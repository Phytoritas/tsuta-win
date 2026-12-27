//! The picture of plain folders. Windows reads it only from a key of the administrators, for every program and every
//! user. With one consent the key gets the path of a file, and from then on a colour or the original picture is only a
//! new content of this file.

use super::super::personal::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use tsuta_ui::emblems::{Emblem, Tone};
use tsuta_ui::ico;
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{RT_GROUP_ICON, RT_ICON, SW_HIDE};
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};

/// The numbers of the stock icons of the shell for a folder and an open one.
const NAMES: [&str; 2] = ["3", "4"];
/// Where Windows itself has the picture in imageres.dll.
const ORIGINAL: u16 = 3;
/// What the program is called with when Windows has asked an administrator.
pub const SET_UP: &str = "--folder-icons";
pub const REMOVE: &str = "--forget-folder-icons";

pub(super) struct Common {
    root: HKEY,
    icons: String,
    own: String,
    /// 32-bit programs have a key of their own.
    views: &'static [REG_SAM_FLAGS],
    folder: PathBuf,
    /// Who makes and removes the file, as in the rights of Windows.
    masters: String,
}

/// What was there before, for each view and value, and who may change the file.
#[derive(Default, Serialize, Deserialize)]
struct Record {
    before: Vec<Before>,
    users: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Before {
    made: bool,
    values: BTreeMap<String, Option<(u32, Vec<u8>)>>,
}

impl Common {
    pub fn here() -> Result<Self> {
        let programs = unsafe {
            let path = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None)?;
            let text = path.to_string();
            CoTaskMemFree(Some(path.0.cast()));
            PathBuf::from(text?)
        };
        Ok(Self {
            root: HKEY_LOCAL_MACHINE,
            icons: r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\Shell Icons".into(),
            own: r"SOFTWARE\Tsuta Win\Folder icons".into(),
            views: &[KEY_WOW64_64KEY, KEY_WOW64_32KEY],
            folder: programs.join(r"Tsuta Win\icons"),
            masters: "BA".into(),
        })
    }

    fn file(&self) -> PathBuf {
        self.folder.join("folder.ico")
    }

    /// The picture as Windows notes it.
    pub fn icon(&self) -> String {
        format!("{},0", self.file().display())
    }

    fn wanted(&self) -> (u32, Vec<u8>) {
        (REG_SZ.0, text(&self.icon()))
    }

    /// Windows looks at our file, and we may change it.
    pub fn ready(&self) -> bool {
        self.installed() && fs::OpenOptions::new().write(true).open(self.file()).is_ok()
    }

    pub fn installed(&self) -> bool {
        self.views.iter().all(|&view| {
            Key::open(self.root, &self.icons, KEY_READ | view).is_ok_and(|key| {
                key.is_some_and(|key| NAMES.iter().all(|name| key.read(name).is_ok_and(|value| value == Some(self.wanted()))))
            })
        })
    }

    fn record(&self) -> Result<Record> {
        let Some(key) = Key::open(self.root, &self.own, KEY_READ | self.views[0])? else { return Ok(Record::default()) };
        let Some((_, bytes)) = key.read("before")? else { return Ok(Record::default()) };
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// Runs as administrator. The file shows the picture of Windows until the user chooses a colour.
    pub fn set_up(&self, user: &str) -> Result<()> {
        let mut record = self.record()?;
        if !record.users.iter().any(|known| known == user) {
            record.users.push(user.to_owned());
        }
        fs::create_dir_all(&self.folder)?;
        protect(&self.folder, &self.masters, &record.users)?;
        if !self.file().try_exists()? {
            fs::write(self.file(), original(ORIGINAL)?)?;
        }
        let known = record.before.len() == self.views.len();
        let keys = self.views.iter().map(|&view| Key::create(self.root, &self.icons, KEY_READ | KEY_WRITE | view));
        let keys = keys.collect::<Result<Vec<_>>>()?;
        if !known {
            record.before.clear();
            for (key, made) in &keys {
                let values = NAMES.iter().map(|&name| Ok((name.to_owned(), key.read(name)?)));
                record.before.push(Before { made: *made, values: values.collect::<Result<_>>()? });
            }
        }
        let own = Key::create(self.root, &self.own, KEY_READ | KEY_WRITE | self.views[0])?.0;
        own.write("before", &(REG_BINARY.0, serde_json::to_vec(&record)?))?;
        for (key, _) in &keys {
            for name in NAMES {
                key.write(name, &self.wanted())?;
            }
        }
        Ok(())
    }

    /// Runs as administrator. Values somebody else has written since then stay.
    pub fn remove(&self) -> Result<()> {
        let record = self.record()?;
        for (&view, before) in self.views.iter().zip(&record.before) {
            let Some(key) = Key::open(self.root, &self.icons, KEY_READ | KEY_WRITE | view)? else { continue };
            let ours = text(&format!("{}\\", self.folder.display()));
            for (name, value) in &before.values {
                if key.read(name)?.is_some_and(|(_, now)| now.starts_with(&ours[..ours.len() - 2])) {
                    match value {
                        Some(value) => key.write(name, value)?,
                        None => key.remove(name)?,
                    }
                }
            }
            let empty = key.is_empty();
            drop(key);
            if before.made && empty {
                unsafe { RegDeleteKeyExW(self.root, &HSTRING::from(&self.icons), view.0, None) }.ok()?;
            }
        }
        for file in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            if file.path().extension().is_some_and(|kind| kind == "ico") {
                fs::remove_file(file.path())?;
            }
        }
        // Only when they are empty.
        let _ = fs::remove_dir(&self.folder);
        let _ = self.folder.parent().map(fs::remove_dir);
        for path in [Some(self.own.as_str()), self.own.rsplit_once('\\').map(|(parent, _)| parent)].into_iter().flatten() {
            unsafe {
                let _ = RegDeleteKeyExW(self.root, &HSTRING::from(path), self.views[0].0, None);
            }
        }
        Ok(())
    }

    /// Fills the file with a colour, or with the picture of Windows. Tells whether anything changed.
    pub fn paint(&self, tone: Option<Tone>) -> Result<bool> {
        let picture = match tone {
            Some(tone) => ico::folder(Emblem::Folder(tone), None)?,
            None => original(ORIGINAL)?,
        };
        replace(&self.file(), &picture)
    }
}

/// As the registry keeps it.
pub(super) fn text(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// The user may write into the file but not make new ones beside it.
fn replace(path: &Path, content: &[u8]) -> Result<bool> {
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let mut before = Vec::new();
    file.read_to_end(&mut before)?;
    if before == content {
        return Ok(false);
    }
    file.rewind()?;
    file.write_all(content)?;
    file.set_len(content.len() as u64)?;
    Ok(true)
}

/// Everybody reads, also packaged programs. The users who asked for it change the file and nothing else.
fn protect(folder: &Path, masters: &str, users: &[String]) -> Result<()> {
    let mut rules = format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{masters})(A;OICI;0x1200a9;;;BU)(A;OICI;0x1200a9;;;AC)");
    for user in users {
        let mut sid = PSID::default();
        unsafe {
            ConvertStringSidToSidW(&HSTRING::from(user.as_str()), &mut sid)?;
            LocalFree(Some(HLOCAL(sid.0)));
        }
        rules += &format!("(A;OIIO;0x12019f;;;{user})");
    }
    unsafe {
        let mut rights = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(rules), SDDL_REVISION_1, &mut rights, None)?;
        let (mut present, mut list, mut usual) = (BOOL::default(), std::ptr::null_mut(), BOOL::default());
        let read = GetSecurityDescriptorDacl(rights, &mut present, &mut list, &mut usual);
        let what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
        let done = read.and_then(|()| {
            SetNamedSecurityInfoW(&HSTRING::from(folder), SE_FILE_OBJECT, what, None, None, Some(list), None).ok()
        });
        LocalFree(Some(HLOCAL(rights.0)));
        Ok(done?)
    }
}

/// A picture of Windows as a file, exactly as it is in the system.
fn original(id: u16) -> Result<Vec<u8>> {
    struct Library(HMODULE);
    impl Drop for Library {
        fn drop(&mut self) {
            let _ = unsafe { FreeLibrary(self.0) };
        }
    }
    let flags = LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE | LOAD_LIBRARY_SEARCH_SYSTEM32;
    let library = Library(unsafe { LoadLibraryExW(w!("imageres.dll"), None, flags)? });
    let find = |id: u16, kind: PCWSTR| -> Result<Vec<u8>> {
        unsafe {
            let place = FindResourceW(Some(library.0), PCWSTR(id as usize as *const u16), kind);
            if place.is_invalid() {
                return Err(windows::core::Error::from_thread().into());
            }
            let size = SizeofResource(Some(library.0), place) as usize;
            let start = LockResource(LoadResource(Some(library.0), place)?).cast::<u8>();
            Ok(if start.is_null() { Vec::new() } else { std::slice::from_raw_parts(start, size).to_vec() })
        }
    };
    let group = find(id, RT_GROUP_ICON)?;
    let entries = group.get(6..).ok_or("no icon")?.as_chunks::<14>().0;
    let pictures = entries.iter().map(|entry| find(u16::from_le_bytes([entry[12], entry[13]]), RT_ICON));
    let pictures = pictures.collect::<Result<Vec<_>>>()?;
    let mut file = group[..6].to_vec();
    let mut offset = 6 + 16 * entries.len();
    for (entry, picture) in entries.iter().zip(&pictures) {
        file.extend(&entry[..8]);
        file.extend((picture.len() as u32).to_le_bytes());
        file.extend((offset as u32).to_le_bytes());
        offset += picture.len();
    }
    file.extend(pictures.concat());
    Ok(file)
}

pub(super) struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    pub fn open(root: HKEY, path: &str, rights: REG_SAM_FLAGS) -> Result<Option<Key>> {
        let mut key = HKEY::default();
        match unsafe { RegOpenKeyExW(root, &HSTRING::from(path), None, rights, &mut key) } {
            ERROR_FILE_NOT_FOUND => Ok(None),
            other => Ok(other.ok().map(|()| Some(Key(key)))?),
        }
    }

    /// Tells as well whether it is new.
    pub fn create(root: HKEY, path: &str, rights: REG_SAM_FLAGS) -> Result<(Key, bool)> {
        let (mut key, mut how) = (HKEY::default(), REG_CREATE_KEY_DISPOSITION::default());
        let (path, usual) = (HSTRING::from(path), REG_OPTION_NON_VOLATILE);
        unsafe { RegCreateKeyExW(root, &path, None, None, usual, rights, None, &mut key, Some(&mut how)) }.ok()?;
        Ok((Key(key), how == REG_CREATED_NEW_KEY))
    }

    pub fn read(&self, name: &str) -> Result<Option<(u32, Vec<u8>)>> {
        let (name, mut kind, mut size) = (HSTRING::from(name), REG_VALUE_TYPE::default(), 0);
        unsafe {
            match RegQueryValueExW(self.0, &name, None, Some(&mut kind), None, Some(&mut size)) {
                ERROR_FILE_NOT_FOUND => return Ok(None),
                other => other.ok()?,
            }
            let mut bytes = vec![0; size as usize];
            RegQueryValueExW(self.0, &name, None, Some(&mut kind), Some(bytes.as_mut_ptr()), Some(&mut size)).ok()?;
            bytes.truncate(size as usize);
            Ok(Some((kind.0, bytes)))
        }
    }

    pub fn write(&self, name: &str, (kind, bytes): &(u32, Vec<u8>)) -> Result<()> {
        Ok(unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_VALUE_TYPE(*kind), Some(bytes)) }.ok()?)
    }

    pub(super) fn remove(&self, name: &str) -> Result<()> {
        Ok(unsafe { RegDeleteValueW(self.0, &HSTRING::from(name)) }.ok()?)
    }

    pub fn is_empty(&self) -> bool {
        let (mut keys, mut values) = (0, 0);
        let read = unsafe {
            RegQueryInfoKeyW(self.0, None, None, None, Some(&mut keys), None, None, Some(&mut values), None, None, None, None)
        };
        read.is_ok() && keys == 0 && values == 0
    }
}

/// The user of this program as Windows writes it, S-1-5-21 and so on.
fn user() -> Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut room = [0u64; 16];
        let mut size = 0;
        let read = GetTokenInformation(token, TokenUser, Some(room.as_mut_ptr().cast()), size_of_val(&room) as u32, &mut size);
        let _ = CloseHandle(token);
        read?;
        let mut letters = PWSTR::null();
        ConvertSidToStringSidW((*room.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut letters)?;
        let text = letters.to_string();
        LocalFree(Some(HLOCAL(letters.0.cast())));
        Ok(text?)
    }
}

/// Windows asks for the consent of an administrator, and this program does the one step in a process of its own.
pub(super) fn ask(what: &str) -> Result<bool> {
    let program = HSTRING::from(std::env::current_exe()?.as_os_str());
    let words = HSTRING::from(if what == SET_UP { format!("{SET_UP} {}", user()?) } else { what.to_owned() });
    let mut call = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(words.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        match ShellExecuteExW(&mut call) {
            Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(false),
            other => other?,
        }
        if call.hProcess.is_invalid() {
            return Err("no process".into());
        }
        WaitForSingleObject(call.hProcess, INFINITE);
        let mut code = 1;
        let ended = GetExitCodeProcess(call.hProcess, &mut code);
        let _ = CloseHandle(call.hProcess);
        ended?;
        if code == 0 { Ok(true) } else { Err("the folder icons were not set up".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Trial(Common);

    impl Trial {
        fn new(name: &str) -> Self {
            let own = format!(r"Software\Tsuta Test\Win {name} {}", std::process::id());
            Self(Common {
                root: HKEY_CURRENT_USER,
                icons: format!(r"{own}\Shell Icons"),
                own: format!(r"{own}\Folder icons"),
                views: &[KEY_WOW64_64KEY],
                folder: std::env::temp_dir().join(format!("tsuta-folder-icons-{name}-{}", std::process::id())).join("icons"),
                masters: user().unwrap(),
            })
        }
    }

    impl Drop for Trial {
        fn drop(&mut self) {
            let top = self.0.own.rsplit_once('\\').unwrap().0;
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(top)) };
            let _ = fs::remove_dir_all(self.0.folder.parent().unwrap());
        }
    }

    #[test]
    fn everything_is_as_before_after_it_was_removed() {
        let trial = Trial::new("removed");
        let common = &trial.0;
        assert!(!common.ready());
        common.set_up(&user().unwrap()).unwrap();
        assert!(common.ready());
        assert_eq!(fs::read(common.file()).unwrap(), original(ORIGINAL).unwrap());
        // A second consent neither loses the record nor the colour.
        fs::write(common.file(), b"colour").unwrap();
        common.set_up(&user().unwrap()).unwrap();
        assert_eq!(fs::read(common.file()).unwrap(), b"colour");
        assert_eq!(common.record().unwrap().users.len(), 1);
        common.remove().unwrap();
        assert!(!common.installed() && !common.folder.exists());
        assert!(Key::open(common.root, &common.icons, KEY_READ).unwrap().is_none());
        assert!(Key::open(common.root, &common.own, KEY_READ).unwrap().is_none());
    }

    #[test]
    fn the_user_changes_the_files_and_makes_no_others() {
        let folder = std::env::temp_dir().join(format!("tsuta-folder-rights-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("folder.ico");
        fs::write(&file, b"before").unwrap();
        let user = user().unwrap();
        protect(&folder, "BA", std::slice::from_ref(&user)).unwrap();
        let elevated = fs::write(folder.join("other.ico"), b"other").is_ok();
        let changed = replace(&file, b"after").unwrap() && fs::read(&file).unwrap() == b"after";
        let kept = elevated || fs::remove_file(&file).is_err();
        protect(&folder, &user, &[]).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        assert!(changed && kept);
    }

    #[test]
    fn values_of_others_come_back_or_stay() {
        let trial = Trial::new("others");
        let common = &trial.0;
        let theirs = (REG_SZ.0, vec![65, 0, 0, 0]);
        let key = Key::create(common.root, &common.icons, KEY_READ | KEY_WRITE).unwrap().0;
        key.write("3", &theirs).unwrap();
        key.write("29", &theirs).unwrap();
        common.set_up(&user().unwrap()).unwrap();
        assert_eq!(key.read("3").unwrap(), Some(common.wanted()));
        key.write("4", &theirs).unwrap();
        common.remove().unwrap();
        for (name, value) in [("3", Some(&theirs)), ("4", Some(&theirs)), ("29", Some(&theirs))] {
            assert_eq!(key.read(name).unwrap().as_ref(), value, "{name}");
        }
    }

    #[test]
    fn a_colour_and_the_original_change_only_the_files() {
        let trial = Trial::new("colour");
        let common = &trial.0;
        common.set_up(&user().unwrap()).unwrap();
        assert!(common.paint(Some(Tone::Plum)).unwrap());
        assert!(!common.paint(Some(Tone::Plum)).unwrap());
        assert!(common.paint(None).unwrap());
        assert_eq!(fs::read(common.file()).unwrap(), original(ORIGINAL).unwrap());
        assert!(common.ready());
    }
}
