//! Brings the results of both engines to the window thread.

use crate::goal::LookedUp;
use crate::settings;
use crate::store::Store;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use trellis_actions::Actions;
use trellis_actions::api::{ActionEvent, ClipboardFiles, Failure};
use trellis_files::Files;
use trellis_files::api::FilesEvent;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Posted to the window when results wait.
pub const WM_RESULTS: u32 = WM_APP + 1;
/// So many questions to the world outside may wait for an answer at the same time.
const QUESTIONS: usize = 8;

pub struct Waiting(pub trellis_actions::locks::Waiting);
impl std::fmt::Debug for Waiting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Waiting")
    }
}
#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // Never many at the same time, and the app takes them by value.
pub enum Event {
    Files(FilesEvent),
    Windows(crate::integrations::Reply),
    Properties(Arc<AtomicBool>, crate::properties::Reply),
    Unblocked(bool),
    Actions(ActionEvent),
    Names {
        field: u64,
        pattern: trellis_actions::naming::Pattern,
        plan: Vec<trellis_actions::naming::Planned>,
    },
    Holders(Box<crate::held::Retry>, Vec<trellis_actions::locks::Holder>),
    Waiting(trellis_actions::api::ActionId, Waiting),
    Released(trellis_actions::api::ActionId, trellis_actions::locks::Release),
    NoWindow(trellis_actions::api::ActionId, u32),
    Changed(trellis_actions::api::ActionId),
    LookedUp(LookedUp),
    Associations(bool),
    /// The files on the clipboard, for a folder.
    Pasted {
        files: Result<Option<ClipboardFiles>, Failure>,
        into: PathBuf,
        /// How often files had gone to the clipboard from here when this was asked.
        copies: u64,
    },
    /// The text on the clipboard, for the field it was read for.
    PastedText {
        text: Result<Option<String>, Failure>,
        field: u64,
    },
    /// One of Trellis's own files could not be written.
    NotSaved(&'static str),
}

#[derive(Default)]
pub struct Results {
    waiting: Mutex<Vec<Event>>,
    window: AtomicIsize,
    announced: AtomicBool,
}

impl Results {
    /// From now on the window is told about new results.
    pub fn announce_to(&self, window: isize) {
        self.window.store(window, Ordering::Release);
        self.announced.store(true, Ordering::Release);
        self.post(window);
    }

    pub fn take(&self) -> Vec<Event> {
        self.announced.store(false, Ordering::Release);
        std::mem::take(&mut *self.waiting.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
    }

    pub fn push(&self, event: Event) {
        self.waiting.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(event);
        let window = self.window.load(Ordering::Acquire);
        if window != 0 && !self.announced.swap(true, Ordering::AcqRel) {
            self.post(window);
        }
    }

    fn post(&self, window: isize) {
        let _ = unsafe { PostMessageW(Some(HWND(window as *mut _)), WM_RESULTS, WPARAM(0), LPARAM(0)) };
    }
}

pub struct Engine {
    pub files: Files,
    pub actions: Actions,
    pub results: Arc<Results>,
    pub store: Store,
    /// Everybody who still waits for an answer has a share of this.
    questions: Arc<()>,
}

impl Engine {
    pub fn start() -> Engine {
        Engine::with(settings::folder().map(|folder| folder.join("unfinished.txt")))
    }

    /// For a window that lives for one question beside the usual one. It reads the settings and keeps nothing.
    pub fn for_a_question() -> Engine {
        let mut engine = Engine::with(None);
        engine.store.stop_writing();
        engine
    }

    /// The file notes large copies that are not finished yet.
    fn with(unfinished: Option<PathBuf>) -> Engine {
        let results = Arc::new(Results::default());
        let (reads, writes, saves) = (results.clone(), results.clone(), results.clone());
        let files = Files::start(move |event| reads.push(Event::Files(event)));
        let reader = files.clone();
        let actions =
            Actions::start(move |event| writes.push(Event::Actions(event)), move |path| reader.release_below(path), unfinished);
        let store =
            Store::open(settings::folder().map(|folder| folder.to_owned()), move |name| saves.push(Event::NotSaved(name)));
        Engine { files, actions, results, store, questions: Arc::default() }
    }

    /// Asks something that may take long, such as a server or the clipboard of a busy program. The question
    /// runs on a thread of its own and brings its answer to the results. Returns false when too many wait
    /// already.
    pub fn ask(&self, question: impl FnOnce(&Results) + Send + 'static) -> bool {
        if Arc::strong_count(&self.questions) > QUESTIONS {
            return false;
        }
        let (share, results) = (self.questions.clone(), self.results.clone());
        let work = move || {
            question(&results);
            drop(share);
        };
        std::thread::Builder::new().name("question".to_owned()).spawn(work).is_ok()
    }
}
