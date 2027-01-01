//! The windows of all programs, and what can be done with them.

mod act;
mod apps;
mod borrowed;
pub mod colours;
mod helper;
pub mod jumps;
mod list;
mod looks;
mod pins;
mod program;
mod recent;
mod rules;
mod settings_visit;
mod start;
mod thumbnail;
mod tracker;

pub use crate::explorer::leave_in_explorer;
pub use borrowed::trellis_path;
pub use helper::serve_looks;
pub use list::{Action, Call, Entry, Group, List, WindowChange};
pub use looks::{Look, file_icon, icon_of};
pub use pins::{Pin, Pins};
pub use program::{Program, is_start};
pub use recent::Recent;
pub use settings_visit::SettingsVisit;
pub use start::{Start, Target, select_file};
pub use thumbnail::Thumbnail;

pub(crate) use looks::described;
pub(crate) use program::{Process, process_of};
pub(crate) use recent::recent_of;
pub(crate) use rules::{Cloak, Facts, seen_frame};
pub(crate) use start::{execute, start_now};
pub(crate) use tracker::{Tracker, title, top_windows};

use crate::errands::Errands;
use crate::pump::{Pump, lock};
use crate::{Event, Sink, Trouble, WindowId};
use std::sync::{Arc, Mutex};

pub(crate) fn bring_now(window: WindowId) -> ::windows::core::Result<()> {
    act::carry_out(Action::Bring, window.handle())
}

pub struct Windows {
    list: Arc<Mutex<List>>,
    sink: Sink,
    acts: Errands,
    starts: Errands,
    files: Errands,
    looks: Errands,
    tracker: Pump<Tracker>,
}

impl Windows {
    pub(crate) fn start(sink: Sink, trouble: Trouble) -> std::io::Result<Windows> {
        let list = Arc::<Mutex<List>>::default();
        let own = sink.clone();
        let tell = Box::new(move |change| own(Event::Windows(change)));
        let tracker = Tracker::start(list.clone(), tell, trouble)?;
        let (acts, looks) = (
            Errands::new("window actions"),
            Errands::new("program icons"),
        );
        Ok(Windows {
            list,
            sink,
            acts,
            starts: Errands::new("program starts"),
            files: Errands::new("open files"),
            looks,
            tracker,
        })
    }

    /// The windows as they are now.
    pub fn list(&self) -> List {
        lock(&self.list).clone()
    }

    /// The user turned to this program, so its hidden windows need not call any longer.
    pub fn answered(&self, process: u32) {
        let change = lock(&self.list).answer(|call| call.process == process);
        if let Some(change) = change {
            (self.sink)(Event::Windows(change));
        }
    }

    /// Titles change many times a minute, which only matters while somebody can read them. On at the start.
    pub fn follow_titles(&self, on: bool) {
        self.tracker.run(move |tracker| tracker.follow_titles(on));
    }

    /// Also follows owned dialogs, which have no place in the list of programs.
    pub fn watch_frames(&self, tell: Option<Box<dyn Fn(WindowId) + Send>>) {
        self.tracker.run(move |tracker| tracker.watch_frames(tell));
    }

    /// A top-level window first appeared. Tell before looking up the program or its title.
    pub(crate) fn watch_new(&self, tell: impl Fn(WindowId) + Send + 'static) {
        self.tracker
            .run(move |tracker| tracker.opened = Some(Box::new(tell)));
    }

    /// Brings the window to the front, also out of the taskbar.
    pub fn bring(&self, window: WindowId) {
        self.act(Action::Bring, window);
    }

    pub fn minimize(&self, window: WindowId) {
        self.act(Action::Minimize, window);
    }

    /// Asks the program to close its window. It may ask the user first.
    pub fn close(&self, window: WindowId) {
        self.act(Action::Close, window);
    }

    fn act(&self, action: Action, window: WindowId) {
        let sink = self.sink.clone();
        self.acts.run(move || {
            if act::carry_out(action, window.handle()).is_err() {
                sink(Event::Windows(WindowChange::Refused {
                    window: Some(window),
                    action,
                }));
            }
        });
    }

    /// Starts a program or opens a file or a folder with the program that belongs to it.
    pub fn start_program(&self, start: Start) {
        let sink = self.sink.clone();
        // COM activation and shell launch handlers can block. Never queue
        // focus, minimize or close for an existing window behind a launch.
        self.starts.run(move || {
            if start_now(&start).is_err() {
                sink(Event::Windows(WindowChange::Refused {
                    window: None,
                    action: Action::Start,
                }));
            }
        });
    }

    /// Starts an app of a package. Windows can take most of a minute to refuse
    /// one, so it gets a thread of its own and no other start waits for it.
    pub fn start_store_app(&self, start: Start, refused: impl FnOnce() + Send + 'static) {
        let thread = std::thread::Builder::new().name("app start".into());
        let _ = thread.spawn(move || {
            let _pixels = crate::monitors::TruePixels::new();
            let _apartment = crate::pump::Apartment::single();
            if start::start_store_app(&start).is_err() {
                refused();
            }
        });
    }

    /// Returns the original path when a file browser should show it instead.
    pub fn open_file(
        &self,
        path: std::path::PathBuf,
        answer: impl FnOnce(windows::core::Result<Option<std::path::PathBuf>>) + Send + 'static,
    ) {
        // A missing drive or offline share must not hold up switching windows.
        self.files
            .run(move || answer(start::open_file(path, start_now)));
    }

    /// The name and the icon of a program, with the side of the icon in pixels. The answer comes on a worker.
    /// A window helps when the program itself has no icon.
    pub fn look(
        &self,
        program: Arc<Program>,
        window: Option<WindowId>,
        side: u32,
        answer: impl FnOnce(Look) + Send + 'static,
    ) {
        self.looks
            .run(move || answer(helper::look_of(&program, window, side)));
    }

    /// Files that were used with the program lately, newest first. The answer comes on a worker.
    pub fn recent(&self, program: Arc<Program>, answer: impl FnOnce(Vec<Recent>) + Send + 'static) {
        self.looks
            .run(move || answer(helper::recent_files(&program)));
    }

    /// What the user pinned to the taskbar of Windows, for the first start. The answer comes on a worker.
    pub fn taskbar_pins(&self, answer: impl FnOnce(Vec<Pin>) + Send + 'static) {
        self.looks.run(move || answer(helper::taskbar_pins()));
    }
}

#[cfg(test)]
pub(crate) mod tests;
