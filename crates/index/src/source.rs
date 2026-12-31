//! Where entries come from.

use crate::index::{Wide, same_path};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::SyncSender,
    },
    time::{Duration, Instant},
};

/// Finds entries and keeps them up to date. Chosen folders and apps are such sources, and one that
/// reads the file table of a whole drive can be added the same way.
pub trait Source: Send {
    /// Only an opted-in source answers folder requests from Trellis.
    fn serves_folders(&self) -> bool {
        false
    }

    /// Check a saved whole-drive snapshot before it becomes searchable.
    fn accepts_drives(&mut self, _bookmark: Option<&[u8]>) -> bool {
        false
    }

    /// Runs on a thread of its own until the desk is closed. Delivers the roots first, then
    /// everything below them, then what changes.
    fn run(self: Box<Self>, desk: Desk);
}

/// A folder where a source begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub path: PathBuf,
    /// Names it is found by. The first is shown. Without names it is never found itself.
    pub names: Vec<String>,
    /// How far it is from the places people work in. Entries nearer by come first.
    pub distance: u8,
}

/// What a folder holds, in packed memory.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    names: Vec<u16>,
    items: Vec<(u32, Details, bool, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Details {
    pub folder: bool,
    pub size: u64,
    /// Last change in seconds since 1970.
    pub modified: i64,
}

impl Listing {
    pub fn push(&mut self, name: &[u16], details: Details) {
        self.record(name, details, false, false);
    }

    pub(crate) fn record(&mut self, name: &[u16], details: Details, hidden: bool, away: bool) {
        self.names.extend(name);
        self.items
            .push((self.names.len() as u32, details, hidden, away));
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&[u16], Details)> {
        self.entries().map(|(name, details, _, _)| (name, details))
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = (&[u16], Details, bool, bool)> {
        let mut begin = 0;
        self.items.iter().map(move |&(end, details, hidden, away)| {
            let name = &self.names[begin..end as usize];
            begin = end as usize;
            (name, details, hidden, away)
        })
    }
}

/// A program of the Start menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// The first name is shown, the app is found by all of them.
    pub names: Vec<String>,
    /// A path or a name in the folder of apps, ready for ShellExecute.
    pub opens: OsString,
}

#[derive(Debug)]
pub enum Delivery {
    /// All roots of the source. Those of an earlier run that are missing here are forgotten.
    Roots(Vec<Root>),
    /// A new local drive arrived while the finder was running.
    Mounted(Root),
    /// From here to the end everything below these folders is delivered. What was not named by
    /// then no longer exists.
    Begin(Vec<PathBuf>),
    Folder(PathBuf, Listing),
    /// The same for a folder alone. What is named says nothing about the contents of its folders.
    Look(PathBuf, Listing),
    /// The folder stays as it was known.
    Unreadable(PathBuf),
    /// Nothing below the folder is worth finding.
    Shut(PathBuf),
    /// Apply this pass, but more changes or failed listings are waiting.
    Scanned,
    End,
    Put(PathBuf, Details),
    Tracked(PathBuf, Details, bool, bool),
    Gone(PathBuf),
    Renamed(PathBuf, PathBuf),
    /// Everything below a root of apps.
    Apps(PathBuf, Vec<App>),
    /// Everything up to here was delivered. The next run gets these bytes back when the index it
    /// begins with holds all of it.
    Bookmark(Vec<u8>),
    /// The same, while changes after it are still on their way.
    Progress(Vec<u8>),
}

pub(crate) enum Message {
    From(usize, Delivery),
    /// Somebody left a wish outside of this queue.
    Wish,
}

type Bell = Box<dyn Fn() + Send>;

/// Opening and drawing can nest, and a Finder may start in the middle of either.
static HOLDS: AtomicUsize = AtomicUsize::new(0);
static GATE: Mutex<()> = Mutex::new(());
static CONTINUE: Condvar = Condvar::new();

/// While this is held, background scans will not start another piece of work.
/// Does not wait for a directory already being read or block a search.
#[must_use]
pub struct BuildHold(());

pub fn hold_first_build() -> BuildHold {
    HOLDS.fetch_add(1, Ordering::AcqRel);
    BuildHold(())
}

impl Drop for BuildHold {
    fn drop(&mut self) {
        if HOLDS.fetch_sub(1, Ordering::AcqRel) == 1 {
            wake_scanners();
        }
    }
}

fn wake_scanners() {
    // Pair with the last check under GATE, so no wake can be lost.
    let _guard = GATE.lock().unwrap_or_else(PoisonError::into_inner);
    CONTINUE.notify_all();
}

/// Tells sources about the end of the finder and about wishes to look again.
#[derive(Default)]
pub(crate) struct Signals {
    /// Saving the index must not become a change that asks for another save.
    saving: Option<(Wide, [Wide; 5])>,
    closed: AtomicBool,
    quiet: Mutex<Option<Instant>>,
    resume: Condvar,
    pub building: AtomicBool,
    pub tables: AtomicBool,
    pub deferred: AtomicUsize,
    /// Some folder could not be reached.
    missing: AtomicBool,
    bells: Mutex<Vec<Bell>>,
}

impl Signals {
    pub fn for_file(file: &Path) -> Self {
        let path = |path: &Path| path.as_os_str().encode_wide().collect::<Wide>();
        let saving = file.parent().map(|parent| {
            (
                path(parent),
                [
                    path(file),
                    path(&file.with_extension("new")),
                    path(&crate::ledger::beside(file)),
                    path(&file.with_added_extension(crate::saved::WORK[0])),
                    path(&file.with_added_extension(crate::saved::WORK[1])),
                ],
            )
        });
        Self {
            saving,
            ..Self::default()
        }
    }

    pub fn writes_in(&self, folder: &[u16]) -> bool {
        self.saving
            .as_ref()
            .is_some_and(|(parent, _)| same_path(parent, folder))
    }

    pub fn writes(&self, path: &[u16]) -> bool {
        self.saving
            .as_ref()
            .is_some_and(|(_, files)| files.iter().any(|file| same_path(path, file)))
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
        *self.quiet.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.resume.notify_all();
        wake_scanners();
        self.ring();
    }

    /// Let an input burst finish before taking more work from the first scan.
    pub fn interacting(&self) {
        let mut quiet = self.quiet.lock().unwrap_or_else(PoisonError::into_inner);
        *quiet = Some(Instant::now() + Duration::from_millis(160));
    }

    pub fn yield_to_input(&self) -> bool {
        loop {
            let mut quiet = self.quiet.lock().unwrap_or_else(PoisonError::into_inner);
            while !self.closed()
                && let Some(until) = *quiet
            {
                let Some(left) = until.checked_duration_since(Instant::now()) else {
                    *quiet = None;
                    break;
                };
                quiet = self
                    .resume
                    .wait_timeout(quiet, left)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            drop(quiet);
            if HOLDS.load(Ordering::Acquire) == 0 || self.closed() {
                return !self.closed();
            }
            let mut gate = GATE.lock().unwrap_or_else(PoisonError::into_inner);
            while HOLDS.load(Ordering::Acquire) != 0 && !self.closed() {
                gate = CONTINUE.wait(gate).unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    pub fn ring(&self) {
        for bell in self
            .bells
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            bell();
        }
    }

    pub fn on_ring(&self, bell: impl Fn() + Send + 'static) {
        self.bells
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Box::new(bell));
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn is_missing_something(&self) -> bool {
        self.missing.load(Ordering::Relaxed)
    }
}

/// Where a source delivers.
#[derive(Clone)]
pub struct Desk {
    pub(crate) source: usize,
    pub(crate) signals: Arc<Signals>,
    pub(crate) keeper: SyncSender<Message>,
    pub(crate) fresh: bool,
    pub(crate) bookmark: Option<Vec<u8>>,
}

impl Desk {
    /// Waits while the index is behind. False when no more deliveries are wanted. The last ones
    /// after the end was called are still taken.
    pub fn deliver(&self, delivery: Delivery) -> bool {
        self.keeper
            .send(Message::From(self.source, delivery))
            .is_ok()
            && !self.closed()
    }

    pub fn closed(&self) -> bool {
        self.signals.closed()
    }

    pub(crate) fn can_scan(&self) -> bool {
        if self.signals.building.load(Ordering::Acquire) {
            self.signals.yield_to_input()
        } else {
            !self.closed()
        }
    }

    /// Tells whether asking again could bring back a folder that could not be reached.
    pub(crate) fn tell_missing(&self, missing: bool) {
        self.signals.missing.store(missing, Ordering::Relaxed);
    }

    /// Whether the index began empty, so that somebody may be waiting for the first entries.
    pub fn is_fresh(&self) -> bool {
        self.fresh
    }

    /// What the source left in [`Delivery::Bookmark`] the last time.
    pub fn bookmark(&self) -> Option<&[u8]> {
        self.bookmark.as_deref()
    }

    /// The bell rings when the desk closes, before the index is saved, and when somebody asks to look
    /// for lost folders again.
    pub fn on_ring(&self, bell: impl Fn() + Send + 'static) {
        self.signals.on_ring(bell);
    }
}
