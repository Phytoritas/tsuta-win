//! Work for several threads whose results come back in order.
//!
//! The threads stay at most one window ahead of the reader. When the reader pauses, they stop by themselves.
use crate::engine::lock;
use std::{
    collections::{HashMap, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Condvar, Mutex},
};

/// Progress inside long pieces that the reader has not seen yet, in bytes.
const AHEAD: u64 = 16 * 1024 * 1024;

/// With tiny files, opening and closing names in one directory costs more than
/// compression. Keep several workers busy without setting up a codec per core.
pub(crate) fn threads(count: usize, bytes: u64) -> usize {
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    if bytes <= count as u64 * 16 * 1024 {
        (cores - cores / 4).min(count.div_ceil(16).max(8))
    } else {
        cores
    }
}

struct State<T> {
    claimed: usize,
    /// The piece the reader waits for. Its place is the front of `done`.
    next: usize,
    done: VecDeque<Option<T>>,
    bytes: u64,
    closed: bool,
}

pub(crate) struct Line<T> {
    count: usize,
    window: usize,
    state: Mutex<State<T>>,
    room: Condvar,
    heard: Condvar,
    ready: Condvar,
}

pub(crate) enum Event<T> {
    /// Bytes done inside pieces that are not finished yet.
    Progress(u64),
    Done(usize, T),
}

impl<T> Line<T> {
    fn claim(&self) -> Option<usize> {
        let mut state = self
            .room
            .wait_while(lock(&self.state), |s| {
                !s.closed && s.claimed < self.count && s.claimed >= s.next + self.window
            })
            .unwrap_or_else(|e| e.into_inner());
        if state.closed || state.claimed == self.count {
            return None;
        }
        state.claimed += 1;
        Some(state.claimed - 1)
    }
    fn put(&self, index: usize, result: T) {
        let mut state = lock(&self.state);
        let place = index - state.next;
        if state.done.len() <= place {
            state.done.resize_with(place + 1, || None);
        }
        state.done[place] = Some(result);
        if place == 0 {
            self.ready.notify_one();
        }
    }
    /// Reports progress inside a piece. False when nobody wants the rest.
    pub fn advance(&self, bytes: u64) -> bool {
        let mut state = self
            .heard
            .wait_while(lock(&self.state), |s| !s.closed && s.bytes > AHEAD)
            .unwrap_or_else(|e| e.into_inner());
        state.bytes += bytes;
        self.ready.notify_one();
        !state.closed
    }
    fn take(&self) -> Option<Event<T>> {
        let mut state = lock(&self.state);
        loop {
            if state.bytes > 0 {
                let bytes = std::mem::take(&mut state.bytes);
                self.heard.notify_all();
                return Some(Event::Progress(bytes));
            }
            if state.next == self.count {
                return None;
            }
            if let Some(Some(_)) = state.done.front() {
                let result = state.done.pop_front().flatten()?;
                state.next += 1;
                let index = state.next - 1;
                if state.next == self.count {
                    self.room.notify_all();
                } else {
                    self.room.notify_one();
                }
                return Some(Event::Done(index, result));
            }
            state = self.ready.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Lets the threads go, also when the reader panics.
struct Close<'a, T>(&'a Line<T>);
impl<T> Drop for Close<'_, T> {
    fn drop(&mut self) {
        lock(&self.0.state).closed = true;
        self.0.room.notify_all();
        self.0.heard.notify_all();
    }
}

/// An order in which neighbours belong to different folders. Windows lets only one thread at a time add names
/// to a folder. Files move by a few thousand places at most, so reading stays near the order of the source.
pub(crate) fn spread<K: Eq + std::hash::Hash>(
    folders: impl Iterator<Item = K> + Clone,
) -> Vec<usize> {
    const REACH: usize = 4096;
    let mut check = folders.clone();
    if let Some(first) = check.next()
        && check.all(|folder| folder == first)
    {
        return (0..folders.count()).collect();
    }
    let mut filled = HashMap::new();
    let mut order = folders
        .enumerate()
        .map(|(index, folder)| {
            let place = filled.entry((index / REACH, folder)).or_insert(0usize);
            *place += 1;
            (index / REACH, *place, index)
        })
        .collect::<Vec<_>>();
    order.sort_unstable();
    order.into_iter().map(|(.., index)| index).collect()
}

/// How many pieces there are, and how many are in work at the same time.
#[derive(Clone, Copy)]
pub(crate) struct Size {
    pub count: usize,
    pub threads: usize,
    pub window: usize,
}

/// `start` runs once on every busy thread. `lost` stands in for a piece whose work panicked. The reader returns
/// false to stop. Everything has ended when this returns.
pub(crate) fn run<T: Send, C>(
    size: Size,
    start: impl Fn() -> C + Sync,
    work: impl Fn(&mut C, usize, &Line<T>) -> T + Sync,
    lost: impl Fn(usize) -> T + Sync,
    mut read: impl FnMut(Event<T>) -> bool,
) {
    let line = Line {
        count: size.count,
        window: size.window,
        state: Mutex::new(State {
            claimed: 0,
            next: 0,
            done: VecDeque::new(),
            bytes: 0,
            closed: false,
        }),
        room: Condvar::new(),
        heard: Condvar::new(),
        ready: Condvar::new(),
    };
    let labour = || {
        let mut context = None;
        while let Some(index) = line.claim() {
            let result = catch_unwind(AssertUnwindSafe(|| {
                work(context.get_or_insert_with(&start), index, &line)
            }))
            .unwrap_or_else(|_| lost(index));
            line.put(index, result);
        }
    };
    std::thread::scope(|scope| {
        let _close = Close(&line);
        let threads = (0..size.threads.min(size.count))
            .take_while(|_| lock(&line.state).claimed < size.count)
            .filter(|_| {
                std::thread::Builder::new()
                    .name("trellis-line".into())
                    .spawn_scoped(scope, labour)
                    .is_ok()
            })
            .count();
        if threads == 0 {
            for index in 0..size.count {
                if !read(Event::Done(index, lost(index))) {
                    break;
                }
            }
            return;
        }
        while let Some(event) = line.take() {
            if !read(event) {
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    const fn size(count: usize, threads: usize, window: usize) -> Size {
        Size {
            count,
            threads,
            window,
        }
    }

    #[test]
    fn spreading_keeps_every_piece_and_separates_a_folder() {
        assert_eq!(spread(["one"; 4].into_iter()), [0, 1, 2, 3]);
        assert_eq!(
            spread(["a", "a", "a", "b", "b", "c"].into_iter()),
            [0, 3, 5, 1, 4, 2]
        );
        let mut order = spread((0..10_000).map(|i| i / 100));
        assert!(order[..4096].iter().all(|index| *index < 4096));
        order.sort_unstable();
        assert!(order.into_iter().eq(0..10_000));
    }

    #[test]
    fn results_keep_their_order_and_a_lost_piece_does_not_stop_the_rest() {
        let mut seen = Vec::new();
        run(
            size(500, 8, 20),
            || (),
            |_, index, _| {
                assert_ne!(index, 77, "expected by this test");
                std::thread::sleep(Duration::from_micros((index % 7) as u64 * 40));
                index as i64
            },
            |_| -1,
            |event| {
                if let Event::Done(index, value) = event {
                    seen.push((index, value));
                }
                true
            },
        );
        let expected = (0..500).map(|i| (i, if i == 77 { -1 } else { i as i64 }));
        assert!(seen.into_iter().eq(expected));
    }

    #[test]
    fn a_reader_that_stops_ends_threads_inside_long_pieces() {
        let begun = AtomicUsize::new(0);
        let mut events = 0;
        run(
            size(1000, 4, 10),
            || (),
            |_, _, line| {
                begun.fetch_add(1, Ordering::Relaxed);
                while line.advance(1024 * 1024) {}
            },
            |_| (),
            |_| {
                events += 1;
                events < 5
            },
        );
        assert!(begun.load(Ordering::Relaxed) <= 4);
    }

    #[test]
    fn threads_stay_inside_the_window_while_the_reader_rests() {
        let begun = AtomicUsize::new(0);
        run(
            size(200, 8, 16),
            || (),
            |_, _, _| begun.fetch_add(1, Ordering::Relaxed),
            |_| 0,
            |event| {
                if let Event::Done(20, _) = event {
                    std::thread::sleep(Duration::from_millis(80));
                    assert!(begun.load(Ordering::Relaxed) <= 21 + 16);
                }
                true
            },
        );
        assert_eq!(begun.load(Ordering::Relaxed), 200);
    }
}
