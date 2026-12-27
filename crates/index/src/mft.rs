//! A single walk of the NTFS file table gives the directory graph.
//! The service sends no paths or file names. Reading each directory by its
//! number as the user supplies sizes, times, hard links and access checks.

use crate::{
    disk::{Owned, join, open_folder},
    index::Wide,
    pipe::{at, invalid},
    profiles::Profiles,
};
use std::{
    collections::HashMap,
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

struct Branch {
    number: u64,
    name: Wide,
}

#[derive(Default)]
struct Tree(HashMap<u64, Vec<Branch>>);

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
        let name: Wide = bytes[start..start + length]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&unit| u16::from_le_bytes(unit))
            .collect();
        if !valid(&name) {
            return Err(invalid());
        }
        self.0.entry(parent).or_default().push(Branch {
            number: folder,
            name,
        });
        Ok(())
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

    fn write(
        mut self,
        owner: &Profiles,
        root: u64,
        drive: Wide,
        mut out: impl Write,
    ) -> io::Result<()> {
        // A level finishes before its children are delivered to the index.
        // Severed records are never sent, even on a volume changing under us.
        let mut level = vec![(root, drive)];
        while !level.is_empty() {
            for batch in level.chunks(4096) {
                out.write_all(&(batch.len() as u32).to_le_bytes())?;
                for &(number, _) in batch {
                    out.write_all(&number.to_le_bytes())?;
                }
            }
            out.write_all(&0u32.to_le_bytes())?;
            let mut next = Vec::new();
            for (folder, path) in level {
                if let Some(children) = self.0.remove(&folder) {
                    for child in children {
                        let path = join(&path, &child.name);
                        if owner.allows(&path) {
                            next.push((child.number, path));
                        }
                    }
                }
            }
            level = next;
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
        assert_eq!(tree.0[&7][0].name, [97]);
        bytes[60] = 92;
        assert!(tree.record(&bytes).is_err());
        bytes[4] = 3;
        assert!(tree.record(&bytes).is_err());
    }
}
