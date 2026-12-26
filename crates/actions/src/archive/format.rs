//! The records of a ZIP file, in the layout of PKWARE's APPNOTE 6.3.
use crate::{api::Reason, native::*};
use std::{fs::File, os::windows::fs::FileExt, path::Path};
use windows::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    Globalization::{
        CP_OEMCP, CP_UTF8, MB_ERR_INVALID_CHARS, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar,
    },
    System::Time::{
        FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
        TzSpecificLocalTimeToSystemTime,
    },
};

pub(super) const STORED: u16 = 0;
pub(super) const DEFLATED: u16 = 8;
const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const END_64: u32 = 0x0606_4b50;
const LOCATOR_64: u32 = 0x0706_4b50;
pub(super) const LOCAL_SIZE: usize = 30;
const CENTRAL_SIZE: usize = 46;
const END_SIZE: usize = 22;
const UTF_8: u16 = 1 << 11;
const SEALED: u16 = 1;
/// Records above this size get 64-bit fields before their packed size is known.
const LARGE: u64 = 0xff00_0000;
/// 1970-01-01 as a Windows file time.
const EPOCH: u64 = 116_444_736_000_000_000;

/// Windows file times, zero when unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Times {
    pub modified: u64,
    pub accessed: u64,
    pub created: u64,
}

/// What a new archive tells about one entry.
#[derive(Clone, Debug, Default)]
pub(super) struct Record {
    pub name: String,
    pub times: Times,
    pub attributes: u32,
    pub method: u16,
    pub crc: u32,
    pub packed: u64,
    pub size: u64,
    pub offset: u64,
    /// The local record has room for 64-bit sizes.
    pub large: bool,
}

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn short(value: u64) -> u32 {
    value.min(u32::MAX.into()) as u32
}

fn file_time(time: u64) -> FILETIME {
    FILETIME {
        dwLowDateTime: time as u32,
        dwHighDateTime: (time >> 32) as u32,
    }
}

/// Date and time of day in local time, in steps of two seconds.
fn to_dos(time: u64) -> (u16, u16) {
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    let known = unsafe {
        FileTimeToSystemTime(&file_time(time), &mut utc).is_ok()
            && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok()
    };
    if !known || local.wYear < 1980 {
        return (0x21, 0);
    }
    if local.wYear > 2107 {
        return (0xff9f, 0xbf7d);
    }
    (
        (local.wYear - 1980) << 9 | local.wMonth << 5 | local.wDay,
        local.wHour << 11 | local.wMinute << 5 | (local.wSecond / 2),
    )
}

fn from_dos(date: u16, time: u16) -> u64 {
    let local = SYSTEMTIME {
        wYear: 1980 + (date >> 9),
        wMonth: date >> 5 & 15,
        wDay: date & 31,
        wHour: time >> 11,
        wMinute: time >> 5 & 63,
        wSecond: (time & 31) * 2,
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    let mut time = FILETIME::default();
    let known = unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).is_ok()
            && SystemTimeToFileTime(&utc, &mut time).is_ok()
    };
    if known {
        u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
    } else {
        0
    }
}

/// Seconds since 1970, for programs that do not read Windows times.
fn put_seconds(out: &mut Vec<u8>, times: &Times) {
    let seconds = times.modified.saturating_sub(EPOCH) / 10_000_000;
    if let Ok(seconds) = i32::try_from(seconds)
        && seconds > 0
    {
        put16(out, 0x5455);
        put16(out, 5);
        out.push(1);
        put32(out, seconds as u32);
    }
}

impl Record {
    pub fn expect(&mut self, size: u64) {
        self.size = size;
        self.large = size >= LARGE;
    }
    fn flags(&self) -> u16 {
        if self.name.is_ascii() { 0 } else { UTF_8 }
    }
    /// The start that local and central record share, from the needed version to the name length.
    fn put_common(&self, out: &mut Vec<u8>, large: bool) {
        let (date, time) = to_dos(self.times.modified);
        put16(out, if large { 45 } else { 20 });
        put16(out, self.flags());
        put16(out, self.method);
        put16(out, time);
        put16(out, date);
        put32(out, self.crc);
        put32(out, if large { u32::MAX } else { short(self.packed) });
        put32(out, if large { u32::MAX } else { short(self.size) });
        put16(out, self.name.len() as u16);
    }
    /// Its length does not depend on sizes and checksum, so that it can be written again with these.
    pub fn put_local(&self, out: &mut Vec<u8>) {
        put32(out, LOCAL);
        self.put_common(out, self.large);
        let length = out.len();
        put16(out, 0);
        out.extend_from_slice(self.name.as_bytes());
        let extra = out.len();
        if self.large {
            put16(out, 1);
            put16(out, 16);
            put64(out, self.size);
            put64(out, self.packed);
        }
        put_seconds(out, &self.times);
        let size = (out.len() - extra) as u16;
        out[length..length + 2].copy_from_slice(&size.to_le_bytes());
    }
    pub fn put_central(&self, out: &mut Vec<u8>) {
        let large = self.size.max(self.packed) >= u32::MAX.into();
        let far = self.offset >= u32::MAX.into();
        put32(out, CENTRAL);
        put16(out, 45);
        self.put_common(out, large);
        let length = out.len();
        put16(out, 0);
        put16(out, 0);
        put16(out, 0);
        put16(out, 0);
        put32(out, self.attributes);
        put32(out, short(self.offset));
        out.extend_from_slice(self.name.as_bytes());
        let extra = out.len();
        if large || far {
            put16(out, 1);
            put16(out, if large { 16 } else { 0 } + if far { 8 } else { 0 });
            if large {
                put64(out, self.size);
                put64(out, self.packed);
            }
            if far {
                put64(out, self.offset);
            }
        }
        if self.times.modified > 0 {
            put16(out, 0x000a);
            put16(out, 32);
            put32(out, 0);
            put16(out, 1);
            put16(out, 24);
            put64(out, self.times.modified);
            put64(out, self.times.accessed);
            put64(out, self.times.created);
        }
        put_seconds(out, &self.times);
        let size = (out.len() - extra) as u16;
        out[length..length + 2].copy_from_slice(&size.to_le_bytes());
    }
}

pub(super) fn put_end(out: &mut Vec<u8>, count: u64, start: u64, size: u64) {
    if count >= u16::MAX.into() || start.max(size) >= u32::MAX.into() {
        put32(out, END_64);
        put64(out, 44);
        put16(out, 45);
        put16(out, 45);
        put32(out, 0);
        put32(out, 0);
        put64(out, count);
        put64(out, count);
        put64(out, size);
        put64(out, start);
        put32(out, LOCATOR_64);
        put32(out, 0);
        put64(out, start + size);
        put32(out, 1);
    }
    put32(out, END);
    put32(out, 0);
    let count = count.min(u16::MAX.into()) as u16;
    put16(out, count);
    put16(out, count);
    put32(out, short(size));
    put32(out, short(start));
    put16(out, 0);
}

/// Reads fields one after the other. None behind the end.
struct Fields<'a>(&'a [u8]);
impl<'a> Fields<'a> {
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(bytes)
    }
    fn u16(&mut self) -> Option<u16> {
        self.bytes(2)?.try_into().ok().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)?.try_into().ok().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.bytes(8)?.try_into().ok().map(u64::from_le_bytes)
    }
}

/// An entry as the central directory describes it.
#[derive(Clone, Debug)]
pub(super) struct Found {
    pub name: String,
    pub times: Times,
    pub attributes: u32,
    /// Kind and permissions, when the archive comes from Unix.
    pub mode: Option<u32>,
    pub method: u16,
    pub sealed: bool,
    pub crc: u32,
    pub packed: u64,
    pub size: u64,
    pub offset: u64,
    /// Length of the name in the file, for finding the contents.
    pub name_length: usize,
}

pub(super) struct Directory {
    pub entries: Vec<Found>,
    /// Where the contents end.
    pub start: u64,
}

pub(super) fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<()> {
    let mut done = 0;
    while done < buffer.len() {
        match file.seek_read(&mut buffer[done..], offset + done as u64)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            count => done += count,
        }
    }
    Ok(())
}

/// How long the local record of an entry is. None when there is no such record.
pub(super) fn local_length(record: &[u8]) -> Option<usize> {
    let mut fields = Fields(record);
    if fields.u32()? != LOCAL {
        return None;
    }
    fields.bytes(22)?;
    Some(LOCAL_SIZE + usize::from(fields.u16()?) + usize::from(fields.u16()?))
}

/// Where the central directory lies, as the end of the file tells.
struct End {
    count: u64,
    size: u64,
    start: u64,
    /// Where the directory ends.
    at: u64,
    /// The archive is spread over several files.
    split: bool,
}

fn parse_end(record: &[u8], at: u64) -> Option<End> {
    let mut fields = Fields(record);
    if fields.u32()? != END {
        return None;
    }
    let disks = [fields.u16()?, fields.u16()?];
    let counts = [fields.u16()?, fields.u16()?];
    let (size, start) = (fields.u32()?, fields.u32()?);
    let comment = fields.u16()?;
    // The signature can also occur inside a comment.
    (fields.0.len() >= comment.into()).then_some(End {
        count: counts[1].into(),
        size: size.into(),
        start: start.into(),
        at,
        split: disks != [0, 0] || counts[0] != counts[1],
    })
}

fn parse_end_64(record: &[u8], at: u64) -> Option<End> {
    let mut fields = Fields(record);
    if fields.u32()? != END_64 {
        return None;
    }
    fields.bytes(12)?;
    let disks = [fields.u32()?, fields.u32()?];
    let counts = [fields.u64()?, fields.u64()?];
    Some(End {
        count: counts[1],
        size: fields.u64()?,
        start: fields.u64()?,
        at,
        split: disks != [0, 0] || counts[0] != counts[1],
    })
}

fn find_end(file: &File, length: u64) -> std::io::Result<Option<End>> {
    const RECORD_64: u64 = 56;
    const LOCATOR: u64 = 20;
    let tail = length.min((END_SIZE + usize::from(u16::MAX)) as u64);
    let mut buffer = vec![0; tail as usize];
    read_at(file, &mut buffer, length - tail)?;
    let starts = 0..(buffer.len() + 1).saturating_sub(END_SIZE);
    let found = starts
        .rev()
        .find_map(|start| parse_end(&buffer[start..], length - tail + start as u64));
    let Some(end) = found else {
        return Ok(None);
    };
    let Some(place) = end.at.checked_sub(LOCATOR + RECORD_64) else {
        return Ok(Some(end));
    };
    let mut locator = [0; LOCATOR as usize];
    read_at(file, &mut locator, end.at - LOCATOR)?;
    if !locator.starts_with(&LOCATOR_64.to_le_bytes()) {
        return Ok(Some(end));
    }
    // The record lies right before its locator, unless it has fields of its own at the end.
    let told = u64::from_le_bytes(locator[8..16].try_into().unwrap_or_default());
    for at in [told, place] {
        let mut record = [0; RECORD_64 as usize];
        if at <= place
            && read_at(file, &mut record, at).is_ok()
            && let Some(large) = parse_end_64(&record, at)
        {
            return Ok(Some(large));
        }
    }
    Ok(None)
}

/// A central record whose name is not text yet.
struct Raw<'a> {
    found: Found,
    name: &'a [u8],
    unicode: Option<&'a [u8]>,
}

fn parse_central<'a>(fields: &mut Fields<'a>) -> Option<Raw<'a>> {
    if fields.u32()? != CENTRAL {
        return None;
    }
    let maker = fields.u16()? >> 8;
    fields.u16()?;
    let flags = fields.u16()?;
    let method = fields.u16()?;
    let (time, date) = (fields.u16()?, fields.u16()?);
    let crc = fields.u32()?;
    let mut packed = u64::from(fields.u32()?);
    let mut size = u64::from(fields.u32()?);
    let lengths = [fields.u16()?, fields.u16()?, fields.u16()?].map(usize::from);
    let disk = fields.u16()?;
    fields.u16()?;
    let attributes = fields.u32()?;
    let mut offset = u64::from(fields.u32()?);
    let name = fields.bytes(lengths[0])?;
    let mut extra = Fields(fields.bytes(lengths[1])?);
    fields.bytes(lengths[2])?;
    if !matches!(disk, 0 | u16::MAX) {
        return None;
    }
    let mut times = Times::default();
    let mut unicode = (flags & UTF_8 != 0).then_some(name);
    while let (Some(kind), Some(length)) = (extra.u16(), extra.u16()) {
        let Some(data) = extra.bytes(length.into()) else {
            break;
        };
        let mut data = Fields(data);
        match kind {
            1 => {
                for value in [&mut size, &mut packed, &mut offset] {
                    if *value == u64::from(u32::MAX) {
                        *value = data.u64()?;
                    }
                }
            }
            0x000a => {
                data.bytes(4);
                if data.u16() == Some(1) && data.u16() == Some(24) {
                    times = Times {
                        modified: data.u64()?,
                        accessed: data.u64()?,
                        created: data.u64()?,
                    };
                }
            }
            0x5455 if times.modified == 0 => {
                if data.bytes(1).is_some_and(|flags| flags[0] & 1 != 0)
                    && let Some(seconds) = data.u32()
                {
                    let ticks = i64::from(seconds as i32) * 10_000_000;
                    times.modified = EPOCH.saturating_add_signed(ticks);
                }
            }
            0x7075 => {
                let current = data.bytes(1) == Some(&[1])
                    && data.u32() == Some(zlib_rs::crc32::crc32(0, name));
                if current && unicode.is_none() {
                    unicode = Some(data.0);
                }
            }
            _ => {}
        }
    }
    if times.modified == 0 {
        times.modified = from_dos(date, time);
    }
    let found = Found {
        name: String::new(),
        times,
        attributes: attributes & 0xffff,
        // Unix and macOS.
        mode: matches!(maker, 3 | 19).then_some(attributes >> 16),
        method,
        sealed: flags & SEALED != 0,
        crc,
        packed,
        size,
        offset,
        name_length: name.len(),
    };
    Some(Raw {
        found,
        name,
        unicode,
    })
}

fn decode(page: u32, flags: MULTI_BYTE_TO_WIDE_CHAR_FLAGS, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    let mut units = vec![0; bytes.len()];
    let count = unsafe { MultiByteToWideChar(page, flags, bytes, Some(&mut units)) };
    (count > 0).then(|| String::from_utf16_lossy(&units[..count as usize]))
}

/// Archives do not say which code page their names have. All names together leave little doubt.
fn code_page(names: &[&[u8]]) -> u32 {
    const KOREAN: u32 = 949;
    if names.iter().all(|name| str::from_utf8(name).is_ok()) {
        CP_UTF8
    } else if names
        .iter()
        .all(|name| decode(KOREAN, MB_ERR_INVALID_CHARS, name).is_some())
    {
        KOREAN
    } else {
        CP_OEMCP
    }
}

pub(super) fn read_directory(file: &File, path: &Path) -> Result<Directory> {
    const MOST: u64 = 1 << 30;
    let damaged = || fail(path, Reason::Damaged, 13);
    let length = file.metadata().map_err(|e| io_error(path, e))?.len();
    let end = find_end(file, length)
        .map_err(|e| io_error(path, e))?
        .ok_or_else(damaged)?;
    if end.split {
        return Err(fail(path, Reason::Unsupported, 50));
    }
    if end.size > length || end.count > end.size / CENTRAL_SIZE as u64 {
        return Err(damaged());
    }
    if end.size > MOST {
        return Err(fail(path, Reason::Unsafe, 13));
    }
    let mut buffer = vec![0; end.size as usize];
    // A program that unpacks itself has the archive behind it, and then all places are further back.
    let near = end.at.checked_sub(end.size);
    let mut start = None;
    for place in near.into_iter().chain([end.start]) {
        let fits = place.checked_add(end.size).is_some_and(|to| to <= length);
        if fits && read_at(file, &mut buffer, place).is_ok() {
            let first = buffer.starts_with(&CENTRAL.to_le_bytes());
            if first || end.count == 0 {
                start = Some(place);
                break;
            }
        }
    }
    let start = start.ok_or_else(damaged)?;
    let shift = start.checked_sub(end.start).ok_or_else(damaged)?;
    let mut fields = Fields(&buffer);
    let raws = (0..end.count)
        .map(|_| parse_central(&mut fields))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(damaged)?;
    let unclear = raws
        .iter()
        .filter(|raw| raw.unicode.is_none() && !raw.name.is_ascii())
        .map(|raw| raw.name)
        .collect::<Vec<_>>();
    let page = code_page(&unclear);
    let entries = raws
        .into_iter()
        .map(|raw| {
            let name = match raw.unicode {
                Some(name) => Some(String::from_utf8_lossy(name).into_owned()),
                None => decode(page, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), raw.name),
            };
            Some(Found {
                name: name?,
                offset: raw.found.offset.checked_add(shift)?,
                ..raw.found
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(damaged)?;
    Ok(Directory { entries, start })
}
