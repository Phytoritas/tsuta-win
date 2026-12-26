//! An archive into a new folder, on all cores.
//!
//! Everything is written into a staged folder first and gets its place when it is complete.
use super::{format::*, layout::Layout};
use crate::{
    api::*,
    engine::Job,
    fresh::Fresh,
    line::{self, Event, Line},
    native::*,
    undo::Step,
};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};
use windows::{
    Win32::{Storage::FileSystem::*, System::Com::CoCreateGuid},
    core::PCWSTR,
};
use zlib_rs::{Inflate, InflateFlush, Status};

/// Files up to these sizes are read and unpacked in one go.
const PACKED: u64 = 1024 * 1024;
const WHOLE: u64 = 4 * 1024 * 1024;
const PIECE: usize = 1024 * 1024;

/// Nobody can change the archive while this handle is open.
pub(super) fn open(archive: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(archive)
        .map_err(|e| io_error(archive, e))
}

/// The folder where everything is built. It disappears with everything in it.
struct Staging {
    path: PathBuf,
    stamp: Stamp,
    owned: bool,
}
impl Staging {
    fn create(into: &Path) -> Result<Self> {
        let guid = unsafe { CoCreateGuid() }.map_err(|e| win_error(into, e))?;
        let path = into.join(format!(".trellis-{guid:?}.tmp"));
        fs::create_dir(&path).map_err(|e| io_error(&path, e))?;
        let stamp = Stamp::of(&path)?;
        Ok(Self {
            path,
            stamp,
            owned: true,
        })
    }
}
fn clean_up(path: &Path, stamp: &Stamp) -> bool {
    match Stamp::of(path) {
        Ok(now) if now.same_item(stamp) => fs::remove_dir_all(path).is_ok(),
        Ok(_) => true,
        Err(e) => e.reason == Reason::NotFound,
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        if !self.owned || clean_up(&self.path, &self.stamp) {
            return;
        }
        // A virus scanner can still read what was just written.
        let (path, stamp) = (self.path.clone(), self.stamp);
        let _ = std::thread::Builder::new()
            .name("trellis-cleanup".into())
            .spawn(move || {
                for delay in [25, 75, 200, 500, 1000, 2000, 4000] {
                    std::thread::sleep(Duration::from_millis(delay));
                    if clean_up(&path, &stamp) {
                        break;
                    }
                }
            });
    }
}

fn basic(entry: &Found) -> FILE_BASIC_INFO {
    let kept = FILE_ATTRIBUTE_READONLY.0 | FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_ARCHIVE.0;
    let Times {
        modified,
        accessed,
        created,
    } = entry.times;
    // Zero leaves a time as it is.
    let time = |time: u64| i64::try_from(time).unwrap_or(0);
    FILE_BASIC_INFO {
        CreationTime: time(if created > 0 { created } else { modified }),
        LastAccessTime: time(accessed),
        LastWriteTime: time(modified),
        ChangeTime: 0,
        FileAttributes: match entry.attributes & kept {
            0 => FILE_ATTRIBUTE_NORMAL.0,
            kept => kept,
        },
    }
}

struct Tools {
    file: Option<File>,
    inflate: Inflate,
    packed: Vec<u8>,
    raw: Vec<u8>,
}

struct Source<'a> {
    archive: &'a Path,
    directory: &'a Directory,
    /// Where a downloaded archive came from. Its files keep that, so that Windows can warn about them.
    zone: Option<Vec<u8>>,
}

impl Source<'_> {
    fn damaged(&self, entry: &Found) -> Failure {
        let name = entry.name.replace('/', "\\");
        fail(&self.archive.join(name), Reason::Damaged, 23)
    }
    fn read(&self, file: &File, buffer: &mut [u8], offset: u64) -> Result<()> {
        read_at(file, buffer, offset).map_err(|e| io_error(self.archive, e))
    }
    /// Where the contents of an entry start. The local record can be longer than the central one tells.
    fn start(&self, file: &File, entry: &Found) -> Result<u64> {
        let mut record = [0; LOCAL_SIZE];
        self.read(file, &mut record, entry.offset)?;
        let length = local_length(&record).ok_or_else(|| self.damaged(entry))?;
        let start = entry.offset + length as u64;
        if start + entry.packed > self.directory.start {
            return Err(self.damaged(entry));
        }
        Ok(start)
    }
    fn target(&self, path: PathBuf) -> Result<Fresh> {
        let target = Fresh::create(path)?;
        if let Some(zone) = &self.zone {
            target.mark(zone)?;
        }
        Ok(target)
    }
    /// A small file. Local record and contents usually come with a single read.
    fn whole(&self, tools: &mut Tools, file: &File, entry: &Found, path: PathBuf) -> Result<Stamp> {
        const SPARE: u64 = 64;
        let damaged = || self.damaged(entry);
        let guess = (LOCAL_SIZE + entry.name_length) as u64 + SPARE + entry.packed;
        let length = guess.min(self.directory.start - entry.offset);
        tools.packed.resize(length as usize, 0);
        self.read(file, &mut tools.packed, entry.offset)?;
        let mut start = local_length(&tools.packed).ok_or_else(damaged)?;
        let packed = entry.packed as usize;
        if tools.packed.len() < start + packed {
            let place = self.start(file, entry)?;
            tools.packed.resize(packed, 0);
            self.read(file, &mut tools.packed, place)?;
            start = 0;
        }
        let packed = &tools.packed[start..start + packed];
        let raw = if entry.method == STORED {
            packed
        } else {
            // One byte more shows contents that are longer than promised.
            let room = entry.size as usize + 1;
            if tools.raw.len() < room {
                tools.raw.resize(room, 0);
            }
            tools.inflate.reset(false);
            let status =
                tools
                    .inflate
                    .decompress(packed, &mut tools.raw[..room], InflateFlush::Finish);
            if status != Ok(Status::StreamEnd) || tools.inflate.total_out() != entry.size {
                return Err(damaged());
            }
            &tools.raw[..entry.size as usize]
        };
        if zlib_rs::crc32::crc32(0, raw) != entry.crc {
            return Err(damaged());
        }
        let mut target = self.target(path)?;
        target.write(raw)?;
        target.finish(&basic(entry))
    }
    /// A long file in pieces, so that pause and cancel work inside it.
    fn long(
        &self,
        tools: &mut Tools,
        file: &File,
        entry: &Found,
        path: PathBuf,
        advance: impl Fn(u64) -> bool,
    ) -> Result<Stamp> {
        let damaged = || self.damaged(entry);
        let stopped = || fail(self.archive, Reason::Other, 1223);
        let mut place = self.start(file, entry)?;
        let mut left = entry.packed;
        let mut target = self.target(path)?;
        let (mut crc, mut size) = (0, 0u64);
        let mut keep = |bytes: &[u8]| {
            size += bytes.len() as u64;
            if size > entry.size {
                return Err(damaged());
            }
            crc = zlib_rs::crc32::crc32(crc, bytes);
            target.write(bytes)?;
            if advance(bytes.len() as u64) {
                Ok(())
            } else {
                Err(stopped())
            }
        };
        tools.inflate.reset(false);
        if tools.raw.len() < PIECE {
            tools.raw.resize(PIECE, 0);
        }
        let mut ended = entry.method == STORED;
        while left > 0 {
            let length = left.min(PIECE as u64);
            tools.packed.resize(length as usize, 0);
            self.read(file, &mut tools.packed, place)?;
            place += length;
            left -= length;
            if entry.method == STORED {
                keep(&tools.packed)?;
                continue;
            }
            let mut input = tools.packed.as_slice();
            // Output can still wait inside when all input is taken.
            loop {
                let before = (tools.inflate.total_in(), tools.inflate.total_out());
                let status = tools
                    .inflate
                    .decompress(input, &mut tools.raw[..PIECE], InflateFlush::NoFlush)
                    .map_err(|_| damaged())?;
                let taken = (tools.inflate.total_in() - before.0) as usize;
                let made = (tools.inflate.total_out() - before.1) as usize;
                input = &input[taken..];
                keep(&tools.raw[..made])?;
                ended = status == Status::StreamEnd;
                if ended || (input.is_empty() && made < PIECE) {
                    break;
                }
                if taken == 0 && made == 0 {
                    return Err(damaged());
                }
            }
            if ended {
                break;
            }
        }
        if !ended || size != entry.size || crc != entry.crc {
            return Err(damaged());
        }
        target.finish(&basic(entry))
    }
    /// The stamp of the new file and the bytes that were not reported yet.
    fn unpack(
        &self,
        tools: &mut Tools,
        entry: &Found,
        path: PathBuf,
        line: &Line<Result<(Stamp, u64)>>,
    ) -> Result<(Stamp, u64)> {
        // Reads through one handle wait for each other, so every thread has its own.
        let file = match tools.file.take() {
            Some(file) => file,
            None => open(self.archive)?,
        };
        let done = if entry.packed <= PACKED && entry.size <= WHOLE {
            let stamp = self.whole(tools, &file, entry, path);
            stamp.map(|stamp| (stamp, entry.size))
        } else {
            let stamp = self.long(tools, &file, entry, path, |bytes| line.advance(bytes));
            stamp.map(|stamp| (stamp, 0))
        };
        tools.file = Some(file);
        done
    }
}

fn check_room(into: &Path, bytes: u64) -> Result<()> {
    let name = extended(into)?;
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(name.as_ptr()), Some(&mut free), None, None) }
        .map_err(|e| win_error(into, e))?;
    if free < bytes {
        return Err(fail(into, Reason::DiskFull, 112));
    }
    Ok(())
}

/// Gives a finished entry its name, or a numbered one when it is taken.
fn publish(from: &Path, wanted: &Path, is_folder: bool) -> Result<PathBuf> {
    let mut path = wanted.to_owned();
    let mut patience = 8;
    for number in 2.. {
        if entry(&path)?.is_none() {
            loop {
                match rename(from, &path, false) {
                    Ok(()) => return Ok(path),
                    Err(e) if e.reason == Reason::NameTaken => break,
                    // A folder cannot move while a virus scanner reads something in it.
                    Err(e) if e.reason == Reason::InUse && patience > 0 => patience -= 1,
                    Err(e) => return Err(e),
                }
            }
        }
        path = numbered(wanted, is_folder, number);
    }
    unreachable!()
}

fn zone(archive: &Path) -> Option<Vec<u8>> {
    let mut name = archive.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    fs::read(name).ok().filter(|zone| zone.len() <= 64 * 1024)
}

fn run(job: &mut Job, archive: &Path, into: &Path, gather: Gather) -> Result<()> {
    safe_path(into)?;
    safe_path(archive)?;
    if !into.is_absolute() || !folder(&fs::metadata(into).map_err(|e| io_error(into, e))?) {
        return Err(fail(into, Reason::NameInvalid, 123));
    }
    job.status.into = Some(into.to_owned());
    job.from = Some(archive.to_owned());
    let held = open(archive)?;
    let directory = read_directory(&held, archive)?;
    let layout = Layout::new(&directory, archive)?;
    if directory.entries.iter().any(|entry| entry.sealed) {
        return Err(fail(archive, Reason::Encrypted, 1326));
    }
    let known = |entry: &Found| matches!(entry.method, STORED | DEFLATED);
    if let Some((index, _)) = layout
        .files
        .iter()
        .find(|(index, _)| !known(&directory.entries[*index]))
    {
        let mut failure = fail(archive, Reason::Unsupported, 50);
        failure.path.push(&directory.entries[*index].name);
        return Err(failure);
    }
    job.about = Some(layout.files.len() as u64);
    job.status.items_total = (layout.files.len() + layout.folders.len()) as u64;
    job.status.bytes_total = layout.bytes;
    job.checkpoint()?;
    check_room(into, layout.bytes)?;
    job.status.state = ActionState::Running;

    let mut staging = Staging::create(into)?;
    for folder in &layout.folders {
        job.checkpoint()?;
        let path = staging.path.join(&folder.path);
        fs::create_dir(&path).map_err(|e| io_error(&path, e))?;
        job.status.items_done += 1;
    }
    let source = Source {
        archive,
        directory: &directory,
        zone: zone(archive),
    };
    let order = line::spread(layout.files.iter().map(|(_, path)| path.parent()));
    let mut stamps = vec![None; layout.files.len()];
    let mut failure = None;
    let threads = line::threads(layout.files.len(), layout.bytes);
    line::run(
        line::Size {
            count: layout.files.len(),
            threads,
            window: threads * 4,
        },
        || Tools {
            file: None,
            inflate: Inflate::new(false, 15),
            packed: Vec::new(),
            raw: Vec::new(),
        },
        |tools, index, line| {
            let (entry, path) = &layout.files[order[index]];
            let path = staging.path.join(path);
            source.unpack(tools, &directory.entries[*entry], path, line)
        },
        |index| Err(source.damaged(&directory.entries[layout.files[order[index]].0])),
        |event| {
            match event {
                Event::Progress(bytes) => job.status.bytes_done += bytes,
                Event::Done(index, Ok((stamp, bytes))) => {
                    job.status.current = Some(into.join(&layout.files[order[index]].1));
                    job.status.bytes_done += bytes;
                    job.status.items_done += 1;
                    stamps[order[index]] = Some(stamp);
                }
                Event::Done(_, Err(e)) => {
                    failure = Some(e);
                    return false;
                }
            }
            job.checkpoint().is_ok()
        },
    );
    if let Some(e) = failure {
        return Err(e);
    }
    if job.cancelled {
        return Ok(());
    }
    // From the inside out, because new contents change the time of a folder.
    let mut folders = Vec::with_capacity(layout.folders.len());
    for folder in layout.folders.iter().rev() {
        let path = staging.path.join(&folder.path);
        folders.push(match folder.entry {
            Some(entry) => finish_folder(&path, &basic(&directory.entries[entry]))?,
            None => Stamp::of(&path)?,
        });
    }
    folders.reverse();
    job.checkpoint()?;

    let around = match gather {
        Gather::Several => layout.top.len() > 1,
        Gather::Always => true,
        Gather::Never => false,
    };
    // The final place of everything at the top of the archive.
    let mut places = HashMap::<OsString, PathBuf>::new();
    if around {
        let name = archive.file_stem().unwrap_or_default();
        let root = publish(&staging.path, &into.join(name), true)?;
        staging.owned = false;
        let stamp = staging.stamp.after_rename(&root).unwrap_or(staging.stamp);
        job.steps.push(Step::Empty(root.clone(), stamp));
        for (name, _) in &layout.top {
            places.insert(name.clone(), root.join(name));
        }
        job.status.results.push(root);
    } else {
        for (name, is_folder) in &layout.top {
            let from = staging.path.join(name);
            match publish(&from, &into.join(name), *is_folder) {
                Ok(path) => {
                    job.status.results.push(path.clone());
                    places.insert(name.clone(), path);
                }
                Err(e) => {
                    // Everything goes back and disappears with the staged folder.
                    for (name, path) in &places {
                        let _ = rename(path, &staging.path.join(name), false);
                    }
                    job.status.results.retain(|path| path.exists());
                    return Err(e);
                }
            }
        }
    }
    let finally = |path: &Path| {
        let mut parts = path.components();
        let top = parts.next().map(|part| part.as_os_str().to_owned());
        let top = top.and_then(|top| places.get(&top)).cloned();
        let rest = parts.as_path();
        let top = top.unwrap_or_else(|| into.join(path));
        if rest.as_os_str().is_empty() {
            (top, true)
        } else {
            (top.join(rest), false)
        }
    };
    for (folder, stamp) in layout.folders.iter().zip(folders) {
        let (path, moved) = finally(&folder.path);
        let stamp = if moved && !around {
            stamp.after_rename(&path).unwrap_or(stamp)
        } else {
            stamp
        };
        job.steps.push(Step::Empty(path, stamp));
    }
    for ((_, file), stamp) in layout.files.iter().zip(stamps.into_iter().flatten()) {
        let (path, moved) = finally(file);
        let stamp = if moved && !around {
            stamp.after_rename(&path).unwrap_or(stamp)
        } else {
            stamp
        };
        job.steps.push(Step::Copy(path, stamp));
    }
    job.stayed = layout.left.iter().map(|path| archive.join(path)).collect();
    Ok(())
}

pub(crate) fn execute(job: &mut Job, archive: PathBuf, into: PathBuf, gather: Gather) {
    if let Err(e) = run(job, &archive, &into, gather) {
        job.error(e);
    }
}
