//! Only an explicit content query reads file bytes. No extracted text goes
//! into the saved name index.

use crate::{
    Ask, Files, Hit, Kind, Line, Reading,
    contents::READER,
    finder::{Answer, Event, Shared},
    index::Index,
    keeper::Marks,
};
use std::{
    fs::File,
    io::Read,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) fn phrase(line: &str) -> Option<&str> {
    let (prefix, value) = line.trim().split_once(':')?;
    (prefix.eq_ignore_ascii_case("text") || prefix == "내용").then(|| value.trim())
}

pub(crate) fn meaning(phrase: &str) -> Line {
    Line {
        reading: Reading::Files(Files {
            words: vec![phrase.into()],
            ..Files::default()
        }),
        parts: Vec::new(),
        also: Vec::new(),
        commands: Vec::new(),
    }
}

fn local(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::*;
    let excluded = FILE_ATTRIBUTE_OFFLINE.0
        | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0
        | FILE_ATTRIBUTE_REPARSE_POINT.0;
    std::fs::symlink_metadata(path)
        .is_ok_and(|data| data.is_file() && data.file_attributes() & excluded == 0)
}

// The standalone library also handles plain text, including a match split
// between two reads. The host reader adds legacy encodings and documents.
fn plain(path: &Path, query: &str, current: &dyn Fn() -> bool) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut chunk = vec![0u8; 65536];
    let mut text = String::new();
    let mut carry = 0;
    let mut utf16 = None;
    let mut first = true;
    while current() {
        let Ok(n) = file.read(&mut chunk[carry..]) else {
            return false;
        };
        let count = n + carry;
        if count == 0 {
            return false;
        }
        if first {
            utf16 = match chunk.get(..2) {
                Some([0xff, 0xfe]) => Some(true),
                Some([0xfe, 0xff]) => Some(false),
                _ => None,
            };
            first = false;
        }
        let data = &chunk[..count];
        let read = if let Some(little) = utf16 {
            let mut units: Vec<u16> = data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&b| {
                    if little {
                        u16::from_le_bytes(b)
                    } else {
                        u16::from_be_bytes(b)
                    }
                })
                .collect();
            if n > 0
                && units
                    .last()
                    .is_some_and(|unit| matches!(unit, 0xd800..=0xdbff))
            {
                units.pop();
            }
            text.push_str(&String::from_utf16_lossy(&units).to_lowercase());
            units.len() * 2
        } else {
            if data.contains(&0) {
                return false;
            }
            let valid = match std::str::from_utf8(data) {
                Ok(valid) => valid,
                Err(e) if e.error_len().is_none() => {
                    std::str::from_utf8(&data[..e.valid_up_to()]).unwrap_or_default()
                }
                Err(_) => return false,
            };
            text.push_str(&valid.to_lowercase());
            valid.len()
        };
        if text.contains(query) {
            return true;
        }
        if n == 0 {
            return false;
        }
        let skip = text.floor_char_boundary(text.len().saturating_sub(query.len()));
        text.drain(..skip);
        chunk.copy_within(read..count, 0);
        carry = count - read;
    }
    false
}

fn wanted(index: &Index, id: usize) -> bool {
    if !index.exists(id as u32) || index.away(id) {
        return false;
    }
    match index.kind(id as u32) {
        Kind::Text
        | Kind::Code
        | Kind::Pdf
        | Kind::Word
        | Kind::Excel
        | Kind::Slides
        | Kind::Hangul
        | Kind::Table => true,
        Kind::Other => {
            // A text file need not have a known extension.
            let keys = index.name(id).keys();
            !keys.contains(&b'.')
                || !matches!(
                    keys.rsplit(|&c| c == b'.').next(),
                    Some(b"bin" | b"lib" | b"pdb" | b"obj" | b"rlib" | b"rmeta")
                )
        }
        _ => false,
    }
}

pub(crate) fn start(shared: &Arc<Shared>, id: u64, ask: &Ask, phrase: &str) {
    struct Active(Arc<Shared>, u64);
    impl Drop for Active {
        fn drop(&mut self) {
            self.0
                .contents
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take_if(|(id, _, _)| *id == self.1);
        }
    }
    let active = Active(shared.clone(), id);
    let limit = ask.limit.max(1);
    let shared = shared.clone();
    let phrase = phrase.to_owned();
    let _ = std::thread::Builder::new()
        .name("file contents".into())
        .spawn(move || {
            let _active = active;
            crate::scan::below_normal();
            let current =
                || !shared.signals.closed() && shared.newest.load(Ordering::Acquire) == id;
            let begin = Instant::now();
            let _stable = shared.shelf.keep_numbers();
            let (count, length) = shared.shelf.read(|index| (index.count(), index.len()));
            let mut result = Answer {
                id,
                line: meaning(&phrase),
                hits: Vec::new(),
                total: 0,
                kinds: Default::default(),
                took: Duration::ZERO,
                entries: count,
                signals: Arc::downgrade(&shared.signals),
            };
            let report = |result: &mut Answer| {
                if current() {
                    result.took = begin.elapsed();
                    (shared.report)(Event::Answer(Box::new(result.clone())));
                }
            };
            if phrase.is_empty() || length == 0 {
                report(&mut result);
                return;
            }
            // Avoid opening documents between consecutive keystrokes.
            std::thread::sleep(Duration::from_millis(160));
            if !current() {
                return;
            }
            let rows = Mutex::new((result, Marks::default(), Instant::now()));
            let query = phrase.to_lowercase();
            let next = AtomicUsize::new(0);
            // Personal folders before the rest of the drive. Both passes
            // work in small pieces so the keeper can continue updating names.
            let pass = length.next_multiple_of(128);
            let worker = || {
                crate::scan::below_normal();
                let mut reader = READER.get().map(|make| make());
                while current() {
                    let batch = next.fetch_add(128, Ordering::Relaxed);
                    if batch >= 2 * pass {
                        return;
                    }
                    let first = batch % pass;
                    let hits: Vec<(u32, Hit)> = shared.shelf.read(|index| {
                        (first..(first + 128).min(length).min(index.len()))
                            .filter(|&at| {
                                let parent = index.parent[at];
                                parent != crate::index::NONE
                                    && (batch < pass) == (index.distance(parent) < 5)
                                    && wanted(index, at)
                            })
                            .map(|at| (at as u32, index.hit(at as u32, 0)))
                            .collect()
                    });
                    for (entry, hit) in hits {
                        if !current() {
                            return;
                        }
                        if !local(&hit.path) {
                            continue;
                        }
                        let matches = match reader.as_mut() {
                            Some(reader) => reader.contains(&hit.path, &phrase, &current),
                            None => {
                                matches!(
                                    hit.kind,
                                    Kind::Text | Kind::Code | Kind::Other | Kind::Table
                                ) && plain(&hit.path, &query, &current)
                            }
                        };
                        if !matches || !current() {
                            continue;
                        }
                        let mut state = rows.lock().unwrap_or_else(PoisonError::into_inner);
                        let (result, found, last) = &mut *state;
                        if found.has(entry) {
                            continue;
                        }
                        found.set(entry);
                        result.total += 1;
                        result.kinds = result.kinds.with(hit.kind);
                        let at = result
                            .hits
                            .partition_point(|known| known.modified >= hit.modified);
                        if at < limit {
                            result.hits.insert(at, hit);
                            result.hits.truncate(limit);
                        }
                        if result.total == 1 || last.elapsed() >= Duration::from_millis(120) {
                            report(result);
                            *last = Instant::now();
                        }
                    }
                }
            };
            // Like Trellis, a reader may have a whole document and a renderer
            // open. This is bounded I/O, not the all-core name search.
            let readers = std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(3);
            std::thread::scope(|scope| {
                for _ in 1..readers {
                    let _ = std::thread::Builder::new().spawn_scoped(scope, worker);
                }
                worker();
            });
            report(&mut rows.into_inner().unwrap_or_else(PoisonError::into_inner).0);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_are_explicit_and_plain_text_spans_reads() {
        assert_eq!(phrase(" TeXt: Is it? "), Some("Is it?"));
        assert_eq!(phrase("내용:임의 용어"), Some("임의 용어"));
        assert_eq!(phrase(r"C:\example"), None);
        let dir = crate::testing::Folder::new("phrase");
        let path = dir.path().join("one.txt");
        let data = format!("{}온실 Fruit", "x".repeat(65535));
        std::fs::write(&path, &data).unwrap();
        assert!(plain(&path, "온실 fruit", &|| true));
        let bytes: Vec<u8> = [0xfeff]
            .into_iter()
            .chain(data.encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(&path, bytes).unwrap();
        assert!(plain(&path, "온실 fruit", &|| true));
        assert!(!plain(&path, "온실 fruit", &|| false));
    }
}
