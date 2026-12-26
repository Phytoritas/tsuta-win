//! Follows the changes in chosen folders.

use crate::{
    disk::{self, Buffer, join, path_buf},
    folders::Plan,
    index::{Wide, same_path, starts_with_path},
    journal::{self, Mark},
    owed::Owed,
    scan::{Failure, Job, want},
    source::{Delivery, Desk},
    watch::{self, Change, FIRST_KEY, Leave, Port, Reach, Returns, Wake, Watch},
};
use std::{
    collections::{HashMap, VecDeque},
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
/// More single changes than this are cheaper to read as a whole.
const MANY: usize = 20_000;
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

/// Changes that wait to be passed on.
#[derive(Default)]
struct Gathered {
    /// Whether the entry came newly to its place.
    touched: HashMap<Wide, bool>,
    renamed: Vec<(Wide, Wide)>,
    old_name: Option<Wide>,
    first: Option<Instant>,
    due: Option<Instant>,
}

impl Gathered {
    fn add(&mut self, change: Change) {
        match change.action {
            FILE_ACTION_RENAMED_OLD_NAME => {
                self.touched.entry(change.path.clone()).or_default();
                self.old_name = Some(change.path);
            }
            FILE_ACTION_RENAMED_NEW_NAME => {
                if let Some(old) = self.old_name.take() {
                    self.renamed.push((old, change.path.clone()));
                }
                self.touched.insert(change.path, true);
            }
            FILE_ACTION_ADDED => {
                self.touched.insert(change.path, true);
            }
            _ => {
                self.touched.entry(change.path).or_default();
            }
        }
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
    /// A failed listing is still owed, even without another change notification.
    retries: HashMap<Wide, bool>,
    retry_at: Option<Instant>,
    delay: Duration,
    owed: Owed,
    later: Option<Instant>,
    checking: bool,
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
            retries: HashMap::new(),
            retry_at: None,
            delay: SOON,
            later: (!owed.is_empty()).then(|| Instant::now() + SOON),
            owed,
            checking: false,
            changed: false,
            around_missing: false,
            unfinished: true,
            drives,
            was_lost,
            safe,
            recent: VecDeque::new(),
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
        self.begun = true;
        self.watch_around();
        loop {
            self.start_scan();
            let wait = if self.scan.is_some() {
                None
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
                    .chain(self.later.filter(|_| !self.unfinished && self.is_level()))
                    .min()
                    .map(|due| due.saturating_duration_since(Instant::now()))
            };
            let wake = self.port.wait(wait);
            if wake == Wake::Nothing && self.unfinished && self.is_level() && !self.desk.closed() {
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
                    for (path, added) in std::mem::take(&mut self.retries) {
                        self.revisit(path, added);
                    }
                    self.gathered.due = Some(Instant::now());
                }
                if !self.unfinished
                    && self.is_level()
                    && self.later.is_some_and(|due| due <= Instant::now())
                {
                    self.later = None;
                    self.checking = true;
                    self.unfinished = true;
                    if self.around_missing {
                        self.watch_around();
                    }
                    self.changed = !self.owed.is_empty();
                    for path in std::mem::take(&mut self.owed).into_paths(&self.plan) {
                        self.revisit(path, true);
                    }
                    self.gathered.due = Some(Instant::now());
                }
                if self.gathered.due.is_some_and(|due| due <= Instant::now()) {
                    self.pass_on();
                }
            }
        }
        self.watches.clear();
        if let Some(scan) = self.scan.take() {
            let _ = scan.join();
        }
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
            *self.gathered.touched.entry(path).or_default() |= added;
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
        if self.checking || self.delay > LAST_TRY || self.owed.contains(&self.plan, &path) {
            self.defer(path);
            return;
        }
        *self.retries.entry(path).or_default() |= added;
        self.retry_at
            .get_or_insert_with(|| Instant::now() + self.delay);
    }

    /// Watches the folders around the roots. A root that is moved away takes its own watch along
    /// and says nothing.
    fn watch_around(&mut self) {
        let mut around: Vec<Wide> = Vec::new();
        for root in &self.plan.roots {
            let end = root.iter().rposition(|&unit| unit == 92).unwrap_or(0);
            // C: alone is not the root of the drive.
            let parent = &root[..if end == 2 { 3 } else { end }];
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
                if let Some(scan) = self.scan.take() {
                    match scan.join() {
                        Ok(failures) => {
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
            self.safe = marks;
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
            if !seen.details.folder || seen.away {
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
                    self.gathered.touched.insert(root.clone(), true);
                }
                self.gathered.wait(SOON);
            } else {
                self.catch_up(path);
                self.gathered.wait(LONGEST);
            }
            return;
        };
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
                self.gathered.add(change);
            } else if change.action != FILE_ACTION_RENAMED_OLD_NAME {
                self.gathered.old_name = None;
            }
        }
        let news = !self.gathered.is_empty();
        if news {
            self.gathered.wait(if only_written { LATER } else { SOON });
        }
        // Something that writes all the time should not wake this thread for every write. Windows
        // keeps the changes until the gathered ones are passed on.
        if !(news && only_written && few) && watch.listen().is_err() {
            self.failed(key, path);
            return;
        }
        if self.gathered.touched.len() > MANY {
            self.gathered = Gathered::default();
            for root in self.plan.roots.clone() {
                self.catch_up(root);
            }
            self.gathered.wait(LONGEST);
        }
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
        // The journal has the real paths, and a root may be reached by way of a link.
        let direct = self
            .plan
            .root_of(&path)
            .is_some_and(|root| journal::is_direct(&self.plan.roots[root]));
        let drive = journal::drive_of(&path).filter(|_| direct);
        match drive.and_then(|drive| journal::mark_for(&self.safe, &drive)) {
            Some(mark) if !self.wanted.since.contains(mark) => self.wanted.since.push(mark.clone()),
            Some(_) => {}
            None if self.plan.is_root(&path) => {
                // One root may lie in another, and each is read by itself.
                if !self.wanted.whole.contains(&path) {
                    self.wanted.whole.push(path);
                }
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
        if !self.is_level() {
            return;
        }
        let mut safe = None;
        while let Some((_, marks)) = self
            .recent
            .pop_front_if(|(time, _)| time.elapsed() > SETTLED)
        {
            safe = Some(marks);
        }
        if let Some(marks) = safe {
            self.leave_bookmark(marks);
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
        if self.wanted.is_empty() || self.gathered.due.is_some() {
            return;
        }
        self.unfinished = true;
        let job = std::mem::take(&mut self.wanted);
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
            // A failed spawn lost the job. Revisit all roots before claiming success.
            for root in self.plan.roots.clone() {
                self.retry(root, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Rules, source::Message};

    #[test]
    fn a_panicked_scanner_wakes_the_follower_and_cancels_the_sweep() {
        let port = Port::new().unwrap();
        let (keeper, events) = std::sync::mpsc::sync_channel(4);
        let desk = Desk {
            source: 0,
            signals: Arc::default(),
            keeper,
            fresh: true,
            bookmark: None,
        };
        let plan = Plan {
            profiles: None,
            roots: vec!["C:\\field".encode_utf16().collect()],
            rules: Rules::default(),
        };
        let mut follower = Follower::new(plan, desk, port.clone());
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
