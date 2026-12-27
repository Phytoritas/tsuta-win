//! The administrator owns one journal. The caller supplies switches, never an executable or a backup.

use super::registry::{load, read, save};
use super::search::Search;
use super::windows::{components, interactive_user, open, user};
use super::{Part, State, reader};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::HSTRING;

pub(crate) struct Lock(HANDLE);

impl Lock {
    pub(crate) fn acquire(name: &str) -> io::Result<Self> {
        let name = HSTRING::from(format!(r"Global\TsutaWin.Components.{name}"));
        unsafe {
            let handle = CreateMutexW(None, false, &name)?;
            match WaitForSingleObject(handle, 0) {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
                _ => {
                    let _ = CloseHandle(handle);
                    Err(io::ErrorKind::WouldBlock.into())
                }
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Record {
    accounts: BTreeMap<String, Account>,
    search: Option<Search>,
}

#[derive(Serialize, Deserialize)]
struct Account {
    bits: u16,
    build: String,
    /// The former and requested parts may both need undoing if power was lost.
    pending: Option<u16>,
}

pub(crate) struct Installed {
    pub(crate) state: State,
    pub(crate) folder: PathBuf,
}

fn valid_build(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn program(folder: &Path) -> PathBuf {
    folder.join("tsuta-win.exe")
}

fn no_links(folder: &Path) -> bool {
    let normal = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|file| file.file_attributes() & 0x400 == 0);
    folder.ancestors().take(4).all(normal) && normal(&program(folder)) && normal(&folder.join("tsuta-tools.exe"))
}

pub(crate) fn installed() -> io::Result<Option<Installed>> {
    let record: Record = load(HKEY_LOCAL_MACHINE)?;
    if record.accounts.is_empty() {
        return Ok(None);
    }
    installation(&record, &user()?)
}

/// More expensive checks belong in the settings worker, not in the launcher.
pub(crate) fn inspect() -> io::Result<(State, Option<Installed>)> {
    let record: Record = load(HKEY_LOCAL_MACHINE)?;
    let id = user()?;
    let installed = installation(&record, &id)?;
    let mut state = installed.as_ref().map(|i| i.state).unwrap_or_default();
    state.shared_search = record.another_search_owner(&id);
    if let Some(bundle) = &installed
        && state.enabled(Part::FileTables)
    {
        state.repair |= !reader::applied(&id, &program(&bundle.folder)).unwrap_or(false);
    }
    if state.enabled(Part::WindowsSearch) {
        state.repair |= record.search.is_none_or(|search| !search.applied().unwrap_or(false));
    }
    Ok((state, installed))
}

fn installation(record: &Record, id: &str) -> io::Result<Option<Installed>> {
    let Some(account) = record.accounts.get(id) else { return Ok(None) };
    if !valid_build(&account.build) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let folder = components()?.join(id).join(&account.build);
    let repair = account.pending.is_some() || !no_links(&folder);
    Ok(Some(Installed { state: State { bits: account.bits, repair, ..State::default() }, folder }))
}

pub(crate) fn remnants() -> io::Result<bool> {
    Ok(read(HKEY_LOCAL_MACHINE, r"Software\Tsuta Win\Components\Packages", &user()?)?.is_some())
}

pub(crate) fn setup(request: u16) -> io::Result<Option<Installed>> {
    let package = std::env::current_exe()?.with_file_name("tsuta-components.exe");
    if !package.is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Tsuta Win components are missing"));
    }
    let mut args = format!("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /OWNER={} /PARTS={request}", user()?);
    // When troubleshooting an install, let Inno choose its own log file.
    // Never forward a filename from the caller to an elevated process.
    if std::env::var_os("TSUTA_COMPONENT_LOG").is_some_and(|value| value == "1") {
        args.push_str(" /LOG");
    }
    open(package.as_os_str(), args.as_ref(), package.parent(), true, true)?;
    let installed = installed()?;
    if installed.as_ref().map_or(request != 0, |i| i.state.bits != request || i.state.repair) || (request == 0 && remnants()?) {
        return Err(io::Error::other("Windows settings did not match the requested changes"));
    }
    Ok(installed)
}

fn trusted_build(owner: &str) -> io::Result<String> {
    let exe = std::env::current_exe()?;
    let build = exe.parent().and_then(Path::file_name).and_then(|name| name.to_str()).unwrap_or_default();
    let folder = components()?.join(owner).join(build);
    if !valid_build(build) || program(&folder) != exe || !no_links(&folder) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(build.to_owned())
}

/// The reader cannot be started with an arbitrary SID or out of a writable installation.
pub(crate) fn reader_allowed(owner: &str) -> io::Result<bool> {
    if user()? != "S-1-5-18" {
        return Ok(false);
    }
    let record: Record = load(HKEY_LOCAL_MACHINE)?;
    let Some(account) = record.accounts.get(owner) else { return Ok(false) };
    Ok(account.bits & Part::FileTables.bit() != 0 && trusted_build(owner)? == account.build)
}

impl Record {
    fn save(&self) -> io::Result<()> {
        let empty = self.accounts.is_empty() && self.search.is_none();
        save(HKEY_LOCAL_MACHINE, (!empty).then_some(self))
    }

    fn another_search_owner(&self, owner: &str) -> bool {
        self.accounts.iter().any(|(id, account)| id != owner && account.bits & Part::WindowsSearch.bit() != 0)
    }
}

pub(crate) fn apply(owner: &str, bits: u16) -> io::Result<()> {
    if bits & !State::MACHINE != 0 || (owner != user()? && owner != interactive_user()?) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let _lock = Lock::acquire("Machine")?;
    let build = trusted_build(owner)?;
    let mut record: Record = load(HKEY_LOCAL_MACHINE)?;
    let before = record.accounts.get(owner).map_or(0, |a| a.bits | a.pending.unwrap_or_default());
    let search = bits & Part::WindowsSearch.bit() != 0;
    let reader = bits & Part::FileTables.bit() != 0;
    let had_reader = before & Part::FileTables.bit() != 0;
    let exe = std::env::current_exe()?;
    let wanted = reader.then_some(exe.as_path());
    let task =
        reader::prepare(owner, wanted, had_reader).map_err(|e| io::Error::other(format!("Inspecting the file reader: {e}")))?;
    let had_search = before & Part::WindowsSearch.bit() != 0;
    let another = record.another_search_owner(owner);
    if search {
        let saved = match &mut record.search {
            Some(saved) => saved,
            None => record.search.insert(Search::prepare()?),
        };
        saved.remember_service()?;
    }
    record.accounts.insert(owner.into(), Account { bits, build, pending: Some(before) });
    record.save()?;
    if let Some(saved) = &record.search
        && (search || (had_search && !another))
    {
        saved.set(search).map_err(|e| io::Error::other(format!("Changing Windows Search: {e}")))?;
        if !search {
            record.search = None;
        }
    }
    if let Some(task) = task {
        task.set(owner, wanted).map_err(|e| io::Error::other(format!("Changing the file reader: {e}")))?;
    }
    if bits == 0 {
        record.accounts.remove(owner);
    } else if let Some(account) = record.accounts.get_mut(owner) {
        account.pending = None;
    }
    record.save()
}

#[test]
fn only_the_last_account_restores_search() {
    let mut record = Record::default();
    for user in ["first", "second"] {
        record.accounts.insert(user.into(), Account { bits: Part::WindowsSearch.bit(), build: String::new(), pending: None });
    }
    assert!(record.another_search_owner("first"));
    record.accounts.remove("first");
    assert!(!record.another_search_owner("second"));
    assert!(!valid_build(r"..\other"));
    assert!(valid_build(&"a".repeat(64)));
}
