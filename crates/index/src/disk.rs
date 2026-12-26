//! Reads folders without opening what they hold.

use crate::{
    index::Wide,
    source::{Desk, Details, Listing},
};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, ERROR_PATH_NOT_FOUND, HANDLE,
        },
        Storage::FileSystem::*,
    },
    core::PCWSTR,
};

pub(crate) struct Owned(pub HANDLE);

// A handle may be used and closed on any thread.
unsafe impl Send for Owned {}
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub(crate) fn path_buf(path: &[u16]) -> PathBuf {
    PathBuf::from(OsString::from_wide(path))
}

/// The form without a limit of length, with its closing zero.
pub(crate) fn verbatim(path: &[u16]) -> Wide {
    let prefix = match path {
        [92, 92, 63 | 46, 92, ..] => "",
        [92, 92, ..] => r"\\?\UNC",
        [_, 58, 92, ..] => r"\\?\",
        _ => "",
    };
    let rest = if prefix.len() > 4 { &path[1..] } else { path };
    prefix
        .encode_utf16()
        .chain(rest.iter().copied())
        .chain([0])
        .collect()
}

pub(crate) fn join(folder: &[u16], name: &[u16]) -> Wide {
    let mut path = Vec::with_capacity(folder.len() + name.len() + 1);
    path.extend(folder);
    if path.last() != Some(&92) {
        path.push(92);
    }
    path.extend(name);
    path
}

/// Seconds since 1970 of a file time.
fn seconds(time: i64) -> i64 {
    time / 10_000_000 - 11_644_473_600
}

/// One entry as its folder describes it.
pub(crate) struct Seen<'a> {
    pub name: &'a [u16],
    pub details: Details,
    pub hidden: bool,
    /// Leads somewhere else, or would be fetched from the cloud when it is read.
    pub away: bool,
}

fn seen<'a>(name: &'a [u16], attributes: u32, tag: u32, size: u64, time: i64) -> Seen<'a> {
    let has = |flag: FILE_FLAGS_AND_ATTRIBUTES| attributes & flag.0 != 0;
    Seen {
        name,
        details: Details {
            folder: has(FILE_ATTRIBUTE_DIRECTORY),
            size,
            modified: seconds(time),
        },
        hidden: has(FILE_ATTRIBUTE_HIDDEN) || has(FILE_ATTRIBUTE_SYSTEM),
        away: away(attributes, tag),
    }
}

pub(crate) fn away(attributes: u32, tag: u32) -> bool {
    let has = |flag: FILE_FLAGS_AND_ATTRIBUTES| attributes & flag.0 != 0;
    // The bit tells links and junctions from the tags of cloud files.
    has(FILE_ATTRIBUTE_REPARSE_POINT) && tag & 0x2000_0000 != 0
        || has(FILE_ATTRIBUTE_OFFLINE)
        || has(FILE_ATTRIBUTE_RECALL_ON_OPEN)
        || has(FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
}

/// Memory for one reader, aligned for the records of Windows.
pub(crate) struct Buffer(Vec<u64>);

impl Buffer {
    pub fn new() -> Buffer {
        Buffer(vec![0; 8192])
    }
}

pub(crate) fn open_folder(
    path: &[u16],
    flags: FILE_FLAGS_AND_ATTRIBUTES,
) -> windows::core::Result<Owned> {
    #[cfg(test)]
    if crate::testing::denied(path, flags == FILE_FLAG_OVERLAPPED) {
        return Err(windows::Win32::Foundation::ERROR_ACCESS_DENIED.into());
    }
    let path = verbatim(path);
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | flags,
            None,
        )
    }?;
    Ok(Owned(handle))
}

/// Shows every entry of a folder.
pub(crate) fn read_folder(
    desk: &Desk,
    path: &[u16],
    buffer: &mut Buffer,
    show: impl FnMut(Seen),
) -> windows::core::Result<()> {
    let folder = open_folder(path, FILE_FLAGS_AND_ATTRIBUTES(0))?;
    read_handle(desk, &folder, buffer, show)
}

fn read_handle(
    desk: &Desk,
    folder: &Owned,
    buffer: &mut Buffer,
    mut show: impl FnMut(Seen),
) -> windows::core::Result<()> {
    const NAME: usize = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
    let size = buffer.0.len() * 8;
    loop {
        // Even one directory can fill hundreds of buffers. Finish a read
        // already in flight, then pause before asking Windows for the next.
        if !desk.can_scan() {
            return Err(windows::Win32::Foundation::ERROR_OPERATION_ABORTED.into());
        }
        let read = unsafe {
            GetFileInformationByHandleEx(
                folder.0,
                FileFullDirectoryInfo,
                buffer.0.as_mut_ptr().cast(),
                size as u32,
            )
        };
        if let Err(error) = read {
            // A path that disappeared during enumeration is not a complete empty listing.
            return if error.code() == ERROR_NO_MORE_FILES.to_hresult() {
                Ok(())
            } else {
                Err(error)
            };
        }
        let mut at = 0;
        while at + size_of::<FILE_FULL_DIR_INFO>() <= size {
            // Windows keeps the records aligned to eight bytes and inside the buffer.
            let record = unsafe { buffer.0.as_ptr().byte_add(at).cast::<FILE_FULL_DIR_INFO>() };
            let info = unsafe { &*record };
            let length = (info.FileNameLength as usize).min(size - at - NAME) / 2;
            let name =
                unsafe { std::slice::from_raw_parts(record.byte_add(NAME).cast::<u16>(), length) };
            if name != [46] && name != [46, 46] {
                let bytes = u64::try_from(info.EndOfFile).unwrap_or(0);
                show(seen(
                    name,
                    info.FileAttributes,
                    info.EaSize,
                    bytes,
                    info.LastWriteTime,
                ));
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            at += info.NextEntryOffset as usize;
        }
    }
}

/// The unfiltered drive source, still under the calling user's token.
pub(crate) fn all(
    plan: &crate::folders::Plan,
    desk: &Desk,
    path: &[u16],
    folder: &Owned,
    buffer: &mut Buffer,
) -> windows::core::Result<(Listing, Vec<Wide>)> {
    let mut listing = Listing::default();
    let mut below = Vec::new();
    let saving = desk.signals.writes_in(path);
    read_handle(desk, folder, buffer, |seen| {
        if saving && desk.signals.writes(&join(path, seen.name)) {
            return;
        }
        if seen.details.folder {
            let child = join(path, seen.name);
            if !plan.holds(&child) || plan.is_root(&child) {
                return;
            }
            if !seen.away {
                below.push(child);
            }
        }
        listing.record(seen.name, seen.details, seen.hidden, seen.away);
    })?;
    Ok((listing, below))
}

/// What there is at a path, from its folder. None when there is nothing.
pub(crate) fn look_at<R>(path: &[u16], show: impl FnOnce(Seen) -> R) -> Result<Option<R>, ()> {
    let pattern = verbatim(path);
    let mut data = WIN32_FIND_DATAW::default();
    let search = unsafe {
        FindFirstFileExW(
            PCWSTR(pattern.as_ptr()),
            FindExInfoBasic,
            (&raw mut data).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_FLAGS(0),
        )
    };
    match search {
        Ok(search) => unsafe {
            let _ = FindClose(search);
        },
        Err(error) => {
            let missing = [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND];
            let missing = missing.iter().any(|code| error.code() == code.to_hresult());
            return if missing { Ok(None) } else { Err(()) };
        }
    }
    let length = data
        .cFileName
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(data.cFileName.len());
    let time = data.ftLastWriteTime;
    Ok(Some(show(seen(
        &data.cFileName[..length],
        data.dwFileAttributes,
        data.dwReserved0,
        u64::from(data.nFileSizeHigh) << 32 | u64::from(data.nFileSizeLow),
        i64::from(time.dwHighDateTime) << 32 | i64::from(time.dwLowDateTime),
    ))))
}

/// Which folders are left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rules {
    /// Names in lower case.
    pub skip: Vec<String>,
    /// Whether folders that begin with a dot are left out. They belong to tools.
    pub skip_dots: bool,
}

impl Default for Rules {
    fn default() -> Rules {
        let skip = [
            "appdata",
            "node_modules",
            "target",
            "__pycache__",
            "site-packages",
            "bower_components",
            "venv",
            "$recycle.bin",
            "system volume information",
            "npm-cache",
        ];
        Rules {
            skip: skip.map(str::to_owned).to_vec(),
            skip_dots: true,
        }
    }
}

impl Rules {
    pub(crate) fn skips(&self, name: &[u16]) -> bool {
        if name.first() == Some(&46) && self.skip_dots {
            return true;
        }
        self.skip.iter().any(|skip| {
            skip.len() == name.len()
                && skip.bytes().zip(name).all(|(byte, &unit)| {
                    u16::from(byte)
                        == if matches!(unit, 65..=90) {
                            unit + 32
                        } else {
                            unit
                        }
                })
        })
    }
}

/// Files that mark a folder as made by a program and easily made again.
const MARKS: [&str; 3] = ["CACHEDIR.TAG", "pyvenv.cfg", "conda-meta"];

pub(crate) enum Contents {
    Kept(Listing, Vec<Wide>),
    Shut,
}

/// The entries of a folder that are worth finding, and the folders to go on with. Folders that are
/// kept elsewhere are left out.
pub(crate) fn list(
    desk: &Desk,
    path: &[u16],
    rules: &Rules,
    elsewhere: impl Fn(&[u16]) -> bool,
    buffer: &mut Buffer,
    root: bool,
) -> windows::core::Result<Contents> {
    let mut listing = Listing::default();
    let mut below = Vec::new();
    let mut marked = false;
    let saving = desk.signals.writes_in(path);
    read_folder(desk, path, buffer, |seen| {
        if saving && desk.signals.writes(&join(path, seen.name)) {
            return;
        }
        marked |= MARKS
            .iter()
            .any(|mark| seen.name.iter().copied().eq(mark.encode_utf16()));
        if seen.hidden || seen.details.folder && (rules.skips(seen.name) || elsewhere(seen.name)) {
            return;
        }
        if seen.details.folder && !seen.away {
            below.push(seen.name.to_vec());
        }
        listing.record(seen.name, seen.details, seen.hidden, seen.away);
    })?;
    // A chosen root is read even if it has a cache marker.
    Ok(if marked && !root {
        Contents::Shut
    } else {
        Contents::Kept(listing, below)
    })
}
