//! Choosing a folder for another program. The window shows the same columns as always, without anything that
//! would touch the files in them, and ends with the answer.

use crate::app::*;
use crate::engine::Engine;
use crate::icons::Icon;
use crate::settings::{Beginning, Group, Settings};
use std::path::{Path, PathBuf};
use std::time::Instant;
use trellis_words::words;

pub mod browser;
use browser::{Browser, Mode};

/// The names of folders need this much room, however narrow the sidebar of the usual window is.
const SIDEBAR: f32 = 212.0;

/// What the other program asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    /// Its window, which takes no input until there is an answer.
    pub owner: Option<isize>,
    pub start: Option<PathBuf>,
    /// Folders it used lately, the newest first.
    pub recent: Vec<PathBuf>,
    /// What the folder is for, and what the main button then does.
    pub title: Option<String>,
    pub button: Option<String>,
}

pub struct Choosing {
    pub(crate) browser: Option<Browser>,
    pub recent: Vec<PathBuf>,
    pub title: String,
    pub button: String,
    /// Folders that were made here. Only they can get another name, since the usual window keeps the tags and
    /// favourites of all others and would not hear of it.
    pub made: Vec<PathBuf>,
    /// The folder the user decided on. It may still have to be read, or its new name is on the way to the disk.
    pub wanted: Option<PathBuf>,
    pub answer: Option<PathBuf>,
}

impl App {
    /// An app that does nothing but ask for a folder. It looks like the usual one and keeps nothing.
    pub fn to_choose(engine: Engine, settings: Settings, question: Question, now: Instant) -> App {
        Self::picker(engine, settings, question, None, now)
    }

    fn picker(engine: Engine, settings: Settings, question: Question, browser: Option<Browser>, now: Instant) -> App {
        let mut settings = Settings {
            tabs: Vec::new(),
            beginning: Beginning::First,
            group: Group::None,
            tiles: false,
            details: false,
            preview: false,
            window: None,
            sidebar_width: settings.sidebar_width.max(SIDEBAR),
            ..settings
        };
        settings.favorites.retain(|favorite| Path::new(&favorite.path).is_absolute());
        let start = question.start.or_else(|| question.recent.first().cloned());
        let choosing = Choosing {
            browser,
            recent: question.recent,
            title: question.title.unwrap_or_else(|| words().choose_title.into()),
            button: question.button.unwrap_or_else(|| words().choose_folder.into()),
            made: Vec::new(),
            wanted: None,
            answer: None,
        };
        let tags = choosing.browser.as_ref().map(|_| crate::tags::Tags::default());
        App::with_tags(engine, settings, start, Some(choosing), now, tags)
    }

    /// The folder the main button gives back. That is the one chosen where the keyboard is, or else the one whose
    /// content the keyboard is in. A search changes nothing until one of its results is chosen.
    pub fn chosen_folder(&self) -> Option<PathBuf> {
        if let Some(find) = self.found()
            && let Some(found) = find.selection.chosen.first().and_then(|row| find.found.get(*row))
        {
            return Some(found.folder.join(&found.entry.name));
        }
        let pane = self.pane();
        let column = pane.column()?;
        // Its new name is known before the list shows it.
        let named = column.reveal.as_ref().filter(|reveal| reveal.shown.is_empty() && pane.is_still_at(&reveal.since));
        let named = named.and_then(|reveal| reveal.names.first());
        let name = named.or_else(|| column.chosen().next().map(|entry| &entry.name));
        Some(name.map_or_else(|| column.path.clone(), |name| column.path.join(name)))
    }

    /// Whether the folder can be opened. None while nobody knows yet.
    pub fn can_open(&self, folder: &Path) -> Option<bool> {
        match self.pane().columns.iter().find(|column| column.path == folder) {
            Some(column) if column.failure.is_some() => Some(false),
            Some(column) => column.listing.is_some().then_some(true),
            // A search found it, and no column shows it.
            None => self.found().map(|_| true),
        }
    }

    /// The user takes the folder that is chosen now.
    pub fn decide(&mut self) {
        if self.browser_mode() == Some(Mode::Files) {
            self.pick_files();
            return;
        }
        if self.browser_mode() == Some(Mode::Save) && !browser::valid_name(self.save_name()) {
            self.edit_save_name();
            return;
        }
        // A folder that is just being made gets its name first.
        if self.asked.values().any(|asked| asked.renamed.is_none()) {
            return;
        }
        let folder = self.chosen_folder();
        if let Some(choosing) = &mut self.choosing {
            choosing.wanted = folder;
            self.answer_when_ready();
        }
    }

    /// Whoever goes on after the decision did not mean it.
    pub fn reconsider(&mut self) {
        if let Some(choosing) = &mut self.choosing {
            choosing.wanted = None;
        }
    }

    /// Ends with the folder that was decided on, as soon as it was read and has its name.
    pub fn answer_when_ready(&mut self) {
        let wanted = self.choosing.as_ref().and_then(|choosing| choosing.wanted.clone());
        let Some(folder) = wanted.filter(|_| !self.is_busy()) else {
            return;
        };
        let can_open = self.can_open(&folder);
        if let (Some(can_open), Some(choosing)) = (can_open, &mut self.choosing) {
            choosing.wanted = None;
            if can_open {
                choosing.answer = Some(folder);
                self.requests.push(Request::Close);
            }
        }
    }

    /// What works while a folder is chosen. New folders are all it can do to a disk.
    pub fn allows(&self, command: Command) -> bool {
        use Command::*;
        let Some(choosing) = &self.choosing else { return true };
        if choosing.browser.is_some() {
            return matches!(
                command,
                GiveFolder | Open | Refresh | ShowHidden | Back | Forward | Parent | Find | EditPath | Quit | Visit(_) | Computer
            ) || command == ChooseAll && self.browser_mode() == Some(Mode::Files);
        }
        match command {
            GiveFolder | Open | NewFolder | Undo | CopyPath | Refresh | ShowHidden | Back | Forward | Parent | Find
            | EditPath | Quit | Visit(_) | Computer => true,
            Rename => self.chosen_folder().is_some_and(|folder| choosing.made.contains(&folder)),
            _ => false,
        }
    }

    /// Opens the chosen folder when only a search shows it. Returns where a new folder belongs.
    pub fn open_chosen(&mut self) -> Option<PathBuf> {
        let folder = self.choosing.as_ref().and_then(|_| self.chosen_folder())?;
        if self.found().is_some() {
            self.go_to_path(&folder);
        }
        Some(folder)
    }

    /// The menu for a folder, or for the space beside the names.
    pub fn choosing_menu(&self, context: &Context) -> Vec<MenuEntry> {
        use Command::*;
        if self.browser_mode().is_some() {
            let hidden = self.entry(ShowHidden, words().show_hidden, Icon::Check, "Ctrl+H");
            return vec![
                self.entry(Refresh, words().refresh, Icon::Refresh, "F5"),
                MenuEntry { icon: None, checked: self.settings.show_hidden, ..hidden },
            ];
        }
        let line = |entry: MenuEntry| MenuEntry { line_before: true, ..entry };
        let new = self.entry(NewFolder, words().new_folder, Icon::Plus, "Ctrl+Shift+N");
        let copy = self.entry(CopyPath, words().copy_path, Icon::Link, "Ctrl+Shift+C");
        if context.one_folder() {
            let inside = MenuEntry { text: words().new_inside.to_owned(), ..new };
            let rename = self.entry(Rename, words().rename, Icon::Pencil, "F2");
            return [rename].into_iter().filter(|_| self.allows(Rename)).chain([copy, inside]).collect();
        }
        let hidden = self.entry(ShowHidden, words().show_hidden, Icon::Check, "Ctrl+H");
        let hidden = MenuEntry { icon: None, checked: self.settings.show_hidden, ..hidden };
        vec![new, copy, line(self.entry(Refresh, words().refresh, Icon::Refresh, "F5")), hidden]
    }
}
