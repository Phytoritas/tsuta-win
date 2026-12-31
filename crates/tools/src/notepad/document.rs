//! Byte ranges into a read-only mapping, interleaved with edit buffers. Nothing
//! scans the file at open. Saving streams the unchanged bytes verbatim, even if
//! a line has mixed terminators or a byte was not decodable.
use super::encoding::Encoding;
use super::search::Search;
use crate::frame::tr;
use memmap2::{Mmap, MmapOptions};
use regex::bytes::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::ops::Range;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_GENERIC_WRITE, FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FileRenameInfoEx,
    SetFileInformationByHandle,
};
use windows::Win32::System::WindowsProgramming::{FILE_RENAME_FLAG_POSIX_SEMANTICS, FILE_RENAME_FLAG_REPLACE_IF_EXISTS};

/// An ordinary rename cannot replace a memory-mapped file on Windows. Keep
/// the old view for undo, while new opens see the fully flushed replacement.
fn replace_open(file: &File, target: &Path) -> io::Result<()> {
    let name = std::path::absolute(target)?.as_os_str().encode_wide().collect::<Vec<_>>();
    let start = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = size_of_val(name.as_slice());
    // Win32 also needs a terminating wide NUL after the counted path.
    let mut buffer = vec![0u64; (start + bytes + size_of::<u16>()).max(size_of::<FILE_RENAME_INFO>()).div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).Anonymous.Flags = FILE_RENAME_FLAG_REPLACE_IF_EXISTS | FILE_RENAME_FLAG_POSIX_SEMANTICS;
        (*info).FileNameLength = bytes as u32;
        let dst = buffer.as_mut_ptr().cast::<u8>().add(start).cast::<u16>();
        dst.copy_from_nonoverlapping(name.as_ptr(), name.len());
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfoEx,
            buffer.as_ptr().cast(),
            size_of_val(buffer.as_slice()) as u32,
        )
    }
    .map_err(io::Error::other)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Piece {
    at: usize,
    from: usize,
    len: usize,
    added: Option<Arc<Vec<u8>>>,
}

impl Piece {
    fn new(bytes: Vec<u8>) -> Self {
        Self { at: 0, from: 0, len: bytes.len(), added: Some(Arc::new(bytes)) }
    }
    fn bytes<'a>(&'a self, file: &'a [u8]) -> &'a [u8] {
        let source = self.added.as_ref().map_or(file, |b| b.as_slice());
        &source[self.from..self.from + self.len]
    }
    fn source(&self) -> Option<*const Vec<u8>> {
        self.added.as_ref().map(Arc::as_ptr)
    }
    fn slice(&self, range: Range<usize>) -> Self {
        Self { at: self.at + range.start, from: self.from + range.start, len: range.len(), added: self.added.clone() }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Draft {
    path: Option<PathBuf>,
    modified: Option<SystemTime>,
    original_len: u64,
    pieces: Vec<Piece>,
    encoding: Encoding,
    // A forced encoding (e.g. /w) need not have a signature on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unsigned: Option<Encoding>,
    eol: String,
    caret: usize,
    dirty: bool,
}

#[derive(Clone)]
struct Change {
    start: usize,
    removed: Vec<Piece>,
    inserted: Vec<Piece>,
    previous: u64,
    current: u64,
    before: Encoding,
    after: Encoding,
}

pub struct Document {
    pub mode: Option<super::Mode>,
    // Retain the non-write-sharing file handle until the view is dropped.
    view: Option<Arc<Mmap>>,
    file: Option<Arc<File>>,
    draft: Draft,
    past: Vec<Change>,
    future: Vec<Change>,
    generation: u64,
    revision: u64,
    saved: Option<u64>,
    disk: Vec<Piece>,
    typing: bool,
    pub caret: usize,
    pub anchor: usize,
    pub top: usize,
}

fn span(pieces: &[Piece]) -> usize {
    pieces.iter().map(|p| p.len).sum()
}

impl Default for Document {
    fn default() -> Self {
        Self {
            mode: None,
            view: None,
            file: None,
            draft: Draft { eol: "\r\n".into(), ..Default::default() },
            past: Vec::new(),
            future: Vec::new(),
            generation: 0,
            revision: 0,
            saved: Some(0),
            disk: Vec::new(),
            typing: false,
            caret: 0,
            anchor: 0,
            top: 0,
        }
    }
}

impl Document {
    pub fn is_markdown(&self) -> bool {
        self.path()
            .and_then(Path::extension)
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
    }

    pub fn mode(&self) -> super::Mode {
        if self.is_markdown() { self.mode.unwrap_or(super::Mode::Preview) } else { super::Mode::Source }
    }

    pub fn open(path: &Path, force: Option<Encoding>) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let file = OpenOptions::new().read(true).share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0).open(&path)?;
        let meta = file.metadata()?;
        let size = usize::try_from(meta.len()).map_err(io::Error::other)?;
        // This handle denies writers, and a replace-by-rename leaves it on the old file.
        let view = if size == 0 { None } else { Some(unsafe { MmapOptions::new().map(&file)? }) };
        let head = &view.as_deref().unwrap_or_default()[..size.min(64 * 1024)];
        let encoding = force.unwrap_or_else(|| Encoding::detect(head));
        let skip = if head.starts_with(encoding.bom()) { encoding.bom().len() } else { 0 };
        let sample = encoding.decode(&head[skip..]);
        let eol = match sample.find(['\r', '\n']).map(|i| &sample[i..]) {
            Some(s) if s.starts_with("\r\n") => "\r\n",
            Some(s) if s.starts_with('\r') => "\r",
            Some(_) => "\n",
            None => "\r\n",
        };
        let mut pieces = Vec::new();
        if size > skip {
            pieces.push(Piece { at: 0, from: skip, len: size - skip, added: None });
        }
        let draft = Draft {
            path: Some(path),
            modified: meta.modified().ok(),
            original_len: meta.len(),
            pieces,
            encoding,
            unsigned: (skip == 0 && !encoding.bom().is_empty()).then_some(encoding),
            eol: eol.into(),
            caret: 0,
            dirty: false,
        };
        let mut disk = draft.pieces.clone();
        if let Some(first) = disk.first_mut() {
            first.at = skip;
        }
        Ok(Self { view: view.map(Arc::new), file: Some(Arc::new(file)), disk, draft, ..Default::default() })
    }

    pub(super) fn snapshot(&self) -> Self {
        Self { view: self.view.clone(), file: self.file.clone(), draft: self.draft.clone(), ..Default::default() }
    }

    pub fn draft(&self) -> Draft {
        // Keep the exact edited revision independently of the undo history.
        let mut draft = Draft {
            path: self.draft.path.clone(),
            modified: self.draft.modified,
            original_len: self.draft.original_len,
            pieces: Vec::new(),
            encoding: self.encoding(),
            unsigned: self.draft.unsigned,
            eol: self.draft.eol.clone(),
            caret: self.caret,
            dirty: self.dirty(),
        };
        if !draft.dirty {
            return draft;
        }
        // Undo can bring back bytes no longer on disk. Only those bytes and
        // newly typed text belong in the session, not the entire mapped file.
        // Saved slices from any one buffer occur in source order.
        let mut saved = std::collections::HashMap::<_, Vec<&Piece>>::new();
        for piece in &self.disk {
            saved.entry(piece.source()).or_default().push(piece);
        }
        for part in &self.draft.pieces {
            let matches = saved.get(&part.source()).map_or(&[][..], Vec::as_slice);
            let mut offset = part.from;
            while offset < part.from + part.len {
                let next = matches.get(matches.partition_point(|p| p.from + p.len <= offset));
                let end = part.from + part.len;
                if let Some(p) = next
                    && p.from <= offset
                {
                    let len = (end - offset).min(p.len - (offset - p.from));
                    draft.pieces.push(Piece { at: 0, from: p.at + offset - p.from, len, added: None });
                    offset += len;
                } else {
                    let len = next.map_or(end, |p| end.min(p.from)) - offset;
                    let start = offset - part.from;
                    if part.from == 0
                        && len == part.len
                        && start == 0
                        && part.added.as_ref().is_some_and(|data| data.len() == len)
                    {
                        draft.pieces.push(part.clone());
                    } else {
                        draft.pieces.push(Piece::new(part.bytes(self.file())[start..start + len].to_vec()));
                    }
                    offset += len;
                }
            }
        }
        draft
    }

    pub fn restore(mut draft: Draft) -> io::Result<Self> {
        let mut doc = if let Some(path) = &draft.path { Self::open(path, None)? } else { Self::default() };
        if draft.dirty {
            if doc.draft.modified != draft.modified || doc.draft.original_len != draft.original_len {
                return Err(io::Error::other(tr(
                    "원본이 바뀌어 임시 탭을 별도로 보관했어요.",
                    "The original changed. The draft was kept separately.",
                )));
            }
            let mut pos = 0_usize;
            for p in &mut draft.pieces {
                let available = p.added.as_ref().map_or_else(|| doc.file().len(), |v| v.len());
                if p.from > available || p.len > available - p.from {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                p.at = pos;
                pos = pos.checked_add(p.len).ok_or(io::ErrorKind::InvalidData)?;
            }
            doc.saved = None;
            doc.draft = draft;
        } else {
            if doc.draft.modified == draft.modified
                && doc.draft.original_len == draft.original_len
                && doc.encoding() != draft.encoding
                && let Some(path) = draft.path.as_deref()
            {
                doc = Self::open(path, Some(draft.encoding))?;
            }
            doc.draft.caret = draft.caret;
        }
        doc.set(doc.boundary(doc.draft.caret), false);
        Ok(doc)
    }

    pub fn len(&self) -> usize {
        self.draft.pieces.last().map_or(0, |p| p.at + p.len)
    }
    pub fn dirty(&self) -> bool {
        self.saved != Some(self.revision)
    }
    pub fn path(&self) -> Option<&Path> {
        self.draft.path.as_deref()
    }
    pub fn encoding(&self) -> Encoding {
        self.draft.encoding
    }
    pub fn eol(&self) -> &str {
        &self.draft.eol
    }

    pub fn name(&self) -> String {
        self.path()
            .and_then(Path::file_name)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| tr("제목 없음", "Untitled").to_owned())
    }

    fn file(&self) -> &[u8] {
        self.view.as_deref().map_or(&[], |v| &v[..])
    }

    fn parts(&self, range: Range<usize>) -> impl Iterator<Item = (&Piece, Range<usize>)> {
        let first = self.draft.pieces.partition_point(|p| p.at + p.len <= range.start);
        self.draft.pieces[first..].iter().take_while(move |p| p.at < range.end).map(move |p| {
            let start = range.start.saturating_sub(p.at);
            (p, start..(range.end - p.at).min(p.len))
        })
    }

    fn pieces(&self, range: Range<usize>) -> impl Iterator<Item = Piece> {
        self.parts(range).filter(|(_, r)| !r.is_empty()).map(|(p, r)| p.slice(r))
    }

    pub fn bytes(&self, range: Range<usize>) -> Cow<'_, [u8]> {
        if range.is_empty() {
            return Cow::Borrowed(&[]);
        }
        let mut parts = self.parts(range.clone());
        let Some((p, r)) = parts.next() else { return Cow::Borrowed(&[]) };
        let first = &p.bytes(self.file())[r];
        if first.len() == range.len() {
            return Cow::Borrowed(first);
        }
        let mut bytes = Vec::with_capacity(range.len());
        bytes.extend_from_slice(first);
        for (p, r) in parts {
            bytes.extend_from_slice(&p.bytes(self.file())[r]);
        }
        Cow::Owned(bytes)
    }

    pub fn text(&self, range: Range<usize>) -> String {
        self.encoding().decode(&self.bytes(range))
    }
    pub fn selected(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }
    pub fn set(&mut self, position: usize, extend: bool) {
        self.typing = false;
        self.caret = position.min(self.len());
        if !extend {
            self.anchor = self.caret;
        }
    }

    fn splice(&mut self, range: Range<usize>, insert: &[Piece]) {
        // Only the two cut ends can split a piece. Keep the unchanged prefix
        // in place, including its offsets and references to the backing bytes.
        let pieces = &mut self.draft.pieces;
        let first = pieces.partition_point(|p| p.at + p.len <= range.start);
        let end = first + pieces[first..].partition_point(|p| p.at < range.end);
        let cut = &pieces[first..end];
        let left = cut.first().filter(|p| p.at < range.start).map(|p| p.slice(0..range.start - p.at));
        let right = cut.last().filter(|p| p.at + p.len > range.end).map(|p| p.slice(range.end - p.at..p.len));
        let mut pos = left.as_ref().map_or(range.start, |p| p.at);
        pieces.splice(first..end, left.into_iter().chain(insert.iter().filter(|p| p.len > 0).cloned()).chain(right));
        for p in &mut pieces[first..] {
            p.at = pos;
            pos += p.len;
        }
        if pieces.capacity() > 4096 && pieces.len() < pieces.capacity() / 4 {
            pieces.shrink_to_fit();
        }
        self.set(range.start + span(insert), false);
        self.top = self.top.min(range.start);
    }

    fn edit(&mut self, range: Range<usize>, inserted: Vec<Piece>, after: Encoding) {
        self.generation += 1;
        let change = Change {
            start: range.start,
            removed: self.pieces(range.clone()).collect(),
            inserted,
            previous: self.revision,
            current: self.generation,
            before: self.encoding(),
            after,
        };
        self.splice(range, &change.inserted);
        self.draft.encoding = after;
        self.revision = self.generation;
        self.past.push(change);
        self.future.clear();
    }

    pub fn replace(&mut self, range: Range<usize>, text: &str) -> io::Result<()> {
        let bytes = self.encoding().encode(text)?;
        let word = range.is_empty()
            && text.chars().next().is_some_and(|ch| ch.len_utf8() == text.len() && (ch.is_alphanumeric() || ch == '_'));
        if word && self.typing && range.start == self.caret && self.dirty() && self.extend_word(&bytes) {
            return Ok(());
        }
        if !range.is_empty() || !bytes.is_empty() {
            self.edit(range, vec![Piece::new(bytes)], self.encoding());
            self.typing = word;
        }
        Ok(())
    }

    // Typing a word adds one undo record, without rebuilding the piece table
    // and copying every prefix on every keystroke. Saving breaks the group.
    fn extend_word(&mut self, bytes: &[u8]) -> bool {
        let Some(last) = self.past.last_mut() else { return false };
        let [old] = last.inserted.as_mut_slice() else { return false };
        let index = self.draft.pieces.partition_point(|p| p.at < self.caret);
        let (before, after) = self.draft.pieces.split_at_mut(index);
        let Some(piece) = before.last_mut() else { return false };
        if piece.at != last.start || piece.at + piece.len != self.caret || piece.from != 0 {
            return false;
        }
        let Some(added) = piece.added.as_mut() else { return false };
        if added.len() != piece.len || !old.added.as_ref().is_some_and(|a| Arc::ptr_eq(a, added)) {
            return false;
        }
        old.added = None;
        Arc::make_mut(added).extend_from_slice(bytes);
        piece.len += bytes.len();
        *old = piece.clone();
        for tail in after {
            tail.at += bytes.len();
        }
        self.caret += bytes.len();
        self.anchor = self.caret;
        true
    }

    pub fn convert(&mut self, to: Encoding) -> io::Result<()> {
        if self.encoding() == to {
            return Ok(());
        }
        let mut pieces = Vec::new();
        let mut at = 0;
        while at < self.len() {
            let next = self.boundary((at + 65536).min(self.len()));
            let next = if at < next { next } else { self.next(at) };
            let text = self.text(at..next);
            if self.encoding().encode(&text)?.as_slice() != self.bytes(at..next).as_ref() {
                return Err(io::Error::other(tr(
                    "읽을 수 없는 문자가 있어 변환하지 않았어요.",
                    "Undecodable characters prevent a lossless conversion.",
                )));
            }
            pieces.push(Piece::new(to.encode(&text)?));
            at = next;
        }
        self.edit(0..self.len(), pieces, to);
        self.set(0, false);
        Ok(())
    }

    pub fn undo(&mut self, redo: bool) {
        if redo {
            if let Some(c) = self.future.pop() {
                self.splice(c.start..c.start + span(&c.removed), &c.inserted);
                self.draft.encoding = c.after;
                self.revision = c.current;
                self.past.push(c);
            }
        } else if let Some(c) = self.past.pop() {
            self.splice(c.start..c.start + span(&c.inserted), &c.removed);
            self.draft.encoding = c.before;
            self.revision = c.previous;
            self.future.push(c);
        }
    }

    pub fn changed_on_disk(&self, path: &Path) -> bool {
        self.path() == Some(path)
            && std::fs::metadata(path)
                .map_or(true, |m| m.len() != self.draft.original_len || m.modified().ok() != self.draft.modified)
    }

    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        let signature = if self.draft.unsigned == Some(self.encoding()) { &[][..] } else { self.encoding().bom() };
        // Revisions are per document. Two documents in one directory may
        // have the same revision, and a previous crash may leave a spare file.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let (temp, file) = loop {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = path.with_file_name(format!(".tsuta-{}-{sequence}.tmp", std::process::id()));
            match OpenOptions::new()
                .create_new(true)
                .write(true)
                .access_mode((FILE_GENERIC_WRITE | DELETE).0)
                .share_mode(0)
                .open(&temp)
            {
                Ok(file) => break (temp, file),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        let result = (|| {
            let mut out = BufWriter::new(file);
            out.write_all(signature)?;
            self.write_bytes(&mut out)?;
            out.flush()?;
            out.get_ref().sync_all()?;
            if replace_open(out.get_ref(), path).is_ok() {
                return Ok(());
            }
            // Some removable and network file systems only implement rename.
            drop(out);
            std::fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result?;
        let meta = std::fs::metadata(path)?;
        if path.extension() != self.path().and_then(Path::extension) {
            self.mode = None;
        }
        self.draft.path = Some(std::path::absolute(path)?);
        self.draft.original_len = meta.len();
        self.draft.modified = meta.modified().ok();
        self.disk = self.draft.pieces.clone();
        for part in &mut self.disk {
            part.at += signature.len();
        }
        self.saved = Some(self.revision);
        self.typing = false;
        Ok(())
    }

    pub fn next(&self, pos: usize) -> usize {
        if pos >= self.len() {
            return self.len();
        }
        let bytes = self.bytes(pos..(pos + 8).min(self.len()));
        let (ch, n) = self.encoding().scalar(&bytes);
        if ch == '\r'
            && let ('\n', second) = self.encoding().scalar(&bytes[n..])
        {
            pos + n + second
        } else {
            pos + n
        }
    }

    pub fn boundary(&self, pos: usize) -> usize {
        let pos = pos.min(self.len());
        if pos == 0 || pos == self.len() {
            return pos;
        }
        let start = match self.encoding() {
            Encoding::Utf8 | Encoding::Utf8Bom => pos.saturating_sub(3),
            Encoding::Le | Encoding::Be => pos.saturating_sub(2) & !1,
            Encoding::Korean => {
                // A CP949 trail can look like a second lead. The first byte
                // after an ASCII byte is unambiguous, except inside CRLF.
                let mut at = pos - 1;
                while at > 0 {
                    let start = at.saturating_sub(4096);
                    if let Some(i) = self.bytes(start..at).iter().rposition(u8::is_ascii) {
                        at = start + i + 1;
                        break;
                    }
                    at = start;
                }
                at
            }
            Encoding::Western => pos - 1,
        };
        let mut here = start;
        while here < pos {
            let next = self.next(here);
            if next > pos {
                break;
            }
            here = next;
        }
        here
    }

    pub fn previous(&self, pos: usize) -> usize {
        if pos == 0 {
            return 0;
        }
        self.boundary(pos - 1)
    }

    /// The newline position in one run. UTF-16 checks both bytes and alignment.
    fn break_at(&self, bytes: &[u8], reverse: bool) -> Option<usize> {
        let mut indices = memchr::memchr2_iter(b'\r', b'\n', bytes);
        let valid = |i: &usize| {
            !self.encoding().wide()
                || if self.encoding() == Encoding::Le {
                    i.is_multiple_of(2) && bytes.get(*i + 1) == Some(&0)
                } else {
                    !i.is_multiple_of(2) && bytes[*i - 1] == 0
                }
        };
        let n = if reverse { indices.rfind(valid) } else { indices.find(valid) }?;
        Some(n - usize::from(self.encoding() == Encoding::Be))
    }

    pub fn line_start(&self, pos: usize) -> usize {
        let mut end = pos.min(self.len());
        if !self.encoding().wide() {
            let last = self.draft.pieces.partition_point(|p| p.at < end);
            for p in self.draft.pieces[..last].iter().rev() {
                if let Some(i) = memchr::memrchr2(b'\r', b'\n', &p.bytes(self.file())[..(end - p.at).min(p.len)]) {
                    return p.at + i + 1;
                }
            }
            return 0;
        }
        end &= !1;
        while end > 0 {
            let start = end.saturating_sub(65536);
            if let Some(at) = self.break_at(&self.bytes(start..end), true) {
                return (start + at + 1 + usize::from(self.encoding().wide())).min(pos);
            }
            end = start;
        }
        0
    }

    /// When viewing the middle of a very long line, start near the caret.
    pub fn nearby_start(&self, pos: usize, budget: usize) -> usize {
        let pos = pos.min(self.len());
        let mut first = pos.saturating_sub(budget);
        if self.encoding().wide() {
            first &= !1;
        }
        if let Some(at) = self.break_at(&self.bytes(first..pos), true) {
            (first + at + 1 + usize::from(self.encoding().wide())).min(pos)
        } else {
            self.boundary(first)
        }
    }

    pub fn line_end(&self, pos: usize) -> usize {
        if !self.encoding().wide() {
            for (p, r) in self.parts(pos..self.len()) {
                let start = p.at + r.start;
                if let Some(i) = memchr::memchr2(b'\r', b'\n', &p.bytes(self.file())[r]) {
                    return start + i;
                }
            }
            return self.len();
        }
        let mut start = pos;
        while start < self.len() {
            let end = (start + 65536).min(self.len());
            if let Some(at) = self.break_at(&self.bytes(start..end), false) {
                return start + at;
            }
            start = end;
        }
        self.len()
    }

    pub fn count_lines(&self, range: Range<usize>) -> usize {
        let mut count = 0;
        let unit = 1 + usize::from(self.encoding().wide());
        let mut cr = range.start >= unit && self.encoding().scalar(&self.bytes(range.start - unit..range.start)).0 == '\r';
        for (piece, range) in self.parts(range) {
            let bytes = &piece.bytes(self.file())[range];
            if !self.encoding().wide() {
                let mut last = if cr { Some(0) } else { None };
                for i in memchr::memchr2_iter(b'\r', b'\n', bytes) {
                    if bytes[i] != b'\n' || last != Some(i) {
                        count += 1;
                    }
                    last = (bytes[i] == b'\r').then_some(i + 1);
                }
                cr = bytes.last() == Some(&b'\r');
            } else {
                for unit in bytes.as_chunks::<2>().0 {
                    let ch = if self.encoding() == Encoding::Le {
                        u16::from_le_bytes([unit[0], unit[1]])
                    } else {
                        u16::from_be_bytes([unit[0], unit[1]])
                    };
                    if ch == 13 || ch == 10 && !cr {
                        count += 1;
                    }
                    cr = ch == 13;
                }
            }
        }
        count
    }

    pub fn search(pattern: &str, regex: bool, case: bool) -> Result<Regex, String> {
        if pattern.is_empty() {
            return Err(tr("찾을 내용을 입력해 주세요.", "Enter search text.").into());
        }
        let pattern = if regex { pattern.to_owned() } else { regex::escape(pattern) };
        RegexBuilder::new(&pattern).multi_line(true).crlf(true).case_insensitive(!case).build().map_err(|e| e.to_string())
    }

    pub(super) fn contiguous(&self) -> Option<&[u8]> {
        match self.draft.pieces.as_slice() {
            [p] => Some(p.bytes(self.file())),
            [] => Some(&[]),
            _ => None,
        }
    }

    pub(super) fn write_bytes(&self, out: &mut dyn Write) -> io::Result<()> {
        for p in &self.draft.pieces {
            out.write_all(p.bytes(self.file()))?;
        }
        Ok(())
    }

    pub fn find(&self, pattern: &Regex, start: usize) -> io::Result<Option<Range<usize>>> {
        let search = Search::new(self, start)?;
        let raw = search.bytes();
        let Some(m) = pattern.find_at(raw, search.start).or_else(|| pattern.find(raw)) else { return Ok(None) };
        let mut offset = search.offsets();
        Ok(Some(offset(m.start())?..offset(m.end())?))
    }

    pub fn substitute(&mut self, pattern: &Regex, replacement: &str, expand: bool, all: bool) -> io::Result<usize> {
        let target = self.selected();
        let mut next = 0;
        let mut pieces = Vec::new();
        let mut count = 0;
        {
            let search = Search::new(self, 0)?;
            let mut offset = search.offsets();
            for captures in pattern.captures_iter(search.bytes()) {
                let Some(found) = captures.get(0) else { continue };
                let start = offset(found.start())?;
                let end = offset(found.end())?;
                if !all && (start..end) != target {
                    continue;
                }
                let mut expanded = Vec::new();
                let text = if expand {
                    captures.expand(replacement.as_bytes(), &mut expanded);
                    std::str::from_utf8(&expanded).map_err(io::Error::other)?
                } else {
                    replacement
                };
                pieces.extend(self.pieces(next..start));
                pieces.push(Piece::new(self.encoding().encode(text)?));
                next = end;
                count += 1;
                if !all {
                    break;
                }
            }
        }
        if count != 0 {
            let after = span(&pieces);
            pieces.extend(self.pieces(next..self.len()));
            self.edit(0..self.len(), pieces, self.encoding());
            self.set(after, false);
        }
        Ok(count)
    }
}
