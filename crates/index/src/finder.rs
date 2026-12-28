//! The search as the program uses it. Everything slow happens on threads of its own.

use crate::{
    civil::{Date, Moment},
    commands::Commands,
    crew::hurry,
    index::{Index, Memory, Wide},
    keeper::{Keeper, Shelf},
    kind::{Kind, Kinds},
    line::{Files, Line, Plain, Reader, Reading},
    saved,
    search::{Hit, Question, Search},
    source::{Desk, Message, Signals, Source},
};
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::GetLocalTime,
        Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTimeEx},
    },
};

/// A line to be answered.
#[derive(Clone, Debug)]
pub struct Ask {
    pub text: String,
    /// The present time where the person is.
    pub now: Moment,
    /// Entries in this folder come a little earlier.
    pub near: Option<PathBuf>,
    pub limit: usize,
}

#[derive(Clone, Debug)]
pub struct Answer {
    /// Number that [`Finder::ask`] gave.
    pub id: u64,
    pub line: Line,
    /// Files and programs, best first. Newest first when no name was asked for.
    pub hits: Vec<Hit>,
    /// All that fit, also those beyond the limit.
    pub total: usize,
    /// The kinds among all that fit.
    pub kinds: Kinds,
    pub took: Duration,
    /// Entries that this search could see. A newer state can arrive in the same batch.
    pub entries: usize,
    pub(crate) signals: std::sync::Weak<Signals>,
}

impl Answer {
    /// Let the scanner give way while somebody browses the answer.
    pub fn interacting(&self) {
        if let Some(signals) = self.signals.upgrade()
            && signals.building.load(Ordering::Acquire)
        {
            signals.interacting();
        }
    }

    /// The first pass can still add results, even when this answer is empty.
    pub fn building(&self) -> bool {
        self.signals
            .upgrade()
            .is_some_and(|signals| signals.building.load(Ordering::Acquire))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub entries: usize,
    /// Whether folders are being read, so that something may still be missing.
    pub reading: bool,
    pub memory: Memory,
}

#[derive(Clone, Debug)]
pub enum Event {
    Answer(Box<Answer>),
    State(State),
}

/// Sources get this long to deliver their last news before the file is written.
const PATIENCE: Duration = Duration::from_secs(1);
/// Folders that could not be reached are tried again at most this often.
const RETRY: Duration = Duration::from_secs(30);

type Report = Arc<dyn Fn(Event) + Send + Sync>;

/// The present time where the person is.
pub fn local_now() -> Moment {
    let now = unsafe { GetLocalTime() };
    Moment {
        date: Date {
            year: now.wYear.into(),
            month: now.wMonth as u8,
            day: now.wDay as u8,
        },
        minute: now.wHour * 60 + now.wMinute,
    }
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

/// Seconds since 1970 of the midnight that begins a day here.
fn midnight(date: Date) -> i64 {
    let local = SYSTEMTIME {
        wYear: date.year.clamp(1601, 9999) as u16,
        wMonth: date.month.into(),
        wDay: date.day.into(),
        ..Default::default()
    };
    let mut time = SYSTEMTIME::default();
    let mut file = FILETIME::default();
    let done = unsafe {
        TzSpecificLocalTimeToSystemTimeEx(None, &local, &mut time)
            .and_then(|()| SystemTimeToFileTime(&time, &mut file))
    };
    if done.is_err() {
        return date.days() * 86_400;
    }
    let ticks = i64::from(file.dwHighDateTime) << 32 | i64::from(file.dwLowDateTime);
    ticks / 10_000_000 - 11_644_473_600
}

pub(crate) struct Shared {
    pub(crate) shelf: Shelf,
    commands: Commands,
    pub(crate) signals: Arc<Signals>,
    asked: Mutex<Option<(u64, Ask)>>,
    bell: Condvar,
    pub(crate) newest: AtomicU64,
    pub(crate) contents: Mutex<Option<(u64, String, usize)>>,
    rests: AtomicBool,
    pub(crate) reading: AtomicBool,
    /// Uses and the wish to save, handed to the keeper without waiting.
    wishes: Mutex<Vec<Wish>>,
    pub(crate) report: Report,
}

enum Wish {
    Used(Wide),
    Save,
}

/// Owns the index and its threads. Dropping it ends them and writes the file if something changed.
pub struct Finder {
    shared: Arc<Shared>,
    keeper: Option<SyncSender<Message>>,
    refreshed: Mutex<Option<Instant>>,
    threads: Vec<JoinHandle<()>>,
}

impl Finder {
    /// Loads the index and lets the sources bring it up to date. Reports arrive on other threads.
    pub fn start(
        file: &Path,
        sources: Vec<Box<dyn Source>>,
        commands: Commands,
        report: impl Fn(Event) + Send + Sync + 'static,
    ) -> std::io::Result<Finder> {
        let shared = Arc::new(Shared {
            shelf: Shelf::new(Index::new()),
            commands,
            signals: Arc::new(Signals::for_file(file)),
            asked: Mutex::new(None),
            bell: Condvar::new(),
            newest: AtomicU64::new(0),
            contents: Mutex::default(),
            rests: AtomicBool::new(false),
            reading: AtomicBool::new(true),
            wishes: Mutex::default(),
            report: Arc::new(report),
        });
        // An answer may precede the first state event. Until the file is
        // loaded that answer, too, is from an incomplete index.
        shared.signals.building.store(true, Ordering::Release);
        if sources.iter().any(|source| source.serves_folders()) {
            crate::below::serve(&shared);
        }
        let (sender, receiver) = sync_channel(16);
        let mut finder = Finder {
            shared: shared.clone(),
            keeper: Some(sender.clone()),
            refreshed: Mutex::default(),
            threads: Vec::new(),
        };
        let thread = |name: &str| std::thread::Builder::new().name(name.to_owned());
        let file = file.to_owned();
        let kept = shared.clone();
        finder.threads.push(
            thread("index keeper").spawn(move || keep(&kept, file, sources, sender, &receiver))?,
        );
        finder
            .threads
            .push(thread("index search").spawn(move || answer_all(&shared))?);
        Ok(finder)
    }

    /// Looks for something new and forgets the question before. The answer comes as an event.
    pub fn ask(&self, ask: Ask) -> u64 {
        let mut asked = lock(&self.shared.asked);
        let mut contents = lock(&self.shared.contents);
        // Index changes prompt the bar to ask again. Those should not keep a
        // long document search restarting at the first file on a busy disk.
        if let Some((id, text, limit)) = contents.as_ref()
            && self.shared.newest.load(Ordering::Acquire) == *id
            && ask.text == *text
            && ask.limit == *limit
        {
            return *id;
        }
        let id = self.shared.newest.fetch_add(1, Ordering::AcqRel) + 1;
        *contents = crate::inside::phrase(&ask.text).map(|_| (id, ask.text.clone(), ask.limit));
        drop(contents);
        *asked = Some((id, ask));
        drop(asked);
        self.shared.bell.notify_one();
        id
    }

    /// Calls off the last question.
    pub fn cancel(&self) {
        let mut asked = lock(&self.shared.asked);
        self.shared.newest.fetch_add(1, Ordering::AcqRel);
        *lock(&self.shared.contents) = None;
        *asked = None;
    }

    /// Remembers that somebody opened a hit, so that it comes earlier next time.
    pub fn used(&self, path: &Path) {
        self.wish(Wish::Used(path.as_os_str().encode_wide().collect()));
    }

    /// Has the file brought up to date in the background. Dropping the finder does the same and
    /// waits for it, which is the better choice when Windows shuts down.
    pub fn save(&self) {
        self.wish(Wish::Save);
        // Sources that keep a bookmark deliver what they know first.
        self.shared.signals.ring();
    }

    /// Tries folders again that could not be reached, for when the line is opened. Everything else is followed all the
    /// time, so mostly there is nothing to do.
    pub fn refresh(&self) {
        let mut last = lock(&self.refreshed);
        if self.shared.signals.is_missing_something()
            && last.is_none_or(|last| last.elapsed() > RETRY)
        {
            *last = Some(Instant::now());
            self.shared.signals.ring();
        }
    }

    /// Gives back memory that only makes the next answer a little faster, for when the line is closed.
    pub fn rest(&self) {
        self.shared.rests.store(true, Ordering::Release);
        // Takes the lock, so that the thread cannot miss the bell on its way to sleep.
        drop(lock(&self.shared.asked));
        self.shared.bell.notify_one();
    }

    /// Counts folders waiting for another attempt and deliberately excluded caches.
    /// Only for diagnostics, since counting the latter visits the whole index.
    pub fn skipped_folders(&self) -> (usize, usize) {
        let deferred = self.shared.signals.deferred.load(Ordering::Acquire);
        let caches = self.shared.shelf.read(|index| {
            (0..index.len() as u32)
                .filter(|&id| index.kind(id) == Kind::Folder && index.is_shut(id))
                .count()
        });
        (deferred, caches)
    }

    pub fn state(&self) -> State {
        state(&self.shared)
    }

    fn wish(&self, wish: Wish) {
        lock(&self.shared.wishes).push(wish);
        if let Some(keeper) = &self.keeper {
            // A full queue means that the keeper is awake and will look anyway.
            let _ = keeper.try_send(Message::Wish);
        }
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.shared.signals.close();
        self.cancel();
        self.shared.bell.notify_all();
        if let Some(keeper) = self.keeper.take() {
            let _ = keeper.try_send(Message::Wish);
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn state(shared: &Shared) -> State {
    let reading = shared.reading.load(Ordering::Acquire);
    shared.shelf.read(|index| State {
        entries: index.count(),
        reading,
        memory: index.memory(),
    })
}

fn keep(
    shared: &Shared,
    file: PathBuf,
    mut sources: Vec<Box<dyn Source>>,
    sender: SyncSender<Message>,
    messages: &Receiver<Message>,
) {
    let mut loaded = saved::load(&file);
    let drives = loaded.index.as_ref().is_some_and(|index| {
        index
            .roots()
            .iter()
            .any(|(_, root)| matches!(root.as_slice(), [_, 58, 92]))
    });
    if drives
        && !sources.iter_mut().enumerate().any(|(number, source)| {
            let bookmark = loaded
                .bookmarks
                .iter()
                .find(|(id, _)| *id as usize == number)
                .map(|(_, bytes)| bytes.as_slice());
            source.accepts_drives(bookmark)
        })
    {
        loaded.index = None;
        loaded.place = None;
        loaded.bookmarks.clear();
    }
    // A bare marker is a memory checkpoint without any verified root.
    // After a crash, do not even briefly serve its unverified entries.
    if loaded
        .bookmarks
        .iter()
        .any(|(_, bytes)| bytes == crate::journal::PARTIAL)
    {
        loaded.index = None;
        loaded.place = None;
        loaded.bookmarks.clear();
    }
    let index = loaded.index.take();
    let fresh = index.is_none();
    let partial = loaded
        .bookmarks
        .iter()
        .any(|(_, bytes)| bytes.starts_with(crate::journal::PARTIAL));
    shared
        .signals
        .building
        .store(fresh || partial, Ordering::Release);
    if let Some(index) = index {
        shared.shelf.replace(index);
    }
    let mut keeper = Keeper::new(&shared.shelf, file, sources.len(), loaded);
    if fresh || partial {
        keeper.building = Some(&shared.signals);
        crate::scan::below_normal();
    }
    (shared.report)(Event::State(state(shared)));
    for (number, source) in sources.into_iter().enumerate() {
        let desk = Desk {
            source: number,
            signals: shared.signals.clone(),
            keeper: sender.clone(),
            fresh,
            bookmark: keeper.bookmark(number).map(<[u8]>::to_vec),
        };
        let thread = std::thread::Builder::new().name("index source".to_owned());
        // Without its thread the source stays silent and the index serves what it knows.
        let _ = thread.stack_size(1 << 19).spawn(move || {
            if fresh || partial {
                crate::scan::below_normal();
            }
            if desk.can_scan() {
                source.run(desk);
            }
        });
    }
    drop(sender);
    let mut progress = Instant::now();
    let mut end = None;
    let mut save_by: Option<Instant> = None;
    loop {
        // A source may hang on a drive that does not answer. The end does not wait for that long.
        if shared.signals.closed() {
            end.get_or_insert_with(|| Instant::now() + PATIENCE);
        }
        let wake = save_by.into_iter().chain(keeper.save_deadline()).min();
        let message = match end.or(wake) {
            Some(by) => messages.recv_timeout(by.saturating_duration_since(Instant::now())),
            None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match message {
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) if end.is_some() => break,
            _ => {}
        }
        for wish in std::mem::take(&mut *lock(&shared.wishes)) {
            match wish {
                Wish::Used(path) => {
                    keeper.used(&path, unix_now().clamp(0, i64::from(u32::MAX)) as u32);
                }
                Wish::Save => save_by = Some(Instant::now() + PATIENCE),
            }
        }
        if let Ok(Message::From(source, delivery)) = message {
            if keeper.building.is_some() {
                shared.signals.yield_to_input();
            }
            let changed = keeper.take(source, delivery);
            if changed
                || (shared.signals.building.load(Ordering::Acquire)
                    && progress.elapsed() >= Duration::from_millis(500))
            {
                progress = Instant::now();
                if !keeper.is_reading() {
                    keeper.building = None;
                    shared.signals.building.store(false, Ordering::Release);
                }
                shared.reading.store(keeper.is_reading(), Ordering::Release);
                (shared.report)(Event::State(state(shared)));
            }
        }
        if save_by.is_some_and(|by| by <= Instant::now())
            || keeper
                .save_deadline()
                .is_some_and(|by| by <= Instant::now())
        {
            save_by = None;
            keeper.save_if_changed();
            keeper.lean_on_file();
        }
    }
    keeper.save_if_changed();
}

fn answer_all(shared: &Arc<Shared>) {
    hurry();
    let mut search = Search::default();
    let mut last = String::new();
    loop {
        let (id, ask) = {
            let mut asked = lock(&shared.asked);
            loop {
                if shared.signals.closed() {
                    return;
                }
                if let Some(next) = asked.take() {
                    break next;
                }
                if shared.rests.swap(false, Ordering::AcqRel) {
                    search.rest();
                    last.clear();
                    shared.shelf.read(Index::let_rest);
                }
                asked = shared
                    .bell
                    .wait(asked)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        // An automatic refresh of the same question must not starve its own scan.
        if ask.text != last {
            shared.signals.interacting();
            last.clone_from(&ask.text);
        }
        let live = || shared.newest.load(Ordering::Relaxed) == id;
        if let Some(phrase) = crate::inside::phrase(&ask.text) {
            crate::inside::start(shared, id, &ask, phrase);
            continue;
        }
        let begin = Instant::now();
        let answer = shared.shelf.read(|index| {
            search.on_version(shared.shelf.version());
            answer(index, &mut search, &shared.commands, &ask, &live)
        });
        if let Some(mut answer) = answer
            && live()
        {
            answer.id = id;
            answer.signals = Arc::downgrade(&shared.signals);
            answer.took = begin.elapsed();
            (shared.report)(Event::Answer(Box::new(answer)));
        }
    }
}

/// What the empty line shows.
const DOCUMENTS: [Kind; 9] = [
    Kind::Picture,
    Kind::Movie,
    Kind::Pdf,
    Kind::Excel,
    Kind::Table,
    Kind::Word,
    Kind::Slides,
    Kind::Hangul,
    Kind::Archive,
];

pub(crate) fn answer(
    index: &Index,
    search: &mut Search,
    commands: &Commands,
    ask: &Ask,
    live: &(dyn Fn() -> bool + Sync),
) -> Option<Answer> {
    let read = |search: &Search, plain| {
        let reader = Reader {
            now: ask.now,
            folder: &|word| search.folder_called(index, word, live),
            commands,
        };
        if plain == Plain::Nothing {
            reader.read(&ask.text)
        } else {
            reader.read_as(&ask.text, plain)
        }
    };
    let near = ask
        .near
        .as_ref()
        .and_then(|near| index.find_path(&near.as_os_str().encode_wide().collect::<Wide>()));
    let run = |search: &mut Search, line: &Line| {
        let question = match (line.files(), &line.reading) {
            (Some(files), _) => question(files, ask.limit),
            (None, Reading::Empty) => Question {
                kinds: Kinds::of(&DOCUMENTS),
                limit: ask.limit,
                ..Question::default()
            },
            (None, _) => return Some(Default::default()),
        };
        search.run(index, near, &question, unix_now(), live)
    };
    let mut line = read(search, Plain::Nothing);
    let mut found = run(search, &line)?;
    if found.total == 0 && matches!(line.reading, Reading::Files(_)) {
        // Perhaps a word was only a name after all.
        for plain in [Plain::Folders, Plain::FoldersAndKinds, Plain::Everything] {
            let other = read(search, plain);
            if other == line {
                continue;
            }
            let more = run(search, &other)?;
            if more.total > 0 {
                (line, found) = (other, more);
                break;
            }
        }
    }
    let hits = found
        .best
        .iter()
        .map(|&(id, points)| index.hit(id, points))
        .collect();
    Some(Answer {
        id: 0,
        line,
        hits,
        total: found.total,
        kinds: found.kinds,
        took: Duration::ZERO,
        entries: index.count(),
        signals: Default::default(),
    })
}

fn question(files: &Files, limit: usize) -> Question {
    Question {
        words: files.words.clone(),
        kinds: files.kinds,
        kind_word: files.kind_word.clone(),
        time: files
            .time
            .map(|(from, to)| midnight(from)..midnight(to.plus(1))),
        time_word: files.time_word.clone(),
        folder: files.folder.clone(),
        limit,
    }
}
