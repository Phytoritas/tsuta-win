//! Share subtrees rather than hives. Even a search confined to one hive uses all cores.
use super::{key::Path, value::hex};
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub struct Hit {
    pub key: Arc<Path>,
    pub name: Option<String>,
    pub text: String,
}

#[derive(Default)]
pub struct Count {
    pub keys: usize,
    pub denied: usize,
}

#[derive(Default)]
struct Queue {
    waiting: Vec<Path>,
    running: usize,
}

// Search the displayed byte stream without expanding a whole binary value to a string.
struct HexFilter {
    text: Vec<u8>,
    back: Vec<usize>,
}
impl HexFilter {
    fn new(query: &str) -> Option<Self> {
        if query.is_empty() || !query.bytes().all(|b| b == b' ' || b.is_ascii_hexdigit()) {
            return None;
        }
        let text = query.to_ascii_uppercase().into_bytes();
        let mut back = vec![0; text.len()];
        for i in 1..text.len() {
            let mut prefix = back[i - 1];
            while prefix > 0 && text[prefix] != text[i] {
                prefix = back[prefix - 1];
            }
            back[i] = prefix + usize::from(text[prefix] == text[i]);
        }
        Some(Self { text, back })
    }

    fn offset(&self, bytes: &[u8]) -> Option<usize> {
        const DIGITS: &[u8] = b"0123456789ABCDEF";
        let mut prefix = 0;
        for (i, &b) in bytes.iter().enumerate() {
            let group = [DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 15)], b' '];
            let length = if i + 1 == bytes.len() { 2 } else { 3 };
            for (j, &ch) in group[..length].iter().enumerate() {
                while prefix > 0 && self.text[prefix] != ch {
                    prefix = self.back[prefix - 1];
                }
                prefix += usize::from(self.text[prefix] == ch);
                if prefix == self.text.len() {
                    return Some((i * 3 + j + 1 - prefix) / 3);
                }
            }
        }
        None
    }
}

pub fn search(
    roots: Vec<Path>,
    query: &str,
    width: usize,
    cancel: &AtomicBool,
    report: impl Fn(Vec<Hit>) -> bool + Sync,
) -> Count {
    let queue = Mutex::new(Queue { waiting: roots, ..Default::default() });
    let ready = Condvar::new();
    let literal = regex::RegexBuilder::new(&regex::escape(query)).case_insensitive(true).build().ok();
    let needle = query.to_lowercase();
    let binary = HexFilter::new(query);
    let width = width.max(query.len()).max(1);
    let workers = thread::available_parallelism().map_or(1, usize::from);
    let worker = || {
        let literal = literal.clone();
        let matches =
            |text: &str| literal.as_ref().map_or_else(|| text.to_lowercase().contains(&needle), |pattern| pattern.is_match(text));
        let mut result = Count::default();
        let mut batch = Vec::new();
        let mut last = None;
        loop {
            let key = {
                let mut q = queue.lock().unwrap();
                while q.waiting.is_empty() && q.running > 0 && !cancel.load(Ordering::Relaxed) {
                    q = ready.wait(q).unwrap();
                }
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Some(next) = q.waiting.pop() else { break };
                q.running += 1;
                next
            };
            result.keys += 1;
            let mut shared = None;
            let mut path = || Arc::clone(shared.get_or_insert_with(|| Arc::new(key.clone())));
            if matches(key.name()) {
                batch.push(Hit { key: path(), name: None, text: String::new() });
            }
            let mut children = Vec::new();
            match key.list() {
                Ok(contents) => {
                    children.extend(contents.children.iter().filter_map(|n| key.child(n).ok()));
                    for (name, value) in contents.values {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let name_matches = matches(&name);
                        let text = if matches!(value.kind, 1 | 2 | 7) || value.number().is_some() {
                            let mut text = value.display();
                            let start = if name_matches {
                                0
                            } else if let Some(pattern) = &literal {
                                let Some(found) = pattern.find(&text) else { continue };
                                found.start()
                            } else if matches(&text) {
                                0
                            } else {
                                continue;
                            };
                            if text.len() > width {
                                let mut preview = String::new();
                                if start > 0 {
                                    preview.push('…');
                                }
                                preview.push_str(&text[start..text.floor_char_boundary((start + width).min(text.len()))]);
                                text = preview;
                            }
                            text
                        } else {
                            let offset = if name_matches {
                                0
                            } else {
                                let Some(offset) = binary.as_ref().and_then(|b| b.offset(&value.bytes)) else { continue };
                                offset
                            };
                            let mut text = hex(&value.bytes[offset..(offset + width).min(value.bytes.len())]);
                            if offset > 0 {
                                text.insert(0, '…');
                            }
                            text
                        };
                        batch.push(Hit { key: path(), name: Some(name), text });
                    }
                }
                Err(_) => result.denied += 1,
            }
            {
                let mut q = queue.lock().unwrap();
                q.running -= 1;
                let wake = q.waiting.is_empty() && (!children.is_empty() || q.running == 0);
                q.waiting.extend(children);
                if wake {
                    ready.notify_all();
                }
            }
            if !batch.is_empty() && (batch.len() >= 128 || last.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(50)))
            {
                if !report(std::mem::take(&mut batch)) {
                    cancel.store(true, Ordering::Relaxed);
                }
                last = Some(Instant::now());
            }
        }
        ready.notify_all();
        if !batch.is_empty() && !cancel.load(Ordering::Relaxed) {
            report(batch);
        }
        result
    };
    thread::scope(|s| {
        let joins: Vec<_> = (1..workers).filter_map(|_| thread::Builder::new().spawn_scoped(s, worker).ok()).collect();
        let mut total = worker();
        for handle in joins {
            let count = handle.join().unwrap();
            total.keys += count.keys;
            total.denied += count.denied;
        }
        total
    })
}

#[test]
fn streaming_hex_matches_the_display_even_between_nibbles() {
    for bytes in [vec![0xab, 0xab, 0xac, 0xa5], vec![0xff; 44], Vec::new()] {
        let rendered = hex(&bytes);
        for q in ["b a", "AB AB AC", "AB AB AB", "FF FF", "F FF FF", "5 ", "a5", " ", "5"] {
            let filter = HexFilter::new(q).unwrap();
            assert_eq!(filter.offset(&bytes), rendered.find(&q.to_ascii_uppercase()).map(|i| i / 3));
        }
    }
}
