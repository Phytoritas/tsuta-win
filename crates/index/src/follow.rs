//! Follows the changes in chosen folders.

use crate::{
    disk::{self, Buffer, join, path_buf},
    folders::Plan,
    index::{Wide, same_path, starts_with_path},
    journal::{self, Mark, Trail},
    owed::Owed,
    scan::{Failure, Job, want},
    source::{Delivery, Desk},
    watch::{self, Change, FIRST_KEY, Leave, Port, Reach, Returns, Wake, Watch},
};
use std::{
    collections::{HashMap, VecDeque, hash_map::Entry},
    sync::{Arc, atomic::Ordering},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::Win32::Storage::FileSystem::{
    FILE_ACTION_ADDED, FILE_ACTION_MODIFIED, FILE_ACTION_RENAMED_NEW_NAME,
    FILE_ACTION_RENAMED_OLD_NAME,
};

/// Changes are gathered this long, so that one save is one update.
const SOON: Duration = Duration::from_millis(250);
/// A file that is only written to is less urgent.
const LATER: Duration = Duration::from_millis(1500);
/// While changes keep coming, they are passed on at least this often.
const LONGEST: Duration = Duration::from_secs(2);
/// A change is reported within this time.
const SETTLED: Duration = Duration::from_millis(400);
/// While scan follows scan, the rest between them doubles up to this. One that comes alone never waits.
const REST: Duration = Duration::from_secs(4);
/// While a scan runs, the journal is read this often, before it forgets.
const TRAIL: Duration = Duration::from_secs(60);
/// More single changes than this are cheaper to read as a whole.
const MANY: usize = 20_000;
/// Cap the UTF-16 buffers too. A long prefix is repeated in every absolute path.
const UNITS: usize = 2 * 1024 * 1024;
/// More watches than this are not worth keeping changes of skipped folders away.
const WATCHES: usize = 64;

/// After 250 + 500 + 1000 + 2000 + 4000 ms, finish with a reminder.
const LAST_TRY: Duration = Duration::from_secs(4);
#[cfg(not(test))]
const AGAIN: Duration = Duration::from_secs(300);
#[cfg(test)]
const AGAIN: Duration = Duration::from_secs(2);

/// Post even when a scan unwinds. Otherwise nobody would join the failed thread.
struct Done(Port);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.done();
    }
}

/// A new entry always needs its contents checked, even after a later write.
/// Return the number of UTF-16 units actually kept, not the size of the event.
fn remember(paths: &mut HashMap<Wide, bool>, path: Wide, added: bool) -> usize {
    match paths.entry(path) {
        Entry::Occupied(mut known) => {
            *known.get_mut() |= added;
            0
        }
        Entry::Vacant(new) => {
            let units = new.key().capacity();
            new.insert(added);
            units
        }
    }
}

/// Changes that wait to be passed on.
#[derive(Default)]
struct Gathered {
    /// Whether the entry came newly to its place.
    touched: HashMap<Wide, bool>,
    renamed: Vec<(Wide, Wide)>,
    old_name: Option<(usize, Wide)>,
    units: usize,
    first: Option<Instant>,
    due: Option<Instant>,
}

impl Gathered {
    fn touch(&mut self, path: Wide, added: bool) {
        self.units += remember(&mut self.touched, path, added);
    }

    fn add(&mut self, key: usize, change: Change) {
        // A hot log often accounts for a whole batch. Comparing a handful
        // of names directly avoids rehashing the absolute path on every write.
        if change.action == FILE_ACTION_MODIFIED
            && self.touched.len() <= 4
            && self.touched.keys().any(|path| path == &change.path)
        {
            self.old_name = None;
            return;
        }
        let previous = self.old_name.take();
        match change.action {
            FILE_ACTION_RENAMED_OLD_NAME => {
                self.touch(change.path.clone(), false);
                self.old_name = Some((key, change.path));
            }
            FILE_ACTION_RENAMED_NEW_NAME => {
                if let Some((source, old)) = previous
                    && source == key
                {
                    self.rename(old, &change.path);
                }
                self.touch(change.path, true);
            }
            _ => self.touch(change.path, change.action == FILE_ACTION_ADDED),
        }
    }

    fn rename(&mut self, old: Wide, new: &[u16]) {
        // Keep the first round trip: it may have displaced an existing entry.
        // Repeating that same trip cannot move anything else. Both paths still
        // get their final check on disk after the ordered renames.
        if let [.., first, back, last] = self.renamed.as_slice()
            && first == last
            && back.0 == old
            && back.1 == new
            && first.0 == new
            && first.1 == old
        {
            self.units -= last.0.capacity() + last.1.capacity();
            self.renamed.pop();
            return;
        }
        let new = new.to_vec();
        self.units += old.capacity() + new.capacity();
        self.renamed.push((old, new));
    }

    fn full(&self) -> bool {
        self.touched.len() + self.renamed.len() > MANY || self.units > UNITS
    }

    fn is_empty(&self) -> bool {
        self.touched.is_empty() && self.renamed.is_empty()
    }

    fn wait(&mut self, time: Duration) {
        let now = Instant::now();
        let last = *self.first.get_or_insert(now) + LONGEST;
        let due = (now + time).min(last);
        // Something urgent is not put off by something that can wait.
        let keep = time > SOON && self.due.is_some_and(|known| known < due);
        if !keep {
            self.due = Some(due);
        }
    }
}

/// Stands for a root in a bookmark. Sharing a bit only means that more is read than needed.
fn bit(number: usize) -> u64 {
    1 << (number % 64)
}

fn parent_of(root: &[u16]) -> &[u16] {
    let end = root.iter().rposition(|&unit| unit == 92).unwrap_or(0);
    // C: alone is not the root of the drive.
    &root[..if end == 2 { 3 } else { end }]
}

pub(crate) struct Follower {
    plan: Arc<Plan>,
    desk: Desk,
    port: Port,
    next_key: usize,
    watches: HashMap<usize, Watch>,
    /// By the number of the root.
    leaves: HashMap<usize, Leave>,
    /// Roots that cannot be read at the moment.
    lost: Vec<usize>,
    /// Roots whose entries are still to be removed.
    forget: Vec<usize>,
    /// Whether the index may hold entries of a root, by the number of the root.
    known: Vec<bool>,
    wanted: Job,
    gathered: Gathered,
    scan: Option<JoinHandle<Vec<Failure>>>,
    /// No new scan before.
    rest: Instant,
    pause: Duration,
    /// Start of coverage by a drive replay or the initial pass. For
    /// overflows only, never by itself a safe, saved bookmark.
    scanning_from: Vec<Mark>,
    /// What the journal told since those positions, as long as a scan runs.
    trails: Vec<Trail>,
    trail_at: Instant,
    /// A failed listing is still owed, even without another change notification.
    retries: HashMap<Wide, bool>,
    retry_units: usize,
    retry_at: Option<Instant>,
    delay: Duration,
    owed: Owed,
    later: Option<Instant>,
    checking: bool,
    /// What the last run still owed is looked at before anything is called finished.
    owing: bool,
    changed: bool,
    around_missing: bool,
    unfinished: bool,
    /// Drives of the roots.
    drives: Vec<Wide>,
    /// A bit for each root that was missing at the end of the last run, so the index lacks it.
    was_lost: u64,
    /// Everything up to these marks was delivered.
    safe: Vec<Mark>,
    /// Marks from the last rounds that are not safe yet.
    recent: VecDeque<(Instant, Vec<Mark>)>,
    /// Everything up to these marks was looked at, and what is left of it is wanted.
    looked: Option<Vec<Mark>>,
    /// The same for what the running scan was given.
    covered: Option<Vec<Mark>>,
    /// Whether the roots have had their first look.
    begun: bool,
}

impl Follower {
    pub fn new(plan: Plan, desk: Desk, port: Port) -> Follower {
        let mut drives: Vec<Wide> = Vec::new();
        for drive in plan.roots.iter().filter_map(|root| journal::drive_of(root)) {
            if !drives.contains(&drive) {
                drives.push(drive);
            }
        }
        let (was_lost, safe, owed) = desk
            .bookmark()
            .filter(|_| !desk.is_fresh())
            .and_then(|bytes| {
                Owed::read(&plan, bytes.strip_prefix(journal::PARTIAL).unwrap_or(bytes))
            })
            .unwrap_or_default();
        Follower {
            known: vec![true; plan.roots.len()],
            plan: Arc::new(plan),
            desk,
            port,
            next_key: FIRST_KEY,
            watches: HashMap::new(),
            leaves: HashMap::new(),
            lost: Vec::new(),
            forget: Vec::new(),
            wanted: Job::default(),
            gathered: Gathered::default(),
            scan: None,
            rest: Instant::now(),
            pause: Duration::ZERO,
            scanning_from: Vec::new(),
            trails: Vec::new(),
            trail_at: Instant::now(),
            retries: HashMap::new(),
            retry_units: 0,
            retry_at: None,
            delay: SOON,
            later: None,
            owing: !owed.is_empty(),
            owed,
            checking: false,
            changed: false,
            around_missing: false,
            unfinished: true,
            drives,
            was_lost,
            safe,
            recent: VecDeque::new(),
            looked: None,
            covered: None,
            begun: false,
        }
    }

    pub fn follow(&mut self) {
        crate::scan::below_normal();
        let _returns = Returns::new(&self.port);
        let marks = self.marks();
        if self.desk.is_fresh() {
            self.wanted.first = marks.clone();
        }
        self.recent.push_back((Instant::now(), marks.clone()));
        for root in 0..self.plan.roots.len() {
            if !self.desk.can_scan() {
                return;
            }
            self.begin(root);
        }
        // begin() has scheduled every available root from its saved position
        // or in full. A notification lost after this point can be replayed
        // from the start of this pass, even when the saved journal expired.
        self.scanning_from = marks.clone();
        self.begun = true;
        if !self.desk.is_fresh() {
            self.looked = Some(marks.clone());
        }
        self.watch_around();
        loop {
            self.start_scan();
            let wait = if self.scan.is_some() {
                (!self.trails.is_empty())
                    .then(|| self.trail_at.saturating_duration_since(Instant::now()))
            } else if self.unfinished && self.is_level() {
                // A quiet write can leave a watch unarmed. Windows may
                // already have a rename waiting for the next listen.
                self.listen();
                if !self.is_level() {
                    continue;
                }
                Some(Duration::ZERO)
            } else {
                self.gathered
                    .due
                    .into_iter()
                    .chain(self.retry_at)
                    .chain((!self.wanted.is_empty()).then_some(self.rest))
                    .chain(self.later.filter(|_| !self.unfinished && self.is_level()))
                    .min()
                    .map(|due| due.saturating_duration_since(Instant::now()))
            };
            let wake = self.port.wait(wait);
            let idle = wake == Wake::Nothing && self.unfinished && self.is_level();
            if idle && !self.desk.closed() && std::mem::take(&mut self.owing) {
                self.check_owed();
            } else if idle && !self.desk.closed() {
                self.unfinished = false;
                self.delay = SOON;
                self.checking = false;
                if self.changed {
                    let safe = if self.safe.is_empty() {
                        marks.clone()
                    } else {
                        self.safe.clone()
                    };
                    self.leave_bookmark(safe);
                }
                self.desk
                    .signals
                    .deferred
                    .store(self.owed.len(), Ordering::Release);
                self.desk.deliver(Delivery::End);
            }
            self.handle(wake);
            if self.desk.closed() {
                self.settle();
                break;
            }
            // Changes seen during a scan wait for its end, or an old listing could undo them.
            if self.scan.is_none() {
                if self.retry_at.is_some_and(|due| due <= Instant::now()) {
                    self.retry_at = None;
                    self.delay *= 2;
                    self.retry_units = 0;
                    for (path, added) in std::mem::take(&mut self.retries) {
                        self.revisit(path, added);
                    }
                    self.gathered.due = Some(Instant::now());
                }
                if !self.unfinished
                    && self.is_level()
                    && self.later.is_some_and(|due| due <= Instant::now())
                {
                    self.check_owed();
                }
                if self.gathered.due.is_some_and(|due| due <= Instant::now()) {
                    self.pass_on();
                }
            } else if self.trail_at <= Instant::now() {
                let desk = &self.desk;
                self.trails
                    .retain_mut(|trail| trail.read_on(&|| desk.closed()).is_some());
                self.trail_at = Instant::now() + TRAIL;
            }
        }
        self.watches.clear();
        if let Some(scan) = self.scan.take() {
            let _ = scan.join();
        }
    }

    /// Looks once more at everything that could not be read.
    fn check_owed(&mut self) {
        self.later = None;
        self.checking = true;
        self.unfinished = true;
        if self.around_missing {
            self.watch_around();
        }
        self.changed |= !self.owed.is_empty();
        for path in std::mem::take(&mut self.owed).into_paths(&self.plan) {
            self.revisit(path, true);
        }
        self.gathered.due = Some(Instant::now());
    }

    fn revisit(&mut self, path: Wide, added: bool) {
        // A locked profile need not restart the other six independent roots.
        if let Some(n) = self
            .plan
            .roots
            .iter()
            .position(|root| same_path(root, &path))
        {
            self.lost.retain(|&number| number != n);
            self.begin(n);
        } else {
            self.gathered.touch(path, added);
        }
    }

    fn defer(&mut self, path: Wide) {
        self.unfinished = true;
        self.owed.add(&self.plan, path);
        self.changed = true;
        self.later.get_or_insert_with(|| Instant::now() + AGAIN);
    }

    fn retry(&mut self, path: Wide, added: bool) {
        self.unfinished = true;
        // Owed persists overflow and folds excessive debt into the affected
        // root. Don't let a single failed sweep fill the fast retry queue.
        let full = self.retries.len() >= MANY || self.retry_units + path.capacity() > UNITS;
        if self.checking
            || self.delay > LAST_TRY
            || self.owed.contains(&self.plan, &path)
            || (full && !self.retries.contains_key(&path))
        {
            self.defer(path);
            return;
        }
        self.retry_units += remember(&mut self.retries, path, added);
        self.retry_at
            .get_or_insert_with(|| Instant::now() + self.delay);
    }

    /// Watches the folders around the roots. A root that is moved away takes its own watch along
    /// and says nothing.
    fn watch_around(&mut self) {
        let mut around: Vec<Wide> = Vec::new();
        for root in &self.plan.roots {
            let parent = parent_of(root);
            if parent.len() > 2
                && parent.len() < root.len()
                && self.plan.root_of(parent).is_none()
                && !around.iter().any(|known| same_path(known, parent))
                // An open folder would keep a drive from being taken out.
                && !journal::on_other_drive(parent)
            {
                around.push(parent.to_vec());
            }
        }
        self.around_missing = false;
        for parent in around {
            if !self
                .watches
                .values()
                .any(|watch| watch.reach == Reach::Folders && same_path(&watch.path, &parent))
                && self.watch(&parent, Reach::Folders).is_none()
            {
                self.around_missing = true;
                self.later.get_or_insert_with(|| Instant::now() + AGAIN);
            }
        }
    }

    fn handle(&mut self, wake: Wake) {
        match wake {
            Wake::Folder(key, bytes, fine) => self.take(key, bytes, fine),
            Wake::Bell | Wake::Return => {
                for root in std::mem::take(&mut self.lost) {
                    self.begin(root);
                }
                if wake == Wake::Return && self.plan.profiles.is_some() && !self.desk.closed() {
                    self.mounted();
                }
                self.desk.tell_missing(!self.lost.is_empty());
                if wake == Wake::Bell && !self.desk.closed() {
                    self.settle();
                }
            }
            Wake::Release(root) => self.release(root),
            // A cancelled scan can only vouch for its own checkpoint. Leave the handle
            // in place until shutdown so settle cannot advance the journal past it.
            Wake::Done if self.desk.closed() => {}
            Wake::Done => {
                let covered = self.covered.take();
                let mut finished = false;
                if let Some(scan) = self.scan.take() {
                    self.rest = Instant::now() + self.pause;
                    match scan.join() {
                        Ok(failures) => {
                            finished = true;
                            for failure in failures {
                                if failure.denied {
                                    self.defer(failure.path);
                                } else {
                                    self.retry(failure.path, true);
                                }
                            }
                        }
                        Err(_) => {
                            // Discard the incomplete sweep, never the entries it missed.
                            self.desk.deliver(Delivery::Begin(Vec::new()));
                            for root in self.plan.roots.clone() {
                                self.defer(root);
                            }
                        }
                    }
                }
                // Apply the sweep before any queued changes, but do not tell
                // the keeper it is current until the follow-up work is done.
                self.desk.deliver(Delivery::Scanned);
                // Changes may go on for hours without a quiet moment.
                if finished && let Some(marks) = covered {
                    self.leave_progress(marks);
                }
                // Another round moves the marks past what was read.
                self.gathered.wait(SOON);
            }
            Wake::Nothing => {}
        }
    }

    fn marks(&self) -> Vec<Mark> {
        self.drives
            .iter()
            .filter_map(|drive| journal::now(drive))
            .collect()
    }

    fn mounted(&mut self) {
        use std::os::windows::ffi::OsStrExt;
        let mut places = Vec::new();
        crate::tables::mounted(&mut places);
        for place in places {
            let path: Wide = place.path.as_os_str().encode_wide().collect();
            if self.plan.is_root(&path) {
                continue;
            }
            if !self.desk.deliver(Delivery::Mounted(place)) {
                return;
            }
            let number = self.plan.roots.len();
            if !self.drives.contains(&path) {
                self.drives.push(path.clone());
            }
            Arc::make_mut(&mut self.plan).roots.push(path);
            self.known.push(true);
            self.changed = true;
            self.begin(number);
        }
    }

    /// Whether everything that is known to have changed was delivered.
    fn is_level(&self) -> bool {
        self.scan.is_none()
            && self.retries.is_empty()
            && self.wanted.is_empty()
            && self.forget.is_empty()
            && self.gathered.is_empty()
    }

    fn leave_bookmark(&mut self, marks: Vec<Mark>) {
        if !self.unfinished && self.is_level() && (marks != self.safe || self.changed) {
            let lost = self.lost.iter().fold(0, |lost, &number| lost | bit(number));
            let bookmark = self.owed.write(&self.plan, lost, &marks);
            self.changed = false;
            self.desk.deliver(Delivery::Bookmark(bookmark));
            self.move_on(marks);
        }
    }

    fn move_on(&mut self, marks: Vec<Mark>) {
        // An older mark from the settling queue may be the last durable
        // one. Don't move an overflow cursor backwards to match it.
        self.scanning_from.retain(|start| {
            journal::mark_for(&marks, &start.drive)
                .is_none_or(|safe| safe.journal != start.journal || safe.next < start.next)
        });
        self.safe = marks;
    }

    /// Tells how far a finished scan came although more changes are waiting. The journal has those.
    /// What else is still to be read goes along by name.
    fn leave_progress(&mut self, marks: Vec<Mark>) {
        let known = self.wanted.gone.is_empty() && self.forget.is_empty();
        if known && !self.desk.closed() && marks != self.safe {
            let mut owed = self.owed.clone();
            for path in self.retries.keys().chain(&self.wanted.whole) {
                owed.add(&self.plan, path.clone());
            }
            let lost = self.lost.iter().fold(0, |lost, &number| lost | bit(number));
            let bookmark = owed.write(&self.plan, lost, &marks);
            self.desk.deliver(Delivery::Progress(bookmark));
            self.move_on(marks);
        }
    }

    /// Delivers what has happened until now without the usual patience.
    fn settle(&mut self) {
        let marks = self.marks();
        self.listen();
        let end = Instant::now() + SETTLED;
        while Instant::now() < end {
            match self.port.wait(Some(Duration::from_millis(5))) {
                Wake::Nothing => break,
                Wake::Bell => {}
                wake => self.handle(wake),
            }
        }
        // The next run finds a large rest with the help of the journal.
        if self.scan.is_none() && self.gathered.touched.len() < 2000 {
            self.pass_on();
            self.leave_bookmark(marks);
        }
    }

    fn watch(&mut self, path: &[u16], reach: Reach) -> Option<usize> {
        let key = self.next_key;
        self.next_key += 1;
        let reach = if self.plan.profiles.is_some() && reach == Reach::Below {
            Reach::Drive
        } else {
            reach
        };
        let watch = Watch::new(&self.port, key, path, reach).ok()?;
        self.watches.insert(key, watch);
        Some(key)
    }

    /// Watches a root and has it read.
    fn begin(&mut self, number: usize) {
        let root = self.plan.roots[number].clone();
        if self.plan.profiles.is_some()
            && matches!(root.as_slice(), [_, 58, 92])
            && !crate::tables::local(&root)
        {
            self.lose(number);
            return;
        }
        self.unwatch(number);
        let mut below = Vec::new();
        let mut skipped = false;
        let read = disk::read_folder(&self.desk, &root, &mut Buffer::new(), |seen| {
            if !seen.details.folder
                || seen.away
                || self.plan.profiles.is_some()
                || below.len() >= WATCHES
            {
                return;
            }
            let path = join(&root, seen.name);
            if seen.hidden || self.plan.rules.skips(seen.name) || self.plan.is_root(&path) {
                skipped = true;
            } else {
                below.push(path);
            }
        });
        if let Err(error) = read {
            if watch::is_missing(&root) {
                self.lose(number);
            } else if error.code() == windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult() {
                if self.plan.profiles.is_some() && std::mem::take(&mut self.known[number]) {
                    self.forget.push(number);
                }
                self.defer(root);
            } else {
                self.retry(root, true);
            }
            return;
        }
        // The user folder holds AppData, where something is written all the time. Watching its other
        // folders one by one lets that pass without waking anybody.
        let apart = self.plan.profiles.is_none() && skipped && below.len() < WATCHES;
        let key = self.watch(&root, if apart { Reach::Here } else { Reach::Below });
        if key.is_none() {
            if watch::is_missing(&root) {
                self.lose(number);
                return;
            }
            self.retry(root.clone(), true);
            // The first listing can still succeed without a watch. Don't
            // repeat that entire walk on every failed attempt to attach.
            if self.begun {
                return;
            }
        }
        if let Some(key) = key
            && journal::on_other_drive(&root)
            && let Some(watch) = self.watches.get(&key)
            && let Some(leave) = Leave::new(&self.port, number, watch)
        {
            self.leaves.insert(number, leave);
        }
        if apart && key.is_some() {
            for path in below {
                if self.watch(&path, Reach::Below).is_none() {
                    self.retry(path, true);
                }
            }
        }
        self.known[number] = true;
        self.wanted.gone.retain(|path| *path != root);
        // A root that was away may have become another one. Only at the start the journal can tell.
        if !self.begun && self.was_lost & bit(number) == 0 {
            self.catch_up(root);
        } else if !self.wanted.whole.contains(&root) {
            self.wanted.whole.push(root);
        }
    }

    /// Ends the watches that belong to a root.
    fn unwatch(&mut self, number: usize) {
        let plan = &self.plan;
        self.watches
            .retain(|_, watch| plan.root_of(&watch.path) != Some(number));
        self.leaves.remove(&number);
    }

    /// Forgets what a root holds until it can be read again.
    fn lose(&mut self, number: usize) {
        self.unwatch(number);
        self.wanted
            .whole
            .retain(|path| self.plan.root_of(path) != Some(number));
        if !self.lost.contains(&number) {
            self.lost.push(number);
            self.desk.tell_missing(true);
            // Looking for it again and again does not remove anything again.
            if std::mem::take(&mut self.known[number]) {
                self.forget.push(number);
            }
        }
    }

    fn release(&mut self, number: usize) {
        let leave = self.leaves.remove(&number);
        self.unwatch(number);
        if let Some(leave) = &leave {
            leave.let_go();
        }
        self.lose(number);
    }

    fn take(&mut self, key: usize, bytes: u32, fine: bool) {
        // Packets of a watch that has ended still arrive.
        let Some(watch) = self.watches.get_mut(&key) else {
            return;
        };
        let changes = watch.take(bytes);
        let path = watch.path.clone();
        let around = watch.reach == Reach::Folders;
        let apart = watch.reach == Reach::Here;
        if !fine || changes.is_none() {
            self.gathered.old_name = None;
        }
        if !fine {
            self.failed(key, path);
            return;
        }
        let Some(changes) = changes else {
            // Too many changes for the buffer. The journal or the folder itself still has them.
            if watch.listen().is_err() {
                self.failed(key, path);
            } else if around {
                // A replacement at the same path takes the old watch with it.
                for root in &self.plan.roots {
                    if same_path(parent_of(root), &path) {
                        self.gathered.touch(root.clone(), true);
                    }
                }
                self.gathered.wait(SOON);
            } else if apart {
                // New direct children may need their own watches.
                self.gathered.touch(path, true);
                self.gathered.wait(SOON);
            } else {
                self.catch_up(path);
                self.gathered.wait(LONGEST);
            }
            return;
        };
        // The entries no longer borrow the Windows buffer. During a scan
        // rearm before filtering them, so a burst can fill it in parallel.
        let interrupted = self.scan.is_some() && watch.listen().is_err();
        let only_written = changes
            .iter()
            .all(|change| change.action == FILE_ACTION_MODIFIED);
        let few = changes.len() < 16;
        for change in changes {
            if self.desk.signals.writes(&change.path) {
                self.gathered.old_name = None;
                continue;
            }
            if self.plan.is_root(&change.path) || !self.plan.leaves_out(&path, &change.path) {
                self.gathered.add(key, change);
            } else {
                self.gathered.old_name = None;
            }
        }
        let news = !self.gathered.is_empty();
        if news {
            self.gathered.wait(if only_written { LATER } else { SOON });
        }
        // Batch routine writes only while pass_on can rearm the watch soon.
        // A long scan would otherwise fill the Windows buffer and force another scan.
        let quiet = self.scan.is_none() && news && only_written && few;
        if interrupted || (!quiet && watch.listen().is_err()) {
            self.failed(key, path);
        }
        if self.gathered.full() {
            self.recover_overflow();
        }
    }

    fn recover_overflow(&mut self) {
        // Both ends of every rename are in touched. A nested root is read
        // separately from its parent, even when only one watch reported it.
        let mut affected = vec![false; self.plan.roots.len()];
        self.gathered.renamed = Vec::new();
        self.gathered.old_name = None;
        self.gathered.units = 0;
        for (path, added) in std::mem::take(&mut self.gathered.touched) {
            match self.plan.root_of(&path) {
                Some(n) if same_path(&self.plan.roots[n], &path) => {
                    // A root itself may have gone away or been replaced.
                    self.gathered.touch(path, added);
                }
                Some(n) => affected[n] = true,
                None => affected.fill(true),
            }
        }
        for (n, changed) in affected.into_iter().enumerate() {
            if !changed {
                continue;
            }
            let root = self.plan.roots[n].clone();
            if self
                .watches
                .values()
                .any(|watch| watch.reach == Reach::Here && same_path(&watch.path, &root))
            {
                self.gathered.touch(root, true);
            } else {
                self.catch_up(root);
            }
        }
        self.gathered.wait(LONGEST);
    }

    fn failed(&mut self, key: usize, path: Wide) {
        let ended = self.watches.remove(&key);
        if ended.is_some_and(|watch| watch.reach == Reach::Folders) {
            self.watch_around();
            return;
        }
        if let Some(number) = self
            .plan
            .roots
            .iter()
            .position(|root| same_path(root, &path))
        {
            if watch::is_missing(&path) {
                self.lose(number);
            } else {
                self.begin(number);
            }
        } else if !watch::is_missing(&path) {
            if self.watch(&path, Reach::Below).is_none() {
                self.retry(path, true);
            } else {
                self.catch_up(path);
            }
        }
    }

    /// Has the missed changes below a folder found, by the journal when it can tell.
    fn catch_up(&mut self, path: Wide) {
        if self.wanted.whole.contains(&path) {
            return;
        }
        // The journal has the real paths, and a root may be reached by way of a link.
        let direct = self
            .plan
            .root_of(&path)
            .is_some_and(|root| journal::is_direct(&self.plan.roots[root]));
        let drive = journal::drive_of(&path).filter(|_| direct);
        match drive.and_then(|drive| {
            journal::mark_for(&self.scanning_from, &drive)
                .or_else(|| journal::mark_for(&self.safe, &drive))
        }) {
            Some(mark) if !self.wanted.since.contains(mark) => self.wanted.since.push(mark.clone()),
            Some(_) => {}
            None if self.plan.is_root(&path) => {
                // One root may lie in another, and each is read by itself.
                self.wanted.whole.push(path);
            }
            None => want(&self.plan, &mut self.wanted.whole, path),
        }
    }

    /// Has every watch report again.
    fn listen(&mut self) {
        let ended: Vec<(usize, Wide)> = self
            .watches
            .iter_mut()
            .filter_map(|(&key, watch)| watch.listen().is_err().then(|| (key, watch.path.clone())))
            .collect();
        for (key, path) in ended {
            self.failed(key, path);
        }
    }

    /// Looks at every path that changed and delivers what is there now.
    fn pass_on(&mut self) {
        let gathered = std::mem::take(&mut self.gathered);
        self.listen();
        // Preserve known contents immediately. The old folder may still have
        // been waiting for its first listing, so verify the new path too.
        for (old, new) in &gathered.renamed {
            self.desk
                .deliver(Delivery::Renamed(path_buf(old), path_buf(new)));
        }
        let mut touched: Vec<(Wide, bool)> = gathered.touched.into_iter().collect();
        // Folders come before what they hold.
        touched.sort_unstable_by_key(|(path, _)| path.len());
        for (path, added) in touched {
            let read = |wanted: &Wide| {
                path.len() > wanted.len()
                    && starts_with_path(&path, wanted)
                    && self.plan.root_of(&path) == self.plan.root_of(wanted)
            };
            if self.plan.is_root(&path) {
                self.look_at_root(&path, added);
                continue;
            }
            if self.wanted.whole.iter().any(read) {
                continue;
            }
            let rules = &self.plan.rules;
            let found = disk::look_at(&path, |seen| {
                let kept = if self.plan.profiles.is_some() {
                    self.plan.holds(&path)
                } else {
                    !seen.hidden && !(seen.details.folder && rules.skips(seen.name))
                };
                // The name on the disk has the right capitals.
                let folder = path.iter().rposition(|&unit| unit == 92).unwrap_or(0);
                kept.then(|| {
                    (
                        join(&path[..folder], seen.name),
                        seen.details,
                        seen.hidden,
                        seen.away,
                    )
                })
            });
            match found {
                Ok(Some(Some((path, details, hidden, away)))) => {
                    self.desk
                        .deliver(Delivery::Tracked(path_buf(&path), details, hidden, away));
                    if details.folder && !away && (added || self.access_changed(&path)) {
                        self.watch_beside(&path);
                        want(&self.plan, &mut self.wanted.whole, path);
                    }
                }
                Ok(_) => {
                    self.desk.deliver(Delivery::Gone(path_buf(&path)));
                }
                // It cannot be told, so keep the entry and try again.
                Err(()) => self.retry(path, added),
            }
        }
        let mut safe = None;
        while let Some((_, marks)) = self
            .recent
            .pop_front_if(|(time, _)| time.elapsed() > SETTLED)
        {
            safe = Some(marks);
        }
        match safe {
            Some(marks) if self.wanted.is_empty() => {
                self.looked = None;
                if self.unfinished || !self.is_level() {
                    self.leave_progress(marks);
                } else {
                    self.leave_bookmark(marks);
                }
            }
            Some(marks) => self.looked = Some(marks),
            None => {}
        }
        self.recent.push_back((Instant::now(), self.marks()));
    }

    /// A directory modification can be a change to its access list. A
    /// normal write in the directory should not start another tree walk.
    fn access_changed(&self, path: &[u16]) -> bool {
        use windows::Win32::{
            Foundation::ERROR_ACCESS_DENIED, Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
        };
        self.plan.profiles.is_some()
            && (self.owed.contains(&self.plan, path)
                || disk::open_folder(path, FILE_FLAG_OPEN_REPARSE_POINT)
                    .is_err_and(|error| error.code() == ERROR_ACCESS_DENIED.to_hresult()))
    }

    /// Notices when a root is gone, back, or another folder under the old name.
    fn look_at_root(&mut self, path: &[u16], added: bool) {
        let missing = watch::is_missing(path);
        for number in 0..self.plan.roots.len() {
            // Other roots may lie in this one and share its fate.
            if !starts_with_path(&self.plan.roots[number], path) {
                continue;
            }
            let lost = self.lost.contains(&number);
            if missing && !lost {
                self.lose(number);
            } else if !missing && (added || lost) {
                self.lost.retain(|&known| known != number);
                self.desk.tell_missing(!self.lost.is_empty());
                self.begin(number);
            }
        }
    }

    /// A new folder needs its own watch where the folders of a root are watched one by one.
    fn watch_beside(&mut self, path: &[u16]) {
        let covered = self.watches.values().any(|watch| {
            starts_with_path(path, &watch.path)
                && (watch.reach.recursive() || same_path(path, &watch.path))
        });
        if !covered && self.watch(path, Reach::Below).is_none() {
            self.retry(path.to_vec(), true);
        }
    }

    fn start_scan(&mut self) {
        if self.scan.is_some() {
            return;
        }
        for number in std::mem::take(&mut self.forget) {
            if !self.known[number] {
                self.wanted.gone.push(self.plan.roots[number].clone());
            }
        }
        // While changes still pour in, reading would have to be repeated.
        if self.wanted.is_empty() || self.gathered.due.is_some() || Instant::now() < self.rest {
            return;
        }
        self.unfinished = true;
        let mut job = std::mem::take(&mut self.wanted);
        self.covered = self.looked.take();
        // A scan that had to wait, or could start only just after the last, belongs to a long burst.
        let begun = Instant::now();
        self.pause = if begun.saturating_duration_since(self.rest) < SOON * 3 {
            (self.pause * 2).clamp(SOON, REST)
        } else {
            Duration::ZERO
        };
        // since() covers every changed directory on this drive up to at
        // least this position, or walks its roots in full. A burst during
        // that work should not enqueue the same long replay again. Never
        // advance for a local subtree, which cannot vouch for its siblings.
        for mark in &job.since {
            if let Some(start) = journal::now(&mark.drive) {
                self.scanning_from.retain(|old| old.drive != start.drive);
                self.scanning_from.push(start);
            }
        }
        self.lay_trails(&mut job);
        let (plan, desk, port) = (self.plan.clone(), self.desk.clone(), self.port.clone());
        let thread = std::thread::Builder::new()
            .name("index scan".to_owned())
            .stack_size(1 << 18);
        self.scan = thread
            .spawn(move || {
                let _done = Done(port);
                job.run(&plan, &desk)
            })
            .ok();
        if self.scan.is_none() {
            self.scanning_from.clear();
            // A failed spawn lost the job. Revisit all roots before claiming success.
            for root in self.plan.roots.clone() {
                self.retry(root, true);
            }
        }
    }

    /// Hands over what the journal told during the last scan, and begins again for the next. An
    /// overflow in a scan that takes longer than the journal remembers would read everything again.
    fn lay_trails(&mut self, job: &mut Job) {
        let used = |trail: &mut Trail| job.since.iter().any(|mark| trail.reaches(mark));
        job.trails = self.trails.extract_if(.., used).collect();
        let marks = self.drives.iter().filter_map(|drive| {
            journal::mark_for(&self.scanning_from, drive)
                .or_else(|| journal::mark_for(&self.safe, drive))
        });
        let mut trails = Vec::new();
        for mark in marks {
            let known = self.trails.iter().position(|trail| trail.reaches(mark));
            trails.push(match known {
                Some(at) => self.trails.swap_remove(at),
                None => Trail::new(mark),
            });
        }
        self.trails = trails;
        self.trail_at = Instant::now() + TRAIL;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rules, source::Message, testing::Folder};
    use std::{fs, os::windows::ffi::OsStrExt, path::Path, sync::mpsc};

    fn wide(path: &Path) -> Wide {
        path.as_os_str().encode_wide().collect()
    }

    fn setup(roots: Vec<Wide>) -> (Follower, mpsc::Receiver<Message>) {
        let (keeper, events) = mpsc::sync_channel(16);
        let desk = Desk {
            source: 0,
            signals: Arc::default(),
            keeper,
            fresh: true,
            bookmark: None,
        };
        let plan = Plan {
            roots,
            rules: Rules::default(),
            profiles: None,
        };
        let mut follower = Follower::new(plan, desk, Port::new().unwrap());
        follower.drives.clear();
        (follower, events)
    }

    #[test]
    fn a_quiet_write_keeps_the_watch_armed_during_a_scan() {
        let folder = Folder::new("writing-during-scan");
        let log = folder.path().join("routine.log");
        fs::write(&log, b"initial").unwrap();
        let root = wide(folder.path());
        let (mut follower, events) = setup(vec![root.clone()]);
        follower.watch(&root, Reach::Drive).unwrap();
        // Keep the scan pending until both notifications have been gathered.
        follower.scan = Some(std::thread::spawn(Vec::new));
        for (path, data) in [
            (log, "replacement"),
            (folder.path().join("later.txt"), "later"),
        ] {
            fs::write(&path, data).unwrap();
            let key = wide(&path);
            let until = Instant::now() + Duration::from_secs(5);
            while !follower.gathered.touched.contains_key(&key) {
                let wake = follower
                    .port
                    .wait(Some(until.saturating_duration_since(Instant::now())));
                assert!(matches!(wake, Wake::Folder(_, _, true)), "{wake:?}");
                follower.handle(wake);
                assert!(Instant::now() < until);
            }
        }
        assert!(follower.wanted.is_empty());
        assert!(events.try_recv().is_err());
        follower.handle(Wake::Done);
        assert!(matches!(
            events.try_recv(),
            Ok(Message::From(0, Delivery::Scanned))
        ));
        follower.pass_on();
        for _ in 0..2 {
            assert!(matches!(
                events.try_recv(),
                Ok(Message::From(0, Delivery::Tracked(..)))
            ));
        }
    }

    fn rename(changes: &mut Gathered, old: &[u16], new: &[u16]) {
        changes.add(
            FIRST_KEY,
            Change {
                action: FILE_ACTION_RENAMED_OLD_NAME,
                path: old.to_vec(),
            },
        );
        changes.add(
            FIRST_KEY,
            Change {
                action: FILE_ACTION_RENAMED_NEW_NAME,
                path: new.to_vec(),
            },
        );
    }

    #[test]
    fn repeated_rename_cycles_keep_the_first_exchange_and_the_final_name() {
        let folder = Folder::new("rename-cycles");
        let (mut follower, events) = setup(vec![wide(folder.path())]);
        let old = wide(&folder.path().join("a"));
        let new = wide(&folder.path().join("final"));
        fs::write(path_buf(&new), b"final contents").unwrap();
        let changes = &mut follower.gathered;
        for _ in 0..MANY {
            rename(changes, &old, &new);
            rename(changes, &new, &old);
        }
        assert_eq!(changes.touched.len(), 2);
        assert_eq!(changes.renamed.len(), 2);
        assert_eq!(changes.units, 3 * (old.len() + new.len()));
        changes.add(
            FIRST_KEY,
            Change {
                action: FILE_ACTION_MODIFIED,
                path: old.clone(),
            },
        );
        assert_eq!(changes.units, 3 * (old.len() + new.len()));
        rename(changes, &old, &new);
        assert!(changes.touched[&old] && changes.touched[&new]);
        assert!(!changes.full());
        follower.pass_on();
        for (a, b) in [(&old, &new), (&new, &old), (&old, &new)] {
            assert!(
                matches!(events.try_recv(), Ok(Message::From(0, Delivery::Renamed(from, to)))
                if from == path_buf(a) && to == path_buf(b))
            );
        }
        assert!(
            matches!(events.try_recv(), Ok(Message::From(0, Delivery::Gone(path))) if path == path_buf(&old))
        );
        assert!(
            matches!(events.try_recv(), Ok(Message::From(0, Delivery::Tracked(path, ..))) if path == path_buf(&new))
        );
        assert!(follower.is_level());
        assert_eq!(follower.gathered.units, 0);
    }

    #[test]
    fn interleaved_parent_and_child_moves_match_the_full_keeper_history() {
        use crate::{
            index::Index,
            keeper::{Keeper, Shelf},
        };
        let folder = Folder::new("nested-renames");
        let root = wide(folder.path());
        let [a, b, ax, ay, bx, by] =
            ["a", "b", r"a\x", r"a\y", r"b\x", r"b\y"].map(|path| wide(&folder.path().join(path)));
        let mut full = Vec::new();
        let mut gathered = Gathered::default();
        for (old, new) in [
            (&a, &b),
            (&b, &a),
            (&a, &b),
            (&b, &a),
            (&a, &b),
            (&bx, &by),
            (&b, &a),
            (&ay, &ax),
            (&a, &b),
            (&b, &a),
            (&a, &b),
            (&b, &a),
        ] {
            full.push((old.clone(), new.clone()));
            rename(&mut gathered, old, new);
        }
        let apply = |moves: &[(Wide, Wide)]| {
            let mut index = Index::new();
            let home = index.put_root(&["home"], &root, 0);
            let mut put =
                |parent, name: &str| index.put(parent, &wide(Path::new(name)), true, 0, 0).0;
            let source = put(home, "a");
            let child = put(source, "x");
            put(child, "kept");
            let target = put(home, "b");
            put(target, "displaced");
            let shelf = Shelf::new(index);
            let mut keeper = Keeper::new(&shelf, Default::default(), 1, Default::default());
            for path in [&a, &b, &bx, &ay] {
                keeper.recent.add(path, 123);
            }
            for (old, new) in moves {
                keeper.take(0, Delivery::Renamed(path_buf(old), path_buf(new)));
            }
            let paths = shelf.read(|index| {
                assert!(
                    index
                        .find_path(&wide(&folder.path().join(r"a\x\kept")))
                        .is_some()
                );
                assert!(index.find_path(&b).is_none());
                (0..index.len() as u32)
                    .filter(|&id| index.exists(id))
                    .map(|id| index.path(id))
                    .collect::<Vec<_>>()
            });
            (paths, keeper.recent.uses)
        };
        assert_eq!(gathered.renamed.len(), 8);
        assert_eq!(apply(&full), apply(&gathered.renamed));
    }

    #[test]
    fn an_overflow_cannot_commit_a_bookmark_before_the_follow_up_sweep() {
        let folder = Folder::new("busy-sweep");
        let changed = folder.path().join("later.txt");
        fs::write(&changed, b"later").unwrap();
        let (mut follower, events) = setup(vec![wide(folder.path())]);
        follower.changed = true;
        follower.unfinished = false;
        follower.scan = Some(std::thread::spawn(Vec::new));
        follower.gathered.touch(wide(&changed), true);
        follower.recover_overflow();
        assert!(events.try_recv().is_err());
        follower.handle(Wake::Done);
        assert!(matches!(
            events.try_recv(),
            Ok(Message::From(0, Delivery::Scanned))
        ));
        follower.pass_on();
        follower.leave_bookmark(Vec::new());
        assert!(events.try_recv().is_err());
        assert!(!follower.is_level());
        follower.start_scan();
        let wake = follower.port.wait(Some(Duration::from_secs(10)));
        assert_eq!(wake, Wake::Done);
        follower.handle(wake);
        assert!(
            matches!(events.try_recv(), Ok(Message::From(0, Delivery::Begin(paths))) if paths == [folder.path()])
        );
        assert!(
            matches!(events.try_recv(), Ok(Message::From(0, Delivery::Folder(path, files)))
            if path == folder.path() && files.entries().any(|(name, ..)| name == wide(Path::new("later.txt"))))
        );
        assert!(matches!(
            events.try_recv(),
            Ok(Message::From(0, Delivery::Scanned))
        ));
        assert!(events.try_recv().is_err());
        assert!(follower.is_level());
    }

    #[test]
    fn a_name_from_one_watch_is_not_paired_with_a_different_watch() {
        let mut changes = Gathered::default();
        changes.add(
            FIRST_KEY,
            Change {
                action: FILE_ACTION_RENAMED_OLD_NAME,
                path: vec![1],
            },
        );
        changes.add(
            FIRST_KEY + 1,
            Change {
                action: FILE_ACTION_RENAMED_NEW_NAME,
                path: vec![2],
            },
        );
        assert!(changes.renamed.is_empty());
        assert_eq!(changes.touched.len(), 2);
    }

    #[test]
    fn a_rename_storm_revisits_only_the_affected_nested_root() {
        let folder = Folder::new("overflow");
        let inner = folder.path().join("nested");
        fs::create_dir(&inner).unwrap();
        let outer = wide(folder.path());
        let nested = wide(&inner);
        let (mut follower, events) = setup(vec![outer.clone(), nested.clone()]);
        let names = ["a", "b", "c"].map(|name| wide(&inner.join(name)));
        for n in 0..MANY {
            rename(&mut follower.gathered, &names[n % 3], &names[(n + 1) % 3]);
            if follower.gathered.full() {
                break;
            }
        }
        assert!(follower.gathered.full());
        assert_eq!(follower.gathered.touched.len(), 3);
        follower.gathered.touch(outer.clone(), true);
        follower.recover_overflow();
        assert_eq!(follower.wanted.whole, std::slice::from_ref(&nested));
        assert!(follower.gathered.touched[&outer]);
        assert!(follower.gathered.renamed.is_empty());
        assert_eq!(follower.gathered.units, outer.len());
        assert!(!follower.is_level());
        assert!(events.try_recv().is_err());

        // An unknown owner cannot safely be assigned to just the last watch.
        follower.gathered.touch(vec![0xFFFF], false);
        follower.recover_overflow();
        assert_eq!(follower.wanted.whole, [nested, outer]);
    }

    #[test]
    fn a_first_scan_replays_only_direct_paths_and_does_not_commit_its_mark() {
        use std::{os::windows::process::CommandExt, process::Command};
        let folder = Folder::new("replay");
        let link = folder.path().join("alias");
        let direct = folder.path().join("target");
        fs::create_dir(&direct).unwrap();
        let created = Command::new("powershell.exe")
            .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:LINK_PATH -Target $env:LINK_TARGET | Out-Null"])
            .env("LINK_PATH", &link)
            .env("LINK_TARGET", &direct)
            .output().unwrap();
        assert!(created.status.success());
        let (mut follower, events) = setup(vec![wide(folder.path()), wide(&direct), wide(&link)]);
        let mark = Mark {
            drive: journal::drive_of(&wide(&direct)).unwrap(),
            journal: 17,
            next: 101,
        };
        follower.scanning_from.push(mark.clone());
        follower.unfinished = false;
        for _ in 0..2 {
            follower.gathered.touch(wide(&direct.join("new")), true);
            follower.gathered.touch(wide(&link.join("new")), true);
            follower.recover_overflow();
        }
        assert_eq!(follower.wanted.since, std::slice::from_ref(&mark));
        assert_eq!(follower.wanted.whole, [wide(&link)]);
        follower.leave_bookmark(vec![mark]);
        assert!(follower.safe.is_empty());
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn a_warm_overflow_uses_the_current_pass_not_the_expired_saved_mark() {
        let folder = Folder::new("warm-overflow");
        let root = wide(folder.path());
        let (mut follower, events) = setup(vec![root.clone()]);
        let mark = |next| Mark {
            drive: journal::drive_of(&root).unwrap(),
            journal: 42,
            next,
        };
        follower.safe = vec![mark(1)];
        follower.scanning_from = vec![mark(500)];
        follower.scan = Some(std::thread::spawn(Vec::new));
        follower.catch_up(root.clone());
        assert_eq!(follower.wanted.since, [mark(500)]);
        follower.handle(Wake::Done);
        assert!(matches!(
            events.try_recv(),
            Ok(Message::From(0, Delivery::Scanned))
        ));

        // A burst during settling is coalesced, not replayed from the old
        // mark. The in-flight cursor cannot be saved yet.
        follower.catch_up(root.clone());
        assert_eq!(follower.wanted.since, [mark(500)]);
        follower.leave_bookmark(vec![mark(700)]);
        assert_eq!(follower.safe, [mark(1)]);
        assert!(events.try_recv().is_err());
        follower.wanted = Job::default();
        follower.unfinished = false;
        follower.leave_bookmark(vec![mark(700)]);
        assert!(follower.scanning_from.is_empty());
        follower.catch_up(root.clone());
        assert_eq!(follower.wanted.since, [mark(700)]);
    }

    #[test]
    fn a_long_path_budget_preserves_retry_debt_and_new_entry_status() {
        let folder = Folder::new("retry-budget");
        let root = wide(folder.path());
        let (mut follower, _events) = setup(vec![root]);
        let one = wide(&folder.path().join("first"));
        let two = wide(&folder.path().join("second"));
        let mut full = Vec::with_capacity(UNITS);
        full.extend_from_slice(&one);
        follower.retry(full, false);
        follower.retry(one.clone(), true);
        follower.retry(two.clone(), false);
        assert_eq!(follower.retry_units, UNITS);
        assert!(follower.retries[&one]);
        assert!(!follower.retries.contains_key(&two));
        let bytes = follower.owed.write(&follower.plan, 0, &[]);
        let (_, _, restored) = Owed::read(&follower.plan, &bytes).unwrap();
        assert!(restored.contains(&follower.plan, &two));
        for (path, added) in std::mem::take(&mut follower.retries) {
            follower.revisit(path, added);
        }
        follower.gathered.touch(two, true);
        assert!(follower.gathered.full());
    }

    #[test]
    fn a_panicked_scanner_wakes_the_follower_and_cancels_the_sweep() {
        let folder = Folder::new("panicked-scan");
        let (mut follower, events) = setup(vec![wide(folder.path())]);
        let port = follower.port.clone();
        follower.scan = Some(std::thread::spawn(move || {
            let _done = Done(port);
            panic!("injected reader failure")
        }));
        let wake = follower.port.wait(Some(Duration::from_secs(20)));
        assert_eq!(wake, Wake::Done);
        follower.handle(wake);
        assert_eq!(follower.owed.len(), 1);
        assert!(
            matches!(events.try_recv(), Ok(Message::From(0, Delivery::Begin(paths))) if paths.is_empty())
        );
        assert!(matches!(
            events.try_recv(),
            Ok(Message::From(0, Delivery::Scanned))
        ));
    }
}
