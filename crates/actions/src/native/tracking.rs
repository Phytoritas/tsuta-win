//! Windows may assign a tracking object ID after a restore has returned.
//! That updates ChangeTime and the USN, even without a write. Only consult
//! the nameless journal on this uncommon conflict, never for directory rows.
use super::*;
use windows::Win32::System::Ioctl::*;

// Never scan back to the beginning of a volume. A missing record,
// unsupported filesystem or a larger gap remains a conflict.
const LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tracking {
    Pending,
    Closed,
}

impl Stamp {
    pub(crate) fn for_copy_undo(&self, path: &Path) -> Result<Self> {
        self.verify_version(path, false)
    }

    pub(super) fn verify_version(&self, path: &Path, in_shell: bool) -> Result<Self> {
        let mut waits = [1, 4, 12].into_iter();
        loop {
            // Drop the handle before any wait. Keeping it open can itself
            // postpone the last CLOSE record.
            let (now, info) = Self::read_info(path, &handle(path, FILE_READ_ATTRIBUTES.0, SHARE)?)?;
            if self == &now
                || (in_shell
                    && info.dwFileAttributes & FILE_ATTRIBUTE_READONLY.0 != 0
                    && Self {
                        changed: self.changed,
                        revision: self.revision,
                        ..now
                    } == *self)
            {
                return Ok(now);
            }
            match self.tracking_change(path, &now) {
                Some(Tracking::Closed) => return Ok(now),
                Some(Tracking::Pending) => {
                    // The object ID and its close need not be visible together.
                    // Recheck from the original receipt, including intervening
                    // writes. Never accept an open interval on timeout.
                    let Some(ms) = waits.next() else { break };
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
                None => break,
            }
        }
        Err(fail(path, Reason::InUse, 1006))
    }

    pub(crate) fn same_version(&self, path: &Path, now: &Self) -> bool {
        self == now || self.tracking_change(path, now) == Some(Tracking::Closed)
    }

    fn tracking_change(&self, path: &Path, now: &Self) -> Option<Tracking> {
        let end = now.revision;
        if !self.same_item(now)
            || !self.same_data(now)
            || self.revision <= 0
            || end <= self.revision
            || end - self.revision >= LIMIT as i64
        {
            return None;
        }
        let parent = path.parent()?;
        let folder = handle(parent, FILE_TRAVERSE.0 | SYNCHRONIZE.0, SHARE).ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(raw(&folder), &mut info) }.ok()?;
        if info.dwVolumeSerialNumber != self.id.0
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        {
            return None;
        }
        let mut journal = USN_JOURNAL_DATA_V0::default();
        let mut count = 0;
        unsafe {
            DeviceIoControl(
                raw(&folder),
                FSCTL_QUERY_USN_JOURNAL,
                None,
                0,
                Some((&raw mut journal).cast()),
                size_of_val(&journal) as u32,
                Some(&mut count),
                None,
            )
        }
        .ok()?;
        if count as usize != size_of_val(&journal)
            || journal.FirstUsn > self.revision
            || journal.LowestValidUsn > self.revision
            || journal.NextUsn <= end
        {
            return None;
        }
        let request = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: self.revision,
            ReasonMask: u32::MAX,
            UsnJournalID: journal.UsnJournalID,
            ..Default::default()
        };
        let mut buffer = vec![0u8; LIMIT];
        unsafe {
            DeviceIoControl(
                raw(&folder),
                FSCTL_READ_UNPRIVILEGED_USN_JOURNAL,
                Some((&raw const request).cast()),
                size_of_val(&request) as u32,
                Some(buffer.as_mut_ptr().cast()),
                buffer.len() as u32,
                Some(&mut count),
                None,
            )
        }
        .ok()?;
        let id = (u64::from(self.id.1) << 32) | u64::from(self.id.2);
        only_object_id(buffer.get(8..count as usize)?, id, self.revision, end)
    }
}

fn only_object_id(mut bytes: &[u8], id: u64, start: i64, end: i64) -> Option<Tracking> {
    let mut last = None;
    while bytes.len() >= size_of::<USN_RECORD_V2>() {
        // V2 consists only of integers. The buffer need not be aligned and
        // the variable-length name is not used.
        let record = unsafe { bytes.as_ptr().cast::<USN_RECORD_V2>().read_unaligned() };
        let size = record.RecordLength as usize;
        if record.MajorVersion != 2
            || size < size_of::<USN_RECORD_V2>()
            || !size.is_multiple_of(8)
            || size > bytes.len()
            || record.Usn > end
            || last.is_some_and(|usn| usn >= record.Usn)
        {
            return None;
        }
        if last.is_none() {
            // Start from the exact closed record in the undo receipt. A
            // missing or coalesced beginning cannot rule out a prior write.
            if record.Usn != start
                || record.FileReferenceNumber != id
                || record.Reason & USN_REASON_CLOSE == 0
            {
                return None;
            }
        } else if record.FileReferenceNumber == id {
            if record.Reason & !USN_REASON_CLOSE != USN_REASON_OBJECT_ID_CHANGE {
                return None;
            }
            if record.Usn == end {
                return Some(if record.Reason & USN_REASON_CLOSE != 0 {
                    Tracking::Closed
                } else {
                    Tracking::Pending
                });
            }
        }
        last = Some(record.Usn);
        bytes = &bytes[size..];
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs an NTFS temporary directory with a readable change journal"]
    fn assigning_a_tracking_id_is_not_a_write_but_editing_the_same_size_is() {
        let temp = crate::tests::Temp::new();
        let path = temp.0.join("tracking.tmp");
        std::fs::write(&path, b"abc").unwrap();
        let original = Stamp::of(&path).unwrap();
        assert!(original.revision > 0);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let mut data = [0u8; 64];
        let mut len = 0;
        unsafe {
            DeviceIoControl(
                raw(&file),
                FSCTL_CREATE_OR_GET_OBJECT_ID,
                None,
                0,
                Some(data.as_mut_ptr().cast()),
                data.len() as u32,
                Some(&mut len),
                None,
            )
        }
        .unwrap();
        drop(file);
        let now = Stamp::of(&path).unwrap();
        assert_ne!(original.revision, now.revision);
        assert_eq!(original.for_copy_undo(&path).unwrap(), now);
        original.check_in_shell(&path).unwrap();
        std::fs::write(&path, b"xyz").unwrap();
        assert!(original.for_copy_undo(&path).is_err());
        assert!(original.check_in_shell(&path).is_err());
        assert!(now.for_copy_undo(&path).is_err());
    }

    fn record(id: u64, usn: i64, reason: u32) -> Vec<u8> {
        let n = size_of::<USN_RECORD_V2>();
        let mut bytes = vec![0; n];
        bytes[0..4].copy_from_slice(&(n as u32).to_le_bytes());
        bytes[4..6].copy_from_slice(&2u16.to_le_bytes());
        bytes[8..16].copy_from_slice(&id.to_le_bytes());
        bytes[24..32].copy_from_slice(&usn.to_le_bytes());
        bytes[40..44].copy_from_slice(&reason.to_le_bytes());
        bytes
    }

    #[test]
    fn require_both_closed_endpoints_and_exclude_every_user_change() {
        let first = record(5, 100, USN_REASON_CLOSE | USN_REASON_RENAME_NEW_NAME);
        let tracked = record(5, 300, USN_REASON_OBJECT_ID_CHANGE);
        let done = record(5, 400, USN_REASON_CLOSE | USN_REASON_OBJECT_ID_CHANGE);
        let other = record(6, 200, USN_REASON_DATA_OVERWRITE);
        let status = |rows: &[&[u8]]| only_object_id(&rows.concat(), 5, 100, 400);
        let check = |rows: &[&[u8]]| status(rows) == Some(Tracking::Closed);
        assert_eq!(
            status(&[&first, &record(5, 400, USN_REASON_OBJECT_ID_CHANGE)]),
            Some(Tracking::Pending)
        );
        assert_eq!(
            status(&[
                &first,
                &tracked,
                &record(5, 350, USN_REASON_DATA_OVERWRITE),
                &done
            ]),
            None
        );
        assert!(check(&[&first, &other, &tracked, &done]));
        assert!(!check(&[&tracked, &done]));
        assert!(!check(&[&first, &tracked]));
        assert!(!check(&[&first, &done[..done.len() - 1]]));
        assert!(!check(&[&first, &tracked, &other, &done]));
        assert!(!check(&[
            &first,
            &record(5, 400, USN_REASON_OBJECT_ID_CHANGE)
        ]));
        assert!(!check(&[
            &first,
            &record(6, 400, USN_REASON_OBJECT_ID_CHANGE | USN_REASON_CLOSE)
        ]));
        for reason in [
            USN_REASON_DATA_OVERWRITE,
            USN_REASON_DATA_TRUNCATION,
            USN_REASON_NAMED_DATA_EXTEND,
            USN_REASON_SECURITY_CHANGE,
            USN_REASON_BASIC_INFO_CHANGE,
            USN_REASON_RENAME_NEW_NAME,
            USN_REASON_FILE_DELETE,
        ] {
            assert!(!check(&[&first, &record(5, 200, reason), &tracked, &done]));
            assert!(!check(&[
                &first,
                &record(
                    5,
                    400,
                    reason | USN_REASON_CLOSE | USN_REASON_OBJECT_ID_CHANGE
                )
            ]));
        }
    }
}
