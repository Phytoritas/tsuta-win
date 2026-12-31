//! Applies what the sources deliver. The only one that changes the index.

use crate::{
    disk::join,
    index::{Index, NONE, Wide, same_path},
    kind::Kind,
    ledger::{self, Changes, Ledger},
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
/// The same for adding the changes to the ledger, which writes little more than their paths.
const NOTE_DELAY: Duration = Duration::from_secs(2 * 60);
/// Changes that never stop are saved this often.
#[cfg(not(test))]
const PROGRESS: Duration = NOTE_DELAY;
#[cfg(test)]
const PROGRESS: Duration = Duration::ZERO;
/// Below this size writing the index as a whole costs no more than looking after a ledger.
#[cfg(not(test))]
const LARGE: usize = 4 << 20;
#[cfg(test)]
const LARGE: usize = 1;
/// A ledger grows up to a part of the index, so that a start never has much to repeat.
const LEDGER: usize = 64 << 20;
/// The most changes that wait in memory for a source to finish its reading.
const WAITING: usize = 16 << 20;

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

    fn first(&self) -> Option<u32> {
        let at = self.0.iter().position(|&word| word != 0)?;
        Some(at as u32 * 64 + self.0[at].trailing_zeros())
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
    /// What was added beside the file since then.
    ledger: Option<Ledger>,
    /// What the ledger lacks. None when something changed that it cannot tell, such as the roots.
    changes: Option<Changes>,
    /// Programs by number with what opens them, until either changes.
    programs: Option<Vec<(u32, Wide)>>,
    /// Whether uses or bookmarks are newer than the file.
    tail_changed: bool,
    settled: bool,
    save_due: Option<Instant>,
    /// When the file last took the changes of a source that is never done.
    noted: Instant,
}

fn wide(path: &Path) -> Wide {
    path.as_os_str().encode_wide().collect()
}

fn find_folder(index: &Index, path: &[u16]) -> Option<u32> {
    index.find_folder(path)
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
            saved: loaded.place.map(|place| (place, loaded.written)),
            ledger: loaded.ledger,
            changes: Some(Changes::default()),
            programs: None,
            tail_changed: false,
            settled: false,
            save_due: None,
            noted: Instant::now(),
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
                self.change_roots(|index| {
                    index.put_root(&names, &path, root.distance);
                });
                self.roots.entry(source).or_default().push(path);
                true
            }
            Delivery::Roots(roots) => {
                self.change_roots(|index| {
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
                let path = wide(&path);
                let pass = self.passes.get_mut(&source);
                let changes = &mut self.changes;
                self.shelf.write(|index| {
                    if let Some(id) = find_folder(index, &path) {
                        if let Some(changes) = changes.as_mut().filter(|_| !index.is_shut(id)) {
                            changes.shut(&path, true);
                        }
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
            Delivery::Progress(bookmark) => {
                self.keep_progress(source as u32, bookmark);
                false
            }
        }
    }

    /// Changes that never stop would put off every save, and the journal soon forgets where to go on.
    fn keep_progress(&mut self, source: u32, bookmark: Vec<u8>) {
        if self.building.is_some() {
            return;
        }
        match self.bookmarks.iter_mut().find(|(n, _)| *n == source) {
            Some((_, known)) if known.starts_with(crate::journal::PARTIAL) => return,
            Some((_, known)) => *known = bookmark,
            None => self.bookmarks.push((source, bookmark)),
        }
        self.tail_changed = true;
        if self.noted.elapsed() < PROGRESS || !self.passes.is_empty() {
            return;
        }
        if self.fits_ledger() && !self.is_ledger_full() && self.private() < self.room() {
            self.note();
        } else {
            self.write_whole();
            self.reopen();
        }
        self.noted = Instant::now();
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
        let known: Vec<Wide> = self.roots.values().flatten().cloned().collect();
        self.change_roots(|index| {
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

    /// Changes something that the ledger has no words for. The next save writes the whole index.
    fn change_roots(&mut self, change: impl FnOnce(&mut Index)) {
        let altered = self.altered();
        self.shelf.write(change);
        if self.altered() != altered {
            self.changes = None;
            self.programs = None;
        }
    }

    fn folder(&mut self, source: usize, path: &[u16], listing: &Listing, alone: bool) {
        // Only the keeper writes. The folder number survives a reader's turn, even
        // in a directory large enough to take many milliseconds in one go.
        let mut items = listing.entries();
        let mut folder = None;
        let mut batch = 0usize;
        loop {
            let mut pass = self.passes.get_mut(&source);
            let changes = &mut self.changes;
            let more = self.shelf.write(|index| {
                if folder.is_none() {
                    let Some(id) = find_folder(index, path) else {
                        return false;
                    };
                    if let Some(changes) = changes.as_mut().filter(|_| index.is_shut(id)) {
                        changes.shut(path, false);
                    }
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
                    let altered = index.altered;
                    let (id, _) =
                        index.put(folder, name, details.folder, details.size, details.modified);
                    index.visibility(id as usize, hidden, away);
                    if let Some(changes) = changes.as_mut().filter(|_| index.altered != altered) {
                        changes.put(&join(path, name), details, hidden, away);
                    }
                    if let Some(pass) = &mut pass {
                        pass.seen.set(id);
                    }
                }
                true
            });
            // Also check inside an unusually large directory. No disk work
            // occurs under the shelf's write lock.
            batch += 1;
            self.bound_changes();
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
        let read = pass.folders.first().or_else(|| pass.looked.first());
        if read.is_some() {
            // What a folder holds always follows it, so nothing before the first one can be missing.
            // For a new folder that leaves a few entries instead of the whole index.
            let marks = [&pass.folders, &pass.looked, &pass.kept];
            let first = marks.into_iter().filter_map(Marks::first).min();
            let first = first.unwrap_or_default();
            self.remove_missing(&pass, first);
            self.mark_used();
        }
    }

    fn remove_missing(&mut self, pass: &Pass, first: u32) {
        #[derive(Clone, Copy, PartialEq)]
        enum Side {
            Outside,
            Inside,
            Kept,
        }
        let missing = self.shelf.read(|index| {
            let mut sides = vec![Side::Outside; index.len() - first as usize];
            let mut missing = Vec::new();
            for id in first..index.len() as u32 {
                if id % 16_384 == 0
                    && let Some(signals) = self.building
                {
                    signals.yield_to_input();
                }
                let parent = index.parent[id as usize];
                let around = if parent == NONE || parent < first {
                    Side::Outside
                } else {
                    sides[(parent - first) as usize]
                };
                let read = around == Side::Inside || parent != NONE && pass.looked.has(parent);
                let gone = read && !pass.seen.has(id) && index.exists(id);
                if gone {
                    missing.push(id);
                }
                // A shut folder holds nothing worth keeping, so it counts as read.
                sides[(id - first) as usize] = if around == Side::Kept || pass.kept.has(id) {
                    Side::Kept
                } else if around == Side::Inside || pass.folders.has(id) {
                    Side::Inside
                } else {
                    Side::Outside
                };
            }
            missing
        });
        if let Some(&first) = missing.first() {
            let changes = &mut self.changes;
            self.shelf.write(|index| {
                if let Some(changes) = changes {
                    // A folder takes along what it held.
                    missing
                        .iter()
                        .filter(|&&id| missing.binary_search(&index.parent[id as usize]).is_err())
                        .for_each(|&id| changes.gone(&index.path(id)));
                }
                missing.iter().for_each(|&id| index.remove(id));
                index.sweep_from(first);
            });
            self.bound_changes();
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
        if self.can_note() {
            if self.is_ledger_full() || self.private() >= self.room() {
                self.lean_on_file();
            } else if self.tail_changed || self.changes.as_ref().is_some_and(|c| c.len() > 0) {
                self.save_due
                    .get_or_insert_with(|| Instant::now() + NOTE_DELAY);
            }
            return;
        }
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

    fn private(&self) -> usize {
        let memory = self.shelf.read(Index::memory);
        memory.names + memory.rest
    }

    /// How much changed memory is worth keeping rather than writing the index again.
    fn room(&self) -> usize {
        if self.fits_ledger() {
            (self.shelf.read(saved::footprint) / 8).clamp(SPARE, 128 << 20)
        } else {
            SPARE
        }
    }

    /// Whether the file and a ledger together can tell what the index holds.
    fn can_note(&self) -> bool {
        !self.is_reading() && self.fits_ledger()
    }

    fn fits_ledger(&self) -> bool {
        self.building.is_none()
            && !self.staged
            && self.saved.is_some()
            && self.changes.is_some()
            && self.shelf.read(saved::footprint) >= LARGE
    }

    fn is_ledger_full(&self) -> bool {
        let added = self
            .ledger
            .as_ref()
            .map_or(0, |ledger| ledger.len() as usize);
        let waiting = self.changes.as_ref().map_or(0, Changes::len);
        added + waiting > (self.shelf.read(saved::footprint) / 8).min(LEDGER)
    }

    /// A long reading can change more than is worth keeping twice in memory.
    fn bound_changes(&mut self) {
        self.changes = self.changes.take().filter(|c| c.len() <= WAITING);
    }

    /// Has the file take the place of the index in memory when much of it has changed.
    pub fn lean_on_file(&mut self) {
        // The numbers of a pass would lead elsewhere afterwards.
        if !self.passes.is_empty() || (self.private() < self.room() && !self.is_ledger_full()) {
            return;
        }
        self.save_whole();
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
            self.programs = None;
            drop(renumber);
            self.mark_used();
        }
    }

    fn put(&mut self, path: &[u16], details: Details, hidden: bool, away: bool) {
        let changes = &mut self.changes;
        self.shelf.write(|index| {
            let altered = index.altered;
            if let Some(old) = ledger::put(index, path, details, hidden, away) {
                index.sweep_from(old);
            }
            if let Some(changes) = changes.as_mut().filter(|_| index.altered != altered) {
                changes.put(path, details, hidden, away);
            }
        });
        self.bound_changes();
    }

    fn gone(&mut self, path: &[u16]) {
        let changes = &mut self.changes;
        let removed = self.shelf.write(|index| {
            let (id, folder) = ledger::gone(index, path)?;
            if folder {
                index.sweep_from(id);
            }
            if let Some(changes) = changes {
                changes.gone(path);
            }
            Some(())
        });
        if removed.is_some() {
            self.bound_changes();
            self.compact_if_wasteful();
        }
    }

    fn renamed(&mut self, old: &[u16], new: &[u16]) {
        let changes = &mut self.changes;
        let done = self.shelf.write(|index| {
            // Between two folders the entry is removed and read again in its new place.
            if let Some(other) = ledger::renamed(index, old, new)? {
                index.sweep_from(other);
            }
            if let Some(changes) = changes {
                changes.renamed(old, new);
            }
            Some(())
        });
        if done.is_some() {
            for used in &mut self.recent.uses {
                if same_path(&used.path, old) {
                    used.path = new.to_vec();
                }
            }
            self.bound_changes();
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
            self.changes = None;
            self.programs = None;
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
        let programs = &mut self.programs;
        let used = self.shelf.read(|index| {
            self.recent
                .uses
                .iter()
                .filter_map(|known| {
                    let id = index.find_path(&known.path).or_else(|| {
                        // This looks at every entry, and it is asked after each small walk.
                        let programs = programs.get_or_insert_with(|| {
                            app_ids(index, None)
                                .into_iter()
                                .filter_map(|id| Some((id, index.opens(id)?)))
                                .collect()
                        });
                        programs
                            .iter()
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
                    self.save_whole();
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
            self.programs = None;
        }
    }

    /// Writes what is newer than the file. Only uses and bookmarks when the index is the same.
    pub fn save_if_changed(&mut self) {
        if self.can_note() && self.unsaved() != 0 && !self.is_ledger_full() {
            self.note();
        } else {
            self.save_whole();
        }
    }

    /// Adds the changes to the ledger. The file stays as it is.
    fn note(&mut self) {
        self.save_due = None;
        let (Some((place, _)), Some(changes)) = (&self.saved, &mut self.changes) else {
            return;
        };
        if changes.len() == 0 && !self.tail_changed {
            return;
        }
        let tail = saved::tail(&self.recent, &self.bookmarks);
        let ledger = self
            .ledger
            .get_or_insert_with(|| Ledger::new(&self.file, place));
        if ledger.add(place, changes, &tail).is_ok() {
            changes.clear();
            self.tail_changed = false;
        } else {
            // A full or missing disk. The changes wait in memory for the next attempt.
            self.save_due = Some(Instant::now() + SAVE_DELAY);
        }
    }

    fn save_whole(&mut self) {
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
        self.write_whole();
    }

    fn write_whole(&mut self) {
        self.save_due = None;
        let tail = saved::tail(&self.recent, &self.bookmarks);
        if self.unsaved() == 0
            && self.ledger.is_none()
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
            self.ledger = None;
            self.changes = Some(Changes::default());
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
