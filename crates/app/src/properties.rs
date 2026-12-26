//! Properties belongs to the selection as it was when the card opened.
mod read;

use crate::{
    app::{App, Asked, Mods, Purpose, Request},
    canvas::composed,
    engine::Event,
    format, system,
    text_field::TextField,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use trellis_actions::{
    InternetMark,
    api::{self, Attributes},
};
use trellis_files::{
    api::{Entry, FileTime},
    properties::{Count, Volume},
};
use trellis_words::words;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Default)]
pub(crate) struct Detached {
    pub native: Vec<PathBuf>,
    pub unblocking: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Name,
    Copy,
    Program,
    Target,
    Unblock,
    ReadOnly,
    Hidden,
    Native,
    Done,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    On,
    Off,
    Mixed,
}
impl Tick {
    fn include(value: &mut Option<Self>, on: bool) {
        let next = if on { Self::On } else { Self::Off };
        *value = Some(if value.is_none_or(|old| old == next) { next } else { Self::Mixed });
    }

    fn toggle(self, initial: Option<Self>) -> Self {
        match self {
            Self::On => Self::Off,
            Self::Off if initial == Some(Self::Mixed) => Self::Mixed,
            _ => Self::On,
        }
    }

    fn edit(self, original: Self) -> Option<bool> {
        (self != original && self != Self::Mixed).then_some(self == Self::On)
    }
}

#[derive(Default, Debug)]
pub struct Details {
    pub entry: Option<Entry>,
    pub items: Vec<Attributes>,
    pub kind: String,
    pub location: Option<PathBuf>,
    pub program: Option<String>,
    pub target: Option<PathBuf>,
    pub disk: Option<u64>,
    pub accessed: FileTime,
    pub count: Count,
    pub read_only: Option<Tick>,
    pub hidden: Option<Tick>,
    pub mark: Option<InternetMark>,
}

#[derive(Debug)]
pub enum Reply {
    Native,
    Drive(Volume),
    Items(Box<Details>),
    Count(Count),
}

pub struct Card {
    pub paths: Arc<Vec<PathBuf>>,
    pub details: Option<Box<Details>>,
    pub drive: Option<Volume>,
    pub focus: Button,
    pub controls: Vec<Button>,
    pub read_only: Option<Tick>,
    pub hidden: Option<Tick>,
    pub confirm: bool,
    pub copied: bool,
    pub since: Instant,
    pub first: usize,
    pub visible: usize,
    pub rows: usize,
    pub follow: bool,
    stop: Arc<AtomicBool>,
}

impl Drop for Card {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Card {
    pub fn new(paths: Vec<PathBuf>, since: Instant) -> Self {
        Self {
            paths: Arc::new(paths),
            since,
            details: None,
            drive: None,
            read_only: None,
            hidden: None,
            focus: Button::Done,
            controls: Vec::new(),
            first: 0,
            visible: 0,
            rows: 0,
            follow: false,
            confirm: false,
            copied: false,
            stop: Arc::default(),
        }
    }

    pub fn show(&mut self, details: Box<Details>) {
        self.read_only = details.read_only;
        self.hidden = details.hidden;
        self.details = Some(details);
    }

    pub fn changes(&self) -> (Option<bool>, Option<bool>) {
        let Some(details) = &self.details else { return (None, None) };
        let edited = |before: Option<Tick>, now: Option<Tick>| now.zip(before).and_then(|(now, old)| now.edit(old));
        (edited(details.read_only, self.read_only), edited(details.hidden, self.hidden))
    }

    pub fn dirty(&self) -> bool {
        self.changes() != (None, None)
    }

    pub fn scroll(&mut self, by: isize) {
        self.first = self.first.saturating_add_signed(by).min(self.rows.saturating_sub(self.visible));
        self.follow = false;
    }

    fn step(&mut self, back: bool) {
        let n = self.controls.len();
        if n == 0 {
            return;
        }
        let i = self.controls.iter().position(|b| *b == self.focus).unwrap_or(0);
        self.focus = self.controls[(i + if back { n - 1 } else { 1 }) % n];
        self.follow = true;
        self.confirm = false;
    }
}

impl App {
    pub(crate) fn accepts_property_text(&self) -> bool {
        self.properties.as_ref().is_none_or(|card| card.focus == Button::Name && self.editing.is_some())
    }
    fn native_properties(&mut self, paths: Vec<PathBuf>) {
        if system::trial() {
            self.say(words().properties_failed, None, true);
        } else if let Some(window) = &mut self.detached {
            window.native = paths;
            self.close();
        } else {
            self.engine.actions.show_properties(paths);
        }
    }

    pub(crate) fn show_properties(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.end_editing();
        self.menu = None;
        self.follow_due = None;
        self.large = None;
        self.settings_open = None;
        self.first_click = None;
        if paths.iter().any(|p| !p.is_absolute() || p.parent().is_none() && (paths.len() != 1 || !system::places::disk(p))) {
            self.native_properties(paths);
            return;
        }
        let card = Card::new(paths, self.now);
        let paths = card.paths.clone();
        let stop = card.stop.clone();
        if self.engine.ask(move |results| read::inspect(&paths, stop, results)) {
            self.properties = Some(Box::new(card));
        } else {
            self.say(words().paths_busy, None, true);
        }
    }

    pub(crate) fn close_properties(&mut self) {
        if self.detached.is_some() {
            self.close();
            return;
        }
        if self.properties.take().is_some() {
            self.cancel_editing();
            self.dirty = true;
        }
    }

    pub(crate) fn refresh_properties(&mut self, renamed: Option<&PathBuf>) {
        let (Some(window), Some(card)) = (&mut self.detached, &self.properties) else { return };
        window.unblocking = false;
        let paths = renamed.map_or_else(|| card.paths.as_ref().clone(), |path| vec![path.clone()]);
        self.show_properties(paths);
    }

    pub(crate) fn property_result(&mut self, id: Arc<AtomicBool>, reply: Reply) {
        let Some(card) = self.properties.as_mut().filter(|c| Arc::ptr_eq(&id, &c.stop)) else { return };
        match reply {
            Reply::Native => self.property_button(Button::Native),
            Reply::Items(details) => card.show(details),
            Reply::Drive(drive) => card.drive = Some(drive),
            Reply::Count(count) => {
                if let Some(details) = &mut card.details {
                    details.count = count;
                }
            }
        }
    }

    pub(crate) fn property_button(&mut self, button: Button) {
        let detached = self.detached.is_some();
        if detached && button != Button::Close && (self.is_busy() || self.detached.as_ref().is_some_and(|w| w.unblocking)) {
            return;
        }
        let Some(card) = &mut self.properties else { return };
        card.focus = button;
        if button != Button::Unblock {
            card.confirm = false;
        }
        match button {
            Button::Close => self.close_properties(),
            Button::Native => {
                let paths = card.paths.as_ref().clone();
                if !detached {
                    self.close_properties();
                }
                self.native_properties(paths);
            }
            Button::Done if self.editing.is_some() => {
                card.focus = Button::Name;
                if self.finish_editing() && !detached {
                    self.close_properties();
                }
            }
            Button::Done => {
                let (read_only, hidden) = card.changes();
                let items = card.details.take().map(|details| details.items).unwrap_or_default();
                let apply = (read_only.is_some() || hidden.is_some()) && !system::trial();
                if !detached || !apply {
                    self.close_properties();
                }
                if apply {
                    self.ask(api::Request::Attributes { items, read_only, hidden }, Asked::default());
                }
            }
            _ => {
                let Some(details) = card.details.as_mut() else { return };
                match button {
                    Button::ReadOnly => card.read_only = card.read_only.map(|tick| tick.toggle(details.read_only)),
                    Button::Hidden => card.hidden = card.hidden.map(|tick| tick.toggle(details.hidden)),
                    Button::Name => {
                        if self.editing.is_some() {
                            return;
                        }
                        let Some(entry) = &details.entry else { return };
                        let Some(folder) = card.paths[0].parent() else { return };
                        let shown = composed(&entry.name.to_string_lossy()).into_owned();
                        let mut field = TextField::new(&shown);
                        field.select(0..if entry.folder { shown.len() } else { format::stem_length(&shown) });
                        let purpose =
                            Purpose::Rename { folder: folder.to_owned(), name: entry.name.clone(), is_folder: entry.folder };
                        self.edit(purpose, field);
                    }
                    Button::Copy => {
                        if let Some(folder) = &details.location {
                            self.requests.push(Request::CopyText(folder.display().to_string()));
                            card.copied = true;
                        }
                    }
                    Button::Target => {
                        if let Some(target) = details.target.take() {
                            if detached {
                                if !system::trial()
                                    && std::env::current_exe()
                                        .and_then(|exe| std::process::Command::new(exe).arg("--select").arg(&target).spawn())
                                        .is_err()
                                {
                                    details.target = Some(target);
                                    self.say(words().properties_failed, None, true);
                                    return;
                                }
                                self.close_properties();
                                return;
                            }
                            self.close_properties();
                            if let Some(parent) = target.parent() {
                                self.go_to_path(parent);
                                self.reveal_in(self.tab().active, &[target], false);
                            } else {
                                self.go_to_path(&target);
                            }
                        }
                    }
                    Button::Program => {
                        self.close_properties();
                        if !system::trial() {
                            self.engine.actions.open(Path::new("ms-settings:defaultapps"));
                        }
                    }
                    Button::Unblock if !card.confirm => card.confirm = true,
                    Button::Unblock => {
                        if let Some(mark) = details.mark.take() {
                            let path = card.paths[0].clone();
                            if let Some(window) = &mut self.detached {
                                window.unblocking = true;
                            } else {
                                self.close_properties();
                            }
                            if !system::trial()
                                && !self.engine.ask(move |results| {
                                    results.push(Event::Unblocked(trellis_actions::unblock(&path, &mark)));
                                })
                            {
                                self.refresh_properties(None);
                                self.say(words().paths_busy, None, true);
                            }
                        }
                    }
                    _ => (),
                }
            }
        }
    }

    pub(crate) fn property_key(&mut self, key: VIRTUAL_KEY, mods: Mods, repeat: bool) -> bool {
        let Some(card) = self.properties.as_mut() else { return false };
        if key == VK_ESCAPE || key == VK_RETURN && mods.alt {
            self.close_properties();
        } else if matches!(key, VK_TAB | VK_UP | VK_DOWN) {
            card.step(key == VK_UP || key == VK_TAB && mods.shift);
        } else if self.editing.is_some() && card.focus == Button::Name {
            if key == VK_RETURN {
                self.property_button(Button::Done);
            } else {
                return self.field_key(key, mods);
            }
        } else {
            match key {
                VK_RIGHT | VK_LEFT => card.step(key == VK_LEFT),
                VK_PRIOR | VK_NEXT => card.scroll(if key == VK_PRIOR { -(card.visible as isize) } else { card.visible as isize }),
                VK_HOME => card.scroll(isize::MIN),
                VK_END => card.scroll(isize::MAX),
                VK_F2 if card.controls.contains(&Button::Name) => self.property_button(Button::Name),
                VK_Z if mods.ctrl && !repeat && self.detached.is_some() => self.run(crate::app::Command::Undo),
                VK_RETURN | VK_SPACE if !repeat => {
                    let focus = card.focus;
                    self.property_button(focus);
                }
                _ => (),
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_deliberate_changes_affect_a_mixed_selection() {
        let mut read_only = None;
        for value in [false, true, true] {
            Tick::include(&mut read_only, value);
        }
        let mut card = Card::new(vec![], Instant::now());
        card.show(Box::new(Details { read_only, hidden: Some(Tick::Off), ..Details::default() }));
        assert_eq!(card.read_only, Some(Tick::Mixed));
        assert!(!card.dirty());
        card.hidden = card.hidden.map(|tick| tick.toggle(Some(Tick::Off)));
        assert_eq!(card.changes(), (None, Some(true)));
        card.read_only = card.read_only.map(|tick| tick.toggle(read_only));
        assert_eq!(card.changes(), (Some(true), Some(true)));
        card.read_only = card.read_only.map(|tick| tick.toggle(read_only));
        assert_eq!(card.changes(), (Some(false), Some(true)));
        card.read_only = card.read_only.map(|tick| tick.toggle(read_only));
        assert_eq!(card.changes(), (None, Some(true)));
    }

    #[test]
    fn keyboard_wraps_and_dropping_the_card_cancels_its_count() {
        let mut card = Card::new(vec![], Instant::now());
        card.controls = vec![Button::Hidden, Button::Done];
        card.step(false);
        assert_eq!(card.focus, Button::Hidden);
        card.step(true);
        assert_eq!(card.focus, Button::Done);
        card.visible = 4;
        card.rows = 8;
        card.scroll(isize::MAX);
        assert_eq!(card.first, 4);
        card.scroll(isize::MIN);
        assert_eq!(card.first, 0);
        let stop = card.stop.clone();
        drop(card);
        assert!(stop.load(Ordering::Relaxed));
    }
}
