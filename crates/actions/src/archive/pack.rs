//! Files and folders into a new archive, on all cores.
//!
//! Every file up to one mebibyte is one piece of work, a longer one is cut into pieces that are compressed at
//! the same time. The pieces arrive in the order of the archive, and one thread writes them.
use super::format::*;
use crate::{
    api::*,
    copy::Stage,
    engine::Job,
    journal::THRESHOLD,
    line::{self, Event},
    native::*,
    undo::Step,
};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::{self, File, Metadata, OpenOptions},
    io::Read,
    os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_SEQUENTIAL_SCAN};
use zlib_rs::{Deflate, DeflateFlush, Status};

const PIECE: u64 = 1024 * 1024;
/// What deflate can look back to.
const WINDOW: u64 = 32 * 1024;
/// Fast and close to the size of the slower levels. The measurements are in examples/measure_zip.rs.
const LEVEL: i32 = 2;

/// Kinds of files that are compressed already.
const PACKED: &[&str] = &[
    "7z", "aac", "apk", "appx", "avi", "avif", "br", "bz2", "cab", "crx", "docx", "epub", "flac",
    "gif", "gz", "heic", "heif", "hwpx", "jar", "jpeg", "jpg", "jxl", "lz4", "m4a", "m4v", "mkv",
    "mov", "mp3", "mp4", "msix", "nupkg", "odp", "ods", "odt", "ogg", "opus", "png", "pptx", "rar",
    "tgz", "vsix", "webm", "webp", "whl", "wma", "wmv", "woff", "woff2", "xlsx", "xz", "zip",
    "zst",
];

struct Item {
    source: PathBuf,
    folder: bool,
    size: u64,
    /// Compressing it would gain nothing. For long files known after a sample.
    dense: OnceLock<std::result::Result<bool, Box<Failure>>>,
    /// The version that all pieces of a long file must come from.
    stamp: Option<Stamp>,
}

/// What goes into the archive. Threads read the items while the records are completed.
#[derive(Default)]
struct Plan {
    items: Vec<Item>,
    records: Vec<Record>,
}

fn changed(path: &Path) -> Failure {
    fail(path, Reason::InUse, 1006)
}

fn open(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN.0)
        .open(path)
        .map_err(|e| io_error(path, e))
}

impl Plan {
    fn add(&mut self, source: PathBuf, name: String, meta: &Metadata) -> Result<u64> {
        if name.len() > u16::MAX.into() {
            return Err(fail(&source, Reason::NameInvalid, 206));
        }
        let folder = folder(meta);
        let mut record = Record {
            name,
            times: Times {
                modified: meta.last_write_time(),
                accessed: meta.last_access_time(),
                created: meta.creation_time(),
            },
            attributes: meta.file_attributes() & KEPT & 0xff,
            ..Default::default()
        };
        if folder {
            record.attributes |= FILE_ATTRIBUTE_DIRECTORY.0;
        }
        record.expect(size(meta));
        let dense = OnceLock::new();
        let ending = source.extension().and_then(OsStr::to_str);
        if ending.is_some_and(|ending| PACKED.binary_search(&&*ending.to_ascii_lowercase()).is_ok())
        {
            let _ = dense.set(Ok(true));
        }
        let mut stamp = None;
        if record.size > PIECE {
            // The list of a folder can lag behind for a file that is being written.
            let now = Stamp::read(&source, &open(&source)?)?;
            record.expect(now.size);
            stamp = Some(now);
        }
        let size = record.size;
        self.records.push(record);
        self.items.push(Item {
            source,
            folder,
            size,
            dense,
            stamp,
        });
        Ok(size)
    }
}

/// Everything below a source, folders before their contents.
fn collect(job: &mut Job, source: PathBuf, name: String, plan: &mut Plan) -> Result<()> {
    safe_path(&source)?;
    let mut work = vec![(required(&source)?, source, name)];
    while let Some((mut meta, path, name)) = work.pop() {
        job.checkpoint()?;
        if link(&path, &meta)? {
            // A link to a file stands for its contents. Behind a link to a folder there can be a circle.
            match fs::metadata(&path) {
                Ok(target) if target.is_file() => meta = target,
                _ => {
                    job.stayed.push(path);
                    continue;
                }
            }
        }
        if !folder(&meta) {
            job.status.bytes_total += plan.add(path, name, &meta)?;
            job.status.items_total += 1;
            continue;
        }
        let first = work.len();
        for inner in fs::read_dir(&path).map_err(|e| io_error(&path, e))? {
            let inner = inner.map_err(|e| io_error(&path, e))?;
            let place = inner.path();
            let meta = inner.metadata().map_err(|e| io_error(&place, e))?;
            let leaf = inner.file_name();
            let leaf = leaf
                .to_str()
                .ok_or_else(|| fail(&place, Reason::NameInvalid, 123))?;
            let name = format!("{name}/{leaf}");
            work.push((meta, place, name));
        }
        work[first..].reverse();
        // The list of the folder around it can show an earlier time.
        let meta = required(&path)?;
        plan.add(path, name + "/", &meta)?;
        job.status.items_total += 1;
    }
    Ok(())
}

/// The names at the top of the archive. Files of the same name from several folders get numbers.
fn top_names(sources: &[PathBuf]) -> Result<Vec<String>> {
    let mut taken = HashSet::new();
    let name = |source: &PathBuf| {
        let invalid = || fail(source, Reason::NameInvalid, 123);
        let leaf = source.file_name().filter(|_| source.is_absolute());
        let wanted = PathBuf::from(leaf.ok_or_else(invalid)?);
        let mut free = wanted.clone();
        for number in 2.. {
            if taken.insert(place(&free)) {
                break;
            }
            free = numbered(&wanted, false, number);
        }
        free.to_str().map(str::to_owned).ok_or_else(invalid)
    };
    sources.iter().map(name).collect()
}

/// Part of the contents of one file, ready for the archive.
struct Piece {
    data: Vec<u8>,
    /// How many bytes of the file these are.
    size: u64,
    crc: u32,
    method: u16,
}

#[derive(Default)]
struct Tools {
    deflate: Option<Deflate>,
    raw: Vec<u8>,
}

fn compress(
    deflate: &mut Option<Deflate>,
    raw: &[u8],
    before: &[u8],
    flush: DeflateFlush,
) -> Option<Vec<u8>> {
    let deflate = deflate.get_or_insert_with(|| Deflate::new(LEVEL, false, 15));
    deflate.reset();
    if !before.is_empty() {
        deflate.set_dictionary(before).ok()?;
    }
    let mut data = Vec::with_capacity(zlib_rs::compress_bound(raw.len()) + 16);
    let status = deflate.compress_uninit(raw, data.spare_capacity_mut(), flush);
    let wanted = if flush == DeflateFlush::Finish {
        Status::StreamEnd
    } else {
        Status::Ok
    };
    let length = deflate.total_out() as usize;
    let whole = deflate.total_in() == raw.len() as u64 && length < data.capacity();
    if status.ok()? != wanted || !whole {
        return None;
    }
    // Deflate has written this many bytes.
    unsafe { data.set_len(length) };
    // Many pieces may be waiting behind one slow read. Give whole unused pages back.
    if data.capacity() - length >= 64 * 1024 {
        data.shrink_to_fit();
    }
    Some(data)
}

/// Compressing took nothing off worth unpacking for.
fn useless(packed: usize, raw: usize) -> bool {
    packed + raw / 50 >= raw
}

fn whole(tools: &mut Tools, item: &Item) -> Result<Piece> {
    let path = &item.source;
    let mut file = open(path)?;
    let before = Stamp::read(path, &file)?;
    let raw = &mut tools.raw;
    if before.size > 8 * PIECE {
        return Err(changed(path));
    }
    raw.resize(before.size as usize, 0);
    file.read_exact(raw).map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => changed(path),
        _ => io_error(path, e),
    })?;
    if Stamp::read(path, &file)? != before {
        return Err(changed(path));
    }
    drop(file);
    let crc = zlib_rs::crc32::crc32(0, raw);
    let size = raw.len() as u64;
    let packed = if raw.is_empty() || matches!(item.dense.get(), Some(Ok(true))) {
        None
    } else {
        compress(&mut tools.deflate, raw, &[], DeflateFlush::Finish)
            .filter(|packed| !useless(packed.len(), raw.len()))
    };
    let (method, data) = match packed {
        Some(data) => (DEFLATED, data),
        None => (STORED, std::mem::take(raw)),
    };
    Ok(Piece {
        data,
        size,
        crc,
        method,
    })
}

/// Tries three places of a long file.
fn is_dense(deflate: &mut Option<Deflate>, file: &File, size: u64) -> std::io::Result<bool> {
    let mut sample = vec![0; 3 * WINDOW as usize];
    for (index, part) in sample.chunks_mut(WINDOW as usize).enumerate() {
        read_at(file, part, (size - WINDOW) / 2 * index as u64)?;
    }
    let packed = compress(deflate, &sample, &[], DeflateFlush::Finish);
    Ok(packed.is_none_or(|packed| useless(packed.len(), sample.len())))
}

fn part(tools: &mut Tools, item: &Item, index: u64) -> Result<Piece> {
    let path = &item.source;
    let file = open(path)?;
    if item.stamp != Some(Stamp::read(path, &file)?) {
        return Err(changed(path));
    }
    let size = item.size;
    // Read and compress the sample only once, even when every worker starts on the same file.
    let dense = *item
        .dense
        .get_or_init(|| {
            is_dense(&mut tools.deflate, &file, size).map_err(|e| Box::new(io_error(path, e)))
        })
        .as_ref()
        .map_err(|failure| (**failure).clone())?;
    let start = index * PIECE;
    let before = if index == 0 || dense { 0 } else { WINDOW };
    let end = size.min(start + PIECE);
    let raw = &mut tools.raw;
    raw.resize((end - start + before) as usize, 0);
    read_at(&file, raw, start - before).map_err(|e| io_error(path, e))?;
    if item.stamp != Some(Stamp::read(path, &file)?) {
        return Err(changed(path));
    }
    let (before, body) = raw.split_at(before as usize);
    let crc = zlib_rs::crc32::crc32(0, body);
    let (method, data) = if dense {
        (STORED, std::mem::take(raw))
    } else {
        let flush = if end == size {
            DeflateFlush::Finish
        } else {
            DeflateFlush::SyncFlush
        };
        let data = compress(&mut tools.deflate, body, before, flush)
            .ok_or_else(|| fail(path, Reason::Other, 0))?;
        (DEFLATED, data)
    };
    Ok(Piece {
        data,
        size: end - start,
        crc,
        method,
    })
}

/// The archive while it grows. Small records are collected first.
struct Sink {
    file: File,
    path: PathBuf,
    /// How much is in the file.
    written: u64,
    buffer: Vec<u8>,
}
impl Sink {
    const FULL: usize = 1024 * 1024;
    fn position(&self) -> u64 {
        self.written + self.buffer.len() as u64
    }
    fn write_at(&self, mut bytes: &[u8], mut offset: u64) -> Result<()> {
        while !bytes.is_empty() {
            let count = self
                .file
                .seek_write(bytes, offset)
                .map_err(|e| io_error(&self.path, e))?;
            bytes = &bytes[count..];
            offset += count as u64;
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        self.write_at(&self.buffer, self.written)?;
        self.written += self.buffer.len() as u64;
        self.buffer.clear();
        Ok(())
    }
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        if self.buffer.len() + bytes.len() > Self::FULL {
            self.flush()?;
        }
        if bytes.len() >= Self::FULL / 2 {
            self.write_at(bytes, self.written)?;
            self.written += bytes.len() as u64;
        } else {
            self.buffer.extend_from_slice(bytes);
        }
        Ok(())
    }
    /// Replaces a record that was put in one piece before.
    fn patch(&mut self, bytes: &[u8], offset: u64) -> Result<()> {
        match offset.checked_sub(self.written) {
            Some(start) => {
                let start = start as usize;
                self.buffer[start..start + bytes.len()].copy_from_slice(bytes);
                Ok(())
            }
            None => self.write_at(bytes, offset),
        }
    }
}

/// One piece of work.
#[derive(Clone, Copy)]
struct Task {
    item: usize,
    part: u64,
    last: bool,
}

fn tasks(items: &[Item]) -> Vec<Task> {
    let parts = |item: &Item| match item.stamp {
        Some(_) => item.size.div_ceil(PIECE).max(1),
        None => 1,
    };
    let each = items.iter().enumerate().flat_map(|(index, item)| {
        let count = parts(item);
        (0..count).map(move |part| Task {
            item: index,
            part,
            last: part + 1 == count,
        })
    });
    each.collect()
}

/// Puts the pieces behind each other. The sizes of a long file are known at its end, so its local record is
/// written twice.
struct Writer {
    sink: Sink,
    records: Vec<Record>,
    header: Vec<u8>,
}
impl Writer {
    fn take(&mut self, task: Task, piece: &Piece) -> Result<()> {
        let record = &mut self.records[task.item];
        let single = task.part == 0 && task.last;
        if task.part == 0 {
            record.offset = self.sink.position();
            record.method = piece.method;
            if single {
                record.expect(piece.size);
                record.crc = piece.crc;
                record.packed = piece.data.len() as u64;
            }
            self.header.clear();
            record.put_local(&mut self.header);
            self.sink.put(&self.header)?;
        }
        self.sink.put(&piece.data)?;
        if !single {
            record.packed += piece.data.len() as u64;
            record.crc = zlib_rs::crc32::crc32_combine(record.crc, piece.crc, piece.size);
            if task.last {
                self.header.clear();
                record.put_local(&mut self.header);
                self.sink.patch(&self.header, record.offset)?;
            }
        }
        Ok(())
    }
    fn finish(mut self) -> Result<()> {
        let start = self.sink.position();
        for record in &self.records {
            self.header.clear();
            record.put_central(&mut self.header);
            self.sink.put(&self.header)?;
        }
        let size = self.sink.position() - start;
        self.header.clear();
        put_end(&mut self.header, self.records.len() as u64, start, size);
        self.sink.put(&self.header)?;
        self.sink.flush()
    }
}

/// Enough to know what is wrong. The rest would say the same.
const MOST_FAILURES: usize = 100;

fn pack(job: &mut Job, sources: Vec<PathBuf>, archive: &Path) -> Result<()> {
    safe_path(archive)?;
    let invalid = || fail(archive, Reason::NameInvalid, 123);
    let parent = archive.parent().ok_or_else(invalid)?;
    named(parent, archive.file_name().ok_or_else(invalid)?)?;
    if !archive.is_absolute() || !folder(&required(parent)?) {
        return Err(invalid());
    }
    job.status.into = Some(parent.to_owned());
    job.about = Some(sources.len() as u64);
    job.from = sources.first().and_then(|s| s.parent()).map(Path::to_owned);
    let mut plan = Plan::default();
    for (name, source) in top_names(&sources)?.into_iter().zip(sources) {
        if let Err(e) = collect(job, source, name, &mut plan) {
            job.error(e);
        }
        if job.cancelled {
            return Ok(());
        }
    }
    if !job.status.failures.is_empty() {
        return Ok(());
    }
    if plan.items.is_empty() {
        return Err(fail(archive, Reason::NotFound, 2));
    }
    job.status.state = ActionState::Running;
    let large = job.status.bytes_total >= THRESHOLD;
    let (stage, file) = Stage::create(archive, large, job.journal())?;
    let Plan { items, records } = plan;
    let mut writer = Writer {
        sink: Sink {
            file,
            path: archive.to_owned(),
            written: 0,
            buffer: Vec::with_capacity(Sink::FULL),
        },
        records,
        header: Vec::new(),
    };
    let tasks = tasks(&items);
    let broken = AtomicBool::new(false);
    let threads = line::threads(tasks.len(), job.status.bytes_total);
    line::run(
        line::Size {
            count: tasks.len(),
            threads,
            window: threads * 4,
        },
        Tools::default,
        |tools, index, _| {
            let task = tasks[index];
            let item = &items[task.item];
            let nothing = Piece {
                data: Vec::new(),
                size: 0,
                crc: 0,
                method: STORED,
            };
            if item.folder {
                Ok(nothing)
            } else if broken.load(Ordering::Relaxed) {
                // The archive is lost. The answer names the other files that cannot be read either.
                if task.part == 0 {
                    open(&item.source)?;
                }
                Ok(nothing)
            } else if item.stamp.is_some() {
                part(tools, item, task.part)
            } else {
                whole(tools, item)
            }
        },
        |index| Err(fail(&items[tasks[index].item].source, Reason::Other, 0)),
        |event| {
            let Event::Done(index, result) = event else {
                return true;
            };
            let task = tasks[index];
            let item = &items[task.item];
            job.status.current = Some(item.source.clone());
            let written = result.and_then(|piece| {
                if !broken.load(Ordering::Relaxed) {
                    writer.take(task, &piece)?;
                    job.status.bytes_done += piece.size;
                    if task.part == 0 && task.last {
                        job.status.bytes_total += piece.size;
                        job.status.bytes_total -= item.size;
                    }
                    job.status.items_done += u64::from(task.last);
                }
                Ok(())
            });
            if let Err(e) = written {
                broken.store(true, Ordering::Relaxed);
                let of_archive = e.path == *archive;
                job.error(e);
                if of_archive || job.status.failures.len() >= MOST_FAILURES {
                    return false;
                }
            }
            job.checkpoint().is_ok()
        },
    );
    if job.cancelled || broken.load(Ordering::Relaxed) {
        // Closes the file, and then the stage removes it.
        drop(writer);
        job.stayed.clear();
        return Ok(());
    }
    writer.finish()?;
    job.checkpoint()?;
    let (path, stamp) = stage.publish_free(archive)?;
    job.steps.push(Step::Copy(path.clone(), stamp));
    job.status.results.push(path);
    Ok(())
}

pub(crate) fn execute(job: &mut Job, sources: Vec<PathBuf>, archive: PathBuf) {
    if let Err(e) = pack(job, sources, &archive) {
        job.error(e);
    }
}
