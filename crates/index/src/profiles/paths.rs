//! Resolve profile roots once, not once per file. The file table uses long
//! names on the target volume, the registry can name a junction or 8.3 alias.

use crate::{
    disk::{join, path_buf, verbatim},
    index::{Wide, same_path},
    pipe::invalid,
    tables,
};
use std::{fs, io, os::windows::ffi::OsStrExt};
use windows::{
    Win32::{
        Foundation::{ERROR_CANT_RESOLVE_FILENAME, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND},
        Storage::FileSystem::*,
    },
    core::PCWSTR,
};

fn end(text: &[u16]) -> &[u16] {
    &text[..text
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(text.len())]
}

fn entry(path: &[u16]) -> io::Result<Option<WIN32_FIND_DATAW>> {
    let pattern = verbatim(path);
    let mut data = WIN32_FIND_DATAW::default();
    let search = unsafe {
        FindFirstFileExW(
            PCWSTR(pattern.as_ptr()),
            FindExInfoStandard,
            (&raw mut data).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_FLAGS(0),
        )
    };
    match search {
        Ok(search) => unsafe {
            let _ = FindClose(search);
            Ok(Some(data))
        },
        // A registered profile can be absent. Keep its reserved spelling.
        Err(error)
            if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND]
                .iter()
                .any(|code| error.code() == code.to_hresult()) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

fn target(path: &[u16]) -> io::Result<Wide> {
    let source = path_buf(path);
    let link = fs::read_link(&source)?;
    let link = if link.is_relative() {
        std::path::absolute(source.parent().ok_or_else(invalid)?.join(link))?
    } else {
        link
    };
    let path: Wide = link.as_os_str().encode_wide().collect();
    let path = match &path[..] {
        [92, 92, 63, 92, rest @ ..] | [92, 63, 63, 92, rest @ ..] => rest,
        rest => rest,
    };
    Ok(path.to_vec())
}

#[derive(Default)]
struct Paths {
    spellings: Vec<(Wide, Wide)>,
    pending: Vec<(usize, Wide)>,
}

impl Paths {
    fn add(&mut self, path: &[u16]) -> io::Result<()> {
        // Read each reparse point itself. Never follow a link out to a share
        // from the scheduled reader.
        if !matches!(path, [65..=90 | 97..=122, 58, 92, ..]) {
            return Err(invalid());
        }
        let first = self.spellings.len();
        let drive = &path[..3];
        if !tables::local(drive) {
            return Err(invalid());
        }
        self.spellings.push((drive.to_vec(), drive.to_vec()));
        for name in path[3..].rsplit(|&unit| unit == 92) {
            if name == [46]
                || name == [46, 46]
                || name
                    .iter()
                    .any(|unit| matches!(unit, 0 | 42 | 47 | 58 | 63))
            {
                return Err(invalid());
            }
            if !name.is_empty() {
                self.pending.push((first, name.to_vec()));
            }
        }
        Ok(())
    }
}

pub(super) fn names(path: Wide) -> io::Result<Vec<Wide>> {
    let mut paths = Paths::default();
    paths.add(&path)?;
    let mut links = Vec::<Wide>::new();
    while let Some((first, name)) = paths.pending.pop() {
        let physical = join(&paths.spellings.last().unwrap().0, &name);
        let data = entry(&physical)?;
        let long = data.as_ref().map_or(name.as_slice(), |d| end(&d.cFileName));
        let short = data
            .as_ref()
            .map(|d| end(&d.cAlternateFileName))
            .filter(|s| !s.is_empty())
            .unwrap_or(long);
        for (full, alias) in &mut paths.spellings[first..] {
            *full = join(full, long);
            *alias = join(alias, short);
        }
        if data.is_some_and(|d| {
            d.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                && d.dwReserved0 & 0x2000_0000 != 0
        }) {
            let link = &paths.spellings.last().unwrap().0;
            if links.iter().any(|seen| same_path(seen, link)) {
                return Err(io::Error::from_raw_os_error(
                    ERROR_CANT_RESOLVE_FILENAME.0 as i32,
                ));
            }
            links.push(link.clone());
            paths.add(&target(link)?)?;
        }
    }
    let mut names = vec![path];
    for (long, short) in paths.spellings {
        for spelling in [long, short] {
            if !names.iter().any(|known| same_path(known, &spelling)) {
                names.push(spelling);
            }
        }
    }
    Ok(names)
}
