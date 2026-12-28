//! Handle-based identity checks, metadata, links and atomic rename.
mod tracking;
use crate::{api::*, shell::wide, texts::texts};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use trellis_words::words;
use windows::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::*,
        System::{
            IO::DeviceIoControl,
            Ioctl::{FSCTL_GET_REPARSE_POINT, FSCTL_SET_REPARSE_POINT},
            SystemServices::{
                IO_REPARSE_TAG_CLOUD, IO_REPARSE_TAG_MOUNT_POINT, IO_REPARSE_TAG_SYMLINK,
            },
        },
        UI::WindowsAndMessaging::CharUpperBuffW,
    },
    core::PCWSTR,
};

pub(crate) type Result<T> = std::result::Result<T, Failure>;
pub(crate) fn fail(path: &Path, reason: Reason, code: u32) -> Failure {
    let message = match reason {
        Reason::NotFound => words().missing,
        Reason::Changed => words().changed,
        Reason::AccessDenied => words().denied,
        Reason::InUse => words().in_use,
        Reason::DiskFull => words().disk_full,
        Reason::NameInvalid => words().invalid_name,
        Reason::NameTaken => words().name_taken,
        Reason::IntoItself => words().into_itself,
        Reason::RecycleUnavailable => words().no_recycle,
        Reason::Damaged => texts().damaged,
        Reason::Encrypted => texts().encrypted,
        Reason::Unsupported => texts().unsupported,
        Reason::Unsafe => texts().unsafe_archive,
        Reason::Other => words().failed,
    };
    Failure {
        path: path.to_owned(),
        reason,
        code,
        message: message.to_owned(),
    }
}

pub(crate) fn io_error(path: &Path, err: io::Error) -> Failure {
    let code = err.raw_os_error().unwrap_or_default() as u32;
    let reason = match code {
        2 | 3 | 53 | 67 => Reason::NotFound,
        5 | 19 | 1314 => Reason::AccessDenied,
        32 | 33 | 145 | 1224 => Reason::InUse,
        39 | 112 | 1295 => Reason::DiskFull,
        80 | 183 => Reason::NameTaken,
        87 | 123 | 161 | 206 | 267 => Reason::NameInvalid,
        _ => Reason::Other,
    };
    fail(path, reason, code)
}

pub(crate) fn win_error(path: &Path, error: windows::core::Error) -> Failure {
    let code = error.code().0 as u32;
    if code >> 16 == 0x8007 {
        return io_error(path, io::Error::from_raw_os_error((code & 65535) as i32));
    }
    fail(path, Reason::Other, code)
}

// Traditional Win32 paths silently discard terminal dots and spaces.
// Never let an operation intended for one entry mutate its trimmed sibling.
pub(crate) fn safe_path(path: &Path) -> Result<()> {
    let raw = path.as_os_str().as_encoded_bytes();
    let ambiguous = raw
        .split(|c| matches!(*c, b'/' | b'\\'))
        .any(|part| matches!(part.last(), Some(b'.' | b' ')));
    let stream=path.components().any(|part|matches!(part,std::path::Component::Normal(n) if n.as_encoded_bytes().contains(&b':')));
    if ambiguous || stream || raw.iter().any(|c| *c < 32) {
        return Err(fail(path, Reason::NameInvalid, 123));
    }
    Ok(())
}

pub(crate) fn extended(path: &Path) -> Result<Vec<u16>> {
    if !path.is_absolute() {
        return Err(fail(path, Reason::NameInvalid, 123));
    }
    let path = std::path::absolute(path).map_err(|e| io_error(path, e))?;
    let text = wide(&path);
    if text[..text.len() - 1].contains(&0) {
        return Err(fail(&path, Reason::NameInvalid, 123));
    }
    if text.starts_with(&[92, 92, 63, 92]) {
        return Ok(text);
    }
    let mut output = vec![92, 92, 63, 92];
    if text.starts_with(&[92, 92]) {
        output.extend("UNC\\".encode_utf16());
        output.extend_from_slice(&text[2..]);
    } else {
        output.extend(text)
    }
    Ok(output)
}

pub(crate) fn named(parent: &Path, name: &OsStr) -> Result<PathBuf> {
    let text = name.encode_wide().collect::<Vec<_>>();
    let stem = name
        .to_string_lossy()
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if text.is_empty()
        || text.len() > 255
        || text
            .iter()
            .any(|c| matches!(*c, 0..=31 | 34 | 42 | 47 | 58 | 60 | 62 | 63 | 92 | 124))
        || matches!(text.last(), Some(32 | 46))
        || matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || (matches!(stem.get(..3), Some("COM" | "LPT"))
            && matches!(
                stem.get(3..),
                Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            ))
    {
        return Err(fail(parent, Reason::NameInvalid, 123));
    }
    Ok(parent.join(name))
}

pub(crate) fn numbered(path: &Path, folder: bool, index: u64) -> PathBuf {
    let mut name = if folder {
        path.file_name()
    } else {
        path.file_stem()
    }
    .unwrap_or_default()
    .to_owned();
    name.push(format!(" ({index})"));
    if !folder && let Some(ext) = path.extension() {
        name.push(".");
        name.push(ext)
    }
    path.with_file_name(name)
}

pub(crate) fn entry(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error(path, e)),
    }
}

// A hard link's directory entry can lag behind the timestamps read by handle.
pub(crate) fn directory_record(path: &Path) -> Result<(bool, u64)> {
    let name = extended(path)?;
    let mut data = WIN32_FIND_DATAW::default();
    unsafe {
        let search = FindFirstFileExW(
            PCWSTR(name.as_ptr()),
            FindExInfoBasic,
            (&raw mut data).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_FLAGS(0),
        )
        .map_err(|error| win_error(path, error))?;
        let _ = FindClose(search);
    }
    let time = data.ftCreationTime;
    Ok((
        data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime),
    ))
}

pub(crate) fn required(path: &Path) -> Result<Metadata> {
    entry(path)?.ok_or_else(|| fail(path, Reason::NotFound, 2))
}

pub(crate) fn folder(meta: &Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 != 0
}
pub(crate) fn reparse(meta: &Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}
pub(crate) fn size(meta: &Metadata) -> u64 {
    if folder(meta) { 0 } else { meta.file_size() }
}
pub(crate) fn side(path: &Path, meta: &Metadata) -> Side {
    Side {
        path: path.to_owned(),
        folder: folder(meta),
        size: size(meta),
        modified: meta.last_write_time(),
    }
}

// Retry individual, idempotent syscalls only. Never replay a committed
// replacement or recursively retry a completed multi-item request.
pub(crate) fn retry_lock<T>(mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
    let mut delays = [30, 70, 140, 260, 500].into_iter();
    loop {
        match attempt() {
            Err(e) if matches!(e.code, 5 | 32 | 33) => {
                let Some(delay) = delays.next() else {
                    return Err(fail(&e.path, Reason::InUse, e.code));
                };
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
thread_local! { pub(crate) static CROSS_VOLUME:std::cell::Cell<bool>=const{std::cell::Cell::new(false)}; }

pub(crate) fn rename(from: &Path, to: &Path, replace: bool) -> Result<()> {
    #[cfg(test)]
    if CROSS_VOLUME.get() {
        return Err(fail(from, Reason::Other, 17));
    }
    publish_name(from, to, replace, false)
}

/// Gives an open entry a free name on the same drive.
pub(crate) fn rename_open(file: &File, to: &Path) -> Result<()> {
    let name = extended(to)?;
    let start = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let length = size_of_val(name.as_slice());
    // Aligned like the structure, which ends with the name.
    let mut buffer = vec![0u64; (start + length).div_ceil(8).max(4)];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).FileNameLength = (length - 2) as u32;
        let place = buffer.as_mut_ptr().cast::<u8>().add(start).cast::<u16>();
        place.copy_from_nonoverlapping(name.as_ptr(), name.len());
        SetFileInformationByHandle(
            raw(file),
            FileRenameInfo,
            buffer.as_ptr().cast(),
            size_of_val(buffer.as_slice()) as u32,
        )
    }
    .map_err(|e| win_error(to, e))
}

/// Renames through a single handle and tells the versions before and after, the latter when it could be
/// read. None when nothing happened, and then [`rename`] tries again and knows the reason.
pub(crate) fn carry(
    from: &Path,
    to: &Path,
    fits: impl Fn(&Stamp) -> bool,
) -> Option<(Stamp, Option<Stamp>)> {
    #[cfg(test)]
    if CROSS_VOLUME.get() {
        return None;
    }
    let access = DELETE.0 | FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0;
    let file = handle(from, access, SHARE).ok()?;
    let before = Stamp::read(from, &file).ok().filter(fits)?;
    rename_open(&file, to).ok()?;
    let after = || {
        let now = Stamp::read(to, &file)?;
        if now.created == before.created {
            return Ok(now);
        }
        // NTFS gives an entry the creation time of one that had its name a moment ago.
        let basic = FILE_BASIC_INFO {
            CreationTime: before.created,
            ..Default::default()
        };
        set_basic(&file, to, &basic)?;
        Stamp::read(to, &file)
    };
    let after: Result<Stamp> = after();
    drop(file);
    Some((before, after.ok().map(|stamp| stamp.closed(to))))
}

pub(crate) fn publish_name(from: &Path, to: &Path, replace: bool, durable: bool) -> Result<()> {
    let src = extended(from)?;
    let dst = extended(to)?;
    let mut flags = if replace {
        MOVEFILE_REPLACE_EXISTING
    } else {
        MOVE_FILE_FLAGS(0)
    };
    if durable {
        flags |= MOVEFILE_WRITE_THROUGH;
    }
    let mut blocked: Option<(Stamp, Option<Stamp>)> = None;
    retry_lock(|| {
        if let Some((source, target)) = blocked {
            source.check(from, true)?;
            if let Some(stamp) = target {
                stamp.check(to, true)?
            }
        }
        let result = unsafe { MoveFileExW(PCWSTR(src.as_ptr()), PCWSTR(dst.as_ptr()), flags) }
            .map_err(|e| win_error(to, e));
        if let Err(e) = &result
            && matches!(e.code, 5 | 32 | 33)
            && blocked.is_none()
        {
            blocked = Some((
                Stamp::of(from)?,
                if replace { Some(Stamp::of(to)?) } else { None },
            ));
        }
        result
    })
}

/// Two paths are the same place when these are equal. Below a folder, the text continues with a zero, so
/// that a sorted list holds a folder right before its contents.
pub(crate) fn place(path: &Path) -> String {
    let mut units = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if units.starts_with(&[92, 92, 63, 92]) {
        let unc = matches!(units.get(4..8), Some([85 | 117, 78 | 110, 67 | 99, 92]));
        units.drain(if unc { 2..8 } else { 0..4 });
    }
    if !units.is_empty() {
        unsafe { CharUpperBuffW(&mut units) };
    }
    for unit in &mut units {
        if matches!(*unit, 47 | 92) {
            *unit = 0;
        }
    }
    while units.last() == Some(&0) {
        units.pop();
    }
    String::from_utf16_lossy(&units)
}

pub(crate) fn raw(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}
pub(crate) fn handle(path: &Path, access: u32, share: u32) -> Result<File> {
    OpenOptions::new()
        .access_mode(access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .map_err(|e| io_error(path, e))
}

pub(crate) const SHARE: u32 = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0;

/// Two saves to a small file can share all three timestamps, even across
/// handles. Use the file's own journal number when available, without
/// opening a volume, reading file contents or hydrating a cloud item.
fn revision(file: &File, attributes: u32) -> i64 {
    use windows::Win32::System::Ioctl::{FSCTL_READ_FILE_USN_DATA, USN_RECORD_V2, USN_RECORD_V3};
    if attributes
        & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_OFFLINE.0)
        != 0
    {
        return 0;
    }
    let mut data = [0u8; 640];
    let mut returned = 0;
    let read = unsafe {
        DeviceIoControl(
            raw(file),
            FSCTL_READ_FILE_USN_DATA,
            None,
            0,
            Some(data.as_mut_ptr().cast()),
            data.len() as u32,
            Some(&mut returned),
            None,
        )
    };
    if read.is_err() || returned < 8 {
        return 0;
    }
    let offset = match u16::from_le_bytes([data[4], data[5]]) {
        2 => std::mem::offset_of!(USN_RECORD_V2, Usn),
        3 => std::mem::offset_of!(USN_RECORD_V3, Usn),
        _ => return 0,
    };
    if (returned as usize) < offset + 8 {
        return 0;
    }
    i64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Stamp {
    id: (u32, u32, u32),
    pub size: u64,
    created: i64,
    modified: i64,
    changed: i64,
    revision: i64,
}
impl Stamp {
    pub fn created(&self) -> i64 {
        self.created
    }
    pub fn read(path: &Path, file: &File) -> Result<Self> {
        Self::read_info(path, file).map(|(stamp, _)| stamp)
    }
    fn read_info(path: &Path, file: &File) -> Result<(Self, BY_HANDLE_FILE_INFORMATION)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        let mut basic = FILE_BASIC_INFO::default();
        unsafe {
            GetFileInformationByHandle(raw(file), &mut info).map_err(|e| win_error(path, e))?;
            GetFileInformationByHandleEx(
                raw(file),
                FileBasicInfo,
                (&mut basic as *mut FILE_BASIC_INFO).cast(),
                size_of_val(&basic) as u32,
            )
            .map_err(|e| win_error(path, e))?;
        }
        let stamp = Self {
            id: (
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            ),
            size: (info.nFileSizeHigh as u64) << 32 | info.nFileSizeLow as u64,
            created: basic.CreationTime,
            modified: basic.LastWriteTime,
            changed: basic.ChangeTime,
            revision: revision(file, info.dwFileAttributes),
        };
        Ok((stamp, info))
    }
    /// NTFS can append a final close record to the journal. Adopt that
    /// number only when the full file identity and times still agree.
    pub fn closed(self, path: &Path) -> Self {
        if self.revision != 0
            && let Ok(current) = Self::of(path)
            && (Self {
                revision: self.revision,
                ..current
            }) == self
        {
            return current;
        }
        self
    }
    pub fn for_delete(path: &Path, shown: Option<(bool, u64)>) -> Result<Self> {
        let Some((folder, created)) = shown else {
            return Self::of(path);
        };
        let file = handle(path, FILE_READ_ATTRIBUTES.0, SHARE)?;
        let (stamp, info) = Self::read_info(path, &file)?;
        let is_folder = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
        // Providers can expose different times by handle. Opening a hard link can
        // also refresh an older directory entry, so its first record is authoritative.
        if is_folder != folder
            || (stamp.created as u64 != created
                && (is_folder || info.nNumberOfLinks <= 1)
                && directory_record(path)? != (folder, created))
        {
            return Err(fail(path, Reason::Changed, 1006));
        }
        Ok(stamp)
    }
    /// Finish the shell's rename in the file journal before saving the undo
    /// receipt. If another program still has this file open for reading,
    /// NTFS may otherwise append CLOSE when that unrelated reader exits.
    /// Never request a record for a lookup, directory, or cloud placeholder.
    pub fn shell_destination(path: &Path, source: &Self) -> Result<Self> {
        use windows::Win32::System::Ioctl::FSCTL_WRITE_USN_CLOSE_RECORD;
        let file = handle(path, FILE_READ_ATTRIBUTES.0, SHARE)?;
        let mut stamp = Self::read(path, &file)?;
        if stamp.revision != 0 && stamp.same_data(source) {
            let mut usn = 0i64;
            let mut returned = 0;
            let closed = unsafe {
                DeviceIoControl(
                    raw(&file),
                    FSCTL_WRITE_USN_CLOSE_RECORD,
                    None,
                    0,
                    Some((&mut usn as *mut i64).cast()),
                    size_of_val(&usn) as u32,
                    Some(&mut returned),
                    None,
                )
            };
            if closed.is_ok() && returned == size_of_val(&usn) as u32 && usn >= stamp.revision {
                stamp.revision = usn;
            }
        }
        Ok(stamp)
    }
    pub fn of(path: &Path) -> Result<Self> {
        Self::read(path, &handle(path, FILE_READ_ATTRIBUTES.0, SHARE)?)
    }
    pub fn same_volume(&self, other: &Self) -> bool {
        self.id.0 == other.id.0
    }
    pub fn same_id(&self, other: &Self) -> bool {
        self.id == other.id
    }
    pub fn same_item(&self, other: &Self) -> bool {
        self.id == other.id && self.created == other.created
    }
    pub fn same_data(&self, other: &Self) -> bool {
        self.same_id(other) && self.size == other.size && self.modified == other.modified
    }
    pub fn after_rename(&self, path: &Path) -> Result<Self> {
        retry_lock(|| Self::after_publication(path, Some(*self), self.created))
    }
    pub fn after_publication(path: &Path, expected: Option<Self>, creation: i64) -> Result<Self> {
        let published = Self::of(path)?;
        if let Some(original) = expected
            && (published.id != original.id || published.size != original.size)
        {
            return Err(fail(path, Reason::InUse, 1006));
        }
        published.restore_creation(path, creation)
    }
    pub fn after_restore(self, path: &Path, original: &Self) -> Result<Self> {
        retry_lock(|| self.restore_creation(path, original.created))
    }
    fn restore_creation(self, path: &Path, creation: i64) -> Result<Self> {
        let published = self;
        if published.created == creation {
            return Ok(published);
        }
        // NTFS tunneling can give a replacement the *old* destination's
        // creation time. Restore it only on the handle we just verified.
        let handle = handle(
            path,
            FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0,
            SHARE,
        )?;
        if Self::read(path, &handle)? != published {
            return Err(fail(path, Reason::InUse, 1006));
        }
        let basic = FILE_BASIC_INFO {
            CreationTime: creation,
            ..Default::default()
        };
        unsafe {
            SetFileInformationByHandle(
                raw(&handle),
                FileBasicInfo,
                (&basic as *const FILE_BASIC_INFO).cast(),
                size_of_val(&basic) as u32,
            )
        }
        .map_err(|e| win_error(path, e))?;
        drop(handle);
        let current = Self::of(path)?;
        if !published.same_id(&current) {
            return Err(fail(path, Reason::InUse, 1006));
        }
        Ok(current)
    }
    pub fn set_folder_meta(&self, path: &Path, meta: &Metadata) -> Result<Self> {
        let file = handle(
            path,
            FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0,
            SHARE,
        )?;
        if !self.same_item(&Self::read(path, &file)?) {
            return Err(fail(path, Reason::InUse, 1006));
        }
        set_meta_on(&file, path, meta)?;
        Self::read(path, &file)
    }
    /// The check inside an operation of the shell. That lifts the read-only attribute for a moment before it
    /// asks, and nothing but the time of the last change tells.
    pub fn check_in_shell(&self, path: &Path) -> Result<()> {
        let file = handle(path, FILE_READ_ATTRIBUTES.0, SHARE)?;
        let (now, info) = Self::read_info(path, &file)?;
        let readonly = info.dwFileAttributes & FILE_ATTRIBUTE_READONLY.0 != 0;
        let lifted = Self {
            changed: self.changed,
            revision: self.revision,
            ..now
        };
        if self.same_version(path, &now) || (readonly && lifted == *self) {
            return Ok(());
        }
        Err(fail(path, Reason::InUse, 1006))
    }
    pub fn check(&self, path: &Path, contents: bool) -> Result<()> {
        let now = Self::of(path)?;
        if !self.same_item(&now) || (contents && *self != now) {
            return Err(fail(path, Reason::InUse, 1006));
        }
        Ok(())
    }
}

pub(crate) fn check_deletable(path: &Path) -> Result<()> {
    retry_lock(|| deletable(path))
}
/// Fails while someone holds the entry so that it cannot be renamed or deleted.
pub(crate) fn deletable(path: &Path) -> Result<()> {
    handle(path, DELETE.0, SHARE).map(drop)
}
/// A handle that stands in nobody's way.
pub(crate) fn inspect(path: &Path) -> Result<File> {
    handle(path, FILE_READ_ATTRIBUTES.0, SHARE)
}
pub(crate) fn remove_verified(path: &Path, stamp: &Stamp) -> Result<()> {
    Deletion::claim(path, stamp, false)?.remove(path)
}
pub(crate) fn remove_regular(path: &Path, stamp: &Stamp) -> Result<()> {
    Deletion::claim(path, stamp, true)?.remove(path)
}
pub(crate) struct Deletion(File);
impl Deletion {
    pub fn claim(path: &Path, stamp: &Stamp, regular_only: bool) -> Result<Self> {
        // A replacement at this path cannot be removed by this handle.
        let file =
            retry_lock(|| handle(path, DELETE.0 | FILE_READ_ATTRIBUTES.0, FILE_SHARE_READ.0))?;
        if regular_only {
            let mut info = BY_HANDLE_FILE_INFORMATION::default();
            unsafe { GetFileInformationByHandle(raw(&file), &mut info) }
                .map_err(|e| win_error(path, e))?;
            if info.dwFileAttributes
                & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_DEVICE)
                    .0
                != 0
                || info.nNumberOfLinks != 1
            {
                return Err(fail(path, Reason::NameInvalid, 123));
            }
        }
        if Stamp::read(path, &file)? != *stamp {
            return Err(fail(path, Reason::InUse, 32));
        }
        Ok(Self(file))
    }
    pub fn remove(self, path: &Path) -> Result<()> {
        let Self(file) = self;
        let disposition = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_INFO_EX_FLAGS(
                FILE_DISPOSITION_FLAG_DELETE.0 | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
            ),
        };
        let result = unsafe {
            SetFileInformationByHandle(
                raw(&file),
                FileDispositionInfoEx,
                (&disposition as *const FILE_DISPOSITION_INFO_EX).cast(),
                size_of_val(&disposition) as u32,
            )
        };
        if let Err(ref error) = result
            && matches!(error.code().0 as u32, 0x80070001 | 0x80070032 | 0x80070057)
        {
            // Older SMB servers may only support the original disposition class.
            let basic = FILE_DISPOSITION_INFO {
                DeleteFile: true.into(),
            };
            return unsafe {
                SetFileInformationByHandle(
                    raw(&file),
                    FileDispositionInfo,
                    (&basic as *const FILE_DISPOSITION_INFO).cast(),
                    size_of_val(&basic) as u32,
                )
            }
            .map_err(|e| win_error(path, e));
        }
        result.map_err(|e| win_error(path, e))
    }
}

pub(crate) fn set_meta(path: &Path, meta: &Metadata) -> Result<()> {
    let file = handle(path, FILE_WRITE_ATTRIBUTES.0, SHARE)?;
    set_meta_on(&file, path, meta)
}

/// The attributes a copy takes over.
pub(crate) const KEPT: u32 = FILE_ATTRIBUTE_READONLY.0
    | FILE_ATTRIBUTE_HIDDEN.0
    | FILE_ATTRIBUTE_SYSTEM.0
    | FILE_ATTRIBUTE_ARCHIVE.0
    | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED.0
    | FILE_ATTRIBUTE_TEMPORARY.0;

pub(crate) fn basic(meta: &Metadata) -> FILE_BASIC_INFO {
    let attrs = meta.file_attributes() & KEPT;
    FILE_BASIC_INFO {
        CreationTime: meta.creation_time() as i64,
        LastAccessTime: meta.last_access_time() as i64,
        LastWriteTime: meta.last_write_time() as i64,
        ChangeTime: 0,
        FileAttributes: if attrs == 0 {
            FILE_ATTRIBUTE_NORMAL.0
        } else {
            attrs
        },
    }
}

fn set_meta_on(file: &File, path: &Path, meta: &Metadata) -> Result<()> {
    set_basic(file, path, &basic(meta))
}

pub(crate) fn set_basic(file: &File, path: &Path, basic: &FILE_BASIC_INFO) -> Result<()> {
    unsafe {
        SetFileInformationByHandle(
            raw(file),
            FileBasicInfo,
            (basic as *const FILE_BASIC_INFO).cast(),
            size_of_val(basic) as u32,
        )
    }
    .map_err(|e| win_error(path, e))
}

/// Sets times and attributes of a folder this program just made and returns its stamp.
pub(crate) fn finish_folder(path: &Path, basic: &FILE_BASIC_INFO) -> Result<Stamp> {
    let file = handle(
        path,
        FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0,
        SHARE,
    )?;
    set_basic(&file, path, basic)?;
    Stamp::read(path, &file)
}

pub(crate) fn directory(src: &Path, dst: &Path) -> Result<()> {
    let from = extended(src)?;
    let to = extended(dst)?;
    unsafe { CreateDirectoryExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), None) }
        .map_err(|e| win_error(dst, e))
}

pub(crate) fn link(path: &Path, meta: &Metadata) -> Result<bool> {
    if !reparse(meta) {
        return Ok(false);
    }
    let file = handle(path, FILE_READ_ATTRIBUTES.0, SHARE)?;
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            raw(&file),
            FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of_val(&tag) as u32,
        )
    }
    .map_err(|e| win_error(path, e))?;
    match tag.ReparseTag {
        IO_REPARSE_TAG_MOUNT_POINT | IO_REPARSE_TAG_SYMLINK => Ok(true),
        t if t & !0xf000 == IO_REPARSE_TAG_CLOUD => Ok(false),
        _ => Err(fail(path, Reason::Other, 50)),
    }
}

pub(crate) fn copy_link(src: &Path, dst: &Path, meta: &Metadata) -> Result<()> {
    let file = handle(src, 0, SHARE)?;
    let mut data = [0u8; 16384];
    let mut len = 0;
    unsafe {
        DeviceIoControl(
            raw(&file),
            FSCTL_GET_REPARSE_POINT,
            None,
            0,
            Some(data.as_mut_ptr().cast()),
            data.len() as u32,
            Some(&mut len),
            None,
        )
    }
    .map_err(|e| win_error(src, e))?;
    match u32::from_le_bytes(data[..4].try_into().unwrap()) {
        IO_REPARSE_TAG_SYMLINK => {
            let target = fs::read_link(src).map_err(|e| io_error(src, e))?;
            let create = if folder(meta) {
                std::os::windows::fs::symlink_dir
            } else {
                std::os::windows::fs::symlink_file
            };
            create(target, dst).map_err(|e| io_error(dst, e))?;
        }
        IO_REPARSE_TAG_MOUNT_POINT => {
            fs::create_dir(dst).map_err(|e| io_error(dst, e))?;
            let dir = handle(dst, 0x40000000, 0)?;
            unsafe {
                DeviceIoControl(
                    raw(&dir),
                    FSCTL_SET_REPARSE_POINT,
                    Some(data.as_ptr().cast()),
                    len,
                    None,
                    0,
                    Some(&mut len),
                    None,
                )
            }
            .map_err(|e| win_error(dst, e))?;
        }
        _ => return Err(fail(src, Reason::Other, 50)),
    }
    set_meta(dst, meta)
}

pub(crate) fn streams(path: &Path) -> Result<Vec<(OsString, i64)>> {
    struct Search(HANDLE);
    impl Drop for Search {
        fn drop(&mut self) {
            let _ = unsafe { FindClose(self.0) };
        }
    }
    let name = extended(path)?;
    let mut data = WIN32_FIND_STREAM_DATA::default();
    let mut result = Vec::new();
    let search = match unsafe {
        FindFirstStreamW(
            PCWSTR(name.as_ptr()),
            FindStreamInfoStandard,
            (&mut data as *mut WIN32_FIND_STREAM_DATA).cast(),
            None,
        )
    } {
        Ok(handle) => Search(handle),
        Err(e) if matches!(e.code().0 as u32, 0x80070026 | 0x80070001 | 0x80070032) => {
            return Ok(result);
        }
        Err(e) => return Err(win_error(path, e)),
    };
    loop {
        let name = &data.cStreamName[..data
            .cStreamName
            .iter()
            .position(|i| *i == 0)
            .unwrap_or(data.cStreamName.len())];
        let name = OsString::from_wide(name);
        if name != "::$DATA" {
            result.push((name, data.StreamSize))
        }
        if let Err(e) =
            unsafe { FindNextStreamW(search.0, (&mut data as *mut WIN32_FIND_STREAM_DATA).cast()) }
        {
            if e.code().0 as u32 != 0x80070026 {
                return Err(win_error(path, e));
            }
            break;
        }
    }
    result.sort();
    Ok(result)
}
