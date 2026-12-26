//! Search below a folder in the running Finder.

use crate::{
    disk::path_buf,
    finder::Shared,
    index::{Index, NONE, Wide, same_path, starts_with_path},
    keys,
    kind::Kind,
    pipe::{self, invalid},
    sieve::{BLOCK, Need},
};
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Arc, Weak, atomic::Ordering},
};
use windows::Win32::{
    Globalization::{NormalizationC, NormalizeString},
    Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
};

#[cfg(not(test))]
const ROLE: &str = "Below";
#[cfg(test)]
const ROLE: &str = "Below.Test";
const BATCH: usize = 256;
const WINDOW: usize = BLOCK * 16;

fn send(out: &mut impl Write, path: &[u16]) -> io::Result<()> {
    let len = u16::try_from(path.len()).map_err(|_| invalid())?;
    out.write_all(&len.to_le_bytes())?;
    for &unit in path {
        out.write_all(&unit.to_le_bytes())?;
    }
    Ok(())
}

fn receive(input: &mut impl Read) -> io::Result<Wide> {
    let mut pair = [0; 2];
    input.read_exact(&mut pair)?;
    let length = usize::from(u16::from_le_bytes(pair));
    let mut bytes = vec![0; 2 * length];
    input.read_exact(&mut bytes)?;
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&unit| u16::from_le_bytes(unit))
        .collect())
}

fn valid(path: &[u16]) -> bool {
    let [letter, 58, 92, tail @ ..] = path else {
        return false;
    };
    if !matches!(*letter, 65..=90 | 97..=122) {
        return false;
    }
    tail.split(|&unit| unit == 92).all(|name| {
        name != [46] && name != [46, 46] && !name.iter().any(|unit| matches!(unit, 0 | 47 | 58))
    })
}

/// Returns the number of folders examined. Fall back to a walk on error.
/// A broken connection can leave partial results. Do not show them twice.
pub fn below(
    root: &Path,
    text: &str,
    show_hidden: bool,
    current: impl Fn() -> bool,
    mut report: impl FnMut(Vec<PathBuf>),
) -> io::Result<u64> {
    let root: Wide = root.as_os_str().encode_wide().collect();
    if !valid(&root) || !current() {
        return Err(invalid());
    }
    let sid = pipe::owner()?;
    let mut file = pipe::connect(ROLE, &sid, &sid)?;
    {
        let mut out = BufWriter::new(&file);
        send(&mut out, &root)?;
        send(&mut out, &text.encode_utf16().collect::<Wide>())?;
        out.write_all(&[u8::from(show_hidden)])?;
        out.flush()?;
    }
    let mut input = BufReader::with_capacity(65536, &mut file);
    let mut paths = Vec::new();
    loop {
        if !current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut path = receive(&mut input)?;
        if path.is_empty() {
            let mut number = [0; 8];
            input.read_exact(&mut number)?;
            if !paths.is_empty() {
                report(paths);
            }
            return Ok(u64::from_le_bytes(number));
        }
        if !valid(&path) || path.len() <= root.len() || !starts_with_path(&path, &root) {
            return Err(invalid());
        }
        path[..root.len()].copy_from_slice(&root);
        paths.push(path_buf(&path));
        if paths.len() == BATCH {
            report(std::mem::take(&mut paths));
        }
    }
}

pub(crate) fn serve(shared: &Arc<Shared>) {
    let weak = Arc::downgrade(shared);
    let _ = std::thread::Builder::new()
        .name("folder searches".into())
        .spawn(move || {
            let Ok(sid) = pipe::owner() else { return };
            let Ok(mut listener) = pipe::Listener::new(ROLE, &sid, &sid) else {
                return;
            };
            let Some(shared) = weak.upgrade() else { return };
            let signals = Arc::downgrade(&shared.signals);
            let wake = sid.clone();
            shared.signals.on_ring(move || {
                if signals.upgrade().is_some_and(|signals| signals.closed()) {
                    let _ = pipe::connect(ROLE, &wake, &wake);
                }
            });
            drop(shared);
            while weak.upgrade().is_some_and(|s| !s.signals.closed()) {
                let _ = listener.accept(|file| answer(file, &weak));
            }
        });
}

fn folded(name: &[u16]) -> String {
    if name.iter().all(|&unit| unit < 128) {
        return name
            .iter()
            .map(|&unit| char::from(unit as u8).to_ascii_lowercase())
            .collect();
    }
    let mut buf = vec![0; name.len() * 3 + 8];
    let n = unsafe { NormalizeString(NormalizationC, name, Some(&mut buf)) };
    let name = if n > 0 { &buf[..n as usize] } else { name };
    String::from_utf16_lossy(name).to_lowercase()
}

fn temporary(name: &str) -> bool {
    name.len() == 49 && name.starts_with(".trellis-") && name.ends_with(".tmp")
}

struct Tree {
    scope: Vec<bool>,
    folders: u64,
    altered: u64,
    show_hidden: bool,
    root: Wide,
}

impl Tree {
    fn new(index: &Index, root: Wide, show_hidden: bool, nested: &[Wide]) -> io::Result<Self> {
        let start = index
            .find_path(&root)
            .filter(|&id| index.kind(id) == Kind::Folder && !index.away(id as usize))
            .ok_or_else(invalid)?;
        if !index
            .roots()
            .iter()
            .any(|(_, path)| same_path(&root[..3], path))
        {
            return Err(invalid());
        }
        let mut scope = vec![false; index.len()];
        scope[start as usize] = true;
        let mut folders = 1;
        // The desktop and other well-known places can have roots of their own.
        for path in nested {
            let Some(id) = index.find_path(path) else {
                return Err(invalid());
            };
            if index.is_shut(id) || index.away(id as usize) {
                continue;
            }
            scope[id as usize] = true;
            folders += 1;
        }
        index.candidates(0..index.len(), &[], None, true, |id| {
            let parent = index.parent[id];
            if parent != NONE
                && scope[parent as usize]
                && !index.away(id)
                && (show_hidden || !index.hidden(id))
                && !index.is_shut(id as u32)
            {
                scope[id] = true;
                folders += 1;
            }
        });
        Ok(Self {
            scope,
            folders,
            altered: index.altered,
            show_hidden,
            root,
        })
    }

    fn visit(
        &self,
        index: &Index,
        first: usize,
        words: &[String],
        need: &Need,
    ) -> io::Result<Vec<Wide>> {
        if self.altered != index.altered || self.scope.len() != index.len() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut paths = Vec::new();
        index.candidates(
            first..(first + WINDOW).min(index.len()),
            &[],
            Some(need),
            false,
            |id| {
                let parent = index.parent[id];
                if (parent == NONE && !self.scope[id])
                    || (parent != NONE && !self.scope[parent as usize])
                    || (!self.show_hidden && index.hidden(id))
                    || index.kind(id as u32) == Kind::App
                {
                    return;
                }
                let name = folded(&index.shown(id as u32));
                if words.iter().all(|word| name.contains(word))
                    && (self.show_hidden || !temporary(&name))
                {
                    let path = index.path(id as u32);
                    if path.len() > self.root.len() && starts_with_path(&path, &self.root) {
                        paths.push(path);
                    }
                }
            },
        );
        Ok(paths)
    }
}

/// Separate roots do not have parent links. Check each such branch once
/// outside the shelf lock, not once per matching file.
fn visible(root: &[u16], path: &[u16], show_hidden: bool) -> bool {
    (root.len() + 1..=path.len())
        .filter(|&end| path.get(end).is_none_or(|&unit| unit == 92))
        .all(|end| {
            crate::disk::look_at(&path[..end], |seen| {
                seen.details.folder && !seen.away && (show_hidden || !seen.hidden)
            })
            .is_ok_and(|result| result == Some(true))
                && crate::disk::open_folder(&path[..end], FILE_FLAG_OPEN_REPARSE_POINT).is_ok()
        })
}

fn answer(file: &mut File, weak: &Weak<Shared>) -> io::Result<()> {
    let mut input = BufReader::new(&*file);
    let root = receive(&mut input)?;
    let text = folded(&receive(&mut input)?);
    let mut hidden = [0; 1];
    input.read_exact(&mut hidden)?;
    if !valid(&root) || hidden[0] > 1 {
        return Err(invalid());
    }
    let shared = weak.upgrade().ok_or_else(invalid)?;
    if shared.reading.load(Ordering::Acquire) || !shared.signals.tables.load(Ordering::Acquire) {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let show_hidden = hidden[0] != 0;
    let mut nested: Vec<Wide> = shared.shelf.read(|index| {
        index
            .roots()
            .iter()
            .filter(|(_, path)| path.len() > root.len() && starts_with_path(path, &root))
            .map(|(_, path)| path.clone())
            .collect()
    });
    nested.retain(|path| visible(&root, path, show_hidden));
    let tree = shared
        .shelf
        .read(|index| Tree::new(index, root, show_hidden, &nested))?;
    let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    let longest = words
        .iter()
        .max_by_key(|word| word.len())
        .map_or("", String::as_str);
    let need = Need::plain(&keys::keys_of(longest));
    let mut out = BufWriter::with_capacity(65536, file);
    for first in (0..tree.scope.len()).step_by(WINDOW) {
        if shared.signals.closed() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        // Never hold the index lock across a pipe write.
        let paths = shared
            .shelf
            .read(|index| tree.visit(index, first, &words, &need))?;
        for path in paths {
            send(&mut out, &path)?;
        }
    }
    send(&mut out, &[])?;
    out.write_all(&tree.folders.to_le_bytes())?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_respects_root_and_hidden_and_offline_ancestors() {
        let wide = |text: &str| text.encode_utf16().collect::<Wide>();
        let mut index = Index::new();
        let drive = index.put_root(&["C"], &wide(r"C:\"), 0);
        let root = index.put(drive, &wide("tree"), true, 0, 0).0;
        for (name, hidden, away) in [("a", false, false), ("b", true, false), ("c", false, true)] {
            let id = index.put(root, &wide(name), true, 0, 0).0;
            index.visibility(id as usize, hidden, away);
            index.put(id, &wide("온실 REPORT.TXT"), false, 123, 0);
        }
        for (show, count) in [(false, 1), (true, 2)] {
            let tree = Tree::new(&index, wide(r"C:\tree"), show, &[]).unwrap();
            let paths = tree
                .visit(
                    &index,
                    0,
                    &["온실".into(), "report".into()],
                    &Need::plain(b"report"),
                )
                .unwrap();
            assert_eq!(paths.len(), count);
        }
        assert!(!valid(&wide(r"C:\tree\..\escape")));
        assert!(!valid(&wide(r"\\host\share")));
    }
}
