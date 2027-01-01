//! The change journal that Windows keeps for each NTFS drive.
//!
//! Without administrator rights it names no files, but it gives the number of the folder in which
//! something changed. That is enough to look only there after a pause, where reading every folder
//! again takes a hundred times as long.

use crate::{
    disk::{self, Owned, path_buf, verbatim},
    index::{Wide, same_path},
};
use std::{
    collections::{HashMap, HashSet},
    os::windows::ffi::OsStrExt,
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_PATH_NOT_FOUND, HANDLE},
        Storage::FileSystem::*,
        System::{IO::DeviceIoControl, Ioctl::*},
    },
    core::PCWSTR,
};

/// A place in the journal of one drive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    /// The drive as Windows writes it, like C:\.
    pub drive: Wide,
    pub journal: u64,
    pub next: i64,
}

/// More changed folders than this are not worth looking up one by one.
const FOLDERS: usize = 200_000;

/// The drive a path lies on.
pub(crate) fn drive_of(path: &[u16]) -> Option<Wide> {
    let path: Wide = path.iter().copied().chain([0]).collect();
    let mut drive = [0; 261];
    unsafe { GetVolumePathNameW(PCWSTR(path.as_ptr()), &mut drive) }.ok()?;
    let length = drive.iter().position(|&unit| unit == 0)?;
    Some(drive[..length].to_vec())
}

fn open(path: &[u16]) -> Option<Owned> {
    let path = verbatim(path);
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            FILE_TRAVERSE.0 | SYNCHRONIZE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    };
    handle.ok().map(Owned)
}

fn journal(folder: &Owned) -> Option<USN_JOURNAL_DATA_V0> {
    let mut data = USN_JOURNAL_DATA_V0::default();
    let mut bytes = 0;
    unsafe {
        DeviceIoControl(
            folder.0,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some((&raw mut data).cast()),
            size_of::<USN_JOURNAL_DATA_V0>() as u32,
            Some(&mut bytes),
            None,
        )
    }
    .ok()?;
    (bytes as usize == size_of::<USN_JOURNAL_DATA_V0>()).then_some(data)
}

/// The end of the journal at the moment. None on drives that keep none.
pub(crate) fn now(drive: &[u16]) -> Option<Mark> {
    let data = journal(&open(drive)?)?;
    Some(Mark {
        drive: drive.to_vec(),
        journal: data.UsnJournalID,
        next: data.NextUsn,
    })
}

/// Folders where something changed.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// Something in them is new, gone or different.
    pub touched: Vec<Wide>,
    /// They came to their place, so that everything below them is new.
    pub arrived: Vec<Wide>,
    /// They came as links, which hold nothing themselves. The folders that hold them are touched.
    pub links: Vec<Wide>,
}

/// What changed since a mark. None when the journal no longer reaches back that far.
#[cfg(test)]
pub(crate) fn since(
    mark: &Mark,
    stop: &dyn Fn() -> bool,
    wanted: &dyn Fn(&[u16]) -> bool,
) -> Option<Changes> {
    Trail::new(mark).finish(stop, wanted)
}

/// What the journal told since a mark. A busy drive forgets within minutes, sooner than a long
/// scan ends, so this can go on reading in between and keeps only the numbers of the folders.
#[derive(Debug)]
pub(crate) struct Trail {
    from: Mark,
    next: i64,
    touched: HashSet<u64>,
    arrived: HashSet<u64>,
    /// The folders around those that changed their access.
    changed: HashMap<u64, u64>,
}

impl Trail {
    pub fn new(mark: &Mark) -> Trail {
        Trail {
            from: mark.clone(),
            next: mark.next,
            touched: HashSet::new(),
            arrived: HashSet::new(),
            changed: HashMap::new(),
        }
    }

    /// Whether it tells everything since a mark that lies in what was read already.
    pub fn reaches(&self, mark: &Mark) -> bool {
        self.from.drive == mark.drive
            && self.from.journal == mark.journal
            && (self.from.next..self.next).contains(&mark.next)
    }

    /// Reads on to the end of the journal. None when something is missing.
    pub fn read_on(&mut self, stop: &dyn Fn() -> bool) -> Option<()> {
        self.read(&open(&self.from.drive)?, stop)
    }

    /// Names the folders. The journal tells of the whole drive, and only those that are wanted count.
    pub fn finish(
        mut self,
        stop: &dyn Fn() -> bool,
        wanted: &dyn Fn(&[u16]) -> bool,
    ) -> Option<Changes> {
        let drive = open(&self.from.drive)?;
        self.read(&drive, stop)?;
        self.resolve(&drive, stop, wanted)
    }

    fn read(&mut self, drive: &Owned, stop: &dyn Fn() -> bool) -> Option<()> {
        let mark = &self.from;
        let (touched, arrived, changed) = (&mut self.touched, &mut self.arrived, &mut self.changed);
        let data = journal(drive)?;
        if data.UsnJournalID != mark.journal
            || self.next < data.FirstUsn
            || self.next > data.NextUsn
        {
            return None;
        }
        const REASONS: u32 = USN_REASON_DATA_OVERWRITE
            | USN_REASON_DATA_EXTEND
            | USN_REASON_DATA_TRUNCATION
            | USN_REASON_FILE_CREATE
            | USN_REASON_FILE_DELETE
            | USN_REASON_RENAME_OLD_NAME
            | USN_REASON_RENAME_NEW_NAME
            | USN_REASON_HARD_LINK_CHANGE
            | USN_REASON_REPARSE_POINT_CHANGE
            | USN_REASON_SECURITY_CHANGE
            | USN_REASON_BASIC_INFO_CHANGE;
        let mut request = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: self.next,
            ReasonMask: REASONS,
            UsnJournalID: mark.journal,
            ..Default::default()
        };
        // Records are aligned to eight bytes.
        let mut buffer = vec![0u64; 8192];
        while request.StartUsn < data.NextUsn {
            if stop() {
                return None;
            }
            let mut bytes = 0;
            unsafe {
                DeviceIoControl(
                    drive.0,
                    FSCTL_READ_UNPRIVILEGED_USN_JOURNAL,
                    Some((&raw const request).cast()),
                    size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
                    Some(buffer.as_mut_ptr().cast()),
                    (buffer.len() * 8) as u32,
                    Some(&mut bytes),
                    None,
                )
            }
            .ok()?;
            let end = (bytes as usize).min(buffer.len() * 8);
            let next = buffer[0] as i64;
            let mut at = 8;
            while at + size_of::<USN_RECORD_V2>() <= end {
                let record = unsafe { &*buffer.as_ptr().byte_add(at).cast::<USN_RECORD_V2>() };
                if record.MajorVersion != 2
                    || record.RecordLength == 0
                    || record.RecordLength % 8 != 0
                {
                    return None;
                }
                touched.insert(record.ParentFileReferenceNumber);
                let came =
                    record.Reason & (USN_REASON_FILE_CREATE | USN_REASON_RENAME_NEW_NAME) != 0;
                let access = record.Reason
                    & (USN_REASON_REPARSE_POINT_CHANGE | USN_REASON_SECURITY_CHANGE)
                    != 0;
                if record.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 && (came || access) {
                    arrived.insert(record.FileReferenceNumber);
                    if access {
                        changed
                            .insert(record.FileReferenceNumber, record.ParentFileReferenceNumber);
                    }
                }
                at += record.RecordLength as usize;
            }
            // The fallback is already certain at this size. Do not keep reading
            // an unbounded journal into memory during a long build.
            if touched.len() + arrived.len() > FOLDERS {
                return None;
            }
            if next <= request.StartUsn {
                // The reply did not reach the captured position. It cannot
                // vouch for the rest of this interval.
                return None;
            }
            request.StartUsn = next;
            self.next = next;
        }
        Some(())
    }

    fn resolve(
        self,
        drive: &Owned,
        stop: &dyn Fn() -> bool,
        wanted: &dyn Fn(&[u16]) -> bool,
    ) -> Option<Changes> {
        let Trail {
            touched,
            arrived,
            changed,
            ..
        } = self;
        // A populated new directory occurs in both sets. Resolve its ID only
        // once: each lookup opens a handle and asks Windows for a final path.
        let mut changes = Changes::default();
        let mut around = HashSet::new();
        for &number in touched.union(&arrived) {
            if stop() {
                return None;
            }
            // A folder that is gone again was noticed in the one that held it.
            let path = match path_of(drive.0, number) {
                Place::Folder(path) if wanted(&path) => path,
                // Many tools leave a link beside every folder they make. Reading all
                // around it each time would take far longer than the change is worth.
                Place::Link(path) if wanted(&path) => {
                    changes.links.push(path);
                    continue;
                }
                // A denied folder need not tell its place. Walk from its parent instead.
                Place::Unknown => {
                    around.extend(changed.get(&number));
                    continue;
                }
                _ => continue,
            };
            if arrived.contains(&number) {
                if touched.contains(&number) {
                    changes.touched.push(path.clone());
                }
                changes.arrived.push(path);
            } else {
                changes.touched.push(path);
            }
        }
        for number in around {
            if let Place::Folder(path) = path_of(drive.0, number)
                && wanted(&path)
            {
                changes.arrived.push(path);
            }
        }
        Some(changes)
    }
}

enum Place {
    Folder(Wide),
    Link(Wide),
    Gone,
    Unknown,
}

/// Where a folder is now. A link is not followed.
fn path_of(drive: HANDLE, number: u64) -> Place {
    let id = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 {
            FileId: number as i64,
        },
    };
    let folder = unsafe {
        OpenFileById(
            drive,
            &id,
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        )
    };
    let folder = match folder {
        Ok(folder) => Owned(folder),
        // Windows calls a number that is no longer in use invalid.
        Err(error)
            if [
                ERROR_INVALID_PARAMETER,
                ERROR_FILE_NOT_FOUND,
                ERROR_PATH_NOT_FOUND,
            ]
            .iter()
            .any(|code| error.code() == code.to_hresult()) =>
        {
            return Place::Gone;
        }
        Err(_) => return Place::Unknown,
    };
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    let told = unsafe {
        GetFileInformationByHandleEx(
            folder.0,
            FileAttributeTagInfo,
            (&raw mut tag).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    match real_path(&folder) {
        Some(path) if told.is_ok() && disk::away(tag.FileAttributes, tag.ReparseTag) => {
            Place::Link(path)
        }
        Some(path) if told.is_ok() => Place::Folder(path),
        _ => Place::Unknown,
    }
}

/// Whether a path is the real one, without links on the way.
pub(crate) fn is_direct(path: &[u16]) -> bool {
    open(path)
        .and_then(|folder| real_path(&folder))
        .is_some_and(|real| same_path(&real, path))
}

pub(crate) fn real_path(folder: &Owned) -> Option<Wide> {
    let mut path = vec![0; 512];
    loop {
        let length = unsafe { GetFinalPathNameByHandleW(folder.0, &mut path, FILE_NAME_NORMALIZED) }
            as usize;
        match length {
            0 => return None,
            _ if length < path.len() => {
                path.truncate(length);
                break;
            }
            _ => path.resize(length + 1, 0),
        }
    }
    // The long form of C:\ begins with \\?\, which the rest of the index does not use.
    match &path[..] {
        [92, 92, 63, 92, _, 58, ..] => Some(path[4..].to_vec()),
        _ => None,
    }
}

/// A partial pass is not a normal bookmark. Older readers must scan it in full.
pub(crate) const PARTIAL: &[u8] = b"FirstPass";

/// Marks of all drives as bytes. The number stands for the folders they belong to, and a bit is set
/// for each root that could not be read by then.
pub(crate) fn write(owner: u64, lost: u64, marks: &[Mark]) -> Vec<u8> {
    let mut bytes = owner.to_le_bytes().to_vec();
    bytes.extend(lost.to_le_bytes());
    for mark in marks {
        bytes.extend((mark.drive.len() as u64).to_le_bytes());
        bytes.extend(mark.journal.to_le_bytes());
        bytes.extend(mark.next.to_le_bytes());
        bytes.extend(mark.drive.iter().flat_map(|unit| unit.to_le_bytes()));
    }
    bytes
}

/// The roots that were lost and the marks. Nothing when they belong to other folders.
pub(crate) fn read(owner: u64, bytes: &[u8]) -> (u64, Vec<Mark>) {
    fn eight(rest: &mut &[u8]) -> Option<[u8; 8]> {
        let (eight, after) = rest.split_first_chunk::<8>()?;
        *rest = after;
        Some(*eight)
    }
    let mut rest = bytes;
    if eight(&mut rest).map(u64::from_le_bytes) != Some(owner) {
        return (0, Vec::new());
    }
    let lost = eight(&mut rest).map_or(0, u64::from_le_bytes);
    let mut marks = Vec::new();
    while let (Some(length), Some(journal), Some(next)) =
        (eight(&mut rest), eight(&mut rest), eight(&mut rest))
    {
        let Some((drive, after)) = rest.split_at_checked(u64::from_le_bytes(length) as usize * 2)
        else {
            break;
        };
        rest = after;
        marks.push(Mark {
            drive: drive
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&two| u16::from_le_bytes(two))
                .collect(),
            journal: u64::from_le_bytes(journal),
            next: i64::from_le_bytes(next),
        });
    }
    (lost, marks)
}

pub(crate) fn mark_for<'a>(marks: &'a [Mark], drive: &[u16]) -> Option<&'a Mark> {
    marks.iter().find(|mark| same_path(&mark.drive, drive))
}

/// Whether a path lies on the drive of Windows, which nobody takes out.
pub(crate) fn on_windows_drive(path: &[u16]) -> bool {
    drive_of(path).is_some() && !on_other_drive(path)
}

/// Whether a path lies on another drive than Windows itself. Such drives can be taken out.
pub(crate) fn on_other_drive(path: &[u16]) -> bool {
    let windows: Wide = std::env::var_os("SystemRoot")
        .unwrap_or_default()
        .encode_wide()
        .collect();
    debug_assert!(!path_buf(&windows).as_os_str().is_empty());
    match (drive_of(path), drive_of(&windows)) {
        (Some(one), Some(other)) => !same_path(&one, &other),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    #[test]
    fn marks_come_back_from_bytes() {
        let mark = |drive: &str, next| Mark {
            drive: drive.encode_utf16().collect(),
            journal: 7,
            next,
        };
        let marks = [mark("C:\\", 5), mark("D:\\", -1)];
        let bytes = write(42, 5, &marks);
        assert_eq!(read(42, &bytes), (5, marks.to_vec()));
        assert_eq!(read(41, &bytes), (0, Vec::new()));
        assert_eq!(read(42, &bytes[..bytes.len() - 1]).1, marks[..1]);
        assert_eq!(read(42, &[]), (0, Vec::new()));
    }

    #[test]
    fn the_journal_names_the_folders_that_changed() {
        let folder = Folder::new("journal");
        let wide = |path: &std::path::Path| path.as_os_str().encode_wide().collect::<Wide>();
        let root = std::fs::canonicalize(folder.path()).expect("the folder");
        let root = path_buf(&wide(&root)[4..]);
        std::fs::create_dir_all(root.join("quiet")).expect("a folder");
        // Drives without a journal are read as a whole, and there is nothing to test.
        let Some(mark) = drive_of(&wide(&root)).and_then(|drive| now(&drive)) else {
            return;
        };
        std::fs::create_dir_all(root.join("새 폴더")).expect("a folder");
        std::fs::write(root.join("새 폴더").join("a.txt"), "a").expect("a file");
        let Some(changes) = since(&mark, &|| false, &|_| true) else {
            return;
        };
        let has = |list: &[Wide], path: &std::path::Path| {
            list.iter().any(|known| same_path(known, &wide(path)))
        };
        assert!(has(&changes.touched, &root) && has(&changes.touched, &root.join("새 폴더")));
        assert!(has(&changes.arrived, &root.join("새 폴더")));
        assert!(!has(&changes.touched, &root.join("quiet")));
        let wrong = Mark {
            journal: mark.journal ^ 1,
            ..mark
        };
        assert!(since(&wrong, &|| false, &|_| true).is_none());
    }

    #[test]
    fn a_new_link_asks_for_a_look_and_not_for_a_walk_around_it() {
        let wide = |path: &std::path::Path| path.as_os_str().encode_wide().collect::<Wide>();
        let folder = Folder::new("links");
        let (target, run) = (folder.path().join("target"), folder.path().join("run"));
        std::fs::create_dir_all(run.join("kept")).expect("a folder");
        std::fs::create_dir_all(&target).expect("a folder");
        let Some(mark) = drive_of(&wide(&run)).and_then(|drive| now(&drive)) else {
            return;
        };
        let link = run.join("current");
        crate::testing::junction(&link, &target);
        let Some(changes) = since(&mark, &|| false, &|_| true) else {
            return;
        };
        let has = |list: &[Wide], path: &std::path::Path| {
            list.iter().any(|known| same_path(known, &wide(path)))
        };
        assert!(has(&changes.links, &link) && has(&changes.touched, &run));
        for path in [&run, &link, &target] {
            assert!(!has(&changes.arrived, path), "{path:?}");
        }
        let places = changes.touched.iter().chain(&changes.arrived);
        assert!(!places.into_iter().any(|path| same_path(path, &wide(&link))));
    }

    #[test]
    fn a_trail_still_knows_what_the_journal_has_forgotten() {
        let folder = Folder::new("trail");
        let wide = |path: &std::path::Path| path.as_os_str().encode_wide().collect::<Wide>();
        let (early, late) = (folder.path().join("early"), folder.path().join("late"));
        std::fs::create_dir_all(&early).expect("a folder");
        std::fs::create_dir_all(&late).expect("a folder");
        let Some(mark) = drive_of(&wide(&early)).and_then(|drive| now(&drive)) else {
            return;
        };
        std::fs::write(early.join("leaf.txt"), "leaf").expect("a file");
        let mut trail = Trail::new(&mark);
        assert!(!trail.reaches(&mark));
        if trail.read_on(&|| false).is_none() {
            return;
        }
        assert!(trail.reaches(&mark) && !trail.reaches(&now(&mark.drive).unwrap()));
        std::fs::write(late.join("leaf.txt"), "leaf").expect("a file");
        // As if the mark were older than everything the journal still holds.
        let old = Mark { next: 0, ..mark };
        trail.from = old.clone();
        assert!(trail.reaches(&old));
        let journal = journal(&open(&old.drive).unwrap()).unwrap();
        if journal.FirstUsn > 0 {
            assert!(since(&old, &|| false, &|_| true).is_none());
        }
        let changes = trail.finish(&|| false, &|_| true).expect("the changes");
        for path in [&early, &late] {
            assert!(
                changes
                    .touched
                    .iter()
                    .any(|known| same_path(known, &wide(path)))
            );
        }
    }
}
