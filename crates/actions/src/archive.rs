//! ZIP archives. [`crate::api::Request::Pack`] and [`crate::api::Request::Unpack`] do the work.
mod format;
mod layout;
pub(crate) mod pack;
pub(crate) mod unpack;

use crate::{
    api::Failure,
    native::{numbered, place},
};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

/// Names only accumulate during planning. On the next collision with the same
/// request, every smaller suffix is still taken. Keep checking new candidates
/// against literal names and aliases, including those added in the meantime.
#[derive(Default)]
struct Names {
    taken: HashSet<(usize, String)>,
    next: HashMap<(usize, OsString, bool), u64>,
}

impl Names {
    fn free(&mut self, around: usize, name: &OsStr, folder: bool) -> PathBuf {
        let wanted = Path::new(name);
        if self.taken.insert((around, place(wanted))) {
            return wanted.to_owned();
        }
        let next = self
            .next
            .entry((around, name.to_owned(), folder))
            .or_insert(2);
        loop {
            let candidate = numbered(wanted, folder, *next);
            *next += 1;
            if self.taken.insert((around, place(&candidate))) {
                return candidate;
            }
        }
    }
}

/// What an archive holds, without unpacking it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contents {
    pub files: u64,
    pub folders: u64,
    /// Bytes after unpacking.
    pub bytes: u64,
    /// Names at the top and whether each is a folder. With several of them,
    /// [`crate::api::Gather::Several`] makes a folder around them.
    pub top: Vec<(String, bool)>,
    /// Some files need a password. Such archives are not unpacked here.
    pub sealed: bool,
}

/// Reads the list at the end of the archive. Call on a worker thread.
pub fn inspect(archive: &Path) -> Result<Contents, Failure> {
    let file = unpack::open(archive)?;
    let directory = format::read_directory(&file, archive)?;
    let sealed = directory.entries.iter().any(|entry| entry.sealed);
    let layout = layout::Layout::new(&directory, archive)?;
    Ok(Contents {
        files: layout.files.len() as u64,
        folders: layout.folders.len() as u64,
        bytes: layout.bytes,
        top: layout
            .top
            .iter()
            .map(|(name, folder)| (name.to_string_lossy().into_owned(), *folder))
            .collect(),
        sealed,
    })
}

#[cfg(test)]
mod tests;
