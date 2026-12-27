//! Trellis's own files. They are read once at the start. Every later version is written by a thread of its
//! own, so a busy disk never holds up the window.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
use trellis_words::words;

type Make = Box<dyn FnOnce() -> serde_json::Result<Vec<u8>> + Send>;

enum Order {
    Write(&'static str, Make),
    /// Answers once everything before it was tried, with whether the disk has the newest version of all.
    Tell(Sender<bool>),
}

pub struct Store {
    folder: Option<PathBuf>,
    /// None when nothing can be kept.
    orders: Option<Sender<Order>>,
    /// Files that could not be read. They stay as they are.
    locked: Vec<&'static str>,
    /// What went wrong with reading, in sentences for the user.
    pub troubles: Vec<String>,
}

impl Store {
    /// The writing thread calls back when something could not be written.
    pub fn open(folder: Option<PathBuf>, failed: impl Fn(&'static str) + Send + 'static) -> Store {
        let (orders, waiting) = channel();
        let writes = folder.clone().is_some_and(|folder| {
            std::thread::Builder::new().name("store".to_owned()).spawn(move || write_orders(&folder, &waiting, failed)).is_ok()
        });
        let mut store = Store { folder, orders: Some(orders), locked: Vec::new(), troubles: Vec::new() };
        if !writes {
            store.only_read(words().read_only);
        }
        store
    }

    /// From now on nothing is written, not even a file that makes no sense is put aside.
    pub fn stop_writing(&mut self) {
        self.orders = None;
    }

    /// The same, and the sentence tells the user why.
    pub fn only_read(&mut self, why: &str) {
        self.stop_writing();
        self.troubles.push(why.to_owned());
    }

    /// None on the first start and when the file cannot be used. One that makes no sense is kept under
    /// another name. One that cannot be read now is not written either, so nothing in it gets lost.
    pub fn read<T: DeserializeOwned>(&mut self, name: &'static str) -> Option<T> {
        let folder = self.folder.as_ref()?;
        let file = folder.join(name);
        let bytes = match patiently(|| std::fs::read(&file)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound && folder.parent().is_some_and(Path::is_dir) => return None,
            Err(_) => return self.lock(name, &file),
        };
        if let Ok(value) = serde_json::from_slice(&bytes) {
            return Some(value);
        }
        self.orders.as_ref()?;
        // Another one from before may still be of use to the user.
        let names = (1..100).map(|number| match number {
            1 => file.with_extension("broken.json"),
            _ => file.with_extension(format!("broken {number}.json")),
        });
        let Some(aside) = names.into_iter().find(|aside| !aside.exists()) else {
            return self.lock(name, &file);
        };
        if patiently(|| std::fs::rename(&file, &aside)).is_err() {
            return self.lock(name, &file);
        }
        self.troubles.push((words().damaged)(&aside.to_string_lossy()));
        None
    }

    fn lock<T>(&mut self, name: &'static str, file: &Path) -> Option<T> {
        self.locked.push(name);
        self.troubles.push((words().unreadable)(&file.to_string_lossy()));
        None
    }

    /// Writes a file soon, whole or not at all.
    pub fn write<T: Serialize + Send + 'static>(&self, name: &'static str, value: T) {
        if let Some(orders) = self.orders.as_ref().filter(|_| !self.locked.contains(&name)) {
            let _ = orders.send(Order::Write(name, Box::new(move || serde_json::to_vec_pretty(&value))));
        }
    }

    /// Waits until everything is written, up to the limit. Returns false when something is not on the disk.
    pub fn flush(&self, limit: Duration) -> bool {
        let (done, wait) = channel();
        let Some(orders) = &self.orders else { return true };
        orders.send(Order::Tell(done)).is_ok() && wait.recv_timeout(limit).unwrap_or(false)
    }
}

/// Of several versions that wait only the newest is written.
fn write_orders(folder: &Path, orders: &Receiver<Order>, failed: impl Fn(&'static str)) {
    let mut missing = HashSet::new();
    while let Ok(first) = orders.recv() {
        let mut newest = BTreeMap::new();
        let mut askers = Vec::new();
        for order in std::iter::once(first).chain(orders.try_iter()) {
            match order {
                Order::Write(name, make) => {
                    newest.insert(name, make);
                }
                Order::Tell(asker) => askers.push(asker),
            }
        }
        for (name, make) in newest {
            if make().map_err(io::Error::from).and_then(|bytes| write(folder, name, &bytes)).is_err() {
                missing.insert(name);
                failed(name);
            } else {
                missing.remove(name);
            }
        }
        for asker in askers {
            let _ = asker.send(missing.is_empty());
        }
    }
}

fn write(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    // A process ID can be reused after a reboot. Never truncate or remove a
    // previous writer's interrupted save, even if it happens to have this ID.
    let pid = std::process::id();
    let mut fresh = folder.join(format!("{name}.{pid}.new"));
    let mut number = 0;
    let mut file = loop {
        match File::create_new(&fresh) {
            Ok(file) => break file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists && number < 32 => {
                number += 1;
                fresh = folder.join(format!("{name}.{pid}.{number}.new"));
            }
            Err(error) => return Err(error),
        }
    };
    // The new content has to be on the disk before it takes the place of the old one.
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let placed = written.and_then(|()| patiently(|| std::fs::rename(&fresh, folder.join(name))));
    if placed.is_err() {
        let _ = std::fs::remove_file(&fresh);
    }
    placed
}

/// Another program, such as a virus scanner, may hold a file for a moment.
fn patiently<T>(attempt: impl Fn() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..4 {
        match attempt() {
            Err(error) if error.kind() != ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(40)),
            result => return result,
        }
    }
    attempt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    const NAME: &str = "numbers.json";

    fn with_folder(name: &str, test: impl FnOnce(&Path)) {
        let folder = std::env::temp_dir().join(format!("trellis-store-{name}-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        test(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    fn open(folder: &Path) -> Store {
        Store::open(Some(folder.join("own")), |_| {})
    }

    fn flushed(store: &Store) -> bool {
        store.flush(Duration::from_secs(10))
    }

    #[test]
    fn the_newest_version_stays_and_no_other_file_is_left() {
        with_folder("newest", |folder| {
            let mut store = open(folder);
            assert_eq!(store.read::<Vec<u32>>(NAME), None);
            assert!(store.troubles.is_empty());
            (0..200u32).for_each(|number| store.write(NAME, vec![number]));
            assert!(flushed(&store));
            assert_eq!(open(folder).read::<Vec<u32>>(NAME), Some(vec![199]));
            assert_eq!(std::fs::read_dir(folder.join("own")).unwrap().count(), 1);
        });
    }

    #[test]
    fn an_interrupted_write_is_neither_loaded_nor_replaced_on_pid_reuse() {
        with_folder("interrupted", |folder| {
            let own = folder.join("own");
            std::fs::create_dir(&own).unwrap();
            let left = own.join(format!("{NAME}.{}.new", std::process::id()));
            std::fs::write(&left, "[1, 2]").unwrap();
            let mut store = open(folder);
            assert_eq!(store.read::<Vec<u32>>(NAME), None);
            store.write(NAME, vec![3u32]);
            assert!(flushed(&store));
            assert_eq!(open(folder).read::<Vec<u32>>(NAME), Some(vec![3]));
            assert_eq!(std::fs::read(&left).unwrap(), b"[1, 2]");
            std::fs::write(&left, "[4, 5, 6]").unwrap();
            assert_eq!(open(folder).read::<Vec<u32>>(NAME), Some(vec![3]));
        });
    }

    #[test]
    fn a_broken_file_is_kept_aside() {
        with_folder("broken", |folder| {
            std::fs::create_dir(folder.join("own")).unwrap();
            std::fs::write(folder.join("own").join(NAME), "[1, 2").unwrap();
            let mut store = open(folder);
            assert_eq!(store.read::<Vec<u32>>(NAME), None);
            assert_eq!(store.troubles.len(), 1);
            store.write(NAME, vec![3u32]);
            assert!(flushed(&store));
            assert_eq!(std::fs::read(folder.join("own/numbers.broken.json")).unwrap(), b"[1, 2");
            assert_eq!(open(folder).read::<Vec<u32>>(NAME), Some(vec![3]));
            // The next one takes another name.
            std::fs::write(folder.join("own").join(NAME), "[4, 5").unwrap();
            assert_eq!(open(folder).read::<Vec<u32>>(NAME), None);
            assert_eq!(std::fs::read(folder.join("own/numbers.broken.json")).unwrap(), b"[1, 2");
            assert_eq!(std::fs::read(folder.join("own/numbers.broken 2.json")).unwrap(), b"[4, 5");
        });
    }

    #[test]
    fn nobody_is_told_that_something_was_saved_when_it_was_not() {
        with_folder("failing", |folder| {
            let store = open(folder);
            // A folder has the name of the file.
            std::fs::create_dir_all(folder.join("own").join(NAME).join("inside")).unwrap();
            store.write(NAME, vec![1u32]);
            assert!(!flushed(&store));
            store.write("other.json", vec![1u32]);
            assert!(!flushed(&store));
            std::fs::remove_dir_all(folder.join("own").join(NAME)).unwrap();
            store.write(NAME, vec![2u32]);
            assert!(flushed(&store));
        });
    }

    #[test]
    fn a_second_window_reads_and_never_writes() {
        with_folder("second", |folder| {
            let first = open(folder);
            first.write(NAME, vec![1u32]);
            assert!(flushed(&first));
            let mut second = open(folder);
            second.only_read("왜 저장하지 않는지");
            assert_eq!(second.read::<Vec<u32>>(NAME), Some(vec![1]));
            assert_eq!(second.troubles.len(), 1);
            second.write(NAME, vec![2u32]);
            assert!(flushed(&second));
            assert_eq!(open(folder).read::<Vec<u32>>(NAME), Some(vec![1]));
            // It leaves a broken file where it is.
            std::fs::write(folder.join("own").join(NAME), "[1, 2").unwrap();
            assert_eq!(second.read::<Vec<u32>>(NAME), None);
            assert_eq!(std::fs::read(folder.join("own").join(NAME)).unwrap(), b"[1, 2");
        });
    }

    #[test]
    fn a_file_that_cannot_be_read_is_never_written_over() {
        with_folder("locked", |folder| {
            let file = folder.join("own").join(NAME);
            std::fs::create_dir(folder.join("own")).unwrap();
            std::fs::write(&file, "[7]").unwrap();
            let mut store = open(folder);
            let held = File::options().read(true).share_mode(0).open(&file).unwrap();
            assert_eq!(store.read::<Vec<u32>>(NAME), None);
            drop(held);
            assert_eq!(store.troubles.len(), 1);
            store.write(NAME, vec![8u32]);
            assert!(flushed(&store));
            assert_eq!(std::fs::read(&file).unwrap(), b"[7]");
        });
    }

    #[test]
    fn a_place_that_is_out_of_reach_is_no_first_start() {
        let mut store = Store::open(Some(PathBuf::from("Q:\\does not exist\\Tsuta Trellis")), |_| {});
        assert_eq!(store.read::<Vec<u32>>(NAME), None);
        assert_eq!(store.troubles.len(), 1);
        let nowhere = Store::open(None, |_| {});
        assert_eq!(nowhere.troubles.len(), 1);
        assert!(flushed(&nowhere));
    }
}
