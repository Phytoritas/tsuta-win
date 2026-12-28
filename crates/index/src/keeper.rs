//! Applies what the sources deliver. The only one that changes the index.

use crate::{
    disk::join,
    index::{Index, NONE, Wide, same_path},
    kind::Kind,
    recent::Recent,
    saved::{self, Loaded, Place},
    source::{App, Delivery, Details, Listing, Signals},
};
use std::{
    collections::{HashMap, HashSet},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{PoisonError, RwLock, RwLockReadGuard, atomic::AtomicUsize, atomic::Ordering},
    time::{Duration, Instant},
};

/// So much changed memory may gather before the file is written again and takes its place.
const SPARE: usize = 6 << 20;
/// The first change in a burst sets a deadline. More changes cannot move it.
const SAVE_DELAY: Duration = Duration::from_secs(10 * 60);

/// The index between those who read and the one who writes.
pub(crate) struct Shelf {
    index: RwLock<Index>,
    /// Readers at the door. The writer lets them go first between two folders.
    waiting: AtomicUsize,
    version: AtomicUsize,
    /// A content search releases the shelf between batches, but still
    /// needs stable entry numbers. Only compacting changes those numbers.
    numbers: RwLock<()>,
}

impl Shelf {
    pub fn new(index: Index) -> Shelf {
        Shelf {
            index: RwLock::new(index),
            waiting: AtomicUsize::new(0),
            version: AtomicUsize::new(0),
            numbers: RwLock::new(()),
        }
    }

    pub fn read<R>(&self, look: impl FnOnce(&Index) -> R) -> R {
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let index = self.index.read().unwrap_or_else(PoisonError::into_inner);
        self.waiting.fetch_sub(1, Ordering::AcqRel);
        look(&index)
    }

    pub fn replace(&self, index: Index) {
        drop(self.write(|old| std::mem::replace(old, index)));
    }

    /// Read under the same lock as the entries. Includes changes in usage order.
    pub fn version(&self) -> usize {
        self.version.load(Ordering::Relaxed)
    }

    pub fn keep_numbers(&self) -> RwLockReadGuard<'_, ()> {
        self.numbers.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write<R>(&self, change: impl FnOnce(&mut Index) -> R) -> R {
        while self.waiting.load(Ordering::Acquire) > 0 {
            std::thread::yield_now();
        }
        let mut index = self.index.write().unwrap_or_else(PoisonError::into_inner);
        self.version.fetch_add(1, Ordering::Relaxed);
        change(&mut index)
    }
}

/// One set of numbers, a bit for each.
#[derive(Default)]
pub(crate) struct Marks(Vec<u64>);

impl Marks {
    pub fn set(&mut self, id: u32) {
        let word = id as usize / 64;
        if word >= self.0.len() {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1 << (id % 64);
    }

    pub fn has(&self, id: u32) -> bool {
        self.0
            .get(id as usize / 64)
            .is_some_and(|word| word >> (id % 64) & 1 == 1)
    }
}

/// A source that is reading everything below some folders.
#[derive(Default)]
struct Pass {
    folders: Marks,
    seen: Marks,
    /// Folders that could not be read. What they held stays.
    kept: Marks,
    /// Folders that were read without what lies deeper.
    looked: Marks,
}

pub(crate) struct Keeper<'a> {
    pub shelf: &'a Shelf,
    pub building: Option<&'a Signals>,
    /// A failed checkpoint should not turn every directory into a disk write.
    next_checkpoint: u64,
    next_stage: u64,
    next_pack: u64,
    staged: bool,
    pub file: PathBuf,
    pub recent: Recent,
    passes: HashMap<usize, Pass>,
    /// Roots by source, until all sources have named theirs.
    roots: HashMap<usize, Vec<Wide>>,
    sources: usize,
    /// Sources that have delivered everything once.
    complete: HashSet<usize>,
    /// What the sources want back at the next start.
    bookmarks: Vec<(u32, Vec<u8>)>,
    /// Where the file ends its index, and the changes the index had seen by then.
    saved: Option<(Place, u64)>,
    /// Whether uses or bookmarks are newer than the file.
    tail_changed: bool,
    settled: bool,
    save_due: Option<Instant>,
}

fn wide(path: &Path) -> Wide {
    path.as_os_str().encode_wide().collect()
}

fn split(path: &[u16]) -> Option<(&[u16], &[u16])> {
    let gap = path.iter().rposition(|&unit| unit == 92)?;
    // The root of a drive keeps its backslash, and the search ignores it elsewhere.
    Some((&path[..gap], &path[gap + 1..]))
}

fn find_folder(index: &Index, path: &[u16]) -> Option<u32> {
    index
        .find_path(path)
        .or_else(|| index.find_path(&[path, &[92]].concat()))
}

impl<'a> Keeper<'a> {
    /// Begins with what was loaded. The index of it is on the shelf already.
    pub fn new(shelf: &'a Shelf, file: PathBuf, sources: usize, loaded: Loaded) -> Keeper<'a> {
        let altered = shelf.read(|index| index.altered);
        let mut keeper = Keeper {
            shelf,
            building: None,
            next_checkpoint: 0,
            next_stage: altered,
            next_pack: altered,
            staged: false,
            file,
            recent: loaded.recent,
            passes: HashMap::new(),
            roots: HashMap::new(),
            sources,
            complete: HashSet::new(),
            bookmarks: loaded.bookmarks,
            saved: loaded.place.map(|place| (place, altered)),
            tail_changed: false,
            settled: false,
            save_due: None,
        };
        keeper.mark_used();
        keeper
    }

    pub fn bookmark(&self, source: usize) -> Option<&[u8]> {
        let known = self
            .bookmarks
            .iter()
            .find(|(number, _)| *number as usize == source)?;
        Some(&known.1)
    }

    fn altered(&self) -> u64 {
        self.shelf.read(|index| index.altered)
    }

    /// Changes of the index since the file was written.
    fn unsaved(&self) -> u64 {
        self.altered() - self.saved.as_ref().map_or(0, |(_, altered)| *altered)
    }

    /// Whether a source is reading everything.
    pub fn is_reading(&self) -> bool {
        !self.passes.is_empty() || self.complete.len() < self.sources
    }

    /// Applies one delivery and tells whether the state is worth showing.
    pub fn take(&mut self, source: usize, delivery: Delivery) -> bool {
        match delivery {
            Delivery::Mounted(root) => {
                let path = wide(&root.path);
                let names: Vec<&str> = root.names.iter().map(String::as_str).collect();
                self.shelf.write(|index| {
                    index.put_root(&names, &path, root.distance);
                });
                self.roots.entry(source).or_default().push(path);
                true
            }
            Delivery::Roots(roots) => {
                self.shelf.write(|index| {
                    for root in &roots {
                        let names: Vec<&str> = root.names.iter().map(String::as_str).collect();
                        index.put_root(&names, &wide(&root.path), root.distance);
                    }
                });
                self.roots
                    .insert(source, roots.iter().map(|root| wide(&root.path)).collect());
                if self.roots.len() == self.sources {
                    self.forget_roots();
                }
                true
            }
            Delivery::Begin(folders) => {
                let mut pass = Pass::default();
                self.shelf.read(|index| {
                    for folder in folders {
                        if let Some(id) = find_folder(index, &wide(&folder)) {
                            pass.folders.set(id);
                        }
                    }
                });
                self.passes.insert(source, pass);
                true
            }
            Delivery::Folder(path, listing) => {
                self.folder(source, &wide(&path), &listing, false);
                false
            }
            Delivery::Look(path, listing) => {
                self.folder(source, &wide(&path), &listing, true);
                false
            }
            Delivery::Unreadable(path) => {
                if let Some(pass) = self.passes.get_mut(&source)
                    && let Some(id) = self.shelf.read(|index| find_folder(index, &wide(&path)))
                {
                    pass.kept.set(id);
                }
                false
            }
            Delivery::Shut(path) => {
                let pass = self.passes.get_mut(&source);
                self.shelf.write(|index| {
                    if let Some(id) = find_folder(index, &wide(&path)) {
                        index.shut(id, true);
                        // Journal replay can report a shut folder without
                        // a full walk of its parent. Forget its old contents.
                        if let Some(pass) = pass {
                            pass.folders.set(id);
                        }
                    }
                });
                false
            }
            Delivery::Scanned => {
                self.complete.remove(&source);
                self.finish_pass(source);
                false
            }
            Delivery::End => {
                self.complete.insert(source);
                let partial = self
                    .bookmark(source)
                    .is_some_and(|mark| mark.starts_with(crate::journal::PARTIAL));
                if partial {
                    self.bookmarks
                        .retain(|(number, _)| *number as usize != source);
                    self.tail_changed = true;
                }
                self.finish_pass(source);
                self.autosave(true);
                self.settled |= !self.is_reading();
                if (self.building.is_some() || self.staged)
                    && !self.is_reading()
                    && (self.staged || self.shelf.read(|index| index.memory().names > 0))
                {
                    self.reopen();
                }
                true
            }
            Delivery::Put(path, details) => {
                self.put(&wide(&path), details, false, false);
                false
            }
            Delivery::Tracked(path, details, hidden, away) => {
                self.put(&wide(&path), details, hidden, away);
                false
            }
            Delivery::Gone(path) => {
                self.gone(&wide(&path));
                false
            }
            Delivery::Renamed(old, new) => {
                self.renamed(&wide(&old), &wide(&new));
                false
            }
            Delivery::Apps(root, apps) => {
                self.complete.insert(source);
                self.apps(&wide(&root), &apps);
                true
            }
            Delivery::Bookmark(bookmark) => {
                self.keep_bookmark(source as u32, bookmark);
                self.autosave(false);
                false
            }
        }
    }

    fn keep_bookmark(&mut self, source: u32, bookmark: Vec<u8>) {
        self.tail_changed = true;
        match self
            .bookmarks
            .iter_mut()
            .find(|(number, _)| *number == source)
        {
            Some(known) => known.1 = bookmark,
            None => {
                self.bookmarks.push((source, bookmark));
                // From here on even a power cut leaves the next start little to read.
                self.save_if_changed();
            }
        }
    }

    /// Entries below roots that no source has any more.
    fn forget_roots(&mut self) {
        let known: Vec<&Wide> = self.roots.values().flatten().collect();
        self.shelf.write(|index| {
            let gone: Vec<u32> = index
                .roots()
                .iter()
                .filter(|(_, path)| !known.iter().any(|root| same_path(root, path)))
                .map(|&(id, _)| id)
                .collect();
            for &id in &gone {
                index.remove(id);
            }
            if !gone.is_empty() {
                index.sweep();
            }
        });
    }

    fn folder(&mut self, source: usize, path: &[u16], listing: &Listing, alone: bool) {
        // Only the keeper writes. The folder number survives a reader's turn, even
        // in a directory large enough to take many milliseconds in one go.
        let mut items = listing.entries();
        let mut folder = None;
        let mut batch = 0usize;
        loop {
            let mut pass = self.passes.get_mut(&source);
            let more = self.shelf.write(|index| {
                if folder.is_none() {
                    let Some(id) = find_folder(index, path) else {
                        return false;
                    };
                    index.shut(id, false);
                    if alone && let Some(pass) = &mut pass {
                        pass.looked.set(id);
                    }
                    folder = Some(id);
                }
                let folder = folder.unwrap();
                for _ in 0..256 {
                    let Some((name, details, hidden, away)) = items.next() else {
                        return false;
                    };
                    let (id, _) =
                        index.put(folder, name, details.folder, details.size, details.modified);
                    index.visibility(id as usize, hidden, away);
                    if let Some(pass) = &mut pass {
                        pass.seen.set(id);
                    }
                }
                true
            });
            // Also check inside an unusually large directory. No disk work
            // occurs under the shelf's write lock.
            batch += 1;
            if !more || batch.is_multiple_of(64) {
                self.checkpoint(source);
            }
            if !more {
                break;
            }
            if let Some(signals) = self.building {
                signals.yield_to_input();
            }
        }
    }

    /// Removes what a source has not seen again.
    fn finish_pass(&mut self, source: usize) {
        let Some(pass) = self.passes.remove(&source) else {
            return;
        };
        if !pass.folders.0.is_empty() || !pass.looked.0.is_empty() {
            self.remove_missing(&pass);
            self.mark_used();
        }
    }

    fn remove_missing(&mut self, pass: &Pass) {
        #[derive(Clone, Copy, PartialEq)]
        enum Side {
            Outside,
            Inside,
            Kept,
        }
        let missing = self.shelf.read(|index| {
            let mut sides = vec![Side::Outside; index.len()];
            let mut missing = Vec::new();
            for id in 0..index.len() as u32 {
                if id % 16_384 == 0
                    && let Some(signals) = self.building
                {
                    signals.yield_to_input();
                }
                let parent = index.parent[id as usize];
                let around = if parent == NONE {
                    Side::Outside
                } else {
                    sides[parent as usize]
                };
                let read = around == Side::Inside || parent != NONE && pass.looked.has(parent);
                let gone = read && !pass.seen.has(id) && index.exists(id);
                if gone {
                    missing.push(id);
                }
                // A shut folder holds nothing worth keeping, so it counts as read.
                sides[id as usize] = if around == Side::Kept || pass.kept.has(id) {
                    Side::Kept
                } else if around == Side::Inside || pass.folders.has(id) {
                    Side::Inside
                } else {
                    Side::Outside
                };
            }
            missing
        });
        if !missing.is_empty() {
            self.shelf.write(|index| {
                missing.iter().for_each(|&id| index.remove(id));
                index.sweep();
            });
        }
    }

    /// The live pass refers to entries by number. A tight index maps back to
    /// exactly the same numbers. Never remap a compacted copy in this pass.
    fn checkpoint(&mut self, source: usize) {
        if !self.passes.contains_key(&source) {
            return;
        }
        if self.building.is_none()
            || self.complete.contains(&source)
            || !self.shelf.read(Index::is_tight)
        {
            self.stage_if_large();
            return;
        }
        let ready = self.shelf.read(|index| {
            index.altered >= self.next_checkpoint && {
                let memory = index.memory();
                memory.names + memory.rest >= 8 << 20
            }
        });
        if !ready {
            return;
        }
        // Until the scanner vouches for a completed root, a crash must lead
        // to a full walk. A previous valid partial journal can still be used.
        if self.bookmark(source).is_none() {
            self.bookmarks
                .push((source as u32, crate::journal::PARTIAL.to_vec()));
            self.tail_changed = true;
        }
        // Each checkpoint rewrites all preceding names. Grow the interval
        // with the table so the total bytes written stay linear. Start
        // with room for about 13 MiB of new columns and keep the private
        // tail small compared with the mapped part on large volumes.
        let count = self.altered();
        self.next_checkpoint = count.saturating_add(131_072 + count / 12);
        self.save_if_changed();
        self.reopen();
    }

    /// A refresh can follow a small, valid saved index for millions of
    /// entries before End. Its unverified work cannot be saved as current.
    fn stage_if_large(&mut self) {
        let altered = self.altered();
        if altered < self.next_stage {
            return;
        }
        self.next_stage = altered.saturating_add(16_384);
        let ready = self.shelf.read(|index| {
            let memory = index.memory();
            let bytes = saved::footprint(index);
            // Geometric growth bounds the cumulative copying in a long pass.
            let private = memory.names + memory.rest;
            private >= (48 << 20).max(bytes / 3) && private - index.table.private() >= bytes / 5
        });
        if !ready {
            return;
        }
        let Some(mut mapped) = self
            .shelf
            .read(|index| saved::stage(&self.file, index, self.building))
        else {
            // A locked, full or unavailable drive must not stall each listing.
            self.next_stage = altered.saturating_add(524_288);
            return;
        };
        self.shelf
            .write(|index| index.exchange_storage(&mut mapped));
        self.staged = true;
    }

    /// Small follow-up walks also end in a bookmark and End. Repacking all
    /// columns there can cost a gigabyte for one new name. Until we flush,
    /// keep BOTH the old columns and their old journal position on disk.
    fn autosave(&mut self, end: bool) {
        let (count, bytes, private) = self.shelf.read(|index| {
            let memory = index.memory();
            (
                index.count(),
                saved::footprint(index),
                memory.names + memory.rest,
            )
        });
        let changes = self.unsaved();
        let substantial = changes > count as u64 / 50;
        let publish = end && (self.tail_changed || self.saved.is_none() || substantial);
        if !publish && private < SPARE {
            return;
        }
        if self.settled
            && !self.is_reading()
            && self.saved.is_some()
            && !self.staged
            && self.building.is_none()
            && changes != 0
            && !substantial
            && bytes >= 64 << 20
            && private < (bytes / 16).clamp(SPARE, 48 << 20)
        {
            self.save_due
                .get_or_insert_with(|| Instant::now() + SAVE_DELAY);
            return;
        }
        if publish {
            self.save_if_changed();
        }
        if private >= SPARE {
            self.lean_on_file();
        }
    }

    // An interrupted walk cannot publish. Do not spin on an elapsed timer
    // while we wait for the last source to complete.
    pub fn save_deadline(&self) -> Option<Instant> {
        self.save_due.filter(|_| !self.is_reading())
    }

    /// Has the file take the place of the index in memory when much of it has changed.
    pub fn lean_on_file(&mut self) {
        let private = |index: &Index| index.memory().names + index.memory().rest;
        // The numbers of a pass would lead elsewhere afterwards.
        if !self.passes.is_empty() || self.shelf.read(private) < SPARE {
            return;
        }
        self.save_if_changed();
        self.reopen();
    }

    fn reopen(&mut self) {
        // Mapping a compacted file can wait. Mapping a tight checkpoint
        // releases private pages without changing numbers.
        let renumber = self.shelf.numbers.try_write().ok();
        if renumber.is_none() && !self.shelf.read(Index::is_tight) {
            return;
        }
        let Some((place, altered)) = &self.saved else {
            return;
        };
        if *altered == self.altered()
            && let Some(mut index) = saved::open(&self.file, place)
        {
            index.altered = *altered;
            self.shelf.replace(index);
            self.staged = false;
            drop(renumber);
            self.mark_used();
        }
    }

    fn put(&mut self, path: &[u16], details: Details, hidden: bool, away: bool) {
        let Some((folder, name)) = split(path) else {
            return;
        };
        self.shelf.write(|index| {
            // Entries of unknown folders lie in one that is left out or still to be read.
            let folder = find_folder(index, folder).filter(|&folder| !index.is_shut(folder));
            let Some(folder) = folder else { return };
            let gone = index.gone();
            let (id, _) = index.put(folder, name, details.folder, details.size, details.modified);
            index.visibility(id as usize, hidden, away);
            if index.gone() > gone {
                index.sweep();
            }
        });
    }

    fn gone(&mut self, path: &[u16]) {
        let removed = self.shelf.write(|index| {
            let id = index
                .find_path(path)
                .filter(|&id| index.parent[id as usize] != NONE)?;
            let folder = index.kind(id) == Kind::Folder;
            index.remove(id);
            if folder {
                index.sweep();
            }
            Some(())
        });
        if removed.is_some() {
            self.compact_if_wasteful();
        }
    }

    fn renamed(&mut self, old: &[u16], new: &[u16]) {
        let (Some((old_folder, _)), Some((new_folder, name))) = (split(old), split(new)) else {
            return;
        };
        // Between two folders the entry is removed and read again in its new place.
        if !same_path(old_folder, new_folder) {
            return;
        }
        let done = self.shelf.write(|index| {
            let id = index
                .find_path(old)
                .filter(|&id| index.parent[id as usize] != NONE)?;
            if let Some(other) = index.find_path(new)
                && other != id
            {
                index.remove(other);
                index.sweep();
            }
            index.rename(id, name);
            Some(())
        });
        if done.is_some() {
            for used in &mut self.recent.uses {
                if same_path(&used.path, old) {
                    used.path = join(new_folder, name);
                }
            }
            self.compact_if_wasteful();
        }
    }

    fn apps(&mut self, root: &[u16], apps: &[App]) {
        let wanted: Vec<(Wide, &App)> = apps
            .iter()
            .map(|app| (app.opens.encode_wide().collect(), app))
            .collect();
        let changed = self.shelf.write(|index| {
            let Some(root) = index.roots().iter().find(|(_, path)| same_path(path, root)) else {
                return false;
            };
            let root = root.0;
            let known = app_ids(index, Some(root));
            let same = known.len() == wanted.len()
                && known.iter().zip(&wanted).all(|(&id, (opens, app))| {
                    index.opens(id).as_ref() == Some(opens) && index.is_named(id, &app.names)
                });
            if same {
                return false;
            }
            for id in known {
                index.remove(id);
            }
            for (opens, app) in &wanted {
                let names: Vec<&str> = app.names.iter().map(String::as_str).collect();
                index.put_app(root, &names, opens);
            }
            true
        });
        if changed {
            self.mark_used();
        }
    }

    pub fn used(&mut self, path: &[u16], now: u32) {
        self.recent.add(path, now);
        self.tail_changed = true;
        self.mark_used();
    }

    /// Finds the entries that were used lately. Their points fade from start to start.
    fn mark_used(&mut self) {
        let now = crate::finder::unix_now().clamp(0, i64::from(u32::MAX)) as u32;
        let used = self.shelf.read(|index| {
            let mut apps = Vec::new();
            self.recent
                .uses
                .iter()
                .filter_map(|known| {
                    let id = index.find_path(&known.path).or_else(|| {
                        if apps.is_empty() {
                            apps = app_ids(index, None)
                                .into_iter()
                                .filter_map(|id| Some((id, index.opens(id)?)))
                                .collect();
                        }
                        apps.iter()
                            .find(|(_, opens)| same_path(opens, &known.path))
                            .map(|&(id, _)| id)
                    })?;
                    Some((id, known.weight_at(now)))
                })
                .collect::<Vec<_>>()
        });
        if !used.is_empty() {
            self.shelf.write(|index| index.set_used(used));
        }
    }

    fn compact_if_wasteful(&mut self) {
        // The numbers of a pass would lead elsewhere afterwards.
        if self.passes.is_empty() && self.shelf.read(Index::is_wasteful) {
            if self.shelf.read(Index::len) >= 65_536 {
                let altered = self.altered();
                if !self.is_reading()
                    && altered >= self.next_pack
                    && self.shelf.numbers.try_write().is_ok()
                {
                    // A missing drive, a full disk or a reader arriving during
                    // the save must not turn every change into a full rewrite.
                    self.next_pack = altered.saturating_add(4096);
                    self.save_if_changed();
                    self.reopen();
                }
            } else {
                self.compact();
            }
        }
    }

    fn compact(&mut self) {
        if self.passes.is_empty()
            && let Ok(_renumber) = self.shelf.numbers.try_write()
        {
            // Searches go on while the copy is made.
            let fresh = self.shelf.read(Index::compact);
            self.shelf.replace(fresh);
        }
    }

    /// Writes what is newer than the file. Only uses and bookmarks when the index is the same.
    pub fn save_if_changed(&mut self) {
        // Only a marked checkpoint may be written during an unfinished walk.
        // This applies to the journal in the tail as well as to the columns.
        if self.is_reading()
            && !self
                .bookmarks
                .iter()
                .any(|(_, bytes)| bytes.starts_with(crate::journal::PARTIAL))
        {
            return;
        }
        self.save_due = None;
        let tail = saved::tail(&self.recent, &self.bookmarks);
        if self.unsaved() == 0
            && let Some((place, _)) = &self.saved
            && (!self.tail_changed || saved::save_tail(&self.file, place, &tail).is_ok())
        {
            self.tail_changed = false;
            return;
        }
        let result = self.shelf.read(|index| {
            saved::save(&self.file, index, &tail, self.building).map(|place| (place, index.altered))
        });
        // A full or missing disk costs a slower start next time, nothing else.
        if let Ok(saved) = result {
            self.saved = Some(saved);
            self.tail_changed = false;
        }
    }
}

fn app_ids(index: &Index, root: Option<u32>) -> Vec<u32> {
    (0..index.len() as u32)
        .filter(|&id| index.kind(id) == Kind::App && index.exists(id))
        .filter(|&id| root.is_none_or(|root| index.parent[id as usize] == root))
        .collect()
}
