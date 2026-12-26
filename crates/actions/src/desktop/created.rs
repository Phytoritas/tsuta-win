//! A ShellNew handler chooses the file name, sometimes in another process.
use crate::shell::wide;
use std::{
    collections::HashSet,
    ffi::OsString,
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::*,
        System::Threading::WaitForSingleObject,
    },
    core::PCWSTR,
};

struct Changes(HANDLE);

impl Drop for Changes {
    fn drop(&mut self) {
        let _ = unsafe { FindCloseChangeNotification(self.0) };
    }
}

pub(super) struct Watch<'a> {
    folder: &'a Path,
    names: HashSet<OsString>,
    changes: Changes,
}

impl<'a> Watch<'a> {
    pub fn start(folder: &'a Path) -> Option<Self> {
        let changes = Changes(unsafe {
            FindFirstChangeNotificationW(
                PCWSTR(wide(folder).as_ptr()),
                false,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_ATTRIBUTES,
            )
            .ok()?
        });
        let names = fs::read_dir(folder)
            .ok()?
            .map(|item| item.map(|e| e.file_name()))
            .collect::<std::io::Result<_>>()
            .ok()?;
        Some(Self {
            folder,
            names,
            changes,
        })
    }

    fn candidate(&self) -> Option<Option<PathBuf>> {
        let mut found = None;
        for entry in fs::read_dir(self.folder).ok()? {
            let entry = entry.ok()?;
            let name = entry.file_name();
            if self.names.contains(&name) || name.as_encoded_bytes().starts_with(b"~$") {
                continue;
            }
            let attr = entry.metadata().ok()?.file_attributes();
            if attr
                & (FILE_ATTRIBUTE_DIRECTORY
                    | FILE_ATTRIBUTE_TEMPORARY
                    | FILE_ATTRIBUTE_HIDDEN
                    | FILE_ATTRIBUTE_SYSTEM)
                    .0
                != 0
            {
                continue;
            }
            // Never pick between two arrivals, even when one looks like a document.
            if found.is_some() {
                return None;
            }
            found = Some(entry.path());
        }
        Some(found)
    }

    pub fn document(self, until: Instant) -> Option<PathBuf> {
        let mut candidate = None;
        loop {
            let next = self.candidate()?;
            if next.is_some() && next == candidate {
                return next;
            }
            let left = until.checked_duration_since(Instant::now())?;
            let wait = if next.is_some() {
                left.min(Duration::from_millis(100))
            } else {
                left
            };
            candidate = next;
            match unsafe { WaitForSingleObject(self.changes.0, wait.as_millis() as u32) } {
                WAIT_OBJECT_0 => {
                    unsafe { FindNextChangeNotification(self.changes.0) }.ok()?;
                    candidate = None;
                }
                WAIT_TIMEOUT if candidate.is_some() => {}
                _ => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Temp;

    #[test]
    fn the_name_can_arrive_after_the_command_finishes() {
        let dir = Temp::new();
        fs::write(dir.0.join("새 문서.txt"), b"old").unwrap();
        let watch = Watch::start(&dir.0).unwrap();
        let name = dir.0.join("새 문서 (2).txt");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(60));
                fs::write(dir.0.join("~$lock.txt"), b"").unwrap();
                fs::create_dir(dir.0.join("Folder")).unwrap();
                fs::write(&name, b"").unwrap();
            });
            assert_eq!(
                watch
                    .document(Instant::now() + Duration::from_secs(2))
                    .as_ref(),
                Some(&name)
            );
        });
    }

    #[test]
    fn cancellation_or_two_arrivals_never_select_a_file() {
        let dir = Temp::new();
        let watch = Watch::start(&dir.0).unwrap();
        assert_eq!(
            watch.document(Instant::now() + Duration::from_millis(20)),
            None
        );
        let watch = Watch::start(&dir.0).unwrap();
        fs::write(dir.0.join("First.txt"), b"").unwrap();
        fs::write(dir.0.join("Second.txt"), b"").unwrap();
        assert_eq!(
            watch.document(Instant::now() + Duration::from_secs(1)),
            None
        );
    }
}
