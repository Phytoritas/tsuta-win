//! Changes since the index was written, in a small file beside it.
//!
//! Writing the whole index again for a few new names can cost more than a gigabyte. Instead the changes are added
//! here with their full paths, so that they fit however the entries are numbered. Each block ends in a state that the
//! bookmarks in it vouch for. A block that was cut off does not count, and neither does a ledger of another index.

use crate::{
    index::{Index, Wide, same_path},
    kind::Kind,
    saved::{HEAD, Place, check},
    source::Details,
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const MAGIC: [u8; 8] = *b"TsutaLg1";
const START: usize = MAGIC.len() + HEAD;
/// Length and check sum in front of a block.
const BLOCK_HEAD: usize = 16;

const PUT: u8 = 0;
const GONE: u8 = 1;
const NAMED: u8 = 2;
const SHUT: u8 = 3;
const OPEN: u8 = 4;

pub(crate) fn beside(file: &Path) -> PathBuf {
    file.with_extension("changes")
}

/// The folder and the name of a path.
pub(crate) fn split(path: &[u16]) -> Option<(&[u16], &[u16])> {
    let gap = path.iter().rposition(|&unit| unit == 92)?;
    // The root of a drive keeps its backslash, and the search ignores it elsewhere.
    Some((&path[..gap], &path[gap + 1..]))
}

/// Brings one entry up to date. Folders whose contents are not kept take none. The answer is the
/// number of a folder that a file took the place of, so that what it held can be swept.
pub(crate) fn put(
    index: &mut Index,
    path: &[u16],
    details: Details,
    hidden: bool,
    away: bool,
) -> Option<u32> {
    let (folder, name) = split(path)?;
    // Entries of unknown folders lie in one that is left out or still to be read.
    let folder = index
        .find_folder(folder)
        .filter(|&folder| !index.is_shut(folder))?;
    let old = index.find(folder, name);
    let gone = index.gone();
    let (id, _) = index.put(folder, name, details.folder, details.size, details.modified);
    index.visibility(id as usize, hidden, away);
    old.filter(|_| index.gone() > gone)
}

/// Removes one entry that is no root. The answer tells its number and whether it was a folder.
pub(crate) fn gone(index: &mut Index, path: &[u16]) -> Option<(u32, bool)> {
    let id = index.find_path(path).filter(|&id| !index.is_top(id))?;
    let folder = index.kind(id) == Kind::Folder;
    index.remove(id);
    Some((id, folder))
}

/// Gives an entry another name in the same folder. None when it is not known.
/// Otherwise the number of what it took the place of.
pub(crate) fn renamed(index: &mut Index, old: &[u16], new: &[u16]) -> Option<Option<u32>> {
    let ((old_folder, _), (new_folder, name)) = (split(old)?, split(new)?);
    if !same_path(old_folder, new_folder) {
        return None;
    }
    let id = index.find_path(old).filter(|&id| !index.is_top(id))?;
    let other = index.find_path(new).filter(|&other| other != id);
    if let Some(other) = other {
        index.remove(other);
    }
    index.rename(id, name);
    Some(other)
}

/// Changes that are not in the file yet.
#[derive(Default)]
pub(crate) struct Changes(Vec<u8>);

impl Changes {
    fn head(&mut self, kind: u8, path: &[u16]) {
        self.0.push(kind);
        self.0.extend((path.len() as u32).to_le_bytes());
        self.0
            .extend(path.iter().flat_map(|unit| unit.to_le_bytes()));
    }

    pub fn put(&mut self, path: &[u16], details: Details, hidden: bool, away: bool) {
        self.head(PUT, path);
        self.0
            .push(u8::from(details.folder) | u8::from(hidden) << 1 | u8::from(away) << 2);
        self.0.extend(details.size.to_le_bytes());
        self.0.extend(details.modified.to_le_bytes());
    }

    pub fn gone(&mut self, path: &[u16]) {
        self.head(GONE, path);
    }

    pub fn renamed(&mut self, old: &[u16], new: &[u16]) {
        self.head(NAMED, old);
        self.0.extend((new.len() as u32).to_le_bytes());
        self.0
            .extend(new.iter().flat_map(|unit| unit.to_le_bytes()));
    }

    pub fn shut(&mut self, path: &[u16], shut: bool) {
        self.head(if shut { SHUT } else { OPEN }, path);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn clear(&mut self) {
        self.0 = Vec::new();
    }
}

struct Rest<'a>(&'a [u8]);

impl<'a> Rest<'a> {
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (bytes, after) = self.0.split_at_checked(count)?;
        self.0 = after;
        Some(bytes)
    }

    fn fixed<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }

    fn text(&mut self) -> Option<Wide> {
        let units = u32::from_le_bytes(self.fixed()?) as usize;
        let bytes = self.bytes(units.checked_mul(2)?)?;
        Some(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&two| u16::from_le_bytes(two))
                .collect(),
        )
    }
}

/// Repeats the changes of a block. What removed folders held is left for one sweep at the end, as
/// no path leads there any more.
fn repeat(index: &mut Index, changes: &[u8]) -> Option<()> {
    let mut rest = Rest(changes);
    while !rest.0.is_empty() {
        let [kind] = rest.fixed()?;
        let path = rest.text()?;
        match kind {
            PUT => {
                let [flags] = rest.fixed()?;
                let details = Details {
                    folder: flags & 1 != 0,
                    size: u64::from_le_bytes(rest.fixed()?),
                    modified: i64::from_le_bytes(rest.fixed()?),
                };
                put(index, &path, details, flags & 2 != 0, flags & 4 != 0);
            }
            GONE => {
                gone(index, &path);
            }
            NAMED => {
                renamed(index, &path, &rest.text()?);
            }
            SHUT | OPEN => {
                if let Some(id) = index.find_folder(&path) {
                    index.shut(id, kind == SHUT);
                }
            }
            _ => return None,
        }
    }
    Some(())
}

/// The ledger of one saved index.
#[derive(Debug)]
pub(crate) struct Ledger {
    path: PathBuf,
    /// Bytes up to the end of the last whole block.
    end: u64,
    /// Every check sum begins with the one before, so that blocks cannot change places.
    sum: u64,
}

impl Ledger {
    /// Begins an empty ledger. The file is made with the first block.
    pub fn new(file: &Path, place: &Place) -> Ledger {
        Ledger {
            path: beside(file),
            end: 0,
            sum: place.sum(),
        }
    }

    pub fn len(&self) -> u64 {
        self.end
    }

    /// Adds the changes, and the uses and bookmarks that go with them.
    pub fn add(&mut self, place: &Place, changes: &Changes, tail: &[u8]) -> std::io::Result<()> {
        let mut block = Vec::with_capacity(BLOCK_HEAD + 4 + tail.len() + changes.len());
        block.extend([0; BLOCK_HEAD]);
        block.extend((tail.len() as u32).to_le_bytes());
        block.extend(tail);
        block.extend(&changes.0);
        let sum = check(&block[BLOCK_HEAD..], self.sum);
        let length = (block.len() - BLOCK_HEAD) as u64;
        block[..8].copy_from_slice(&length.to_le_bytes());
        block[8..BLOCK_HEAD].copy_from_slice(&sum.to_le_bytes());
        let mut file = File::options()
            .write(true)
            .create(true)
            .truncate(self.end == 0)
            .open(&self.path)?;
        let mut end = self.end;
        if end == 0 {
            file.write_all(&MAGIC)?;
            file.write_all(place.head())?;
            end = START as u64;
        }
        // Whatever an earlier attempt left behind goes first.
        file.set_len(end)?;
        file.seek(SeekFrom::Start(end))?;
        file.write_all(&block)?;
        file.sync_data()?;
        self.end = end + block.len() as u64;
        self.sum = sum;
        Ok(())
    }

    /// Forgets the ledger once the index was written as a whole.
    pub fn remove(file: &Path) {
        let _ = std::fs::remove_file(beside(file));
    }

    /// Repeats what was added since the index was written and gives the last uses and bookmarks.
    /// An error leaves an index that nothing vouches for.
    pub fn read(
        file: &Path,
        place: &Place,
        index: &mut Index,
    ) -> Result<Option<(Ledger, Vec<u8>)>, ()> {
        let mut ledger = Ledger::new(file, place);
        let Ok(mut open) = File::open(&ledger.path) else {
            return Ok(None);
        };
        let size = open.metadata().map_or(0, |data| data.len());
        let mut start = [0; START];
        if open.read_exact(&mut start).is_err()
            || start[..MAGIC.len()] != MAGIC
            || start[MAGIC.len()..] != *place.head()
        {
            return Ok(None);
        }
        let mut end = START as u64;
        let mut tail = None;
        let mut block = Vec::new();
        loop {
            let mut head = [0; BLOCK_HEAD];
            if open.read_exact(&mut head).is_err() {
                break;
            }
            let length = u64::from_le_bytes(head[..8].try_into().unwrap_or_default());
            if length < 4 || length > size.saturating_sub(end + BLOCK_HEAD as u64) {
                break;
            }
            block.resize(length as usize, 0);
            if open.read_exact(&mut block).is_err() {
                break;
            }
            let sum = check(&block, ledger.sum);
            if head[8..] != sum.to_le_bytes() {
                break;
            }
            let mut rest = Rest(&block);
            let Some(uses) = rest
                .fixed()
                .and_then(|count| rest.bytes(u32::from_le_bytes(count) as usize))
            else {
                break;
            };
            let uses = uses.to_vec();
            // The sum was right, so only a mistake of this program gets here.
            repeat(index, rest.0).ok_or(())?;
            tail = Some(uses);
            end += BLOCK_HEAD as u64 + length;
            (ledger.end, ledger.sum) = (end, sum);
        }
        if tail.is_some() {
            index.sweep();
        }
        Ok(tail.map(|tail| (ledger, tail)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        keeper::{Keeper, Shelf},
        saved::{self, Loaded},
        source::{Delivery, Listing, Root},
        testing::Folder,
    };
    use std::collections::BTreeSet;

    fn wide(text: &str) -> Wide {
        text.encode_utf16().collect()
    }

    const LEAF: Details = Details {
        folder: false,
        size: 4,
        modified: 2,
    };
    const BRANCH: Details = Details {
        folder: true,
        size: 0,
        modified: 1,
    };

    /// Everything a search could tell apart, whatever the numbers are.
    fn contents(index: &Index) -> BTreeSet<(Wide, u32, u32, bool, bool, bool, bool)> {
        (0..index.len())
            .filter(|&id| index.exists(id as u32))
            .map(|id| {
                (
                    index.path(id as u32),
                    index.size[id],
                    index.time[id],
                    index.kind(id as u32) == Kind::Folder,
                    index.is_shut(id as u32),
                    index.hidden(id),
                    index.away(id),
                )
            })
            .collect()
    }

    /// An index with enough entries that the ledger has room, and its keeper after the first pass.
    fn begin<'a>(shelf: &'a Shelf, file: &Path) -> Keeper<'a> {
        let mut keeper = Keeper::new(shelf, file.to_owned(), 1, Loaded::default());
        keeper.take(0, Delivery::Roots(vec![Root::new(r"C:\", &[], 5)]));
        keeper.take(0, Delivery::Begin(vec![r"C:\".into()]));
        let mut top = Listing::default();
        for branch in 0..4 {
            top.push(&wide(&format!("bed-{branch}")), BRANCH);
        }
        keeper.take(0, Delivery::Folder(r"C:\".into(), top));
        for branch in 0..4 {
            let mut listing = Listing::default();
            for leaf in 0..2000 {
                listing.push(&wide(&format!("Leaf {leaf} 온실.csv")), LEAF);
            }
            keeper.take(
                0,
                Delivery::Folder(format!(r"C:\bed-{branch}").into(), listing),
            );
        }
        keeper.take(0, Delivery::Bookmark(vec![0]));
        keeper.take(0, Delivery::End);
        keeper.save_if_changed();
        keeper
    }

    #[test]
    fn a_ledger_brings_back_every_change_and_leaves_the_index_file_alone() {
        let folder = Folder::new("ledger");
        let file = folder.path().join("index.bin");
        let shelf = Shelf::new(Index::new());
        let mut keeper = begin(&shelf, &file);
        let written = std::fs::read(&file).unwrap();
        let mut seed = 7u32;
        let mut random = |below: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) % below
        };
        let mut noted = 0;
        for turn in 1..=60u8 {
            for _ in 0..8 {
                let bed = format!(r"C:\bed-{}", random(5));
                let leaf = format!(r"{bed}\Leaf {} 온실.csv", random(12));
                let details = Details {
                    size: random(9000).into(),
                    modified: random(9000).into(),
                    ..LEAF
                };
                let delivery = match random(8) {
                    0 => Delivery::Gone(leaf.into()),
                    1 => Delivery::Gone(bed.into()),
                    2 => Delivery::Put(bed.into(), BRANCH),
                    // A file takes the place of a folder, or the other way round.
                    3 => Delivery::Put(leaf.into(), BRANCH),
                    4 => Delivery::Renamed(
                        leaf.into(),
                        format!(r"{bed}\LEAF {}.csv", random(12)).into(),
                    ),
                    5 => Delivery::Tracked(leaf.into(), details, random(2) == 0, random(2) == 0),
                    6 => Delivery::Put(format!(r"{leaf}\deep {}.txt", random(3)).into(), details),
                    _ => Delivery::Put(leaf.into(), details),
                };
                keeper.take(0, delivery);
            }
            // A walk below one folder removes what it does not name, and may close or open it.
            let bed = PathBuf::from(format!(r"C:\bed-{}", random(5)));
            keeper.take(0, Delivery::Begin(vec![bed.clone()]));
            if random(5) == 0 {
                keeper.take(0, Delivery::Shut(bed));
            } else {
                let mut listing = Listing::default();
                for leaf in 0..random(40) {
                    listing.push(&wide(&format!("Leaf {leaf} 온실.csv")), LEAF);
                }
                keeper.take(0, Delivery::Folder(bed, listing));
            }
            keeper.take(0, Delivery::Scanned);
            keeper.take(0, Delivery::Bookmark(vec![turn]));
            keeper.take(0, Delivery::End);
            assert!(!keeper.is_reading());
            keeper.save_if_changed();
            noted += u32::from(beside(&file).exists());
            let loaded = saved::load(&file);
            assert_eq!(loaded.bookmarks, [(0, vec![turn])]);
            let again = loaded.index.expect("the index and its ledger");
            assert_eq!(contents(&again), shelf.read(contents), "turn {turn}");
            if noted == u32::from(turn) {
                assert_eq!(std::fs::read(&file).unwrap(), written);
            }
        }
        assert!(noted > 20, "only {noted} saves used the ledger");
    }

    #[test]
    fn a_block_that_was_cut_off_or_damaged_does_not_count() {
        let folder = Folder::new("ledger-cut");
        let file = folder.path().join("index.bin");
        let shelf = Shelf::new(Index::new());
        let mut keeper = begin(&shelf, &file);
        let mut ends = Vec::new();
        for turn in 1..=3u8 {
            keeper.take(
                0,
                Delivery::Put(format!(r"C:\bed-0\new {turn}.txt").into(), LEAF),
            );
            keeper.take(0, Delivery::Bookmark(vec![turn]));
            keeper.save_if_changed();
            ends.push(beside(&file).metadata().unwrap().len() as usize);
        }
        let whole = std::fs::read(beside(&file)).unwrap();
        let known = |loaded: &Loaded| {
            let index = loaded.index.as_ref().expect("the index");
            (1..=3)
                .filter(|turn| {
                    index
                        .find_path(&wide(&format!(r"C:\bed-0\new {turn}.txt")))
                        .is_some()
                })
                .count()
        };
        for at in (0..whole.len()).step_by(7).chain([whole.len() - 1]) {
            let sound = ends.iter().filter(|&&end| end <= at).count();
            let mut damaged = whole.clone();
            damaged[at] ^= 0x20;
            for bytes in [&whole[..at], &damaged[..]] {
                std::fs::write(beside(&file), bytes).unwrap();
                let loaded = saved::load(&file);
                assert_eq!(known(&loaded), sound, "{at}");
                assert_eq!(loaded.bookmarks, [(0, vec![sound as u8])], "{at}");
            }
        }
        // The next run goes on behind the last sound block and removes the rest.
        std::fs::write(beside(&file), &whole[..ends[1] + 5]).unwrap();
        let mut loaded = saved::load(&file);
        let shelf = Shelf::new(loaded.index.take().unwrap());
        let mut keeper = Keeper::new(&shelf, file.clone(), 1, loaded);
        keeper.take(0, Delivery::Roots(vec![Root::new(r"C:\", &[], 5)]));
        keeper.take(0, Delivery::End);
        keeper.take(0, Delivery::Put(r"C:\bed-0\new 3.txt".into(), LEAF));
        keeper.take(0, Delivery::Bookmark(vec![9]));
        keeper.save_if_changed();
        let loaded = saved::load(&file);
        assert_eq!((known(&loaded), loaded.bookmarks), (3, vec![(0, vec![9])]));
    }

    #[test]
    fn a_ledger_of_an_earlier_index_is_left_out() {
        let folder = Folder::new("ledger-old");
        let file = folder.path().join("index.bin");
        let shelf = Shelf::new(Index::new());
        let mut keeper = begin(&shelf, &file);
        keeper.take(0, Delivery::Gone(r"C:\bed-1".into()));
        keeper.take(0, Delivery::Bookmark(vec![1]));
        keeper.save_if_changed();
        let old = std::fs::read(beside(&file)).unwrap();
        // Another root is more than the ledger can tell, so the index is written as a whole.
        keeper.take(0, Delivery::Mounted(Root::new(r"D:\", &[], 5)));
        keeper.take(0, Delivery::Put(r"C:\bed-1".into(), BRANCH));
        keeper.take(0, Delivery::Bookmark(vec![2]));
        keeper.save_if_changed();
        assert!(!beside(&file).exists());
        std::fs::write(beside(&file), old).unwrap();
        let loaded = saved::load(&file);
        assert!(loaded.ledger.is_none());
        assert_eq!(loaded.bookmarks, [(0, vec![2])]);
        assert_eq!(contents(&loaded.index.unwrap()), shelf.read(contents));
    }
}
