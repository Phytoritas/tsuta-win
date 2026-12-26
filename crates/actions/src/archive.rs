//! ZIP archives. [`crate::api::Request::Pack`] and [`crate::api::Request::Unpack`] do the work.
mod format;
mod layout;
pub(crate) mod pack;
pub(crate) mod unpack;

use crate::api::Failure;
use std::path::Path;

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
