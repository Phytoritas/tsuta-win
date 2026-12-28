//! Files written, named and dated through a single handle.
//!
//! Every time a path is opened, Windows asks the virus scanner and every other filter. For small files that
//! takes longer than their contents.
use crate::native::*;
use std::{
    cell::RefCell,
    ffi::c_void,
    fs::{File, Metadata, OpenOptions},
    io::{Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows::{
    Wdk::Storage::FileSystem::{FILE_EA_INFORMATION, FileEaInformation, NtQueryInformationFile},
    Win32::{
        Security::{GetKernelObjectSecurity, PSECURITY_DESCRIPTOR, SECURITY_DESCRIPTOR_RELATIVE},
        Storage::FileSystem::*,
        System::{Com::CoCreateGuid, IO::IO_STATUS_BLOCK},
    },
};

/// A new file that disappears again unless it is finished, also when this program is ended halfway.
pub(crate) struct Fresh {
    file: File,
    path: PathBuf,
    kept: bool,
}

impl Drop for Fresh {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        let _ = self.dispose(
            FILE_DISPOSITION_FLAG_DELETE.0
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS.0
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
        );
    }
}

impl Fresh {
    pub fn create(path: PathBuf) -> Result<Self> {
        let access = FILE_GENERIC_WRITE.0 | FILE_READ_ATTRIBUTES.0 | DELETE.0;
        let file = OpenOptions::new()
            .write(true)
            .access_mode(access)
            .create_new(true)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
            .open(&path)
            .map_err(|e| io_error(&path, e))?;
        Ok(Self {
            file,
            path,
            kept: false,
        })
    }
    fn dispose(&self, flags: u32) -> Result<()> {
        let info = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_INFO_EX_FLAGS(flags),
        };
        unsafe {
            SetFileInformationByHandle(
                raw(&self.file),
                FileDispositionInfoEx,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )
        }
        .map_err(|e| win_error(&self.path, e))
    }
    /// The file no longer goes away with its handle.
    fn stay(&self) -> Result<()> {
        self.dispose(FILE_DISPOSITION_FLAG_ON_CLOSE.0)
    }
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.file
            .write_all(bytes)
            .map_err(|e| io_error(&self.path, e))
    }
    /// Notes where the contents came from.
    pub fn mark(&self, zone: &[u8]) -> Result<()> {
        let mut name = self.path.as_os_str().to_owned();
        name.push(":Zone.Identifier");
        std::fs::write(name, zone).map_err(|e| io_error(&self.path, e))
    }
    /// Sets times and attributes and keeps the file.
    pub fn finish(mut self, basic: &FILE_BASIC_INFO) -> Result<Stamp> {
        self.stay()?;
        set_basic(&self.file, &self.path, basic)?;
        let stamp = Stamp::read(&self.path, &self.file)?;
        self.kept = true;
        let path = std::mem::take(&mut self.path);
        drop(self);
        Ok(stamp.closed(&path))
    }
    /// The same under another name, which must be free.
    fn publish(mut self, to: &Path, basic: &FILE_BASIC_INFO) -> Result<Stamp> {
        self.stay()?;
        set_basic(&self.file, &self.path, basic)?;
        rename_open(&self.file, to)?;
        let mut stamp = Stamp::read(to, &self.file)?;
        if stamp.created() != basic.CreationTime {
            // NTFS gives a file the creation time of one that had its name a moment ago.
            let again = FILE_BASIC_INFO {
                CreationTime: basic.CreationTime,
                ..Default::default()
            };
            set_basic(&self.file, to, &again)?;
            stamp = Stamp::read(to, &self.file)?;
        }
        self.kept = true;
        drop(self);
        Ok(stamp.closed(to))
    }
}

/// Whether a file consists of its contents, times and attributes only. Named streams, extended attributes and
/// classifications of a company need more than that.
fn plain(file: &File) -> bool {
    let mut streams = [0u64; 64];
    let single = unsafe {
        GetFileInformationByHandleEx(
            raw(file),
            FileStreamInfo,
            streams.as_mut_ptr().cast(),
            size_of_val(&streams) as u32,
        )
        .is_ok()
            && (*streams.as_ptr().cast::<FILE_STREAM_INFO>()).NextEntryOffset == 0
    };
    let mut attributes = FILE_EA_INFORMATION::default();
    let mut status = IO_STATUS_BLOCK::default();
    let none = unsafe {
        NtQueryInformationFile(
            raw(file),
            &mut status,
            (&raw mut attributes).cast::<c_void>(),
            size_of_val(&attributes) as u32,
            FileEaInformation,
        )
        .is_ok()
    } && attributes.EaSize == 0;
    single && none && !classified(file)
}

fn classified(file: &File) -> bool {
    const ATTRIBUTE_SECURITY_INFORMATION: u32 = 0x20;
    let mut buffer = [0u64; 32];
    let mut needed = 0;
    let answer = unsafe {
        GetKernelObjectSecurity(
            raw(file),
            ATTRIBUTE_SECURITY_INFORMATION,
            Some(PSECURITY_DESCRIPTOR(buffer.as_mut_ptr().cast())),
            size_of_val(&buffer) as u32,
            &mut needed,
        )
    };
    answer.is_err()
        || unsafe { (*buffer.as_ptr().cast::<SECURITY_DESCRIPTOR_RELATIVE>()).Sacl != 0 }
}

thread_local! {
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Copies a small plain file to a free name. In a folder that is new itself the file has its name from the
/// start, elsewhere it gets the name when it is complete. None when it has more to it or anything is in the way, and then
/// nothing is left behind. The general way in [`crate::copy`] takes over and knows the reason.
pub(crate) fn copy(from: &Path, to: &Path, meta: &Metadata, new_folder: bool) -> Option<Stamp> {
    if meta.file_attributes() & !(KEPT | FILE_ATTRIBUTE_NORMAL.0) != 0 {
        return None;
    }
    let mut source = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_SEQUENTIAL_SCAN.0)
        .open(from)
        .ok()?;
    let original = Stamp::read(from, &source).ok()?;
    if original.size != size(meta) || !plain(&source) {
        return None;
    }
    BUFFER.with_borrow_mut(|buffer| {
        // The second stamp also checks the length. No extra read for EOF on every file.
        buffer.resize(usize::try_from(original.size).ok()?, 0);
        source.read_exact(buffer).ok()?;
        if Stamp::read(from, &source).ok()? != original {
            return None;
        }
        if new_folder {
            let mut target = Fresh::create(to.to_owned()).ok()?;
            target.write(buffer).ok()?;
            return target.finish(&basic(meta)).ok();
        }
        let guid = unsafe { CoCreateGuid() }.ok()?;
        let mut target = Fresh::create(to.with_file_name(format!(".trellis-{guid:?}.tmp"))).ok()?;
        target.write(buffer).ok()?;
        target.publish(to, &basic(meta)).ok()
    })
}
