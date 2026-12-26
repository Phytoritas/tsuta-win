//! Switching an entry changes only its Task Manager approval record.
//! The sign-in shell consumes eligible RunOnce values separately.
mod packages;
mod sign_in;
pub(crate) use sign_in::start;
mod watch;
pub use watch::Watch;

use crate::text::taken;
use crate::windows::Program;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::Foundation::{E_INVALIDARG, ERROR_FILE_NOT_FOUND};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, PWSTR, Result};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Run,
    Run32,
    Folder,
    Package,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub source: Source,
    pub machine: bool,
    /// Value name, entire shortcut filename or family and task ID.
    pub name: String,
}

impl Key {
    fn approved(&self) -> HSTRING {
        let branch = match self.source {
            Source::Run => "Run",
            Source::Run32 => "Run32",
            Source::Folder => "StartupFolder",
            Source::Package => unreachable!(),
        };
        HSTRING::from(format!(r"{APPROVED}\{branch}"))
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub key: Key,
    pub label: String,
    pub program: Arc<Program>,
    pub on: bool,
    pub settings: bool,
}

fn flags(note: &[u8]) -> Option<u32> {
    let bytes: &[u8; 12] = note.try_into().ok()?;
    Some(u32::from_le_bytes(bytes[..4].try_into().ok()?))
}

fn record(previous: u32, on: bool, now: u64) -> [u8; 12] {
    let mut bytes = [0u8; 12];
    let state = (previous & !3) | if on { 2 } else { 3 };
    bytes[..4].copy_from_slice(&state.to_le_bytes());
    if !on {
        bytes[4..].copy_from_slice(&now.to_le_bytes());
    }
    bytes
}

fn state(root: HKEY, key: &HSTRING, name: &HSTRING) -> Result<u32> {
    let mut note = [0u8; 12];
    let mut size = note.len() as u32;
    let result = unsafe {
        RegGetValueW(
            root,
            key,
            name,
            RRF_RT_REG_BINARY,
            None,
            Some(note.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if result == ERROR_FILE_NOT_FOUND {
        return Ok(2);
    }
    result.ok()?;
    flags(&note[..size as usize]).ok_or_else(|| E_INVALIDARG.into())
}

pub(crate) fn enabled(root: HKEY, key: &HSTRING, name: &HSTRING) -> Result<bool> {
    Ok(state(root, key, name)? & 1 == 0)
}

pub(crate) fn set(key: &HSTRING, name: &HSTRING, on: bool) -> Result<()> {
    let old = state(HKEY_CURRENT_USER, key, name)?;
    let now = unsafe { GetSystemTimeAsFileTime() };
    let bytes = record(
        old,
        on,
        u64::from(now.dwHighDateTime) << 32 | u64::from(now.dwLowDateTime),
    );
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            REG_BINARY.0,
            Some(bytes.as_ptr().cast()),
            bytes.len() as u32,
        )
    }
    .ok()
}

/// Only keys read from the current user's two locations can ever be written.
pub fn switch(entry: &Entry, on: bool) -> Result<()> {
    let k = &entry.key;
    if k.machine || entry.settings || !matches!(k.source, Source::Run | Source::Folder) {
        return Err(E_INVALIDARG.into());
    }
    let file = match k.source {
        Source::Run => command(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN),
            &HSTRING::from(&k.name),
        ),
        _ => folder(false)
            .map(|p| p.join(&k.name))
            .filter(|p| p.is_file()),
    };
    if file.is_none() || file != entry.program.path {
        return Err(E_INVALIDARG.into());
    }
    set(&k.approved(), &HSTRING::from(&k.name), on)
}

fn entry(root: HKEY, source: Source, name: String, label: String, path: PathBuf) -> Entry {
    let key = Key {
        source,
        machine: root == HKEY_LOCAL_MACHINE,
        name,
    };
    let on = enabled(root, &key.approved(), &HSTRING::from(&key.name));
    let settings = key.machine || on.is_err();
    Entry {
        key,
        label,
        program: Arc::new(Program::new(Some(path), None)),
        on: on.unwrap_or(false),
        settings,
    }
}

fn folder(machine: bool) -> Option<PathBuf> {
    let id = if machine {
        FOLDERID_CommonStartup
    } else {
        FOLDERID_Startup
    };
    let path = unsafe { SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY, None) }.ok()?;
    taken(path).map(PathBuf::from)
}

fn executable(line: &str) -> Option<PathBuf> {
    let text = line.trim_start();
    let file = if let Some(quoted) = text.strip_prefix('"') {
        quoted.split_once('"')?.0
    } else if let Some(end) = text.as_bytes().windows(4).enumerate().find_map(|(at, w)| {
        if !w.eq_ignore_ascii_case(b".exe")
            || text
                .as_bytes()
                .get(at + 4)
                .is_some_and(|ch| !ch.is_ascii_whitespace())
        {
            return None;
        }
        let prefix = &text[..at];
        let first = prefix.split_whitespace().next().unwrap_or("");
        // An executable named in a bare command's arguments isn't
        // the command itself. Retain compatibility with unquoted paths.
        (!prefix.contains('"') && (first == prefix || first.contains(['\\', '/']))).then_some(at)
    }) {
        &text[..end + 4]
    } else {
        text.split_whitespace().next()?
    };
    (!file.is_empty()).then(|| PathBuf::from(file))
}

fn command(root: HKEY, key: &HSTRING, name: &HSTRING) -> Option<PathBuf> {
    let mut data = vec![0u16; 32768];
    let mut bytes = size_of_val(&data[..]) as u32;
    unsafe {
        RegGetValueW(
            root,
            key,
            name,
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    executable(&crate::text::until_end(&data))
}

struct Open(HKEY);

impl Open {
    fn key(root: HKEY, path: &HSTRING, access: REG_SAM_FLAGS) -> Option<Self> {
        let mut key = HKEY::default();
        unsafe { RegOpenKeyExW(root, path, None, access, &mut key) }
            .is_ok()
            .then_some(Self(key))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn run(root: HKEY, source: Source, entries: &mut Vec<Entry>) {
    let key = HSTRING::from(if source == Source::Run32 {
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run"
    } else {
        RUN
    });
    let Some(open) = Open::key(root, &key, KEY_QUERY_VALUE) else {
        return;
    };
    let mut text = vec![0u16; 16384];
    for i in 0.. {
        let mut length = text.len() as u32;
        if unsafe {
            RegEnumValueW(
                open.0,
                i,
                Some(PWSTR(text.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            )
        }
        .is_err()
        {
            break;
        }
        let name = String::from_utf16_lossy(&text[..length as usize]);
        if !name.is_empty()
            && let Some(file) = command(root, &key, &HSTRING::from(&name))
        {
            entries.push(entry(root, source, name.clone(), name, file));
        }
    }
}

fn files(root: HKEY, path: &Path, entries: &mut Vec<Entry>) {
    let Ok(files) = std::fs::read_dir(path) else {
        return;
    };
    for file in files.flatten() {
        let path = file.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.eq_ignore_ascii_case("desktop.ini") || !path.is_file() {
            continue;
        }
        let label = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        entries.push(entry(root, Source::Folder, name.into(), label, path));
    }
}

fn classic() -> Vec<Entry> {
    let mut entries = Vec::new();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        run(root, Source::Run, &mut entries);
        if root == HKEY_LOCAL_MACHINE && cfg!(target_pointer_width = "64") {
            run(root, Source::Run32, &mut entries);
        }
        if let Some(folder) = folder(root == HKEY_LOCAL_MACHINE) {
            files(root, &folder, &mut entries);
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_bytes_preserve_flags_and_only_disabled_entries_have_a_time() {
        let now = 0x0102030405060708;
        assert_eq!(record(2, false, now), [3, 0, 0, 0, 8, 7, 6, 5, 4, 3, 2, 1]);
        assert_eq!(record(3, true, now), [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(flags(&record(6, false, now)), Some(7));
        assert_eq!(flags(&record(7, true, now)), Some(6));
        assert_eq!(flags(&[2, 0]), None);
        assert_eq!(flags(&[0u8; 13]), None);
    }
    #[test]
    fn names_of_run_commands_remain_separate_from_arguments() {
        let app = Some(PathBuf::from(r"C:\Two Words\Editor.EXE"));
        assert_eq!(executable(r#""C:\Two Words\Editor.EXE" "my file""#), app);
        assert_eq!(executable(r"C:\Two Words\Editor.EXE --hidden"), app);
        assert_eq!(executable(""), None);
    }
}
