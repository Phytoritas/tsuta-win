use crate::api::*;
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::Path,
};
use windows::{
    Win32::{
        Foundation::{FILETIME, HANDLE},
        Storage::FileSystem::*,
    },
    core::{Error, PCWSTR},
};

pub(crate) fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

pub(crate) fn path_buf(path: &Path) -> Vec<u16> {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let raw = wide(absolute.as_os_str());
    if raw.starts_with(&[92, 92, 63, 92]) || raw.starts_with(&[92, 92, 46, 92]) {
        return raw;
    }
    if raw.starts_with(&[92, 92]) {
        return r"\\?\UNC\"
            .encode_utf16()
            .chain(raw[2..].iter().copied())
            .collect();
    }
    if raw.get(1) == Some(&58) && raw.get(2) == Some(&92) {
        return r"\\?\".encode_utf16().chain(raw).collect();
    }
    raw
}

pub(crate) fn terminated(buf: &[u16]) -> &[u16] {
    &buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]
}

fn stamp(t: FILETIME) -> FileTime {
    FileTime(((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64)
}

pub(crate) fn offline(flags: u32) -> bool {
    flags
        & (FILE_ATTRIBUTE_OFFLINE.0
            | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0)
        != 0
}

/// A WSL share can start a distribution on the first read, even of an icon.
pub fn is_wsl(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => {
            server.eq_ignore_ascii_case("wsl.localhost") || server.eq_ignore_ascii_case("wsl$")
        }
        _ => false,
    }
}
pub(crate) fn hidden(flags: u32) -> bool {
    flags & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0
}
/// A copy of our own that is still being written, `.trellis-{GUID}.tmp`.
fn unfinished(name: &[u16]) -> bool {
    let ascii = |text: &str, part: &[u16]| part.iter().copied().eq(text.encode_utf16());
    name.len() == 49 && ascii(".trellis-", &name[..9]) && ascii(".tmp", &name[45..])
}

fn entry(data: &WIN32_FIND_DATAW, name: &[u16]) -> Entry {
    let attributes = data.dwFileAttributes;
    Entry {
        name: OsString::from_wide(name),
        folder: attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
        size: ((data.nFileSizeHigh as u64) << 32) | data.nFileSizeLow as u64,
        modified: stamp(data.ftLastWriteTime),
        created: stamp(data.ftCreationTime),
        attributes,
        hidden: hidden(attributes) || unfinished(name),
        link: is_link(data),
        online_only: offline(attributes),
    }
}

struct Find(HANDLE);
impl Drop for Find {
    fn drop(&mut self) {
        unsafe {
            let _ = FindClose(self.0);
        }
    }
}
// RECALL_ON_OPEN is reported by directory enumeration. Opening a placeholder
// just to inspect metadata can already trigger hydration on some providers.
pub(crate) fn attributes(path: &Path) -> Option<u32> {
    let (flags, link) = lookup(path)?;
    if !offline(flags) && link {
        let target = std::fs::canonicalize(path).ok()?;
        let (target_flags, nested) = lookup(&target)?;
        return (!nested).then_some(target_flags);
    }
    Some(flags)
}
fn first(p: &[u16]) -> Option<WIN32_FIND_DATAW> {
    let mut data = WIN32_FIND_DATAW::default();
    let result = unsafe {
        FindFirstFileExW(
            PCWSTR(p.as_ptr()),
            FindExInfoBasic,
            (&raw mut data).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_FLAGS(0),
        )
    };
    let _search = Find(result.ok()?);
    Some(data)
}

/// Use only the directory record. Do not resolve links or open placeholders.
pub fn named(path: &Path) -> Option<Entry> {
    record(path).map(|(entry, _)| entry)
}

pub(crate) fn record(path: &Path) -> Option<(Entry, FileTime)> {
    let data = first(&path_buf(path))?;
    Some((
        entry(&data, terminated(&data.cFileName)),
        stamp(data.ftLastAccessTime),
    ))
}

fn lookup(path: &Path) -> Option<(u32, bool)> {
    let p = path_buf(path);
    if let Some(data) = first(&p) {
        return Some((data.dwFileAttributes, is_link(&data)));
    }
    // Roots and paths ending in a separator cannot be used as file patterns.
    let flags = unsafe { GetFileAttributesW(PCWSTR(p.as_ptr())) };
    (flags != INVALID_FILE_ATTRIBUTES).then_some((flags, false))
}
fn is_link(data: &WIN32_FIND_DATAW) -> bool {
    // The name-surrogate bit distinguishes junctions and symlinks from cloud tags.
    data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        && data.dwReserved0 & 0x2000_0000 != 0
}
pub(crate) fn visit(path: &Path, accept: impl FnMut(Entry, &[u16]) -> bool) -> Result<(), Failure> {
    visit_with(path, FIND_FIRST_EX_FLAGS(0), accept)
}
/// Columns usually consume a whole directory. Larger transfers reduce
/// round trips for long names, especially in WinSxS.
pub(crate) fn column(
    path: &Path,
    mut accept: impl FnMut(Entry, &[u16]) -> bool,
) -> Result<(), Failure> {
    let mut started = false;
    let result = visit_with(path, FIND_FIRST_EX_LARGE_FETCH, |e, n| {
        started = true;
        accept(e, n)
    });
    if !started && matches!(&result,Err(e) if matches!(e.code,50|87)) {
        return visit(path, accept);
    }
    result
}
fn visit_with(
    path: &Path,
    flags: FIND_FIRST_EX_FLAGS,
    mut accept: impl FnMut(Entry, &[u16]) -> bool,
) -> Result<(), Failure> {
    let pattern = path_buf(&path.join("*"));
    let mut data = WIN32_FIND_DATAW::default();
    let search = unsafe {
        FindFirstFileExW(
            PCWSTR(pattern.as_ptr()),
            FindExInfoBasic,
            (&raw mut data).cast(),
            FindExSearchNameMatch,
            None,
            flags,
        )
    };
    let h = match search {
        Ok(h) => Find(h),
        Err(e) if win32(&e) == 2 => {
            // Some redirectors return FILE_NOT_FOUND on a valid, empty folder.
            let p = path_buf(path);
            let flags = unsafe { GetFileAttributesW(PCWSTR(p.as_ptr())) };
            if flags != INVALID_FILE_ATTRIBUTES && flags & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                return Ok(());
            }
            return Err(failure(e));
        }
        Err(e) => return Err(failure(e)),
    };
    loop {
        let name = terminated(&data.cFileName);
        if name != [46] && name != [46, 46] && !accept(entry(&data, name), name) {
            return Ok(());
        }
        if let Err(e) = unsafe { FindNextFileW(h.0, &mut data) } {
            return if win32(&e) == 18 {
                Ok(())
            } else {
                Err(failure(e))
            };
        }
    }
}
fn win32(e: &Error) -> u32 {
    let code = e.code().0 as u32;
    if code >> 16 == 0x8007 {
        code & 0xffff
    } else {
        code
    }
}
pub(crate) fn failure(e: Error) -> Failure {
    let code = win32(&e);
    let reason = match code {
        2 | 3 | 267 => Reason::NotFound,
        5 | 65 | 1314 => Reason::AccessDenied,
        15 | 21 | 1117 | 1167 => Reason::NotReady,
        53 | 54 | 55 | 59 | 64 | 67 | 121 | 1201 | 1222 | 1231 | 1232 | 2250 => {
            Reason::NetworkUnavailable
        }
        _ => Reason::Other,
    };
    Failure {
        code,
        reason,
        message: reason.message().to_owned(),
    }
}
