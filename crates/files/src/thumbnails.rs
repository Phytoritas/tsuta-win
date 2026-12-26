use crate::{
    Sink,
    api::*,
    images::{Apartment, Decoder},
    preview, worker,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::OsString,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex},
};

// Keep at most two decoders active on each volume. A replacement updates the
// visible set atomically, including requests already in flight.
#[derive(Default)]
struct Queue {
    running: usize,
    pending: VecDeque<ThumbnailKey>,
    active: HashSet<ThumbnailKey>,
    wanted: HashSet<ThumbnailKey>,
}
impl Queue {
    fn update(&mut self, keys: Vec<ThumbnailKey>) {
        let old = std::mem::take(&mut self.wanted);
        self.pending.clear();
        let mut existing = VecDeque::new();
        for key in keys {
            if !self.wanted.insert(key.clone()) || self.active.contains(&key) {
                continue;
            }
            if old.contains(&key) {
                existing.push_back(key)
            } else {
                self.pending.push_back(key)
            }
        }
        self.pending.append(&mut existing);
    }
    fn take(&mut self) -> Option<ThumbnailKey> {
        let key = self.pending.pop_front()?;
        self.active.insert(key.clone());
        Some(key)
    }
    fn finish(&mut self, key: &ThumbnailKey) -> bool {
        self.active.remove(key);
        self.wanted.remove(key)
    }
}
type Queues = Arc<Mutex<HashMap<OsString, Queue>>>;
#[derive(Default)]
pub(crate) struct Thumbnails(Queues);
impl Drop for Thumbnails {
    fn drop(&mut self) {
        self.0.lock().unwrap().clear();
    }
}
impl Thumbnails {
    pub fn replace(&self, keys: Vec<ThumbnailKey>, sink: Sink, gate: Arc<crate::gate::Gate>) {
        let mut groups: HashMap<OsString, Vec<_>> = HashMap::new();
        for key in keys {
            let volume = key
                .path
                .components()
                .next()
                .map(|c| c.as_os_str().to_ascii_uppercase())
                .unwrap_or_default();
            groups.entry(volume).or_default().push(key);
        }
        let mut workers = Vec::new();
        {
            let mut all = self.0.lock().unwrap();
            for volume in groups.keys() {
                all.entry(volume.clone()).or_default();
            }
            for (volume, q) in all.iter_mut() {
                q.update(groups.remove(volume).unwrap_or_default());
                for _ in 0..q.pending.len().min(2 - q.running) {
                    q.running += 1;
                    workers.push(volume.clone());
                }
            }
        }
        for volume in workers {
            let all = self.0.clone();
            let sink = sink.clone();
            let gate = gate.clone();
            worker("thumbnails", move || drain(all, volume, sink, gate));
        }
    }
}

fn drain(all: Queues, volume: OsString, sink: Sink, gate: Arc<crate::gate::Gate>) {
    let _com = Apartment::enter();
    let mut decoder = Decoder::default();
    loop {
        let key = {
            let mut all = all.lock().unwrap();
            let Some(q) = all.get_mut(&volume) else {
                return;
            };
            let Some(key) = q.take() else {
                q.running -= 1;
                if q.running == 0 {
                    all.remove(&volume);
                }
                return;
            };

            key
        };
        let result = catch_unwind(AssertUnwindSafe(|| match gate.enter(&key.path, None) {
            Ok(lease) => preview::thumbnail(&key, &lease, &mut decoder),
            Err(_) => Thumbnail::None,
        }))
        .unwrap_or(Thumbnail::None);
        let send = {
            let mut all = all.lock().unwrap();
            let Some(q) = all.get_mut(&volume) else {
                return;
            };
            q.finish(&key)
        };
        if send {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                sink(FilesEvent::Thumbnail { key, result })
            }));
        }
    }
}

#[test]
fn latest_visible_first_and_in_flight_discarded() {
    let make = |path: &str| ThumbnailKey {
        path: path.into(),
        modified: FileTime(0),
        size: 0,
        edge: 48,
    };
    let (a, b, c, d) = (make("a"), make("b"), make("c"), make("d"));
    let mut q = Queue::default();
    q.update(vec![a.clone(), b.clone(), c.clone()]);
    assert_eq!(q.take(), Some(a.clone()));
    q.update(vec![b.clone(), d.clone(), b.clone()]);
    assert!(!q.finish(&a));
    assert_eq!(q.take(), Some(d.clone()));
    q.update(vec![b.clone(), d.clone()]);
    assert_eq!(q.take(), Some(b));
    assert!(q.take().is_none());
    assert!(q.finish(&d));
    q.update(vec![d.clone()]);
    assert_eq!(q.take(), Some(d));
}
