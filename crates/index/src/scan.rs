//! Reads folders on a few threads of low priority.

use crate::{
    disk::{self, Buffer, Contents, join, path_buf},
    folders::Plan,
    index::{Wide, starts_with_path},
    journal::{self, Mark, Trail},
    source::{Delivery, Desk},
};
use std::sync::{Condvar, Mutex, PoisonError, atomic::Ordering};
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY,
    THREAD_PRIORITY_BELOW_NORMAL,
};

pub(crate) struct Failure {
    pub path: Wide,
    pub denied: bool,
}

impl Failure {
    pub fn new(path: Wide, error: &windows::core::Error) -> Self {
        Self {
            path,
            denied: error.code() == windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult(),
        }
    }
}

/// What is to be read.
#[derive(Default)]
pub(crate) struct Job {
    /// Folders with everything below them.
    pub whole: Vec<Wide>,
    /// Drives where only the changes after a mark are of interest.
    pub since: Vec<Mark>,
    /// What the journal told while an earlier scan ran.
    pub trails: Vec<Trail>,
    /// Roots already gone before a scan began.
    pub gone: Vec<Wide>,
    /// Journal positions taken before the first directory was read.
    pub first: Vec<Mark>,
}

/// Adds a folder, unless one around it is there already.
pub(crate) fn want(plan: &Plan, folders: &mut Vec<Wide>, path: Wide) {
    // A walk deliberately skips every nested root, even if its path is below ours.
    let root = plan.root_of(&path);
    if !folders
        .iter()
        .any(|known| starts_with_path(&path, known) && plan.root_of(known) == root)
    {
        folders.retain(|known| !starts_with_path(known, &path) || plan.root_of(known) != root);
        folders.push(path);
    }
}

fn set_priority(priority: THREAD_PRIORITY) {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), priority);
    }
}

pub(crate) fn below_normal() {
    set_priority(THREAD_PRIORITY_BELOW_NORMAL);
}

/// On a dedicated worker only. Also yield disk bandwidth to foreground apps.
pub(crate) fn background() {
    if unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_err() {
        below_normal();
    }
}

/// The drive reader and the ordinary fallback share the same concurrency cap.
pub(crate) fn readers() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    (cores / 4).clamp(1, 2)
}

impl Job {
    pub fn is_empty(&self) -> bool {
        self.whole.is_empty() && self.since.is_empty() && self.gone.is_empty()
    }

    pub fn run(mut self, plan: &Plan, desk: &Desk) -> Vec<Failure> {
        let mut retry = Vec::new();
        background();
        let mut whole = self.whole;
        let mut touched = Vec::new();
        for mark in &self.since {
            let wanted = |path: &[u16]| {
                plan.holds(path) || plan.roots.iter().any(|root| starts_with_path(root, path))
            };
            let known = self.trails.iter().position(|trail| trail.reaches(mark));
            let trail = match known {
                Some(at) => self.trails.swap_remove(at),
                None => Trail::new(mark),
            };
            let Some(changes) = trail.finish(&|| !desk.signals.yield_to_input(), &wanted) else {
                let drive =
                    |root: &&Wide| journal::drive_of(root).is_some_and(|drive| drive == mark.drive);
                for root in plan.roots.iter().filter(drive) {
                    // Roots inside of others are left out there, so each is read by itself.
                    if !whole.contains(root) {
                        whole.push(root.clone());
                    }
                }
                continue;
            };
            touched.extend(changes.touched);
            // A link can stand where a folder was. What that held is gone with it, and
            // the look at the folder around it brings the link itself.
            for link in changes.links.iter().filter(|link| plan.holds(link)) {
                desk.deliver(Delivery::Gone(path_buf(link)));
            }
            for folder in changes.arrived {
                // Each root is read by itself, also one that came with a folder around it.
                for root in plan
                    .roots
                    .iter()
                    .filter(|root| starts_with_path(root, &folder))
                {
                    if !whole.contains(root) {
                        whole.push(root.clone());
                    }
                }
                // A containing tree never includes a nested root. Neither can
                // replace the other when a folder arrived while we were away.
                if plan.holds(&folder) && !plan.is_root(&folder) {
                    want(plan, &mut whole, folder);
                }
            }
        }
        // A journal fallback can request even an unavailable root. It must
        // stay gone, rather than become a kept, unreadable directory.
        if !self.gone.is_empty() {
            let available = |path: &Wide| {
                plan.root_of(path)
                    .is_none_or(|root| !self.gone.contains(&plan.roots[root]))
            };
            touched.retain(available);
            whole.retain(available);
        }
        // A resumed pass must stay open through both journal replay and the remaining trees.
        let paths = whole
            .iter()
            .chain(&self.gone)
            .map(|path| path_buf(path))
            .collect();
        if desk.closed() || !desk.deliver(Delivery::Begin(paths)) {
            return retry;
        }
        let mut buffer = Buffer::new();
        for folder in touched.iter().filter(|folder| plan.holds(folder)) {
            if !desk.signals.yield_to_input() {
                return retry;
            }
            if whole.iter().any(|known| {
                starts_with_path(folder, known) && plan.root_of(known) == plan.root_of(folder)
            }) {
                continue;
            }
            match read_one(plan, desk, folder, &mut buffer) {
                Ok((delivery, _)) => {
                    desk.deliver(match delivery {
                        Delivery::Folder(path, listing) => Delivery::Look(path, listing),
                        other => other,
                    });
                }
                Err(error) => {
                    let failure = Failure::new(folder.clone(), &error);
                    if plan.profiles.is_some() && failure.denied {
                        desk.deliver(Delivery::Shut(path_buf(folder)));
                    }
                    retry.push(failure);
                }
            }
        }
        if plan.profiles.is_some() {
            // The ordinary walk also covers drives without an MFT.
            let mut covered = Vec::new();
            for root in whole
                .iter()
                .filter(|root| matches!(root.as_slice(), [_, 58, 92]))
            {
                if !desk.can_scan() {
                    return retry;
                }
                let mut missed = Vec::new();
                if crate::tables::read(plan, desk, root, &mut missed).is_ok() {
                    covered.push(root.clone());
                    retry.extend(missed);
                }
            }
            whole.retain(|root| {
                !covered.iter().any(|drive| starts_with_path(root, drive))
                    || !journal::is_direct(root)
            });
        }
        if !whole.is_empty() {
            read_whole(plan, desk, whole, &self.first, &mut retry);
        }
        retry
    }
}

/// Folders still to be read, and how many threads are reading one that may add more.
type Queue = Mutex<(Vec<Wide>, usize)>;

fn read_whole(
    plan: &Plan,
    desk: &Desk,
    mut folders: Vec<Wide>,
    first: &[Mark],
    retry: &mut Vec<Failure>,
) {
    let threads = readers();
    let mut complete = 0u64;
    if !first.is_empty() && plan.roots.len() <= 64 {
        for (number, root) in plan.roots.iter().enumerate() {
            if folders.contains(root)
                && journal::is_direct(root)
                && journal::drive_of(root)
                    .is_some_and(|drive| journal::mark_for(first, &drive).is_some())
            {
                complete |= 1 << number;
            }
        }
    }
    let missed = Mutex::new(Vec::new());
    // They are taken from the end, and the roots people work in are named first.
    folders.reverse();
    let queue: Queue = Mutex::new((folders, 0));
    let more = Condvar::new();
    std::thread::scope(|scope| {
        // The job already has a dedicated thread. A second reader helps at
        // first, then leaves long first scans to one background reader.
        let until = desk
            .signals
            .building
            .load(Ordering::Acquire)
            .then(|| Instant::now() + Duration::from_secs(20));
        if threads > 1 {
            let thread = std::thread::Builder::new().stack_size(1 << 18);
            let (queue, more, missed) = (&queue, &more, &missed);
            let _ = thread.spawn_scoped(scope, move || {
                background();
                read_queue(plan, desk, queue, more, missed, until);
            });
        }
        read_queue(plan, desk, &queue, &more, &missed, None);
    });
    let (unread, busy) = queue.into_inner().unwrap_or_else(PoisonError::into_inner);
    if busy != 0 {
        return;
    }
    retry.extend(missed.into_inner().unwrap_or_else(PoisonError::into_inner));
    retry.extend(unread.into_iter().map(|path| Failure {
        path,
        denied: false,
    }));
    if complete != 0 && desk.closed() {
        // Only complete roots may use the journal. A partly read tree starts again,
        // as do roots on redirected paths and drives without a usable journal.
        for failed in retry {
            let Some(number) = plan.root_of(&failed.path) else {
                return;
            };
            complete &= !(1 << number);
        }
        if complete != 0 {
            let mut partial = journal::PARTIAL.to_vec();
            partial.extend(journal::write(plan.number(), !complete, first));
            desk.deliver(Delivery::Bookmark(partial));
        }
    }
}

fn read_queue(
    plan: &Plan,
    desk: &Desk,
    queue: &Queue,
    more: &Condvar,
    missed: &Mutex<Vec<Failure>>,
    until: Option<Instant>,
) {
    let mut buffer = Buffer::new();
    loop {
        let folder = {
            let mut waiting = queue.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if desk.closed() || until.is_some_and(|end| Instant::now() >= end) {
                    more.notify_all();
                    return;
                }
                if let Some(folder) = waiting.0.pop() {
                    waiting.1 += 1;
                    break folder;
                }
                if waiting.1 == 0 {
                    more.notify_all();
                    return;
                }
                waiting = more.wait(waiting).unwrap_or_else(PoisonError::into_inner);
            }
        };
        // A waiter may have been asleep when a panel opened. Keep the path in
        // the unfinished queue if shutdown arrives while it is paused.
        if !desk.signals.yield_to_input() {
            let mut waiting = queue.lock().unwrap_or_else(PoisonError::into_inner);
            waiting.0.push(folder);
            waiting.1 -= 1;
            more.notify_all();
            return;
        }
        // If a reader unwinds, its peers must not wait forever for the
        // directory counted as busy. Keep its subtree and try again later.
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            read_one(plan, desk, &folder, &mut buffer)
        }));
        let (delivery, mut next) = match read {
            Ok(Ok(done)) => done,
            failed => {
                let failure = match failed {
                    Ok(Err(error)) => Failure::new(folder, &error),
                    _ => Failure {
                        path: folder,
                        denied: true,
                    },
                };
                // A transient error keeps the last good listing, but not
                // after we lose permission to list a drive directory.
                let delivery = if plan.profiles.is_some() && failure.denied {
                    Delivery::Shut(path_buf(&failure.path))
                } else {
                    Delivery::Unreadable(path_buf(&failure.path))
                };
                missed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(failure);
                (delivery, Vec::new())
            }
        };
        desk.deliver(delivery);
        let mut waiting = queue.lock().unwrap_or_else(PoisonError::into_inner);
        waiting.1 -= 1;
        waiting.0.append(&mut next);
        more.notify_all();
    }
}

/// Reads one folder and names those below it.
fn read_one(
    plan: &Plan,
    desk: &Desk,
    folder: &[u16],
    buffer: &mut Buffer,
) -> windows::core::Result<(Delivery, Vec<Wide>)> {
    let path = path_buf(folder);
    if plan.profiles.is_some() {
        if !plan.holds(folder) {
            return Ok((Delivery::Shut(path), Vec::new()));
        }
        let handle = disk::open_folder(
            folder,
            windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
        )?;
        if !journal::real_path(&handle).is_some_and(|real| crate::index::same_path(&real, folder)) {
            return Ok((Delivery::Shut(path), Vec::new()));
        }
        let mut children = Vec::new();
        let listing = disk::all(plan, desk, folder, &handle, buffer, |path| {
            children.push(path)
        })?;
        return Ok((Delivery::Folder(path, listing), children));
    }
    let elsewhere = |name: &[u16]| plan.is_root(&join(folder, name));
    Ok(
        match disk::list(
            desk,
            folder,
            &plan.rules,
            elsewhere,
            buffer,
            plan.is_root(folder),
        )? {
            Contents::Kept(listing, below) => (
                Delivery::Folder(path, listing),
                below.iter().map(|name| join(folder, name)).collect(),
            ),
            Contents::Shut => (Delivery::Shut(path), Vec::new()),
        },
    )
}
