//! A single walk of the NTFS file table gives the directory graph.
//! The service sends no paths or file names. Reading each directory by its
//! number as the user supplies sizes, times, hard links and access checks.

use crate::{
    column::{Column, Plain},
    disk::{Owned, open_folder},
    index::Wide,
    pipe::{at, invalid},
    profiles::Profiles,
};
use std::{
    collections::{HashMap, VecDeque},
    io::{self, Write},
};
use windows::{
    Win32::{
        Foundation::{ERROR_HANDLE_EOF, GENERIC_READ},
        Storage::FileSystem::*,
        System::{IO::DeviceIoControl, Ioctl::*},
    },
    core::PCWSTR,
};

// Each parent's last child links to its first. This keeps encounter order
// without a separate allocation (and spare capacity) for every sibling list.
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct Branch {
    number: u64,
    link: usize,
    end: usize,
}

impl Plain for Branch {}
impl Plain for u16 {}

#[derive(Default)]
struct Tree {
    tails: HashMap<u64, usize>,
    branches: Column<Branch>,
    names: Column<u16>,
    scratch: Wide,
}

const DRIVE: usize = usize::MAX;
const BATCH: usize = 4096;

#[derive(Clone, Copy)]
struct Prefix {
    at: usize,
    len: usize,
}

fn write_batch(out: &mut impl Write, batch: &[u64]) -> io::Result<()> {
    out.write_all(&(batch.len() as u32).to_le_bytes())?;
    for number in batch {
        out.write_all(&number.to_le_bytes())?;
    }
    Ok(())
}

fn valid(name: &[u16]) -> bool {
    !name.is_empty()
        && name != [46]
        && name != [46, 46]
        && !name.iter().any(|unit| matches!(unit, 0 | 47 | 58 | 92))
}

impl Tree {
    fn record(&mut self, bytes: &[u8]) -> io::Result<()> {
        let short = |i| u16::from_le_bytes([bytes[i], bytes[i + 1]]) as usize;
        let number = |i| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        if bytes.len() < 60 || short(4) != 2 {
            return Err(invalid());
        }
        let flags = u32::from_le_bytes(bytes[52..56].try_into().unwrap());
        let folder = number(8);
        let parent = number(16);
        if flags & FILE_ATTRIBUTE_DIRECTORY.0 == 0 || folder == parent {
            return Ok(());
        }
        let (length, start) = (short(56), short(58));
        if !length.is_multiple_of(2) || start < 60 || start + length > bytes.len() {
            return Err(invalid());
        }
        self.scratch.clear();
        self.scratch.extend(
            bytes[start..start + length]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&unit| u16::from_le_bytes(unit)),
        );
        if !valid(&self.scratch) {
            return Err(invalid());
        }
        self.names.extend(&self.scratch);
        let here = self.branches.len();
        let first = match self.tails.insert(parent, here) {
            None => here,
            Some(last) => {
                let tail = self.branches[last];
                self.branches.set(last, Branch { link: here, ..tail });
                tail.link
            }
        };
        self.branches.push(Branch {
            number: folder,
            link: first,
            end: self.names.len(),
        });
        Ok(())
    }

    fn name(&self, at: usize) -> &[u16] {
        let start = if at == 0 {
            0
        } else {
            self.branches[at - 1].end
        };
        &self.names[start..self.branches[at].end]
    }

    fn read(volume: Owned) -> io::Result<Self> {
        let mut request = MFT_ENUM_DATA_V0 {
            HighUsn: i64::MAX,
            ..Default::default()
        };
        let mut tree = Tree::default();
        let mut buffer = vec![0u8; 1 << 20];
        loop {
            let mut length = 0;
            let read = unsafe {
                DeviceIoControl(
                    volume.0,
                    FSCTL_ENUM_USN_DATA,
                    Some((&raw const request).cast()),
                    size_of::<MFT_ENUM_DATA_V0>() as u32,
                    Some(buffer.as_mut_ptr().cast()),
                    buffer.len() as u32,
                    Some(&mut length),
                    None,
                )
            };
            if let Err(error) = read {
                if error.code() == ERROR_HANDLE_EOF.to_hresult() {
                    break;
                }
                return Err(at("FSCTL_ENUM_USN_DATA")(error));
            }
            let data = buffer.get(..length as usize).ok_or_else(invalid)?;
            let (cursor, mut records) = data.split_first_chunk::<8>().ok_or_else(invalid)?;
            let next = u64::from_le_bytes(*cursor);
            if next <= request.StartFileReferenceNumber {
                return Err(invalid());
            }
            request.StartFileReferenceNumber = next;
            while !records.is_empty() {
                let len =
                    u32::from_le_bytes(*records.first_chunk::<4>().ok_or_else(invalid)?) as usize;
                let (record, rest) = records.split_at_checked(len).ok_or_else(invalid)?;
                tree.record(record).map_err(at("decode MFT record"))?;
                records = rest;
            }
        }
        Ok(tree)
    }

    fn write(self, owner: &Profiles, root: u64, drive: Wide, out: impl Write) -> io::Result<()> {
        self.write_if(root, drive, out, |path| owner.allows(path))
    }

    fn write_if(
        mut self,
        root: u64,
        mut path: Wide,
        mut out: impl Write,
        mut allows: impl FnMut(&[u16]) -> bool,
    ) -> io::Result<()> {
        // Claim each sibling list once, in breadth-first order. A severed
        // record or denied path cannot claim its descendants.
        let mut parents = VecDeque::new();
        if let Some(tail) = self.tails.remove(&root) {
            parents.push_back((DRIVE, tail));
        }
        let drive = Prefix {
            at: DRIVE,
            len: path.len(),
        };
        let mut previous = drive;
        let mut shared = drive;
        let mut ancestors = Vec::new();
        let mut batch = vec![root];
        while !batch.is_empty() {
            // Keep the final batch until here, even for exact multiples of
            // BATCH. No allowed children means the end of the table.
            write_batch(&mut out, &batch)?;
            batch.clear();
            out.write_all(&0u32.to_le_bytes())?;

            for _ in 0..parents.len() {
                let (parent, tail) = parents.pop_front().unwrap();
                // Keep one full path. Descending a chain can reuse the
                // previous prefix, and siblings can reuse their shared one.
                let mut at = parent;
                while at != DRIVE && at != previous.at && at != shared.at {
                    ancestors.push(at);
                    at = self.branches[at].link;
                }
                if at == DRIVE {
                    previous = drive;
                } else if at == shared.at {
                    previous = shared;
                }
                path.truncate(previous.len);
                for at in ancestors.drain(..).rev() {
                    shared = previous;
                    path.extend_from_slice(self.name(at));
                    path.push(92);
                    previous = Prefix {
                        at,
                        len: path.len(),
                    };
                }
                let prefix = path.len();

                let mut at = self.branches[tail].link;
                loop {
                    let child = self.branches[at];
                    path.truncate(prefix);
                    path.extend_from_slice(self.name(at));
                    if allows(&path) {
                        if batch.len() == BATCH {
                            write_batch(&mut out, &batch)?;
                            batch.clear();
                        }
                        batch.push(child.number);
                        if let Some(children) = self.tails.remove(&child.number) {
                            // The sibling link is no longer needed. Use it
                            // to recover this particular path to the parent.
                            self.branches.set(
                                at,
                                Branch {
                                    link: parent,
                                    ..child
                                },
                            );
                            parents.push_back((at, children));
                        }
                    }
                    if at == tail {
                        break;
                    }
                    at = child.link;
                }
            }
        }
        out.write_all(&0u32.to_le_bytes())?;
        out.flush()
    }
}

pub(crate) fn send(owner: &Profiles, letter: u8, out: impl Write) -> io::Result<()> {
    if !letter.is_ascii_uppercase() {
        return Err(invalid());
    }
    let drive = vec![u16::from(letter), 58, 92];
    if !crate::tables::local(&drive) {
        return Err(invalid());
    }
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let folder =
        open_folder(&drive, FILE_FLAGS_AND_ATTRIBUTES(0)).map_err(at("open drive root"))?;
    unsafe { GetFileInformationByHandle(folder.0, &mut info) }.map_err(at("read drive root ID"))?;
    let root = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    let device = [92, 92, 46, 92, u16::from(letter), 58, 0];
    let volume = Owned(
        unsafe {
            CreateFileW(
                PCWSTR(device.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .map_err(at("open NTFS volume"))?,
    );
    Tree::read(volume)?.write(owner, root, drive, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(parent: u64, number: u64, name: &str) -> Vec<u8> {
        let mut bytes = vec![0; 60];
        bytes[4] = 2;
        bytes[8..16].copy_from_slice(&number.to_le_bytes());
        bytes[16..24].copy_from_slice(&parent.to_le_bytes());
        bytes[52] = FILE_ATTRIBUTE_DIRECTORY.0 as u8;
        bytes[58] = 60;
        bytes.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        let length = (bytes.len() - 60) as u16;
        bytes[56..58].copy_from_slice(&length.to_le_bytes());
        bytes
    }

    fn wire(levels: &[&[u64]]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for level in levels {
            for chunk in level.chunks(4096) {
                bytes.extend((chunk.len() as u32).to_le_bytes());
                bytes.extend(chunk.iter().copied().flat_map(u64::to_le_bytes));
            }
            bytes.extend(0u32.to_le_bytes());
        }
        bytes.extend(0u32.to_le_bytes());
        bytes
    }

    #[test]
    fn checks_each_path_and_expands_only_the_first_allowed_link() {
        let mut tree = Tree::default();
        for (parent, number, name) in [
            (1, 2, "Users"),
            (4, 6, "Documents"),
            (1, 4, "Restricted"),
            (2, 4, "Own"),
            (1, 3, "Data"),
            (3, 5, "Room"),
            (2, 10, "Other"),
            (2, 12, "Public"),
            (3, 4, "Shared"),
            (3, 1, "Back"),
            (5, 7, "Photos"),
            (6, 8, "Folder"),
            (7, 9, "앨범"),
            (12, 13, "Public Photos"),
            (10, 11, "Hidden"),
            (80, 81, "Disconnected"),
        ] {
            tree.record(&directory(parent, number, name)).unwrap();
        }
        let mut seen = Vec::new();
        let mut bytes = Vec::new();
        tree.write_if(1, r"Q:\".encode_utf16().collect(), &mut bytes, |path| {
            let path = String::from_utf16(path).unwrap();
            let allowed = !matches!(path.as_str(), r"Q:\Restricted" | r"Q:\Users\Other");
            seen.push(path);
            allowed
        })
        .unwrap();
        assert_eq!(
            seen,
            [
                r"Q:\Users",
                r"Q:\Restricted",
                r"Q:\Data",
                r"Q:\Users\Own",
                r"Q:\Users\Other",
                r"Q:\Users\Public",
                r"Q:\Data\Room",
                r"Q:\Data\Shared",
                r"Q:\Data\Back",
                r"Q:\Users\Own\Documents",
                r"Q:\Users\Public\Public Photos",
                r"Q:\Data\Room\Photos",
                r"Q:\Users\Own\Documents\Folder",
                r"Q:\Data\Room\Photos\앨범",
            ]
        );
        assert_eq!(
            bytes,
            wire(&[&[1], &[2, 3], &[4, 12, 5, 4, 1], &[6, 13, 7], &[8, 9]])
        );
    }

    #[test]
    fn preserves_batch_and_level_boundaries_including_an_all_denied_level() {
        for count in [0, 4095, 4096, 4097, 8192] {
            let mut tree = Tree::default();
            let ids: Vec<_> = (2..2 + count).collect();
            for &id in &ids {
                tree.record(&directory(1, id, "name")).unwrap();
            }
            tree.record(&directory(1, u64::MAX, "private")).unwrap();
            let mut bytes = Vec::new();
            tree.write_if(1, r"Q:\".encode_utf16().collect(), &mut bytes, |path| {
                path[3] != b'p' as u16
            })
            .unwrap();
            let expected = if count == 0 {
                wire(&[&[1]])
            } else {
                wire(&[&[1], &ids])
            };
            assert_eq!(bytes, expected);
        }
    }

    #[test]
    fn preserves_raw_utf16_and_stops_at_a_broken_pipe() {
        let mut tree = Tree::default();
        let mut record = directory(1, 2, "a");
        record[60..].copy_from_slice(&0xd800u16.to_le_bytes());
        tree.record(&record).unwrap();
        tree.record(&directory(2, 3, "x")).unwrap();
        let mut space = [0; 16];
        let mut checks = 0;
        let result = tree.write_if(1, vec![81, 58, 92], &mut space[..], |path| {
            checks += 1;
            assert_eq!(path, [81, 58, 92, 0xd800]);
            true
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::WriteZero);
        assert_eq!(checks, 1);
    }

    #[test]
    fn checks_offsets_and_versions_before_using_a_file_record() {
        let mut tree = Tree::default();
        assert!(tree.record(&[]).is_err());
        let mut bytes = [0; 64];
        bytes[4] = 2;
        bytes[8] = 9;
        bytes[16] = 7;
        bytes[52] = FILE_ATTRIBUTE_DIRECTORY.0 as u8;
        bytes[56] = 6;
        bytes[58] = 60;
        bytes[60] = b'a';
        assert!(tree.record(&bytes).is_err());
        bytes[56] = 2;
        tree.record(&bytes).unwrap();
        assert_eq!(tree.name(tree.tails[&7]), [97]);
        bytes[60] = 92;
        assert!(tree.record(&bytes).is_err());
        bytes[4] = 3;
        assert!(tree.record(&bytes).is_err());
    }
}
