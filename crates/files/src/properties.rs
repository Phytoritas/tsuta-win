//! Read on the Properties worker. Listing the contents never opens a child file.
use crate::{api::*, images, scan};
use std::{
    fs::OpenOptions,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    Win32::{Foundation::HANDLE, Storage::FileSystem::*, UI::Shell::*},
    core::{HSTRING, PCWSTR, PWSTR},
};

#[derive(Debug)]
pub struct Volume {
    pub name: String,
    pub system: String,
    pub capacity: u64,
    pub free: u64,
}

pub fn volume(root: &Path) -> Option<Volume> {
    let root = HSTRING::from(root);
    let (mut name, mut system) = ([0; 261], [0; 261]);
    let (mut free, mut capacity) = (0, 0);
    unsafe {
        GetVolumeInformationW(&root, Some(&mut name), None, None, None, Some(&mut system)).ok()?;
        GetDiskFreeSpaceExW(&root, Some(&mut free), Some(&mut capacity), None).ok()?;
    }
    Some(Volume {
        name: String::from_utf16_lossy(scan::terminated(&name)),
        system: String::from_utf16_lossy(scan::terminated(&system)),
        free,
        capacity,
    })
}

/// Both times and the recall flags come from FindFirstFile.
pub fn record(path: &Path) -> Option<(Entry, FileTime)> {
    scan::record(path)
}

pub fn file_type(path: &Path, attributes: u32) -> String {
    let _apartment = images::Apartment::enter();
    images::type_name(path, attributes)
}

pub fn opens_with(path: &Path) -> Option<String> {
    let extension = HSTRING::from(format!(".{}", path.extension()?.to_str()?));
    let _apartment = images::Apartment::enter();
    let mut name = [0; 1024];
    let mut n = name.len() as u32;
    unsafe {
        AssocQueryStringW(
            ASSOCF_NOTRUNCATE,
            ASSOCSTR_FRIENDLYAPPNAME,
            &extension,
            PCWSTR::null(),
            Some(PWSTR(name.as_mut_ptr())),
            &mut n,
        )
        .ok()
        .ok()?;
    }
    let name = String::from_utf16_lossy(scan::terminated(&name));
    (!name.trim().is_empty()).then_some(name)
}

pub fn allocation(path: &Path, entry: &Entry) -> Option<u64> {
    if entry.folder || entry.link || entry.online_only {
        return None;
    }
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
        .ok()?;
    let mut info = FILE_STANDARD_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
        )
        .ok()?;
    }
    info.AllocationSize.try_into().ok()
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub totals: FolderTotals,
    pub partial: bool,
}

impl Count {
    /// A folder's own size is the size of what lies below it.
    pub fn add(&mut self, entry: &Entry) {
        if entry.folder {
            self.totals.folders += 1;
        } else {
            self.totals.files += 1;
            self.totals.bytes = self.totals.bytes.saturating_add(entry.size);
        }
    }

    pub fn below(
        mut self,
        mut folders: Vec<PathBuf>,
        cancelled: impl Fn() -> bool,
        mut report: impl FnMut(Self),
    ) {
        let mut last = Instant::now();
        while let Some(folder) = folders.pop() {
            if cancelled() {
                return;
            }
            // The folder may have been replaced by a junction since its parent was listed.
            if !scan::named(&folder).is_some_and(|e| e.folder && !e.link && !e.online_only) {
                self.partial = true;
                continue;
            }
            let result = scan::column(&folder, |entry, _| {
                if cancelled() {
                    return false;
                }
                self.add(&entry);
                if entry.folder && !entry.link {
                    if entry.online_only {
                        self.partial = true;
                    } else {
                        folders.push(folder.join(&entry.name));
                    }
                }
                if last.elapsed() >= Duration::from_millis(150) {
                    report(self);
                    last = Instant::now();
                }
                true
            });
            self.partial |= result.is_err();
        }
        if !cancelled() {
            self.totals.complete = true;
            report(self);
        }
    }
}
