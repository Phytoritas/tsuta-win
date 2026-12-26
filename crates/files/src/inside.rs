//! Three low-priority readers share a bounded queue. Directory enumeration,
//! document processing and result delivery each stop on the same search ticket.
use crate::{
    Sink,
    api::*,
    gate::Gate,
    host::{Host, Reply, Request},
    pages, preview, scan, text,
    tree::{self, Ticket},
};
use std::{
    io::Read,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::*,
    },
    time::{Duration, Instant},
};
use trellis_documents::Opened;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};

fn mark(line: &str, query: &str, page: Option<u32>, number: Option<u32>) -> Option<Place> {
    let line = line.trim();
    if !query.is_ascii() && line.is_ascii() {
        return None;
    }
    let folded = tree::fold(line);
    let hit = folded.find(query)?;
    let end = hit + query.len();
    let start = folded[..hit]
        .chars()
        .rev()
        .take(56)
        .map(char::len_utf8)
        .sum::<usize>();
    let tail = folded[end..]
        .chars()
        .take(84)
        .map(char::len_utf8)
        .sum::<usize>();
    // Keep the original case if normalization and folding preserved offsets.
    let source = if line.len() == folded.len()
        && [hit - start, hit, end, end + tail]
            .iter()
            .all(|&i| line.is_char_boundary(i))
        && tree::fold(&line[hit..end]) == query
    {
        line
    } else {
        &folded
    };
    Some(Place {
        words: source[hit - start..end + tail].into(),
        mark: (start, start + query.len()),
        page,
        line: number,
    })
}
fn find(text: &str, query: &str, page: Option<u32>) -> Option<Place> {
    text.lines().enumerate().find_map(|(i, line)| {
        mark(
            line,
            query,
            page,
            if page.is_none() { Some(i as u32) } else { None },
        )
    })
}
/// Texts without pages of their own are laid out like the preview does it, so a page means the same there.
pub fn document(path: &Path, bytes: &[u8], query: &str, ink: Ink) -> Option<Place> {
    let ext = preview::extension(path);
    if matches!(ext.as_str(), "pdf" | "doc" | "ppt" | "eml" | "msg") {
        return find(
            &trellis_documents::filter_text(path, bytes).ok()?,
            query,
            None,
        );
    }
    if ext == "svg" {
        return find(&String::from_utf8_lossy(bytes), query, None);
    }
    match trellis_documents::open(path, bytes, ink, 320).ok()? {
        Opened::Pages(mut doc) => {
            let mut result = None;
            doc.text(&mut |page, s| {
                result = find(s, query, Some(page as u32));
                result.is_none()
            });
            result
        }
        Opened::Tables(tables) => tables.iter().enumerate().find_map(|(sheet, t)| {
            t.rows.iter().enumerate().find_map(|(row, cells)| {
                mark(
                    &cells.join(" "),
                    query,
                    Some(sheet as u32),
                    Some(row as u32),
                )
            })
        }),
        Opened::Text(s) if s.contains('\x0c') => s
            .split('\x0c')
            .enumerate()
            .find_map(|(i, t)| find(t, query, Some(i as u32))),
        Opened::Text(s) => find(&s, query, None),
        Opened::Picture(_) => None,
    }
}
struct Work {
    file: PathBuf,
    entry: Entry,
}

#[derive(Default)]
struct Worker {
    host: Host,
    bytes: Vec<u8>,
    text: String,
}

#[derive(Default)]
struct Reader {
    worker: Worker,
    gate: Arc<Gate>,
    phrase: String,
    query: String,
}

/// One reader per index worker, reusing the isolated process between files.
pub fn content_reader() -> Box<dyn tsuta_index::Contents> {
    Box::<Reader>::default()
}

impl tsuta_index::Contents for Reader {
    fn contains(&mut self, path: &Path, phrase: &str, current: &dyn Fn() -> bool) -> bool {
        if !current() || phrase.is_empty() || scan::is_wsl(path) {
            return false;
        }
        let Ok(lease) = self.gate.enter(path, None) else {
            return false;
        };
        let Some(entry) = scan::named(path) else {
            return false;
        };
        if entry.folder
            || entry.online_only
            || entry.link
            || entry.size == 0
            || entry.name.as_encoded_bytes().starts_with(b"~$")
        {
            return false;
        }
        let valid = || current() && !lease.cancelled();
        if self.phrase != phrase {
            phrase.clone_into(&mut self.phrase);
            self.query = tree::fold(phrase);
        }
        let place = find_content(
            path,
            &preview::extension(path),
            &mut self.worker,
            &self.query,
            Ink::default(),
            valid,
        );
        place.is_some() && valid()
    }
}

fn find_content(
    path: &Path,
    ext: &str,
    worker: &mut Worker,
    query: &str,
    ink: Ink,
    current: impl Fn() -> bool,
) -> Option<Place> {
    if !trellis_documents::reader_supports(ext) && !trellis_documents::has_filter(ext) {
        let file = crate::stream::file(path, 0).ok()?;
        return search_text(worker, file, query, current);
    }
    let (stamp, bytes) = pages::read_while(path, &current).ok()?;
    let request = Request::Find {
        path: path.as_os_str().encode_wide().collect(),
        bytes,
        query: query.to_owned(),
        ink,
    };
    match worker.host.call_while(request, &stamp, current)? {
        Reply::Found(place) => place,
        _ => None,
    }
}

fn inspect(
    w: &Work,
    worker: &mut Worker,
    gate: &Arc<Gate>,
    ticket: &Ticket,
    query: &str,
    ink: Ink,
) -> Option<Place> {
    let path = &w.file;
    let ext = preview::extension(path);
    if matches!(
        ext.as_str(),
        "exe"
            | "dll"
            | "sys"
            | "lib"
            | "pdb"
            | "lnk"
            | "bin"
            | "obj"
            | "rlib"
            | "rmeta"
            | "mp4"
            | "mkv"
            | "mov"
            | "avi"
            | "wav"
            | "flac"
            | "mp3"
            | "otf"
            | "ttf"
            | "ttc"
    ) || preview::image(&ext)
    {
        return None;
    }
    let lease = gate.enter(path, None).ok()?;
    let valid = || ticket.current() && !lease.cancelled();
    find_content(path, &ext, worker, query, ink, valid)
}

// Carry incomplete characters through the decoder. Keep a short suffix of a
// long line, including enough context for a match that crosses the next read.
fn search_text(
    worker: &mut Worker,
    mut file: impl Read,
    query: &str,
    current: impl Fn() -> bool,
) -> Option<Place> {
    use encoding_rs::{Decoder, EUC_KR, Encoding, UTF_8, UTF_16BE, UTF_16LE};
    let mut decoder: Option<Decoder> = None;
    const BLOCK: usize = 128 * 1024;
    let part = &mut worker.bytes;
    part.resize(BLOCK + 3, 0);
    let mut line_number = 0u32;
    let pending = &mut worker.text;
    pending.clear();
    let keep = query.len().saturating_mul(4).saturating_add(512);
    while current() {
        let mut n = file.read(&mut part[..BLOCK]).ok()?;
        // If the first high byte lands exactly at a read boundary, it could
        // still begin either a CP949 pair or a UTF-8 sequence.
        if decoder.is_none() && n > 0 && part[n - 1] >= 0x80 {
            for _ in 0..3 {
                if !std::str::from_utf8(&part[..n]).is_err_and(|e| e.error_len().is_none()) {
                    break;
                }
                if file.read(&mut part[n..n + 1]).ok()? == 0 {
                    break;
                }
                n += 1;
            }
        }
        let raw = &part[..n];
        if decoder.is_none() && (!raw.is_ascii() || raw.contains(&0)) {
            let encoding = Encoding::for_bom(raw).map(|(e, _)| e).or_else(|| {
                if raw.contains(&0) {
                    return text::utf16_order(raw).map(|le| if le { UTF_16LE } else { UTF_16BE });
                }
                Some(match std::str::from_utf8(raw) {
                    Err(err) if err.error_len().is_some() => EUC_KR,
                    _ => UTF_8,
                })
            })?;
            decoder = Some(encoding.new_decoder_with_bom_removal());
        }
        let start = pending.len();
        if let Some(dec) = decoder.as_mut() {
            pending.reserve(dec.max_utf8_buffer_length(n)?);
            let (_, consumed, errors) = dec.decode_to_string(raw, pending, n == 0);
            if errors || consumed != n {
                return None;
            }
        } else {
            pending.push_str(std::str::from_utf8(raw).ok()?);
        }
        if pending[start..]
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t' | '\x0c'))
        {
            return None;
        }
        let end = pending.rfind('\n').map_or(0, |i| i + 1);
        for line in pending[..end].lines() {
            if !current() {
                return None;
            }
            if let Some(place) = mark(line, query, None, Some(line_number)) {
                return Some(place);
            }
            line_number = line_number.saturating_add(1);
        }
        pending.drain(..end);
        if n == 0 || pending.len() > keep.saturating_mul(2) {
            if let Some(place) = mark(pending, query, None, Some(line_number)) {
                return Some(place);
            }
            if n == 0 {
                return None;
            }
            let discard = pending.floor_char_boundary(pending.len() - keep);
            pending.drain(..discard);
        }
    }
    None
}
#[test]
fn first_cp949_character_can_straddle_a_read() {
    let mut raw = vec![b'x'; 128 * 1024 - 1];
    raw.extend([0xc7, 0xd1, 0xb1, 0xdb]);
    let hit = search_text(&mut Worker::default(), &raw[..], "한글", || true).unwrap();
    assert_eq!(&hit.words[hit.mark.0..hit.mark.1], "한글");
}

#[test]
fn long_lines_match_across_reads_in_either_utf16_order() {
    let mut line = "x\n".repeat(2);
    line.push_str(&"a".repeat(65531));
    line.push_str("한글");
    for little in [true, false] {
        let bytes: Vec<_> = line
            .encode_utf16()
            .flat_map(|n| {
                if little {
                    n.to_le_bytes()
                } else {
                    n.to_be_bytes()
                }
            })
            .collect();
        let hit = search_text(&mut Worker::default(), &bytes[..], "한글", || true).unwrap();
        assert_eq!(hit.line, Some(2));
        assert_eq!(&hit.words[hit.mark.0..hit.mark.1], "한글");
    }
}
pub fn run(
    root: PathBuf,
    text: String,
    hidden: bool,
    ink: Ink,
    ticket: Ticket,
    sink: Sink,
    gate: Arc<Gate>,
) {
    let id = SearchId(ticket.id);
    let query = Arc::new(tree::fold(text.trim()));
    if query.is_empty() {
        if ticket.current() {
            sink(FilesEvent::Search {
                id,
                found: Vec::new(),
                folders_read: 0,
                complete: true,
            })
        }
        return;
    }
    let ticket = Arc::new(ticket);
    let (waiting, commands) = sync_channel::<Work>(64);
    let commands = Arc::new(Mutex::new(commands));
    let (tx, rx) = channel();
    let folders = Arc::new(AtomicU64::new(0));
    for _ in 0..3 {
        let (queue, tx, gate, ticket, query) = (
            commands.clone(),
            tx.clone(),
            gate.clone(),
            ticket.clone(),
            query.clone(),
        );
        crate::worker("inside", move || {
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            let _apt = crate::images::Apartment::enter();
            let mut worker = Worker::default();
            while ticket.current() {
                let Ok(mut w) = queue.lock().unwrap().recv() else {
                    break;
                };
                if !ticket.current() {
                    break;
                }
                if let Some(place) = inspect(&w, &mut worker, &gate, &ticket, &query, ink) {
                    w.file.pop();
                    let _ = tx.send(Found {
                        folder: w.file,
                        entry: w.entry,
                        place: Some(place),
                    });
                }
            }
        });
    }
    drop(tx);
    drop(commands);
    {
        let (ticket, folders) = (ticket.clone(), folders.clone());
        crate::worker("inside-walk", move || {
            let mut dirs = vec![root];
            while let Some(dir) = dirs.pop() {
                if !ticket.current() {
                    return;
                }
                let Ok(lease) = gate.enter(&dir, None) else {
                    continue;
                };
                let mut entries = Vec::new();

                let mut sub = Vec::new();
                let result = scan::visit(&dir, |entry, _| {
                    if !ticket.current() || lease.cancelled() {
                        return false;
                    }
                    if !entry.online_only && !entry.link && (hidden || !entry.hidden) {
                        if entry.folder {
                            sub.push(entry)
                        } else if entry.size != 0 && !entry.name.to_string_lossy().starts_with("~$")
                        {
                            entries.push(entry)
                        }
                    }
                    true
                });
                if result.is_err() || lease.cancelled() {
                    continue;
                }
                drop(lease);
                folders.fetch_add(1, Ordering::Relaxed);
                sub.sort_unstable_by_key(|e| e.modified);
                dirs.reserve(sub.len());
                dirs.extend(sub.into_iter().map(|e| dir.join(e.name)));

                entries.sort_unstable_by_key(|e| std::cmp::Reverse(e.modified));
                for entry in entries {
                    if !ticket.current()
                        || waiting
                            .send(Work {
                                file: dir.join(&entry.name),
                                entry,
                            })
                            .is_err()
                    {
                        return;
                    }
                }
            }
        });
    }
    let mut last = Instant::now();
    let mut found = Vec::new();
    let mut sent = 0;
    while ticket.current() {
        let mut complete = false;
        match rx.recv_timeout(Duration::from_millis(105).saturating_sub(last.elapsed())) {
            Ok(hit) => found.push(hit),
            Err(RecvTimeoutError::Disconnected) => complete = true,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if complete || last.elapsed() >= Duration::from_millis(105) {
            let count = folders.load(Ordering::Relaxed);
            if (complete || !found.is_empty() || count != sent) && ticket.current() {
                sink(FilesEvent::Search {
                    id,
                    found: std::mem::take(&mut found),
                    folders_read: count,
                    complete,
                });
                sent = count;
            }
            if complete {
                break;
            }
            last = Instant::now();
        }
    }
}
