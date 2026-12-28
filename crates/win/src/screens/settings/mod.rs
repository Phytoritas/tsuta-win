//! Win+I. One Tsuta panel for the shell and the bar. A Windows link is
//! explicit and uses the ordinary Settings visit instead of re-entering here.
mod catalog;
mod control;
mod details;
mod input;
mod inspection;
mod paint;
mod preferences;
mod rows;
#[cfg(test)]
mod tests;

use super::Screen;
use crate::settings::ThemeChoice;
use crate::{
    panel::*,
    parts, pc,
    state::{Command, Part, State, What},
    words::{self, either},
};
pub use catalog::Page;
pub(crate) use catalog::{action_for_uri, destination, open_applet};
pub use preferences::Preference;
use std::{
    any::Any,
    time::{Duration, Instant},
};
use tsuta_shell::system::links::{DisplayId, Target, Wish};
use tsuta_ui::{
    canvas::Canvas,
    geometry::{Point, Rect},
    icons::Icon,
    text_field::TextField,
};

#[derive(Clone, PartialEq, Eq)]
enum Slider {
    Master,
    Voice(String),
    Light(Option<DisplayId>),
}

#[derive(Clone)]
enum Act {
    None,
    Go(Page),
    Send(Box<Command>),
    Slide(Slider),
    Plan(usize),
    TryMode(usize),
    Set(Preference, u32, u32),
    Confirm(bool),
}

#[derive(Clone, Copy, PartialEq)]
enum Face {
    Line,
    Tile,
    Group,
    Item,
    Caption,
    Switch(bool),
    Choice(bool),
    Level(u8),
    Gauge(f32),
}

struct Row {
    icon: Icon,
    name: String,
    note: String,
    act: Act,
    face: Face,
    area: Rect,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Spot {
    #[default]
    Search,
    Clear,
    Back,
    Refresh,
    Close,
    Parent,
    Forward,
    Theme(ThemeChoice),
    Nav(Page),
    Row(usize),
}

struct Loaded {
    snapshot: pc::Snapshot,
    preferences: preferences::Values,
    defaults: Option<String>,
}

// Independent of device snapshots. Opening Win+I never enumerates applications.
struct SoftwareRead {
    request: u64,
    entries: Vec<(String, String)>,
}

enum ResultOf {
    Read(Box<Loaded>),
    Applied(bool),
    Preview(Option<pc::Preview>),
}

// A settings page can also be a Control Panel item. Retain how it was
// reached, including when the user goes back or forward through history.
#[derive(Clone, Copy)]
struct Step {
    from: Page,
    to: Page,
    panel_item: bool,
    from_scroll: f32,
    to_scroll: f32,
}

#[derive(Default)]
pub struct Pane {
    area: Rect,
    page: Page,
    history: Vec<Step>,
    future: Vec<Step>,
    field: TextField,
    focus: Spot,
    by_keys: bool,
    hovered: Option<Spot>,
    pressed: Option<Spot>,
    rows: Vec<Row>,
    scroll: f32,
    height: f32,
    rail_scroll: f32,
    serial: u64,
    loading: bool,
    busy: bool,
    error: bool,
    snapshot: pc::Snapshot,
    preferences: preferences::Values,
    defaults: Option<String>,
    software: Option<Vec<(String, String)>>,
    inspection: inspection::Inspection,
    software_request: u64,
    reading_software: bool,
    preview: Option<pc::Preview>,
    timeout: Option<(Target, Instant)>,
}

impl Pane {
    fn modal(&self) -> bool {
        self.preview.is_some() || self.busy
    }

    fn load_software(&mut self, cx: &mut Cx) {
        if self.page != Page::Software || self.reading_software || self.software.is_some() {
            return;
        }
        if cx.window.0 == 0 {
            self.software = Some(vec![
                ("Paint".into(), "Microsoft".into()),
                ("Tsuta Win".into(), format!("Phytoritas · {}", env!("CARGO_PKG_VERSION"))),
            ]);
        } else if cx.state.session.real {
            self.software_request = self.software_request.wrapping_add(1);
            let request = self.software_request;
            self.reading_software = true;
            cx.orders.work(move || SoftwareRead { request, entries: pc::software() });
        }
    }

    fn work(&mut self, cx: &mut Cx, job: impl FnOnce() -> ResultOf + Send + 'static) {
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        cx.orders.work(move || (serial, job()));
    }

    fn read(&mut self, cx: &mut Cx) {
        let korean = words::is_korean();
        if cx.window.0 == 0 {
            self.snapshot = pc::Snapshot::sample(korean);
            self.preferences = preferences::Values::sample();
            self.defaults = Some(".txt  ✓     .md  –     .markdown  –     .log  –".into());
        } else if cx.state.session.real {
            self.loading = true;
            self.work(cx, move || {
                use tsuta_takeover::settings::{NOTEPAD_EXTENSIONS, notepad_defaults, notepad_registered};
                let defaults = notepad_registered().then(|| {
                    NOTEPAD_EXTENSIONS
                        .into_iter()
                        .zip(notepad_defaults())
                        .map(|(ext, active)| {
                            format!(
                                "{}  {}",
                                ext,
                                match active {
                                    Some(true) => "✓",
                                    Some(false) => "–",
                                    None => "?",
                                }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("     ")
                });
                ResultOf::Read(Box::new(Loaded {
                    snapshot: pc::read(korean),
                    preferences: preferences::Values::read(),
                    defaults,
                }))
            });
        }
    }

    fn watch_link(&mut self, cx: &mut Cx) {
        if let Some(target) = &cx.state.links.waiting {
            if self.timeout.as_ref().is_none_or(|(current, _)| current != target) {
                let end = cx.now + Duration::from_secs(60);
                self.timeout = Some((target.clone(), end));
                cx.orders.wake_at(end);
            }
        } else {
            self.timeout = None;
        }
    }

    fn rebuild(&mut self, cx: &mut Cx) {
        self.watch_link(cx);
        let old = |spot: Spot| match spot {
            Spot::Row(i) => self.rows.get(i).map(|row| (i, row.name.clone(), row.slider().cloned(), row.connection())),
            _ => None,
        };
        let down = self.pressed.and_then(old);
        let focus = old(self.focus);
        self.rows = self.contents(cx.state);
        // Device or session lists can change while a button is held.
        let still = |(i, name, slider, part): (usize, String, Option<Slider>, Option<Part>)| {
            self.rows.get(i).is_some_and(|row| row.name == name && row.slider() == slider.as_ref() && row.connection() == part)
        };
        if down.is_some_and(|old| !still(old)) {
            self.pressed = None;
        }
        if focus.is_some_and(|old| !still(old)) {
            self.focus = self.first().unwrap_or(Spot::Search);
        }
        self.layout();
        cx.orders.repaint();
    }

    fn parent(&self) -> Page {
        if let Some(step) = self.history.last()
            && (step.panel_item || matches!(self.page, Page::Choose(_) | Page::Modes(_)))
        {
            return step.from;
        }
        self.page.parent()
    }

    fn category(&self) -> Page {
        if self.parent() == Page::Control {
            return Page::Control;
        }
        if matches!(self.page, Page::Choose(_) | Page::Modes(_)) {
            if self.history.iter().rev().nth(1).is_some_and(|step| step.panel_item) {
                return Page::Control;
            }
            return self.parent().category();
        }
        self.page.category()
    }

    fn navigate(&mut self, page: Page, panel_item: bool, cx: &mut Cx) {
        if self.field.text().is_empty() && self.history.last().is_some_and(|step| step.from == page) {
            self.back(cx);
            return;
        }
        if self.page != page {
            self.future.clear();
            let from_scroll = if self.field.text().is_empty() { self.scroll } else { 0. };
            self.history.push(Step { from: self.page, to: page, panel_item, from_scroll, to_scroll: 0. });
            self.page = page;
        }
        self.reset(cx);
    }

    fn reset(&mut self, cx: &mut Cx) {
        self.probe(cx, true);
        self.field = TextField::default();
        self.pressed = None;
        self.hovered = None;
        self.focus = Spot::Search;
        self.scroll = 0.;
        self.error = false;
        self.load_software(cx);
        self.inspection.visit(self.page, cx);
        self.rebuild(cx);
        self.show_nav(self.category());
    }

    fn confirm(&mut self, keep: bool, cx: &mut Cx) {
        let Some(preview) = self.preview.take() else { return };
        self.busy = true;
        self.work(cx, move || ResultOf::Applied(if keep { preview.keep() } else { preview.revert() }.is_ok()));
        self.rebuild(cx);
    }

    fn probe(&self, cx: &Cx, visible: bool) {
        if cx.window.0 != 0 && std::env::var_os("TSUTA_SHELL_PROBE").is_some() {
            use windows::{
                Win32::{
                    Foundation::{HANDLE, HWND},
                    UI::WindowsAndMessaging::{RemovePropW, SetPropW},
                },
                core::w,
            };
            let window = HWND(cx.window.0 as _);
            unsafe {
                if visible {
                    let _ = SetPropW(window, w!("Tsuta.Win.SettingsHub"), Some(HANDLE(1usize as _)));
                } else {
                    let _ = RemovePropW(window, w!("Tsuta.Win.SettingsHub"));
                }
                if visible && self.page == Page::Display {
                    let _ = SetPropW(window, w!("Tsuta.Win.SettingsDisplay"), Some(HANDLE(1usize as _)));
                } else {
                    let _ = RemovePropW(window, w!("Tsuta.Win.SettingsDisplay"));
                }
            }
        }
    }
}

impl Panel for Pane {
    fn place(&mut self, room: &Room, _: &State, _: &mut Canvas) -> Rect {
        let free = room.free();
        let pane = free.centered((free.w - 20.).clamp(1., 1360.), (free.h - 20.).clamp(1., 800.));
        let window = parts::around(pane);
        self.area = parts::inner(Rect { x: 0., y: 0., ..window });
        self.layout();
        window
    }

    fn holds(&self, at: Point) -> bool {
        self.area.contains(at)
    }
    fn backdrop(&self, v: &View) -> Backdrop {
        parts::pane_backdrop(v)
    }

    fn opened(&mut self, cx: &mut Cx) {
        parts::appear(cx.stage);
        if self.modal() {
            self.probe(cx, true);
            return;
        }
        self.page = match cx.part {
            Part::Settings(page) => page,
            _ => Page::Home,
        };
        self.history.clear();
        self.future.clear();
        self.rail_scroll = 0.;
        self.by_keys = false;
        self.snapshot = pc::Snapshot::default();
        self.preferences = preferences::Values::default();
        self.inspection.reset();
        self.defaults = None;
        self.software = None;
        self.reading_software = false;
        self.software_request = self.software_request.wrapping_add(1);
        self.read(cx);
        self.reset(cx);
        cx.send(Command::Link(Wish::Open(true)));
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        self.probe(cx, false);
        self.inspection.reset();
        self.serial = self.serial.wrapping_add(1);
        self.software_request = self.software_request.wrapping_add(1);
        self.software = None;
        self.reading_software = false;
        self.preview = None;
        self.timeout = None;
        self.loading = false;
        self.busy = false;
        self.pressed = None;
        cx.send(Command::Link(Wish::Open(false)));
        parts::vanish(cx.stage)
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        if what == What::Language && !self.modal() {
            self.inspection.reset();
            self.inspection.visit(self.page, cx);
            self.read(cx);
        }
        // A volume meter or link update must not rebuild the entire app list.
        if self.page == Page::Software && !matches!(what, What::Language | What::Settings) {
            return;
        }
        // Search hits depend on the query and language only. Don't re-rank
        // them on every meter tick. A pending radio still needs its timer.
        if self.page != Page::Software && !self.field.text().trim().is_empty() && what != What::Language {
            if what == What::Network {
                self.watch_link(cx);
            }
            return;
        }
        if matches!(
            what,
            What::Sounds | What::Network | What::Settings | What::Language | What::Power | What::Scenery | What::Tidying
        ) || (what == What::Day && self.page == Page::Privacy)
            || (matches!(self.page, Page::Detail(_) | Page::Panel(_))
                && matches!(what, What::Day | What::Clock | What::Alerts | What::Quiet | What::Clips | What::Input))
        {
            self.rebuild(cx);
        }
    }

    fn confirming(&self) -> bool {
        self.modal()
    }

    fn done(&mut self, result: Box<dyn Any + Send>, cx: &mut Cx) {
        let result = match result.downcast::<inspection::Report>() {
            Ok(report) => {
                if self.inspection.accept(*report) {
                    self.rebuild(cx);
                }
                return;
            }
            Err(other) => other,
        };
        let result = match result.downcast::<SoftwareRead>() {
            Ok(read) => {
                if read.request == self.software_request {
                    self.software = Some(read.entries);
                    self.reading_software = false;
                    if self.page == Page::Software {
                        self.rebuild(cx);
                    }
                }
                return;
            }
            Err(other) => other,
        };
        let Ok(answer) = result.downcast::<(u64, ResultOf)>() else { return };
        let (serial, result) = *answer;
        if serial != self.serial {
            return;
        }
        self.loading = false;
        self.busy = false;
        match result {
            ResultOf::Read(data) => {
                self.pressed = None;
                self.snapshot = data.snapshot;
                self.preferences = data.preferences;
                self.defaults = data.defaults;
            }
            ResultOf::Preview(Some(preview)) => {
                self.preview = Some(preview);
                self.scroll = 0.;
                self.focus = Spot::Search;
                cx.wake_in(Duration::from_millis(200));
            }
            ResultOf::Preview(None) | ResultOf::Applied(false) => {
                self.error = true;
                self.read(cx);
            }
            ResultOf::Applied(true) => {
                self.error = false;
                self.read(cx);
            }
        }
        self.rebuild(cx);
        if self.preview.is_some() {
            self.focus = self.first().unwrap_or(Spot::Close);
            self.by_keys = true;
        }
    }

    fn woke(&mut self, cx: &mut Cx) {
        if let Some((target, end)) = &self.timeout {
            if cx.now >= *end {
                cx.send(Command::Link(Wish::Timeout(target.clone())));
                self.timeout = None;
            } else {
                cx.orders.wake_at(*end);
            }
        }
        if let Some(preview) = &self.preview {
            if preview.remaining().is_zero() {
                self.confirm(false, cx);
            } else {
                self.rebuild(cx);
                cx.wake_in(Duration::from_millis(250));
            }
        }
    }

    fn paint(&mut self, c: &mut Canvas, _: Rect, v: &View) {
        self.draw(c, v)
    }
    fn pointer(&mut self, p: Pointer, mods: Mods, cx: &mut Cx) {
        self.point(p, mods, cx)
    }
    fn key(&mut self, key: Key, mods: Mods, cx: &mut Cx) -> bool {
        self.press(key, mods, cx)
    }
    fn field(&mut self) -> Option<&mut TextField> {
        (self.focus == Spot::Search && !self.modal()).then_some(&mut self.field)
    }
    fn edited(&mut self, cx: &mut Cx) {
        self.scroll = 0.;
        self.rebuild(cx);
    }
    fn names(&self, v: &View) -> Vec<Named> {
        self.controls(v.state.settings.theme)
    }
}
