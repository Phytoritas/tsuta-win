//! The entries in packed memory.
//!
//! Every column is an array of its own and an entry is its number in them. Folders are known to
//! their entries by number, and a folder always has a smaller number than what it holds, so one
//! pass from the front carries anything from folders down to their entries.

use crate::{
    column::{Column, Plain},
    keys::{self, Coded, NEXT_NAME, Rest},
    kind::Kind,
    matching::{self, Name, PAD},
};

pub(crate) const NONE: u32 = u32::MAX;
const GONE: u8 = 31;
const KIND: u8 = 31;
const USED: u8 = 128;
/// Keys longer than this have their length in front of them.
const LONG: u8 = u8::MAX;
/// Marks a folder whose contents are not kept.
const SHUT: u32 = 1 << 31;

fn capitals(keys: &[u8]) -> usize {
    keys.iter()
        .filter(|key| key.is_ascii_lowercase())
        .count()
        .div_ceil(8)
}

/// A path in the units of Windows, which may hold what Unicode does not allow.
pub(crate) type Wide = Vec<u16>;

#[derive(Default)]
pub(crate) struct Index {
    /// Keys of every name and what is needed to restore it, followed by the padding.
    pub(crate) names: Column<u8>,
    pub(crate) begin: Column<u32>,
    pub(crate) length: Column<u8>,
    /// Kind in five bits, then how the name is restored, then whether it was used lately.
    pub(crate) about: Column<u8>,
    pub(crate) parent: Column<u32>,
    /// Packed size. For a folder, how far it is from the places people work in.
    pub(crate) size: Column<u32>,
    /// Seconds since 1970.
    pub(crate) time: Column<u32>,
    pub(crate) bits: Column<u64>,
    pub(crate) rows: Column<u64>,
    /// Entries by folder and name, open addressing with a power of two.
    pub(crate) table: Column<u32>,
    table_used: usize,
    /// A table rebuild clears stale slots but does not reclaim old spellings.
    stale_names: usize,
    gone: usize,
    /// Counts every change, so that a file knows whether it is still right.
    pub(crate) altered: u64,
    coded: Coded,
    used: Vec<(u32, f32)>,
    roots: Vec<(u32, Wide)>,
}

/// How much memory the index takes, in bytes. What only repeats the saved file does not count, because Windows can
/// take that back at any time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub names: usize,
    pub rest: usize,
}

/// Renumber survivors without keeping a second ID for every entry during a
/// save. Each group of 32 needs just the number of earlier survivors and
/// one bit per entry. With only spelling changes the numbering is unchanged.
struct PackedNumbers(Vec<(u32, u32)>);

impl PackedNumbers {
    fn new(index: &Index) -> Self {
        if index.gone == 0 {
            return Self(Vec::new());
        }
        let mut groups = Vec::with_capacity(index.len().div_ceil(32));
        let mut earlier = 0;
        for chunk in index.about.chunks(32) {
            let mut live = 0u32;
            for (bit, &about) in chunk.iter().enumerate() {
                live |= u32::from(about & KIND != GONE) << bit;
            }
            groups.push((earlier, live));
            earlier += live.count_ones();
        }
        debug_assert_eq!(earlier as usize, index.count());
        Self(groups)
    }

    fn get(&self, old: u32) -> u32 {
        if old == NONE || self.0.is_empty() {
            return old;
        }
        let (earlier, live) = self.0[old as usize / 32];
        let bit = 1u32 << (old % 32);
        if live & bit == 0 {
            return NONE;
        }
        // Only survivors before this bit contribute to its new number.
        earlier + (live & (bit - 1)).count_ones()
    }
}

/// Exact below 128 MB and to eight digits above.
pub(crate) fn pack_size(size: u64) -> u32 {
    let shift = (64 - size.leading_zeros()).saturating_sub(27).min(31);
    (size >> shift).min((1 << 27) - 1) as u32 | shift << 27
}

pub(crate) fn unpack_size(size: u32) -> u64 {
    u64::from(size & ((1 << 27) - 1)) << (size >> 27)
}

fn hash(parent: u32, keys: &[u8]) -> usize {
    const TURN: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut hash = u64::from(parent).wrapping_mul(TURN);
    let (chunks, rest) = keys.as_chunks::<8>();
    for &chunk in chunks {
        let eight = u64::from_le_bytes(chunk);
        hash = (hash.rotate_left(23) ^ eight).wrapping_mul(TURN);
    }
    for &key in rest {
        hash = (hash.rotate_left(9) ^ u64::from(key)).wrapping_mul(TURN);
    }
    (hash ^ hash >> 29) as usize
}

impl Index {
    pub fn new() -> Index {
        Index {
            names: Column::filled(PAD, 0),
            ..Index::default()
        }
    }

    /// Numbers in use, including those of removed entries.
    pub fn len(&self) -> usize {
        self.begin.len()
    }

    /// Entries that exist.
    pub fn count(&self) -> usize {
        self.len() - self.gone
    }

    pub fn gone(&self) -> usize {
        self.gone
    }

    pub fn memory(&self) -> Memory {
        let four = [
            &self.begin,
            &self.parent,
            &self.size,
            &self.time,
            &self.table,
        ];
        Memory {
            names: self.names.private(),
            rest: four.map(Column::private).iter().sum::<usize>()
                + self.length.private()
                + self.about.private()
                + self.bits.private()
                + self.rows.private(),
        }
    }

    /// Give up the reverse lookup pages. Do not forcibly evict the mapped
    /// search columns on every close. Windows can reclaim them on demand.
    pub fn let_rest(&self) {
        self.table.let_rest();
    }

    #[inline]
    pub fn exists(&self, id: u32) -> bool {
        self.about[id as usize] & KIND != GONE
    }

    #[inline]
    pub fn kind_number(&self, id: usize) -> u8 {
        self.about[id] & KIND
    }

    pub fn kind(&self, id: u32) -> Kind {
        Kind::from_number(self.about[id as usize] & KIND).unwrap_or(Kind::Other)
    }

    fn is_folder(&self, id: u32) -> bool {
        self.kind_number(id as usize) == Kind::Folder as u8
    }

    /// Where the keys of a name are.
    #[inline]
    fn place(&self, id: usize) -> (usize, usize) {
        let begin = self.begin[id] as usize;
        match self.length[id] {
            LONG => {
                let length = u16::from_le_bytes([self.names[begin], self.names[begin + 1]]);
                (begin + 2, usize::from(length))
            }
            length => (begin, usize::from(length)),
        }
    }

    #[inline]
    pub fn name(&self, id: usize) -> Name<'_> {
        let (begin, length) = self.place(id);
        Name::new(&self.names, begin, length, self.how(id) == Rest::Label)
    }

    fn how(&self, id: usize) -> Rest {
        Rest::from_number(self.about[id] >> 5)
    }

    /// What follows the keys.
    fn rest(&self, id: usize) -> &[u8] {
        let (begin, length) = self.place(id);
        let end = begin + length;
        match self.how(id) {
            Rest::Nothing => &[],
            Rest::Capitals => {
                let bytes = capitals(&self.names[begin..end]);
                &self.names[end..end + bytes]
            }
            Rest::Name | Rest::Label => {
                let length = u16::from_le_bytes([self.names[end], self.names[end + 1]]);
                &self.names[end + 2..end + 2 + usize::from(length)]
            }
        }
    }

    /// Bytes in the packed names that belong to an entry.
    fn extent(&self, id: usize) -> std::ops::Range<usize> {
        let (begin, length) = self.place(id);
        let head = if matches!(self.how(id), Rest::Name | Rest::Label) {
            2
        } else {
            0
        };
        self.begin[id] as usize..begin + length + head + self.rest(id).len()
    }

    /// The name people see.
    pub fn shown(&self, id: u32) -> Wide {
        let id = id as usize;
        let (begin, length) = self.place(id);
        keys::restore(
            &self.names[begin..begin + length],
            self.rest(id),
            self.how(id),
        )
    }

    /// What opens an entry that has a label. For a root this is its path.
    pub fn opens(&self, id: u32) -> Option<Wide> {
        if self.how(id as usize) != Rest::Label {
            return None;
        }
        let rest = self.rest(id as usize);
        let gap = rest.iter().position(|&byte| byte == NEXT_NAME)?;
        let mut path = Vec::new();
        keys::wide(&rest[gap + 1..], &mut path);
        Some(path)
    }

    pub fn path(&self, id: u32) -> Wide {
        let mut line = vec![id];
        while let Some(&last) = line.last()
            && self.parent[last as usize] != NONE
            && self.how(last as usize) != Rest::Label
        {
            line.push(self.parent[last as usize]);
        }
        let mut path = Vec::new();
        for id in line.into_iter().rev() {
            if let Some(root) = self.opens(id) {
                path = root;
            } else {
                if path.last() != Some(&92) {
                    path.push(92);
                }
                path.extend(self.shown(id));
            }
        }
        path
    }

    /// How far a folder is from the places people work in.
    #[inline]
    pub fn distance(&self, folder: u32) -> u32 {
        self.size[folder as usize] & 0xff
    }

    pub fn is_shut(&self, folder: u32) -> bool {
        self.size[folder as usize] & SHUT != 0
    }

    pub fn shut(&mut self, folder: u32, shut: bool) {
        if self.is_shut(folder) != shut {
            let size = self.size[folder as usize] ^ SHUT;
            self.size.set(folder as usize, size);
            self.altered += 1;
        }
    }

    pub fn roots(&self) -> &[(u32, Wide)] {
        &self.roots
    }

    pub(crate) fn read_roots(&mut self) {
        self.roots = (0..self.len() as u32)
            .filter(|&id| self.parent[id as usize] == NONE && self.exists(id))
            .filter_map(|id| Some((id, self.opens(id)?)))
            .collect();
    }

    /// Adds a root that is found by its names and opened by its path.
    pub fn put_root(&mut self, names: &[&str], path: &[u16], distance: u8) -> u32 {
        if let Some(&(id, _)) = self.roots.iter().find(|(_, known)| same_path(known, path)) {
            let size = u32::from(distance) | self.size[id as usize] & SHUT;
            self.altered += u64::from(self.size[id as usize] != size);
            self.size.set(id as usize, size);
            return id;
        }
        let id = self.put_label(NONE, names, path, Kind::Folder, u32::from(distance));
        self.roots.push((id, path.to_vec()));
        id
    }

    pub fn put_app(&mut self, root: u32, names: &[&str], opens: &[u16]) -> u32 {
        self.put_label(root, names, opens, Kind::App, 0)
    }

    fn put_label(
        &mut self,
        parent: u32,
        names: &[&str],
        opens: &[u16],
        kind: Kind,
        size: u32,
    ) -> u32 {
        let mut coded = std::mem::take(&mut self.coded);
        coded.set_label(names, opens);
        let id = self.push(parent, &coded, kind, size, 0, hash(parent, &coded.keys));
        self.coded = coded;
        id
    }

    /// Adds an entry or brings a known one up to date. Tells whether it is new.
    pub fn put(
        &mut self,
        parent: u32,
        name: &[u16],
        folder: bool,
        size: u64,
        time: i64,
    ) -> (u32, bool) {
        let mut coded = std::mem::take(&mut self.coded);
        coded.set(name);
        let time = time.clamp(0, i64::from(u32::MAX)) as u32;
        let (mut known, slot) = self.find_coded(parent, &coded);
        if let Some(id) = known
            && self.is_folder(id) != folder
        {
            self.remove(id);
            known = None;
        }
        let result = match known {
            Some(id) => {
                let at = id as usize;
                let size = if folder {
                    self.size[at]
                } else {
                    pack_size(size)
                };
                self.altered += u64::from((self.size[at], self.time[at]) != (size, time));
                self.size.set(at, size);
                self.time.set(at, time);
                if self.capitals_differ(at, &coded) {
                    self.rename_coded(id, &coded);
                }
                (id, false)
            }
            None => {
                let (kind, size) = if folder {
                    let distance = if parent == NONE {
                        0
                    } else {
                        self.distance(parent) + 1
                    };
                    (Kind::Folder, distance.min(0xff))
                } else {
                    (Kind::of(&coded.keys), pack_size(size))
                };
                (self.push(parent, &coded, kind, size, time, slot), true)
            }
        };
        self.coded = coded;
        result
    }

    pub fn find(&self, parent: u32, name: &[u16]) -> Option<u32> {
        let mut coded = Coded::default();
        coded.set(name);
        self.find_coded(parent, &coded).0
    }

    /// The entry at a path, as far as it lies below a root.
    pub fn find_path(&self, path: &[u16]) -> Option<u32> {
        let (root, length) = self
            .roots
            .iter()
            .filter(|(_, root)| starts_with_path(path, root))
            .map(|(id, root)| (*id, root.len()))
            .max_by_key(|&(_, length)| length)?;
        let mut id = root;
        for name in path[length..]
            .split(|&unit| unit == 92)
            .filter(|name| !name.is_empty())
        {
            id = self.find(id, name)?;
        }
        Some(id)
    }

    /// Changes the name and keeps everything below. The place must be free.
    pub fn rename(&mut self, id: u32, name: &[u16]) {
        let mut coded = std::mem::take(&mut self.coded);
        coded.set(name);
        self.rename_coded(id, &coded);
        self.coded = coded;
    }

    fn rename_coded(&mut self, id: u32, coded: &Coded) {
        let at = id as usize;
        if self.name(at).keys() == coded.keys && !self.capitals_differ(at, coded) {
            return;
        }
        self.altered += 1;
        let folder = self.is_folder(id);
        let kind = if folder {
            Kind::Folder
        } else {
            Kind::of(&coded.keys)
        };
        let old = self.extent(at);
        // A hot log or export file may alternate between two names indefinitely.
        // Reuse the tail instead of appending the same names again and again.
        if old.end == self.names.len() - PAD {
            self.names.truncate(old.start + PAD);
        } else {
            self.stale_names += old.len();
        }
        let (begin, length) = self.push_name(coded);
        self.begin.set(at, begin);
        self.length.set(at, length);
        self.bits.set(at, matching::signature(&coded.keys));
        let (hidden, away) = (self.hidden(at), self.away(at));
        crate::sieve::leave(&mut self.rows, at);
        crate::sieve::enter(&mut self.rows, at, &coded.keys, kind, false);
        self.visibility(at, hidden, away);
        let used = self.about[at] & USED;
        self.about.set(at, used | about(kind, coded));
        self.enter(id, hash(self.parent[at], &coded.keys));
    }

    /// Removes one entry. What lies below a folder goes with the next [`Index::sweep`].
    pub fn remove(&mut self, id: u32) {
        if self.exists(id) {
            let gone = self.about[id as usize] | GONE;
            self.about.set(id as usize, gone);
            crate::sieve::leave(&mut self.rows, id as usize);
            self.gone += 1;
            self.altered += 1;
            if self.parent[id as usize] == NONE {
                self.roots.retain(|&(root, _)| root != id);
            }
        }
    }

    /// Removes what lies in removed folders.
    pub fn sweep(&mut self) {
        self.sweep_from(0);
    }

    /// The same when nothing before this entry was removed. What a folder holds always follows it,
    /// so for a new folder this looks at a few entries instead of millions.
    pub fn sweep_from(&mut self, first: u32) {
        for id in first as usize..self.len() {
            let parent = self.parent[id];
            if parent != NONE && self.about[parent as usize] & KIND == GONE {
                self.remove(id as u32);
            }
        }
    }

    /// Whether nothing lies around an entry.
    pub fn is_top(&self, id: u32) -> bool {
        self.parent[id as usize] == NONE
    }

    /// The entry of a folder. A path that was split has lost the backslash of a drive.
    pub fn find_folder(&self, path: &[u16]) -> Option<u32> {
        self.find_path(path)
            .or_else(|| self.find_path(&[path, &[92]].concat()))
    }

    /// Whether every byte and slot belongs to an entry, so that the columns can be written as they are.
    pub fn is_tight(&self) -> bool {
        self.gone == 0 && self.stale_names == 0 && self.table_used == self.len()
    }

    /// Whether so much was removed that a fresh copy is worth its while.
    pub fn is_wasteful(&self) -> bool {
        (self.gone > 4096 && self.gone > self.len() / 6)
            || (self.stale_names >= 1 << 20 && self.stale_names > self.names.len() / 6)
    }

    /// A reversible change of backing storage, not a compacted or published index.
    /// Entry numbers, holes, usage weights and the active pass all stay as they were.
    pub(crate) fn exchange_storage(&mut self, other: &mut Index) {
        use std::mem::swap;
        swap(&mut self.names, &mut other.names);
        swap(&mut self.begin, &mut other.begin);
        swap(&mut self.length, &mut other.length);
        swap(&mut self.about, &mut other.about);
        swap(&mut self.parent, &mut other.parent);
        swap(&mut self.size, &mut other.size);
        swap(&mut self.time, &mut other.time);
        swap(&mut self.bits, &mut other.bits);
        swap(&mut self.rows, &mut other.rows);
        // The reverse lookup changes on every insertion. Staging it only
        // to make the same pages private again would waste disk traffic.
    }

    fn append_to(&self, id: usize, fresh: &mut Index, parent: u32) {
        fresh.begin.push(fresh.names.len() as u32);
        fresh.names.extend(&self.names[self.extent(id)]);
        fresh.length.push(self.length[id]);
        fresh.about.push(self.about[id]);
        fresh.parent.push(parent);
        fresh.size.push(self.size[id]);
        fresh.time.push(self.time[id]);
        fresh.bits.push(self.bits[id]);
    }

    fn append_features(&self, id: usize, fresh: &mut Index, at: usize) {
        crate::sieve::enter(
            &mut fresh.rows,
            at,
            self.name(id).keys(),
            self.kind(id as u32),
            true,
        );
        fresh.visibility(at, self.hidden(id), self.away(id));
    }

    fn survivors(&self) -> impl Iterator<Item = usize> {
        (0..self.len()).filter(|&id| self.exists(id as u32))
    }

    /// Columns in a packed file have known offsets. Only the translation of old
    /// numbers and the reverse lookup table must survive across output blocks.
    pub(crate) fn packed_shape(&self) -> (usize, usize, usize) {
        let names = self
            .survivors()
            .map(|id| self.extent(id).len())
            .sum::<usize>()
            + PAD;
        (self.count(), names, self.table_size())
    }

    // Complete one column at a time in file order. Only the last part may
    // end between checksum blocks. The caller never needs to reread the file.
    pub(crate) fn packed_columns(
        &self,
        mut part: impl FnMut(&[u8], bool) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        fn values<T: Plain>(
            entries: impl Iterator<Item = T>,
            part: &mut impl FnMut(&[u8], bool) -> std::io::Result<()>,
        ) -> std::io::Result<()> {
            let mut buffer = Column::default();
            for entry in entries {
                buffer.push(entry);
                if buffer.len() == 65_536 {
                    part(buffer.as_bytes(), false)?;
                    buffer.truncate(0);
                }
            }
            part(buffer.as_bytes(), true)
        }

        let numbers = PackedNumbers::new(self);
        let lookup = || {
            let mut table = Column::filled(self.table_size(), NONE);
            for (new, id) in self.survivors().enumerate() {
                let parent = numbers.get(self.parent[id]);
                Self::insert_slot(&mut table, new as u32, hash(parent, self.name(id).keys()));
            }
            table
        };
        std::thread::scope(|scope| {
            let helper = std::thread::Builder::new()
                .name("index lookup".into())
                .spawn_scoped(scope, || {
                    crate::scan::below_normal();
                    lookup()
                });
            // Spellings are variable-length. Keep at most 31 bytes across
            // writes, even when the next long name crosses the boundary.
            let mut names = Vec::with_capacity((1 << 20) + 4096);
            for id in self.survivors() {
                names.extend_from_slice(&self.names[self.extent(id)]);
                if names.len() >= 1 << 20 {
                    let end = names.len() & !31;
                    part(&names[..end], false)?;
                    names.drain(..end);
                }
            }
            names.extend_from_slice(&[0; PAD]);
            part(&names, true)?;
            drop(names);
            let mut offset = 0u32;
            values(
                self.survivors().map(|id| {
                    let begin = offset;
                    offset += self.extent(id).len() as u32;
                    begin
                }),
                &mut part,
            )?;
            values(
                self.survivors().map(|id| numbers.get(self.parent[id])),
                &mut part,
            )?;
            values(self.survivors().map(|id| self.size[id]), &mut part)?;
            values(self.survivors().map(|id| self.time[id]), &mut part)?;
            values(self.survivors().map(|id| self.bits[id]), &mut part)?;
            let table = match helper {
                Ok(worker) => worker
                    .join()
                    .map_err(|_| std::io::Error::other("index lookup failed"))?,
                Err(_) => lookup(),
            };
            part(table.as_bytes(), true)
        })?;
        drop(numbers);
        values(self.survivors().map(|id| self.length[id]), &mut part)?;
        values(self.survivors().map(|id| self.about[id]), &mut part)?;
        let mut batch = Index::default();
        const GROUP: usize = 16 * crate::sieve::BLOCK;
        for (new, id) in self.survivors().enumerate() {
            self.append_features(id, &mut batch, new % GROUP);
            if (new + 1).is_multiple_of(GROUP) {
                part(batch.rows.as_bytes(), false)?;
                batch.rows.truncate(0);
            }
        }
        part(batch.rows.as_bytes(), true)
    }

    /// A copy without gaps in the smallest memory.
    pub fn compact(&self) -> Index {
        let mut fresh = Index::new();
        fresh.names.truncate(0);
        let numbers = PackedNumbers::new(self);
        for (new, id) in self.survivors().enumerate() {
            self.append_to(id, &mut fresh, numbers.get(self.parent[id]));
            self.append_features(id, &mut fresh, new);
        }
        fresh.names.extend(&[0; PAD]);
        fresh.used = self
            .used
            .iter()
            .map(|&(id, points)| (numbers.get(id), points))
            .filter(|&(id, _)| id != NONE)
            .collect();
        fresh.altered = self.altered;
        fresh.rebuild_table();
        fresh.read_roots();
        fresh
    }

    /// Marks what was used lately with the points it gets for that.
    pub fn set_used(&mut self, mut used: Vec<(u32, f32)>) {
        for &(id, _) in &self.used {
            let about = self.about[id as usize] & !USED;
            self.about.set(id as usize, about);
        }
        used.sort_by_key(|&(id, _)| id);
        for &(id, _) in &used {
            let about = self.about[id as usize] | USED;
            self.about.set(id as usize, about);
        }
        self.used = used;
    }

    #[inline]
    pub fn used(&self, id: usize) -> f32 {
        if self.about[id] & USED == 0 {
            return 0.0;
        }
        let place = self.used.binary_search_by_key(&(id as u32), |&(id, _)| id);
        place.map_or(0.0, |place| self.used[place].1)
    }

    /// Whether an entry with a label has exactly these names.
    pub fn is_named(&self, id: u32, names: &[String]) -> bool {
        let keys: Vec<Vec<u8>> = names.iter().map(|name| keys::keys_of(name)).collect();
        self.name(id as usize).keys() == keys.join(&NEXT_NAME)
    }

    fn capitals_differ(&self, at: usize, coded: &Coded) -> bool {
        Some(self.how(at)) != coded.how || self.rest(at) != coded.rest
    }

    fn push(
        &mut self,
        parent: u32,
        coded: &Coded,
        kind: Kind,
        size: u32,
        time: u32,
        slot: usize,
    ) -> u32 {
        self.altered += 1;
        let id = self.len() as u32;
        let (begin, length) = self.push_name(coded);
        self.begin.push(begin);
        self.length.push(length);
        self.about.push(about(kind, coded));
        self.parent.push(parent);
        self.size.push(size);
        self.time.push(time);
        self.bits.push(matching::signature(&coded.keys));
        crate::sieve::enter(&mut self.rows, id as usize, &coded.keys, kind, true);
        self.enter(id, slot);
        id
    }

    fn push_name(&mut self, coded: &Coded) -> (u32, u8) {
        self.names.truncate(self.names.len() - PAD);
        let begin = self.names.len() as u32;
        let length = coded.keys.len().min(usize::from(u16::MAX));
        let short = if length >= usize::from(LONG) {
            self.names.extend(&(length as u16).to_le_bytes());
            LONG
        } else {
            length as u8
        };
        self.names.extend(&coded.keys[..length]);
        if matches!(coded.how, Some(Rest::Name | Rest::Label)) {
            let rest = coded.rest.len().min(usize::from(u16::MAX));
            self.names.extend(&(rest as u16).to_le_bytes());
            self.names.extend(&coded.rest[..rest]);
        } else {
            self.names.extend(&coded.rest);
        }
        self.names.extend(&[0; PAD]);
        (begin, short)
    }

    /// The matching entry and the point in its probe sequence where an
    /// insertion can resume. A resize rebuilds all slots instead.
    fn find_coded(&self, parent: u32, coded: &Coded) -> (Option<u32>, usize) {
        let Some(mask) = self.table.len().checked_sub(1) else {
            return (None, 0);
        };
        let mut slot = hash(parent, &coded.keys) & mask;
        loop {
            let id = self.table[slot];
            if id == NONE {
                return (None, slot);
            }
            let at = id as usize;
            if self.parent[at] == parent
                && self.exists(id)
                && self.name(at).keys() == coded.keys
                && self.same_name(at, coded)
            {
                return (Some(id), slot);
            }
            slot = (slot + 1) & mask;
        }
    }

    /// Names with the same keys are the same to Windows, unless they differ in more than capitals.
    fn same_name(&self, at: usize, coded: &Coded) -> bool {
        let plain = |how| matches!(how, Rest::Nothing | Rest::Capitals);
        match (self.how(at), coded.how.unwrap_or(Rest::Nothing)) {
            (ours, theirs) if plain(ours) && plain(theirs) => true,
            (Rest::Name, Rest::Name) => {
                let (ours, theirs) = (self.rest(at), &coded.rest[..]);
                ours == theirs || lower(ours) == lower(theirs)
            }
            _ => false,
        }
    }

    fn enter(&mut self, id: u32, hash: usize) {
        if (self.table_used + 1) * 8 > self.table.len() * 7 {
            self.rebuild_table();
            // The new table already holds every entry that has a name.
            return;
        }
        Self::insert_slot(&mut self.table, id, hash);
        self.table_used += 1;
    }

    fn insert_slot(table: &mut Column<u32>, id: u32, hash: usize) {
        let mask = table.len() - 1;
        let mut slot = hash & mask;
        while table[slot] != NONE {
            slot = (slot + 1) & mask;
        }
        table.set(slot, id);
    }

    fn table_size(&self) -> usize {
        ((self.count() + 1) * 5 / 4).next_power_of_two().max(64)
    }

    pub(crate) fn rebuild_table(&mut self) {
        let size = self.table_size();
        self.table = Column::default();
        self.table = Column::filled(size, NONE);
        self.table_used = 0;
        for id in 0..self.len() {
            if self.exists(id as u32) {
                let slot = hash(self.parent[id], self.name(id).keys());
                Self::insert_slot(&mut self.table, id as u32, slot);
                self.table_used += 1;
            }
        }
    }

    /// Finds out what is not in the columns. For a file that this program has just written.
    pub(crate) fn trust(&mut self) {
        self.table_used = self.len();
        self.read_roots();
    }

    /// Checks everything that later code relies on. For what was read from a file.
    pub(crate) fn is_sound(&self) -> bool {
        let count = self.begin.len();
        let columns = [self.parent.len(), self.size.len(), self.time.len()];
        if columns.iter().any(|&length| length != count)
            || [self.length.len(), self.about.len(), self.bits.len()]
                .iter()
                .any(|&l| l != count)
            || self.rows.len() != crate::sieve::size(count)
            || !self.table.len().is_power_of_two()
            || self.table.len() * 7 < count * 8
            || self.names.len() < PAD
            || self.names[self.names.len() - PAD..] != [0; PAD]
        {
            return false;
        }
        let end = self.names.len() - PAD;
        for id in 0..count {
            let begin = self.begin[id] as usize;
            let parent = self.parent[id];
            // The padding covers the lengths that are read before they are checked.
            if begin > end
                || parent != NONE && parent as usize >= id
                || Kind::from_number(self.about[id] & KIND).is_none()
            {
                return false;
            }
            let (keys, length) = self.place(id);
            if keys + length > end {
                return false;
            }
            let after = keys + length;
            let bytes = match self.how(id) {
                Rest::Nothing => 0,
                Rest::Capitals => capitals(&self.names[keys..after]),
                Rest::Name | Rest::Label => {
                    let rest = u16::from_le_bytes([self.names[after], self.names[after + 1]]);
                    2 + usize::from(rest)
                }
            };
            if after + bytes > end {
                return false;
            }
        }
        self.table.iter().filter(|&&id| id != NONE).count() == count
            && self
                .table
                .iter()
                .all(|&id| id == NONE || (id as usize) < count)
    }

    /// Uses are restored separately from the tail after loading a file.
    pub(crate) fn restore(&mut self) {
        self.trust();
        for id in 0..self.len() {
            if self.about[id] & USED != 0 {
                self.about.set(id, self.about[id] & !USED);
            }
        }
    }
}

fn about(kind: Kind, coded: &Coded) -> u8 {
    kind as u8 | (coded.how.unwrap_or(Rest::Nothing) as u8) << 5
}

fn lower(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_lowercase()
}

fn lower_unit(unit: u16) -> u32 {
    let lower = char::from_u32(unit.into()).and_then(|letter| letter.to_lowercase().next());
    lower.map_or(unit.into(), u32::from)
}

pub(crate) fn same_path(one: &[u16], other: &[u16]) -> bool {
    one.len() == other.len()
        && one
            .iter()
            .zip(other)
            .all(|(&a, &b)| a == b || lower_unit(a) == lower_unit(b))
}

/// Whether a path is a folder or lies below it.
pub(crate) fn starts_with_path(path: &[u16], folder: &[u16]) -> bool {
    path.len() >= folder.len()
        && same_path(&path[..folder.len()], folder)
        && (path.len() == folder.len() || path[folder.len()] == 92 || folder.last() == Some(&92))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn units(text: &str) -> Wide {
        text.encode_utf16().collect()
    }

    fn root(index: &mut Index) -> u32 {
        index.put_root(&["Home"], &units("C:\\Home"), 0)
    }

    #[test]
    fn packed_numbers_preserve_parents_and_uses_across_empty_groups() {
        let mut index = Index::new();
        let home = root(&mut index);
        for n in 1..=128 {
            let name = units(&format!("folder-{n}"));
            assert_eq!(index.put(home, &name, true, 0, 0).0, n);
        }
        let file = index.put(95, &units("엽록소.csv"), false, 17, 3).0;
        let unchanged = PackedNumbers::new(&index);
        assert!(unchanged.0.is_empty());
        assert_eq!(unchanged.get(file), file);
        index.set_used(vec![(32, 1.0), (95, 2.0), (file, 3.0)]);
        for old in 31..=64 {
            index.remove(old);
        }
        index.remove(127);

        // A full empty group, both ends of neighbouring groups and a
        // partial final group. Check against independent sequential IDs.
        let numbers = PackedNumbers::new(&index);
        assert_eq!(numbers.get(NONE), NONE);
        let mut next = 0;
        for old in 0..=file {
            if matches!(old, 31..=64 | 127) {
                assert_eq!(numbers.get(old), NONE);
            } else {
                assert_eq!(numbers.get(old), next);
                next += 1;
            }
        }
        let packed = index.compact();
        assert!(packed.is_sound());
        assert_eq!(packed.used, [(61, 2.0), (94, 3.0)]);
        let path = units(r"C:\Home\folder-95\엽록소.csv");
        assert_eq!(packed.find_path(&path), Some(94));
        assert_eq!(packed.path(94), path);
    }

    #[test]
    fn sizes_keep_eight_digits() {
        for size in [
            0,
            1,
            134_217_727,
            134_217_728,
            5_000_000_001,
            1 << 40,
            u64::MAX >> 6,
        ] {
            let packed = unpack_size(pack_size(size));
            assert!(size - packed <= size >> 26, "{size} {packed}");
        }
        assert_eq!(unpack_size(pack_size(123_456_789)), 123_456_789);
    }

    #[test]
    fn renames_reuse_the_last_spelling_and_reclaim_earlier_ones() {
        let mut index = Index::new();
        let home = root(&mut index);
        let short = units("leaf.csv");
        let long = units(&"엽록소-측정-".repeat(4));
        let (first, _) = index.put(home, &short, false, 1, 1);
        let (second, _) = index.put(home, &units("other.csv"), false, 1, 1);
        index.visibility(first as usize, true, true);
        index.rename(first, &long);
        let largest = index.names.len();
        for _ in 0..4096 {
            index.rename(first, &short);
            index.rename(first, &long);
        }
        assert_eq!(largest, index.names.len());
        assert_eq!(index.find(home, &long), Some(first));
        assert_eq!(index.find(home, &short), None);
        assert!(index.hidden(first as usize) && index.away(first as usize));
        assert_eq!(index.find(home, &units("other.csv")), Some(second));
        index.rebuild_table();
        assert!(!index.is_tight());
        let compact = index.compact();
        assert!(compact.is_tight() && compact.is_sound());
        assert_eq!(compact.names.len() + index.stale_names, largest);
    }

    #[test]
    fn paths_lead_to_entries_and_back() {
        let mut index = Index::new();
        let home = root(&mut index);
        let (folder, new) = index.put(home, &units("온실 Notes"), true, 0, 5);
        assert!(new);
        let (file, _) = index.put(folder, &units("Report ㅋㅋ.DOCX"), false, 77, 9);
        let path = units("C:\\Home\\온실 Notes\\Report ㅋㅋ.DOCX");
        assert_eq!(index.path(file), path);
        assert_eq!(index.find_path(&path), Some(file));
        assert_eq!(
            index.find_path(&units("c:\\home\\온실 notes\\report ㅋㅋ.docx")),
            Some(file)
        );
        assert_eq!(index.find_path(&units("C:\\Home2")), None);
        assert_eq!(index.kind(file), Kind::Word);
        assert_eq!(index.distance(folder), 1);
    }

    #[test]
    fn a_renamed_folder_keeps_what_it_holds() {
        let mut index = Index::new();
        let home = root(&mut index);
        let (folder, _) = index.put(home, &units("old"), true, 0, 0);
        let (file, _) = index.put(folder, &units("a.txt"), false, 1, 1);
        index.rename(folder, &units("New"));
        assert_eq!(index.path(file), units("C:\\Home\\New\\a.txt"));
        assert_eq!(index.find_path(&units("C:\\Home\\old")), None);
        index.remove(folder);
        index.sweep();
        assert_eq!(index.count(), 1);
        assert_eq!(index.compact().count(), 1);
    }

    #[test]
    fn capitals_can_change_and_wide_twins_stay_apart() {
        let mut index = Index::new();
        let home = root(&mut index);
        let (first, _) = index.put(home, &units("abc.txt"), false, 1, 1);
        assert_eq!(
            index.put(home, &units("ABC.txt"), false, 1, 1),
            (first, false)
        );
        assert_eq!(index.shown(first), units("ABC.txt"));
        let (wide, new) = index.put(home, &units("ａｂｃ.txt"), false, 1, 1);
        assert!(new && wide != first);
        assert_eq!(index.find(home, &units("ａｂｃ.txt")), Some(wide));
        assert_eq!(index.find(home, &units("abc.txt")), Some(first));
    }
}
