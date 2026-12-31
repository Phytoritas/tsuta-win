//! Where the entries of an archive go. Nothing here can lead out of the folder it is unpacked into.
use super::format::*;
use crate::{api::Reason, native::*};
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

pub(super) struct Folder {
    pub path: PathBuf,
    /// The entry with its times. None when the archive only names something inside.
    pub entry: Option<usize>,
}

pub(super) struct Layout {
    /// Outer folders first, all relative.
    pub folders: Vec<Folder>,
    /// Index of the entry and its path.
    pub files: Vec<(usize, PathBuf)>,
    /// Links and devices, which stay in the archive.
    pub left: Vec<PathBuf>,
    pub bytes: u64,
    pub top: Vec<(OsString, bool)>,
}

/// No honest archive goes deeper.
const DEEPEST: usize = 400;
/// Everything below these limits is unpacked, whatever its ratio.
const HARMLESS: u64 = 10 << 30;
const MOST_RATIO: u64 = 200;
/// Deflate cannot make more than this many bytes from one.
const DEFLATE_RATIO: u64 = 1032;

/// The parts of a name as Windows can have them. None when it wants to leave the folder.
fn parts(name: &str) -> Option<Vec<OsString>> {
    let bytes = name.as_bytes();
    let drive = bytes.len() > 2 && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\');
    if drive || name.starts_with(['/', '\\']) {
        return None;
    }
    let mut parts = Vec::new();
    for part in name.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            part => parts.push(allowed(part)),
        }
    }
    (parts.len() <= DEEPEST).then_some(parts)
}

/// Other systems allow names that Windows does not.
fn allowed(name: &str) -> OsString {
    let forbidden = |c: char| c < ' ' || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*');
    let mut text = name.replace(forbidden, "_");
    let end = text.trim_end_matches(['.', ' ']).len();
    let tail = "_".repeat(text.len() - end);
    text.replace_range(end.., &tail);
    let units = text.encode_utf16().count();
    if units > 255 {
        let (stem, ending) = match text.rsplit_once('.') {
            Some((stem, ending)) if ending.chars().count() <= 20 => (stem, format!(".{ending}")),
            _ => (text.as_str(), String::new()),
        };
        text = stem.chars().take(100).collect::<String>() + &ending;
    }
    if named(Path::new(""), text.as_ref()).is_err() {
        text.insert(0, '_');
    }
    text.into()
}

#[derive(Default)]
struct Tree {
    folders: Vec<Folder>,
    /// By the number of the folder around it, zero for the top, and its name in the archive.
    known: HashMap<(usize, String), usize>,
    names: super::Names,
    top: Vec<(OsString, bool)>,
}
impl Tree {
    fn path(&self, folder: usize) -> PathBuf {
        match folder {
            0 => PathBuf::new(),
            _ => self.folders[folder - 1].path.clone(),
        }
    }
    /// A name that nothing else in this folder has. An archive from elsewhere can have a.txt and A.txt.
    fn free(&mut self, around: usize, name: &OsString, folder: bool) -> OsString {
        let free = self.names.free(around, name, folder);
        if around == 0 {
            self.top.push((free.clone().into(), folder));
        }
        free.into()
    }
    fn folder(&mut self, around: usize, name: &OsString) -> usize {
        let key = (around, place(Path::new(name)));
        if let Some(index) = self.known.get(&key) {
            return *index;
        }
        let free = self.free(around, name, true);
        self.folders.push(Folder {
            path: self.path(around).join(free),
            entry: None,
        });
        self.known.insert(key, self.folders.len());
        self.folders.len()
    }
}

impl Layout {
    pub fn new(directory: &Directory, archive: &Path) -> Result<Self> {
        const DIRECTORY: u32 = 0x10;
        const KIND: u32 = 0o170_000;
        const REGULAR: u32 = 0o100_000;
        const UNIX_DIRECTORY: u32 = 0o040_000;
        let mut tree = Tree::default();
        let mut files = Vec::new();
        let mut left = Vec::new();
        let mut bytes = 0u64;
        let mut packed = 0u64;
        let refuse = |name: &str, reason| fail(&archive.join(allowed(name)), reason, 13);
        for (index, entry) in directory.entries.iter().enumerate() {
            let mut parts =
                parts(&entry.name).ok_or_else(|| refuse(&entry.name, Reason::Unsafe))?;
            let kind = entry.mode.map_or(0, |mode| mode & KIND);
            let folder = entry.name.ends_with(['/', '\\'])
                || (entry.size == 0 && entry.attributes & DIRECTORY != 0)
                || kind == UNIX_DIRECTORY;
            let Some(name) = parts.pop() else {
                continue;
            };
            if !folder && !matches!(kind, 0 | REGULAR) {
                left.push(parts.into_iter().chain([name]).collect());
                continue;
            }
            let around = parts
                .iter()
                .fold(0, |around, part| tree.folder(around, part));
            if folder {
                let made = tree.folder(around, &name);
                tree.folders[made - 1].entry = Some(index);
                continue;
            }
            let possible = match entry.method {
                STORED => entry.size == entry.packed || entry.sealed,
                DEFLATED => entry.size / DEFLATE_RATIO <= entry.packed,
                _ => true,
            };
            if !possible {
                return Err(refuse(&entry.name, Reason::Damaged));
            }
            bytes = bytes
                .checked_add(entry.size)
                .ok_or_else(|| fail(archive, Reason::Unsafe, 13))?;
            packed = packed.saturating_add(entry.packed);
            let name = tree.free(around, &name, false);
            files.push((index, tree.path(around).join(name)));
        }
        if bytes > HARMLESS && bytes / MOST_RATIO > packed {
            return Err(fail(archive, Reason::Unsafe, 13));
        }
        check_places(directory, archive)?;
        Ok(Self {
            folders: tree.folders,
            files,
            left,
            bytes,
            top: tree.top,
        })
    }
}

/// Entries that share their contents are the way to make petabytes from a small file.
fn check_places(directory: &Directory, archive: &Path) -> Result<()> {
    let mut places = directory
        .entries
        .iter()
        .map(|entry| {
            let head = (LOCAL_SIZE + entry.name_length) as u64;
            let end = entry.offset.checked_add(head)?.checked_add(entry.packed)?;
            Some((entry.offset, end))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| fail(archive, Reason::Damaged, 13))?;
    places.sort_unstable();
    if places.last().is_some_and(|(_, end)| *end > directory.start) {
        return Err(fail(archive, Reason::Damaged, 13));
    }
    if places.windows(2).any(|two| two[0].1 > two[1].0) {
        return Err(fail(archive, Reason::Unsafe, 13));
    }
    Ok(())
}
