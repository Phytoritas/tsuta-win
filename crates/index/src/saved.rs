//! The index as one file.
//!
//! A head with lengths and a check sum, then the columns of the index as they lie in memory, each
//! from a whole page on so that Windows can put them there without a copy, then a tail with what was used lately and the bookmarks of the sources. A new file is written next to
//! the old one and takes its place at once. The small tail alone is written in place.

use crate::{
    column::{Column, PAGE, Plain, Section},
    index::{Index, Wide},
    journal,
    ledger::Ledger,
    recent::Recent,
    source::Signals,
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
};

/// Changes with every change of the layout or of how names become keys.
// Version 3 could mark an incomplete walk as current in the journal.
// Version 4 could save entries without names after another file had taken the place of a mapped one.
// Version 6 adds transposed name rows, including visibility for folder searches.
const VERSION: u32 = 6;
const MAGIC: [u8; 8] = *b"TsutaIdx";
pub(crate) const HEAD: usize = 48;
/// Length and check sum in front of the tail.
const TAIL_HEAD: usize = 16;
/// No sound file comes near this.
const LARGEST: u64 = 1 << 36;

/// A quick check sum over four lanes of eight bytes.
pub(crate) fn check(bytes: &[u8], seed: u64) -> u64 {
    let mut lanes = lanes(seed);
    let (blocks, rest) = bytes.as_chunks::<32>();
    mix(&mut lanes, blocks);
    finish(lanes, rest, bytes.len())
}

const TURN: u64 = 0x9e37_79b9_7f4a_7c15;

fn lanes(seed: u64) -> [u64; 4] {
    [seed, seed ^ TURN, seed.rotate_left(17), !seed]
}

fn mix(lanes: &mut [u64; 4], blocks: &[[u8; 32]]) {
    for block in blocks {
        for (lane, eight) in lanes.iter_mut().zip(block.as_chunks::<8>().0) {
            *lane = (lane.rotate_left(29) ^ u64::from_le_bytes(*eight)).wrapping_mul(TURN);
        }
    }
}

fn finish(lanes: [u64; 4], rest: &[u8], len: usize) -> u64 {
    let mut sum = len as u64;
    for lane in lanes {
        sum = (sum.rotate_left(29) ^ lane).wrapping_mul(TURN);
    }
    for &byte in rest {
        sum = (sum.rotate_left(9) ^ u64::from(byte)).wrapping_mul(TURN);
    }
    sum ^ sum >> 31
}

fn columns(index: &Index) -> [&[u8]; 10] {
    [
        index.names.as_bytes(),
        index.begin.as_bytes(),
        index.parent.as_bytes(),
        index.size.as_bytes(),
        index.time.as_bytes(),
        index.bits.as_bytes(),
        index.table.as_bytes(),
        index.length.as_bytes(),
        index.about.as_bytes(),
        index.rows.as_bytes(),
    ]
}

/// Where a file ends its index, and the head by which it is known again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    head: [u8; HEAD],
    end: u64,
}

impl Place {
    fn for_shape((count, names, table): (usize, usize, usize), sum: u64) -> Place {
        let mut head = [0; HEAD];
        head[..8].copy_from_slice(&MAGIC);
        head[8..12].copy_from_slice(&VERSION.to_le_bytes());
        head[12..16].copy_from_slice(&(count as u32).to_le_bytes());
        head[16..24].copy_from_slice(&(names as u64).to_le_bytes());
        head[24..32].copy_from_slice(&(table as u64).to_le_bytes());
        head[32..40].copy_from_slice(&sum.to_le_bytes());
        let own = check(&head[..40], 0);
        head[40..].copy_from_slice(&own.to_le_bytes());
        Place::new(head)
    }

    fn number(&self, at: usize) -> u64 {
        u64::from_le_bytes(self.head[at..at + 8].try_into().unwrap_or_default())
    }

    fn new(head: [u8; HEAD]) -> Place {
        let mut place = Place { head, end: 0 };
        let last = place.columns()[if place.number(8) as u32 >= 6 { 9 } else { 8 }];
        place.end = last.0 + pages(last.1);
        place
    }

    /// Where each column begins and how many bytes it has.
    fn columns(&self) -> [(u64, u64); 10] {
        let count = self.number(8) >> 32;
        let (names, table) = (self.number(16), self.number(24));
        let mut begin = PAGE as u64;
        let bytes = [
            names,
            count * 4,
            count * 4,
            count * 4,
            count * 4,
            count * 8,
            table * 4,
            count,
            count,
            if self.number(8) as u32 >= 6 {
                crate::sieve::size(count as usize) as u64 * 8
            } else {
                0
            },
        ];
        bytes.map(|bytes| {
            let place = (begin, bytes);
            begin += pages(bytes);
            place
        })
    }

    /// The sum over the index, which a tail has to fit as well.
    pub(crate) fn sum(&self) -> u64 {
        self.number(32)
    }

    pub(crate) fn head(&self) -> &[u8; HEAD] {
        &self.head
    }
}

fn pages(bytes: u64) -> u64 {
    bytes.saturating_add(PAGE as u64 - 1) & !(PAGE as u64 - 1)
}

/// Uses and bookmarks as bytes.
pub(crate) fn tail(recent: &Recent, bookmarks: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let uses = recent.write();
    let mut tail = (uses.len() as u32).to_le_bytes().to_vec();
    tail.extend(uses);
    for (source, bookmark) in bookmarks {
        tail.extend(source.to_le_bytes());
        tail.extend((bookmark.len() as u32).to_le_bytes());
        tail.extend(bookmark);
    }
    tail
}

fn read_tail(tail: &[u8], loaded: &mut Loaded) -> Option<()> {
    fn four(rest: &mut &[u8]) -> Option<u32> {
        let (four, after) = rest.split_first_chunk::<4>()?;
        *rest = after;
        Some(u32::from_le_bytes(*four))
    }
    let mut rest = tail;
    let length = four(&mut rest)? as usize;
    let (uses, mut rest) = rest.split_at_checked(length)?;
    loaded.recent = Recent::read(uses)?;
    while !rest.is_empty() {
        let source = four(&mut rest)?;
        let length = four(&mut rest)? as usize;
        let (bookmark, after) = rest.split_at_checked(length)?;
        loaded.bookmarks.push((source, bookmark.to_vec()));
        rest = after;
    }
    Some(())
}

fn with_head(tail: &[u8], sum: u64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(TAIL_HEAD + tail.len());
    bytes.extend((tail.len() as u64).to_le_bytes());
    bytes.extend(check(tail, sum).to_le_bytes());
    bytes.extend(tail);
    bytes
}

pub(crate) fn footprint(index: &Index) -> usize {
    columns(index).iter().map(|column| column.len()).sum()
}

fn shape(index: &Index) -> (usize, usize, usize) {
    (index.len(), index.names.len(), index.table.len())
}

fn write_columns(
    out: &mut File,
    index: &Index,
    place: &Place,
    pause: &impl Fn(),
) -> std::io::Result<()> {
    for (column, (begin, len)) in columns(index).into_iter().zip(place.columns()) {
        if len == 0 {
            continue;
        }
        debug_assert_eq!(len, column.len() as u64);
        out.seek(SeekFrom::Start(begin))?;
        for part in column.chunks(1 << 20) {
            pause();
            out.write_all(part)?;
        }
    }
    Ok(())
}

/// Pack into the final file in bounded batches. On an ordinary save the
/// source stays searchable throughout, including by readers holding old IDs.
fn write_packed(out: &mut File, index: &Index, pause: impl Fn()) -> std::io::Result<Place> {
    let shape = index.packed_shape();
    let place = Place::for_shape(shape, 0);
    let layout = place.columns();
    let mut column = 0;
    let mut written = 0;
    let mut sum = 0;
    let mut state = lanes(sum);
    // Version 6 chains each column into the next. Write in that same
    // order so the filesystem need not fill large gaps or reread the data.
    let invalid = std::io::ErrorKind::InvalidData;
    index.packed_columns(|bytes, last| {
        let &(start, size) = layout.get(column).ok_or(invalid)?;
        if written == 0 {
            out.seek(SeekFrom::Start(start))?;
        }
        written += bytes.len() as u64;
        if written > size || (last && written != size) {
            return Err(invalid.into());
        }
        let mut rest = &[][..];
        for part in bytes.chunks(1 << 20) {
            pause();
            out.write_all(part)?;
            let (blocks, trailing) = part.as_chunks::<32>();
            mix(&mut state, blocks);
            rest = trailing;
        }
        if last {
            sum = finish(state, rest, size as usize);
            state = lanes(sum);
            written = 0;
            column += 1;
        } else if !rest.is_empty() {
            return Err(invalid.into());
        }
        Ok(())
    })?;
    if column != layout.len() || written != 0 {
        return Err(invalid.into());
    }
    Ok(Place::for_shape(shape, sum))
}

/// Writes an index without gaps.
pub(crate) fn save(
    file: &Path,
    index: &Index,
    tail: &[u8],
    building: Option<&Signals>,
) -> std::io::Result<Place> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let fresh = file.with_extension("new");
    let mut out = File::options()
        .write(true)
        .read(true)
        .create(true)
        .truncate(true)
        .open(&fresh)?;
    let pause = || {
        if let Some(signals) = building {
            signals.yield_to_input();
        }
    };
    let written = (|| {
        let place = if !index.is_tight() && index.len() >= 65_536 {
            write_packed(&mut out, index, pause)?
        } else {
            let packed = (!index.is_tight()).then(|| index.compact());
            let index = packed.as_ref().unwrap_or(index);
            let sum = columns(index).iter().fold(0, |sum, column| {
                pause();
                check(column, sum)
            });
            let place = Place::for_shape(shape(index), sum);
            write_columns(&mut out, index, &place, &pause)?;
            place
        };
        out.seek(SeekFrom::Start(0))?;
        out.write_all(&place.head)?;
        out.seek(SeekFrom::Start(place.end))?;
        out.write_all(&with_head(tail, place.sum()))?;
        out.sync_data()?;
        Ok(place)
    })();
    drop(out);
    let result = written.and_then(|place| std::fs::rename(&fresh, file).map(|()| place));
    if result.is_err() {
        let _ = std::fs::remove_file(&fresh);
    } else {
        // It belongs to the index before. After a crash here its head tells the same.
        Ledger::remove(file);
    }
    result
}

/// Unfinished refreshes must never replace the last verified snapshot. Keep
/// their exact IDs, including holes, in a private, delete-on-close mapping.
pub(crate) fn stage(file: &Path, index: &Index, signals: Option<&Signals>) -> Option<Index> {
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE,
    };
    if !can_be_mapped(file) {
        return None;
    }
    let mut out = WORK.iter().find_map(|extension| {
        File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode(0)
            .attributes(FILE_ATTRIBUTE_TEMPORARY.0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
            .open(file.with_added_extension(extension))
            .ok()
    })?;
    // The hot lookup table stays in place across each storage exchange.
    let place = Place::for_shape((index.len(), index.names.len(), 0), 0);
    out.set_len(place.end).ok()?;
    write_columns(&mut out, index, &place, &|| {
        if let Some(signals) = signals {
            signals.yield_to_input();
        }
    })
    .ok()?;
    map(&out, &place)
}

// The old view stays live until its replacement has been mapped successfully.
pub(crate) const WORK: [&str; 2] = ["scan-a", "scan-b"];

/// Writes only the tail, for an index that has not changed since the file was made.
pub(crate) fn save_tail(file: &Path, place: &Place, tail: &[u8]) -> std::io::Result<()> {
    let mut file = File::options().read(true).write(true).open(file)?;
    let mut head = [0; HEAD];
    file.read_exact(&mut head)?;
    if head != place.head {
        // Somebody else has replaced the file.
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let bytes = with_head(tail, place.sum());
    file.seek(SeekFrom::Start(place.end))?;
    file.write_all(&bytes)?;
    // Windows does not shorten a file that is mapped. The length in front of the tail tells where it ends.
    let _ = file.set_len(place.end + bytes.len() as u64);
    file.sync_data()
}

/// What could be read. Uses outlive a damaged index, but bookmarks do not, because they stand for
/// what the index holds.
#[derive(Default)]
pub(crate) struct Loaded {
    pub index: Option<Index>,
    pub recent: Recent,
    pub bookmarks: Vec<(u32, Vec<u8>)>,
    pub place: Option<Place>,
    /// How many changes the index had seen when it was written. Those of the ledger are newer.
    pub written: u64,
    pub ledger: Option<Ledger>,
}

impl Loaded {
    /// Keeps the uses alone, for an index that has to be made again.
    pub fn forget(&mut self) {
        self.index = None;
        self.place = None;
        self.ledger = None;
        self.bookmarks.clear();
    }
}

/// The index of a file that this program has just written.
pub(crate) fn open(file: &Path, place: &Place) -> Option<Index> {
    if !can_be_mapped(file) {
        return None;
    }
    let mut file = File::open(file).ok()?;
    let mut head = [0; HEAD];
    file.read_exact(&mut head).ok()?;
    let mut index = (head == place.head).then(|| map(&file, place))??;
    index.trust();
    Some(index)
}

/// A drive that is taken out would take the mapped memory along.
fn can_be_mapped(file: &Path) -> bool {
    journal::on_windows_drive(&file.as_os_str().encode_wide().collect::<Wide>())
}

pub(crate) fn load(file: &Path) -> Loaded {
    load_as(file, can_be_mapped(file))
}

fn load_as(file: &Path, mapped: bool) -> Loaded {
    let mut loaded = Loaded::default();
    // Every failure means the same, that part has to be made again.
    let _ = read(file, mapped, &mut loaded);
    if let (Some(index), Some(place)) = (&mut loaded.index, &loaded.place) {
        loaded.written = index.altered;
        match Ledger::read(file, place, index) {
            Ok(None) => {}
            Ok(Some((ledger, tail))) => {
                loaded.bookmarks.clear();
                if read_tail(&tail, &mut loaded).is_none() {
                    loaded.index = None;
                }
                loaded.ledger = Some(ledger);
            }
            Err(()) => loaded.index = None,
        }
    }
    if loaded.index.is_none() {
        loaded.forget();
    }
    loaded
}

/// Read the names and check their bounds alongside the sequential check
/// of the whole file. Neither one changes the mapped columns.
fn valid(index: &Index, expected: u64) -> bool {
    let matches = || {
        columns(index)
            .iter()
            .fold(0, |sum, column| check(column, sum))
            == expected
    };
    if index.len() < 100_000 {
        return matches() && index.is_sound();
    }
    std::thread::scope(|scope| {
        let helper = std::thread::Builder::new().spawn_scoped(scope, || index.is_sound());
        let checked = matches();
        match helper {
            Ok(worker) => worker.join().unwrap_or(false) && checked,
            Err(_) => checked && index.is_sound(),
        }
    })
}

fn read(file: &Path, mapped: bool, loaded: &mut Loaded) -> Option<()> {
    let mut file = File::open(file).ok()?;
    let size = file.metadata().ok()?.len();
    let mut head = [0; HEAD];
    file.read_exact(&mut head).ok()?;
    let mut place = Place { head, end: 0 };
    if place.head[..8] != MAGIC
        || !(3..=VERSION).contains(&(place.number(8) as u32))
        || size > LARGEST
        || place.number(16) > size
        || place.number(24) > size / 4
        || place.number(40) != check(&place.head[..40], 0)
    {
        return None;
    }
    // The head passed its own check, so these lengths are small enough to be added up.
    place = Place::new(head);
    if size < place.end {
        return None;
    }
    // The latest uses still have the same representation in the old file.
    if place.number(8) as u32 == VERSION {
        let mut index = match mapped.then(|| map(&file, &place)).flatten() {
            Some(index) => index,
            None => copy(&mut file, &place)?,
        };
        if valid(&index, place.sum()) {
            index.restore();
            loaded.index = Some(index);
            loaded.place = Some(place);
        }
    }
    let mut rest = Vec::new();
    file.seek(SeekFrom::Start(place.end)).ok()?;
    file.read_to_end(&mut rest).ok()?;
    let (head, tail) = rest.split_at_checked(TAIL_HEAD)?;
    let length = u64::from_le_bytes(head[..8].try_into().ok()?);
    let tail = tail.get(..usize::try_from(length).ok()?)?;
    if head[8..] == check(tail, place.sum()).to_le_bytes() {
        read_tail(tail, loaded)?;
    }
    Some(())
}

fn map(file: &File, place: &Place) -> Option<Index> {
    fn column<T: Plain>(section: &Section, (begin, bytes): (u64, u64)) -> Option<Column<T>> {
        section.column(begin, bytes as usize / size_of::<T>())
    }
    let section = Section::new(file, place.end)?;
    let [
        names,
        begin,
        parent,
        size,
        time,
        bits,
        table,
        length,
        about,
        rows,
    ] = place.columns();
    let mut index = Index::default();
    index.names = column(&section, names)?;
    index.begin = column(&section, begin)?;
    index.parent = column(&section, parent)?;
    index.size = column(&section, size)?;
    index.time = column(&section, time)?;
    index.bits = column(&section, bits)?;
    index.table = column(&section, table)?;
    index.length = column(&section, length)?;
    index.about = column(&section, about)?;
    index.rows = column(&section, rows)?;
    Some(index)
}

fn copy(file: &mut File, place: &Place) -> Option<Index> {
    fn column<T: Plain>(file: &mut File, (begin, bytes): (u64, u64)) -> Option<Column<T>> {
        file.seek(SeekFrom::Start(begin)).ok()?;
        Column::read(bytes as usize / size_of::<T>(), |bytes| {
            file.read_exact(bytes).ok()
        })
    }
    let [
        names,
        begin,
        parent,
        size,
        time,
        bits,
        table,
        length,
        about,
        rows,
    ] = place.columns();
    let mut index = Index::default();
    index.names = column(file, names)?;
    index.begin = column(file, begin)?;
    index.parent = column(file, parent)?;
    index.size = column(file, size)?;
    index.time = column(file, time)?;
    index.bits = column(file, bits)?;
    index.table = column(file, table)?;
    index.length = column(file, length)?;
    index.about = column(file, about)?;
    index.rows = column(file, rows)?;
    Some(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;

    #[test]
    fn packed_blocks_match_the_original_snapshot_including_padding_and_tombstones() {
        let folder = Folder::new("packed");
        let path = folder.path().join("index.bin");
        let reference = folder.path().join("reference.bin");
        let wide = |name: &str| name.encode_utf16().collect::<Wide>();
        let mut index = Index::new();
        let root = index.put_root(&["쓰임"], &wide(r"C:\field"), 0);
        let dead = index.put(root, &wide("obsolete.txt"), false, 0, 0).0;
        let mut parent = root;
        for id in 0..65_535 {
            let is_dir = id % 2048 == 0;
            let name = if id == 32767 {
                "경로".repeat(130)
            } else {
                format!("Series-field-{id}.tif")
            };
            let n = index.put(parent, &wide(&name), is_dir, id, id as i64).0;
            if is_dir {
                parent = n;
            }
            index.visibility(n as usize, id % 317 == 0, id % 257 == 0);
        }
        index.set_used(vec![(parent, 2.0)]);
        index.remove(dead);
        let clean = index.compact();
        let tail = tail(&Recent::default(), &[(1, vec![7; 11])]);
        let packed = save(&reference, &clean, &tail, None).unwrap();
        // A full scalar buffer, multiple spelling and feature buffers, then
        // a short last block in every column after one more entry.
        for short in [false, true] {
            if short {
                index.put(parent, &wide("final.txt"), false, 0, 0);
                save(&reference, &index.compact(), &tail, None).unwrap();
            }
            let place = save(&path, &index, &tail, None).unwrap();
            assert_eq!(
                std::fs::read(&reference).unwrap(),
                std::fs::read(&path).unwrap()
            );
            assert_eq!(load(&path).place, Some(place));
            if !short {
                assert_eq!(place, packed);
            }
        }
    }

    #[test]
    fn staging_keeps_live_numbers_and_never_publishes_unfinished_work() {
        let folder = Folder::new("staged");
        let path = folder.path().join("index.bin");
        let wide = |name: &str| name.encode_utf16().collect::<Wide>();
        let mut index = Index::new();
        let root = index.put_root(&["Lab"], &wide(r"C:\Lab"), 0);
        let lost = index.put(root, &wide("stale"), false, 0, 0).0;
        let item = index.put(root, &wide("current"), false, 0, 0).0;
        let tail = tail(&Recent::default(), &[(0, vec![42])]);
        save(&path, &index, &tail, None).unwrap();
        let original = std::fs::read(&path).unwrap();
        index.remove(lost);
        index.set_used(vec![(item, 5.0)]);
        for turn in 0..4 {
            let mut staged = stage(&path, &index, None).unwrap();
            index.exchange_storage(&mut staged);
            drop(staged);
            assert_eq!(index.find(root, &wide("current")), Some(item));
            assert_eq!(index.gone(), 1);
            assert!(!index.exists(lost));
            assert_eq!(index.used(item as usize), 5.0);
            index.put(root, &wide(&format!("added-{turn}")), false, 0, 0);
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
        let replacements = WORK.map(|ext| path.with_added_extension(ext));
        let signals = Signals::for_file(&path);
        for temp in &replacements {
            let wide = temp.as_os_str().encode_wide().collect::<Wide>();
            assert!(signals.writes(&wide));
        }
        let other = path.with_extension(WORK[0]);
        assert!(!signals.writes(&other.as_os_str().encode_wide().collect::<Wide>()));
        drop(index);
        for temp in &replacements {
            assert!(!temp.exists());
            std::fs::write(temp, b"occupied").unwrap();
        }
        assert!(stage(&path, &Index::new(), None).is_none());
        for temp in replacements {
            assert_eq!(std::fs::read(temp).unwrap(), b"occupied");
        }
        assert_eq!(load(&path).index.unwrap().count(), 3);
    }

    #[test]
    fn older_versions_keep_recent_uses_but_rebuild_even_with_a_valid_checksum() {
        let folder = Folder::new("old-index");
        let path = folder.path().join("index");
        let mut recent = Recent::default();
        let name: Wide = "C:\\field".encode_utf16().collect();
        recent.add(&name, 5);
        let mut index = Index::new();
        index.put_root(&["field"], &name, 0);
        let mut head = save(&path, &index, &tail(&recent, &[(0, vec![9])]), None)
            .unwrap()
            .head;
        let old_sum = columns(&index)[..9]
            .iter()
            .fold(0, |sum, column| check(column, sum));
        head[32..40].copy_from_slice(&old_sum.to_le_bytes());
        for version in 3..VERSION {
            head[8..12].copy_from_slice(&version.to_le_bytes());
            let sum = check(&head[..40], 0);
            head[40..].copy_from_slice(&sum.to_le_bytes());
            // Versions before 6 had no name rows. Move the tail back too.
            let old_place = Place::new(head);
            let mut out = File::options().write(true).open(&path).unwrap();
            out.write_all(&head).unwrap();
            out.seek(SeekFrom::Start(old_place.end)).unwrap();
            out.write_all(&with_head(&tail(&recent, &[(0, vec![9])]), old_place.sum()))
                .unwrap();
            let end = out.stream_position().unwrap();
            out.set_len(end).unwrap();
            drop(out);
            let old = load(&path);
            assert!(old.index.is_none() && old.place.is_none() && old.bookmarks.is_empty());
            assert_eq!(old.recent.uses, recent.uses);
        }
    }

    #[test]
    fn damage_anywhere_is_noticed() {
        let folder = Folder::new("saved");
        let path = folder.path().join("index");
        let mut index = Index::new();
        let wide = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        let root = index.put_root(&["Home"], &wide("C:\\Home"), 0);
        for number in 0..500 {
            index.put(
                root,
                &wide(&format!("파일 Number {number}.txt")),
                false,
                number,
                7,
            );
        }
        let mut recent = Recent::default();
        recent.add(&wide("C:\\Home\\파일 Number 3.txt"), 5);
        let place = save(
            &path,
            &index.compact(),
            &tail(&Recent::default(), &[(2, vec![9])]),
            None,
        )
        .ok();
        let uses = tail(&recent, &[(0, vec![1, 2, 3]), (7, Vec::new())]);
        assert!(save_tail(&path, &place.expect("the saved index"), &uses).is_ok());
        let loaded = load(&path);
        assert_eq!(loaded.recent.uses, recent.uses);
        assert_eq!(loaded.bookmarks, [(0, vec![1, 2, 3]), (7, Vec::new())]);
        assert_eq!(loaded.place, place);
        let read = loaded.index.map(|index| (index.count(), index.path(77)));
        assert_eq!(read, Some((501, index.path(77))));

        let whole = std::fs::read(&path).unwrap_or_default();
        let end = place.map_or(0, |place| place.end as usize);
        for at in (0..whole.len())
            .step_by(whole.len() / 397)
            .chain(end..whole.len())
        {
            let mut bytes = whole.clone();
            bytes[at] ^= 0x10;
            assert!(std::fs::write(&path, &bytes).is_ok());
            let loaded = load_as(&path, at % 2 == 0);
            // Nobody reads what fills the last page of a column.
            let place = place.expect("the saved index");
            let holds =
                |&(begin, bytes): &(u64, u64)| (begin..begin + bytes).contains(&(at as u64));
            if (HEAD..end).contains(&at) && !place.columns().iter().any(holds) {
                assert!(loaded.index.is_some(), "{at}");
                continue;
            }
            assert_eq!(loaded.index.is_none(), at < end, "{at}");
            assert!(loaded.bookmarks.is_empty(), "{at}");
            assert_eq!(
                loaded.recent.uses.is_empty(),
                at < HEAD || at >= end,
                "{at}"
            );
        }
        let other = Index::new().compact();
        assert!(save(&path, &other, &uses, None).is_ok());
        assert!(place.is_some_and(|place| save_tail(&path, &place, &uses).is_err()));
        assert!(std::fs::write(&path, &whole[..whole.len() / 2]).is_ok());
        assert!(load(&path).index.is_none());
        assert!(load(&folder.path().join("missing")).index.is_none());
    }
}
