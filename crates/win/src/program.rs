//! The rules of Tsuta Win. Which panels are open, what closes what, who gets a key and when something is painted.
//! Windows are behind [Frames], so the examples walk through the same rules without any.

mod splitting;
mod switching;

use crate::bar::Bar;
use crate::engine::{Attention, Engine, Reply};
use crate::panel::*;
use crate::screens::Screen;
use crate::settings::ThemeChoice;
use crate::shown::{Pressed, Shown};
use crate::state::*;
use crate::{assets, words};
use std::any::Any;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use tsuta_shell::system::tray::TrayWish;
use tsuta_shell::{Rect as Pixels, WindowId};
use tsuta_ui::canvas::Canvas;
use tsuta_ui::desk::Ground;
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::graphics::{Cooldown, Device};
use tsuta_ui::layers::{self, Stage};
use tsuta_ui::theme::Desk;
use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
use windows::Win32::System::SystemServices::{HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION};
use windows::core::Result;

/// How long a closed panel is kept, in case it is opened again.
const RESTS: Duration = Duration::from_secs(6);
/// How long the things all panels share stay after the last one went. Together with [RESTS] below ten seconds.
const SHARED_RESTS: Duration = Duration::from_secs(2);

/// The windows of the panels. All areas are pixels of the screen.
pub trait Frames {
    type Frame;

    /// A window that nobody sees yet, with room for layers.
    fn make(&mut self, device: &Device, manners: Manners, area: Pixels) -> Result<(Self::Frame, Stage)>;
    fn window(&self, frame: &Self::Frame) -> WindowId;
    fn place(&mut self, frame: &mut Self::Frame, device: &Device, area: Pixels) -> Result<()>;
    /// Where the blurred desktop shines through.
    fn shape(&mut self, frame: &mut Self::Frame, canvas: &Canvas, desk: &Desk, backdrop: &Backdrop) -> Result<()>;
    /// Whether the last picture is on its way, so that the next one does not have to wait.
    fn is_ready(&self, frame: &Self::Frame) -> bool;
    fn draw(
        &mut self,
        frame: &mut Self::Frame,
        canvas: &mut Canvas,
        scale: f32,
        change: Paint,
        paint: &mut dyn FnMut(&mut Canvas, Rect),
    ) -> Result<()>;
    /// Lies directly under the other frame, or above everything.
    fn show(&mut self, frame: &mut Self::Frame, manners: Manners, under: Option<&Self::Frame>);
    fn hide(&mut self, frame: &mut Self::Frame);
    /// Gives the keyboard to the window.
    fn focus(&mut self, frame: &Self::Frame);
    fn take_drops(&mut self, _frame: &mut Self::Frame) {}
    fn take_app_drops(&mut self, _frame: &mut Self::Frame, _buttons: crate::apps::Buttons) {}
    fn drag(&mut self, _things: Vec<crate::drawer::Thing>) {}
    fn recipient(&self) -> tsuta_shell::system::clipboard::Destination {
        Default::default()
    }
    fn ime(&self, _frame: &Self::Frame, _caret: Rect, _scale: f32) {}
    /// Calls off what the input method is writing.
    fn stop_ime(&self, _frame: &Self::Frame) {}
    /// The monitor under the pointer.
    fn pointed(&self) -> Option<isize> {
        None
    }
    /// Does something slow and gives the result to [Program::done].
    fn work(&mut self, pane: u64, job: Job);
    /// Reads the text of the clipboard and gives it to [Program::pasted].
    fn paste(&mut self, pane: u64);
}

/// A monitor with a bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Site {
    pub room: Room,
    pub scale: f32,
    /// The upper left corner of the monitor in pixels.
    pub corner: (i32, i32),
    /// Has only a small bar with windows, clock and bell.
    pub slim: bool,
    /// A program fills the screen, so the bar steps back.
    pub covered: bool,
}

impl Site {
    fn pixels(&self, area: Rect) -> Pixels {
        let pixel = |length: f32| (length * self.scale).round() as i32;
        let (x, y) = (self.corner.0 + pixel(area.x), self.corner.1 + pixel(area.y));
        Pixels::new(x, y, pixel(area.w).max(1), pixel(area.h).max(1))
    }
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Open,
    /// On its way out until then.
    Leaving(Instant),
    Hidden(Cooldown),
}

pub struct Pane<F> {
    pub number: u64,
    pub shown: Shown,
    pub frame: F,
    manners: Manners,
    phase: Phase,
    paint: Option<Paint>,
    backdrop: Option<Backdrop>,
    wake: Option<Instant>,
    /// How often it was asked for.
    opened: u32,
}

impl<F> Pane<F> {
    pub fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Open)
    }

    pub fn is_seen(&self) -> bool {
        !matches!(self.phase, Phase::Hidden(_))
    }

    pub fn manners(&self) -> Manners {
        self.manners
    }

    pub fn is_bar(&self) -> bool {
        self.shown.screen.is_none()
    }
}

pub struct Program<F: Frames> {
    pub state: State,
    pub engine: Box<dyn Engine>,
    pub canvas: Canvas,
    pub frames: F,
    /// Bars first, then the other panels in the order in which they were opened.
    pub panes: Vec<Pane<F::Frame>>,
    pub sites: Vec<Site>,
    /// The monitor for screens that no bar asked for.
    pub home: usize,
    /// What Windows wants, for [ThemeChoice::Follow].
    pub windows_dark: bool,
    pub ended: bool,
    /// Something could not be drawn, so the device should be looked at.
    pub trouble: bool,
    pub work: Work,
    queue: VecDeque<(Command, Option<Origin>)>,
    numbers: u64,
    /// The session is locked.
    locked: bool,
    /// The pointer is over a bar.
    pointed: bool,
    attention: Attention,
    /// The menu that the present press closed. The same press should not open it again.
    closed_menu: Option<Rect>,
    /// The screens that were open when the press on a bar began.
    pressed_with: Vec<(u64, u32)>,
    /// The shared caches rest, and the device can give memory back.
    warm: Cooldown,
}

/// What the program did so far, for measurements.
#[derive(Default)]
pub struct Work {
    pub pictures: u32,
    /// Which changes the panels were told about, and how often.
    pub told: Vec<(What, u32)>,
}

/// Where a command comes from.
#[derive(Clone, Copy, Debug)]
struct Origin {
    site: usize,
    /// On the monitor.
    anchor: Option<Rect>,
}

impl<F: Frames> Program<F> {
    pub fn new(state: State, engine: Box<dyn Engine>, device: Device, frames: F) -> Result<Program<F>> {
        let canvas = assets::canvas(device)?;
        // The start leaves as much behind as a large screen.
        let mut warm = Cooldown::new(RESTS);
        warm.rest(layers::now());
        Ok(Program {
            state,
            engine,
            canvas,
            frames,
            panes: Vec::new(),
            sites: Vec::new(),
            home: 0,
            windows_dark: false,
            ended: false,
            trouble: false,
            work: Work::default(),
            queue: VecDeque::new(),
            numbers: 0,
            locked: false,
            pointed: false,
            attention: Attention::Resting,
            closed_menu: None,
            pressed_with: Vec::new(),
            warm,
        })
    }

    pub fn pane(&self, number: u64) -> Option<&Pane<F::Frame>> {
        self.panes.iter().find(|pane| pane.number == number)
    }

    fn at(&self, number: u64) -> Option<usize> {
        self.panes.iter().position(|pane| pane.number == number)
    }

    pub fn screen(&self, screen: Screen) -> Option<&Pane<F::Frame>> {
        self.panes.iter().find(|pane| pane.shown.screen == Some(screen))
    }

    /// A passive edge or notification needs no extra title tracking or live tray refreshes.
    pub fn is_busy(&self) -> bool {
        self.panes
            .iter()
            .any(|pane| !pane.is_bar() && !matches!(pane.shown.screen, Some(Screen::Handle | Screen::Moments)) && pane.is_seen())
    }

    // Monitors.

    pub fn tidy_monitors(&mut self, monitors: Vec<tsuta_shell::Monitor>) {
        if self.state.tidying.monitors != monitors {
            self.close(Screen::Preview);
            if self.state.split.as_ref().is_some_and(|split| !monitors.contains(&split.monitor)) {
                self.stop_splitting();
            }
            self.state.tidying.monitors = monitors;
            self.tell(What::Tidying);
        }
    }

    /// Puts a bar on each of these monitors. Open screens follow theirs, and close when it is gone.
    pub fn set_sites(&mut self, sites: Vec<Site>) {
        if self.sites != sites {
            self.close(Screen::Preview);
            self.stop_splitting();
        }
        let before = std::mem::replace(&mut self.sites, sites);
        self.allow_switching();
        for pane in std::mem::take(&mut self.panes) {
            let site = self.sites.iter().find(|site| site.room.monitor == pane.shown.room.monitor).copied();
            let old = before.iter().find(|site| site.room.monitor == pane.shown.room.monitor);
            match (site, old) {
                // These panes also open on a screen whose secondary bar is turned off.
                (None, None) if pane.is_open() && pane.shown.screen.is_some_and(Screen::splitting) => self.panes.push(pane),
                (None, None)
                    if pane.is_open()
                        && pane.shown.screen == Some(Screen::Desktop)
                        && self.state.tidying.monitors.iter().any(|m| m.handle == pane.shown.room.monitor) =>
                {
                    self.panes.push(pane)
                }
                (Some(site), Some(old)) if site == *old => self.panes.push(pane),
                (Some(site), Some(old)) if site.slim == old.slim && pane.is_seen() => self.follow(pane, site),
                _ => self.drop_pane(pane),
            }
        }
        for site in self.sites.clone() {
            let has_bar = |pane: &Pane<F::Frame>| pane.is_bar() && pane.shown.room.monitor == site.room.monitor;
            if !self.panes.iter().any(has_bar)
                && let Some(mut pane) = self.make_bar(site)
            {
                pane.phase = Phase::Open;
                self.panes.insert(0, pane);
                self.draw(0);
                if !site.covered {
                    self.show(0);
                }
            }
        }
        self.note_open();
        self.settle();
    }

    fn follow(&mut self, mut pane: Pane<F::Frame>, site: Site) {
        let anchor = pane.shown.room.anchor;
        pane.shown.room = Room { anchor, ..site.room };
        pane.shown.scale = site.scale;
        self.panes.push(pane);
        let index = self.panes.len() - 1;
        self.place(index, true);
        if (self.panes[index].is_bar() || self.panes[index].shown.screen == Some(Screen::Handle)) && site.covered {
            self.frames.hide(&mut self.panes[index].frame);
        } else {
            self.show(index);
        }
    }

    /// The program in front fills this monitor, or does not any more.
    pub fn cover(&mut self, monitor: isize, covered: bool) {
        let Some(site) = self.sites.iter_mut().find(|site| site.room.monitor == monitor && site.covered != covered) else {
            return;
        };
        site.covered = covered;
        if covered && self.state.split.as_ref().is_some_and(|split| split.monitor.handle == monitor) {
            self.stop_splitting();
        }
        for index in 0..self.panes.len() {
            let pane = &mut self.panes[index];
            if pane.shown.room.monitor != monitor || !pane.is_seen() {
                continue;
            }
            match (pane.is_bar() || pane.shown.screen == Some(Screen::Handle), covered) {
                (true, true) => self.frames.hide(&mut pane.frame),
                (true, false) => {
                    pane.paint = Some(Paint::All);
                    self.draw(index);
                    self.show(index);
                }
                (false, true) if pane.shown.screen == Some(Screen::Switcher) => {}
                (false, true) => {
                    if pane.shown.screen == Some(Screen::Moments) {
                        self.state.moments.defer();
                    }
                    self.leave(index, false)
                }
                _ => {}
            }
        }
        self.settle();
    }

    // Opening and closing.

    fn make_bar(&mut self, site: Site) -> Option<Pane<F::Frame>> {
        let bar = Bar::new(site.slim);
        let buttons = bar.buttons.clone();
        let mut pane = self.make(None, Box::new(bar), site, Part::Usual)?;
        if self.state.starts.is_some() && std::env::var_os("TSUTA_HOME").is_none() {
            self.frames.take_app_drops(&mut pane.frame, buttons);
        }
        Some(pane)
    }

    fn make(&mut self, screen: Option<Screen>, panel: Box<dyn Panel>, site: Site, part: Part) -> Option<Pane<F::Frame>> {
        let device = self.canvas.device.clone();
        let draft = Stage::without_window(&device, site.scale);
        let mut shown = Shown::new(screen, panel, draft, site.room, site.scale, part);
        shown.place(&self.state, &mut self.canvas);
        let manners = shown.panel.manners();
        let made = self.frames.make(&device, manners, site.pixels(shown.area));
        let (mut frame, stage) = made.inspect_err(|_| self.trouble = true).ok()?;
        if matches!(screen, Some(Screen::Drawer | Screen::Handle)) {
            self.frames.take_drops(&mut frame);
        }
        shown.window = self.frames.window(&frame);
        shown.stage = stage;
        shown.layers(&self.state, &mut self.canvas);
        self.numbers += 1;
        self.engine.own_window(shown.window);
        Some(Pane {
            number: self.numbers,
            shown,
            frame,
            manners,
            phase: Phase::Hidden(Cooldown::new(RESTS)),
            paint: Some(Paint::All),
            backdrop: None,
            wake: None,
            opened: 0,
        })
    }

    /// Asks for the place again. Layers are made anew when the size or the resolution is another one.
    fn place(&mut self, index: usize, anew: bool) {
        let monitor = self.panes[index].shown.room.monitor;
        let Some(site) = self.switch_site(monitor) else { return };
        let pane = &mut self.panes[index];
        let before = pane.shown.area;
        let moved = pane.shown.place(&self.state, &mut self.canvas);
        if moved || anew {
            let placed = self.frames.place(&mut pane.frame, &self.canvas.device, site.pixels(pane.shown.area));
            self.trouble |= placed.is_err();
        }
        if anew || (before.w, before.h) != (pane.shown.area.w, pane.shown.area.h) {
            pane.shown.layers(&self.state, &mut self.canvas);
            (pane.paint, pane.backdrop) = (Some(Paint::All), None);
        }
    }

    fn open(&mut self, screen: Screen, part: Part, origin: Option<Origin>) {
        let _hold = tsuta_index::hold_first_build();
        let mut place = origin.map_or(self.home, |origin| origin.site);
        if screen == Screen::Tidy {
            let start =
                origin.and_then(|origin| self.sites.get(origin.site).map(|site| site.room.monitor)).or(self.state.tidying.front);
            self.state.tidying.start = start;
            if let Some(index) = self.sites.iter().position(|site| Some(site.room.monitor) == start) {
                place = index;
            }
        }
        let site = if screen == Screen::Desktop {
            self.state.desktop.as_ref().and_then(|menu| {
                let point = Pixels::new(menu.at.0, menu.at.1, 1, 1);
                self.sites
                    .iter()
                    .find(|site| site.pixels(site.room.screen).contains(&point))
                    .copied()
                    .or_else(|| {
                        let monitor = self.state.tidying.monitors.iter().find(|m| m.area.contains(&point))?;
                        self.switch_site(monitor.handle)
                    })
                    .filter(|site| !site.covered)
            })
        } else if screen == Screen::Peek {
            let Part::Peek { monitor, .. } = part else { return };
            if self.locked || self.state.tidying.sharing || !self.state.is_open(Screen::Preview) || !self.state.hint_held {
                return;
            }
            self.switch_site(monitor).filter(|site| !site.covered)
        } else if screen.splitting() {
            self.state.split.as_ref().and_then(|split| self.switch_site(split.monitor.handle)).filter(|site| !site.covered)
        } else if screen == Screen::Switcher
            && let Some(visit) = &self.state.switches.visit
        {
            self.switch_site(visit.monitor)
        } else {
            self.sites.get(place).or(self.sites.first()).copied()
        };
        let Some(site) = site else { return };
        // Nothing comes up over a program that fills the monitor.
        if screen == Screen::Moments && site.covered {
            self.state.moments.defer();
            return;
        }
        let anchor = if screen == Screen::Desktop {
            self.state.desktop.as_ref().map(|menu| {
                let x = (menu.at.0 - site.corner.0) as f32 / site.scale;
                let y = (menu.at.1 - site.corner.1) as f32 / site.scale;
                Rect::new(x, y, 0.0, 0.0)
            })
        } else {
            origin.and_then(|origin| origin.anchor)
        };
        let room = Room { anchor, ..site.room };
        let known = self.panes.iter().position(|pane| pane.shown.screen == Some(screen));
        let index = match known {
            // A window stays on the monitor it was made for.
            Some(index)
                if self.panes[index].shown.room.monitor == room.monitor
                    && (screen != Screen::Snap
                        || self.state.split.as_ref().is_some_and(|split| split.manners() == self.panes[index].manners)) =>
            {
                let pane = &mut self.panes[index];
                let other = pane.shown.scale != site.scale;
                (pane.shown.room, pane.shown.scale, pane.shown.part) = (room, site.scale, part);
                self.place(index, other);
                index
            }
            known => {
                if let Some(index) = known {
                    let pane = self.panes.remove(index);
                    self.drop_pane(pane);
                }
                let Some(pane) = self.make(Some(screen), screen.panel(), Site { room, ..site }, part) else { return };
                self.panes.push(pane);
                self.panes.len() - 1
            }
        };
        let manners = self.panes[index].manners;
        let was_seen = self.panes[index].is_seen();
        let pane = &mut self.panes[index];
        pane.phase = Phase::Open;
        pane.opened += 1;
        pane.shown.ask(&self.state, &mut self.canvas, |panel, cx| panel.opened(cx));
        if !matches!(screen, Screen::Handle | Screen::Moments) {
            self.warm.wake();
        }
        // The newest one lies on top and gets the keys.
        let pane = self.panes.remove(index);
        self.panes.push(pane);
        let index = self.panes.len() - 1;
        // What the panel asked for while opening belongs into its first picture.
        self.take_orders(index);
        self.draw(index);
        if !was_seen {
            self.show(index);
        }
        if manners.focus {
            self.frames.focus(&self.panes[index].frame);
            if let Some(caret) = self.panes[index].shown.caret() {
                let pane = &self.panes[index];
                self.frames.ime(&pane.frame, caret, pane.shown.scale);
            }
        }
        // The others go last. The keyboard then never passes through the program below.
        if manners.alone {
            for other in 0..index {
                let pane = &self.panes[other];
                if pane.is_open() && (pane.manners.leaves || pane.manners.alone) {
                    self.leave(other, false);
                }
            }
        }
        self.note_open();
    }

    fn show(&mut self, index: usize) {
        let monitor = self.panes[index].shown.room.monitor;
        let bar = self.panes.iter().position(|pane| pane.is_bar() && pane.shown.room.monitor == monitor);
        // The pointer must be able to move straight from one thumbnail to the next.
        let bar = if self.panes[index].shown.screen == Some(Screen::Peek) {
            self.panes.iter().position(|pane| pane.shown.screen == Some(Screen::Preview) && pane.is_open()).or(bar)
        } else {
            bar
        };
        let bar = bar.or_else(|| {
            // A secondary monitor need not have a bar to keep the plate below the choices.
            (self.panes[index].shown.screen == Some(Screen::SnapPlate))
                .then(|| self.panes.iter().position(|pane| pane.shown.screen == Some(Screen::Snap) && pane.is_open()))
                .flatten()
        });
        let manners = self.panes[index].manners;
        match bar.filter(|bar| manners.under_bar && *bar != index) {
            Some(bar) => {
                let (one, other) = self.panes.split_at_mut(index.max(bar));
                let (pane, bar) = if index > bar { (&mut other[0], &one[bar]) } else { (&mut one[index], &other[0]) };
                self.frames.show(&mut pane.frame, manners, Some(&bar.frame));
            }
            None => self.frames.show(&mut self.panes[index].frame, manners, None),
        }
    }

    /// Lets a panel go, at once or with its movement.
    fn leave(&mut self, index: usize, calmly: bool) {
        let pane = &mut self.panes[index];
        if !pane.is_open() {
            return;
        }
        let time = pane.shown.ask(&self.state, &mut self.canvas, |panel, cx| panel.closing(cx));
        pane.wake = None;
        if pane.shown.screen == Some(Screen::Preview) {
            (self.state.hint, self.state.hint_held) = (None, false);
        }
        if pane.shown.screen == Some(Screen::Desktop) {
            self.state.desktop = None;
        }
        if matches!(pane.shown.screen, Some(Screen::Snap | Screen::SnapPicker))
            && self.state.split.as_ref().is_some_and(|split| !split.dragging())
        {
            self.state.split = None;
        }
        // Commands of the last moment still count, all other wishes are too late.
        let orders = std::mem::take(&mut pane.shown.orders);
        let origin = Origin { site: 0, anchor: None };
        self.queue.extend(orders.commands.into_iter().map(|command| (command, Some(origin))));
        if calmly && !time.is_zero() {
            pane.phase = Phase::Leaving(layers::now() + time);
        } else {
            self.put_away(index);
        }
        self.note_open();
    }

    fn put_away(&mut self, index: usize) {
        let mut rest = Cooldown::new(RESTS);
        rest.rest(layers::now());
        let pane = &mut self.panes[index];
        (pane.phase, pane.paint, pane.wake) = (Phase::Hidden(rest), None, None);
        // The keyboard goes back to the screen below, before the window is gone and Windows chooses another one.
        if pane.manners.focus
            && let Some(below) = self.panes.iter().rfind(|pane| pane.is_open() && pane.manners.focus)
        {
            self.frames.focus(&below.frame);
        }
        self.frames.hide(&mut self.panes[index].frame);
    }

    /// For an open screen that goes without its movement. A note that somebody is writing still wants to be kept.
    fn last_words(&mut self, pane: &mut Pane<F::Frame>) {
        if pane.is_open() {
            pane.shown.ask(&self.state, &mut self.canvas, |panel, cx| panel.closing(cx));
            if pane.shown.screen == Some(Screen::Desktop) {
                self.state.desktop = None;
            }
            let orders = std::mem::take(&mut pane.shown.orders);
            self.queue.extend(orders.commands.into_iter().map(|command| (command, None)));
        }
    }

    fn drop_pane(&mut self, mut pane: Pane<F::Frame>) {
        self.last_words(&mut pane);
        self.frames.hide(&mut pane.frame);
        self.warm = Cooldown::new(SHARED_RESTS);
        self.warm.rest(layers::now());
    }

    pub fn close(&mut self, screen: Screen) {
        if let Some(index) = self.panes.iter().position(|pane| pane.shown.screen == Some(screen)) {
            self.leave(index, true);
        }
    }

    pub fn close_pane(&mut self, number: u64) {
        if let Some(index) = self.at(number).filter(|index| !self.panes[*index].is_bar()) {
            self.leave(index, true);
            self.settle();
        }
    }

    /// Whether a bar can be seen.
    pub fn is_looked_at(&self) -> bool {
        let is_on = self.state.power.as_ref().is_none_or(|power| power.screen_on);
        is_on && !self.locked && self.sites.iter().any(|site| !site.covered)
    }

    pub(crate) fn can_prepare(&self) -> bool {
        self.is_looked_at()
            && !self.pointed
            && !self.state.power.as_ref().is_some_and(|power| power.saving)
            && self.panes.iter().all(|pane| !pane.is_seen() || pane.is_bar() || pane.shown.screen == Some(Screen::Handle))
    }

    /// The user locked the session, or came back.
    pub fn lock(&mut self, locked: bool) {
        self.locked = locked;
        if locked {
            self.close(Screen::Preview);
            self.close(Screen::Notice);
            self.stop_splitting();
        }
        self.allow_switching();
        self.settle();
    }

    fn attend(&mut self) {
        let attention = match (self.is_looked_at(), self.pointed || self.is_busy()) {
            (false, _) => Attention::Away,
            (true, near) => {
                if near {
                    Attention::Near
                } else {
                    Attention::Resting
                }
            }
        };
        if attention != self.attention {
            self.attention = attention;
            self.engine.attend(attention);
        }
    }

    pub(crate) fn deactivated(&mut self, number: u64) {
        let Some(pane) = self.pane(number).filter(|pane| pane.is_open()) else { return };
        if !pane.shown.panel.defer_dismissal() {
            self.leave_all();
        }
        self.settle();
    }

    /// Closes what does not want to stay when the user goes somewhere else.
    pub fn leave_all(&mut self) {
        for index in 0..self.panes.len() {
            if self.panes[index].manners.leaves {
                self.leave(index, true);
            }
        }
    }

    /// Tells the state which screens are open and which bar has a sheet under it.
    fn note_open(&mut self) {
        let open: Vec<Screen> = self.panes.iter().filter(|pane| pane.is_open()).filter_map(|pane| pane.shown.screen).collect();
        let melted = self.panes.iter().find(|pane| pane.manners.under_bar && !pane.manners.through && pane.is_seen());
        let melted = melted.map(|pane| pane.shown.room.monitor);
        if (&open, melted) != (&self.state.open, self.state.melted) {
            // A preview or a menu is nothing the other screens have to paint for.
            let matters = |screens: &[Screen]| -> Vec<Screen> {
                let small = [
                    Screen::Handle,
                    Screen::Moments,
                    Screen::Preview,
                    Screen::Peek,
                    Screen::Menu,
                    Screen::Desktop,
                    Screen::Volume,
                    Screen::Notice,
                    Screen::Switcher,
                    Screen::Snap,
                    Screen::SnapPlate,
                    Screen::SnapPicker,
                ];
                screens.iter().filter(|screen| !small.contains(screen)).copied().collect()
            };
            let differs = matters(&open) != matters(&self.state.open) || melted != self.state.melted;
            (self.state.open, self.state.melted) = (open, melted);
            if differs {
                self.engine.screens(&self.state);
                self.tell(What::Screens);
            }
        }
    }

    // Commands.

    /// Carries out a command that no panel sent.
    pub fn command(&mut self, command: Command) {
        self.queue.push_back((command, None));
        self.settle();
    }

    fn run(&mut self, mut command: Command, origin: Option<Origin>) {
        if let Some(page) = crate::screens::settings::destination(&command) {
            command = Command::Open(Screen::Settings, Part::Settings(page));
        }
        if let Command::TrayPlaces(places) = command {
            let Some(site) = origin.and_then(|origin| self.sites.get(origin.site)) else { return };
            let places = places.into_iter().map(|(id, area)| (id, site.pixels(area))).collect();
            command = Command::Tray(TrayWish::Places(places));
        }
        if let Command::Tray(TrayWish::Hidden) = &command
            && let Some(Origin { site, anchor: Some(anchor) }) = origin
            && let Some(site) = self.sites.get(site)
        {
            command = Command::Tray(TrayWish::HiddenAt { arrow: site.pixels(anchor), at_bottom: site.room.at_bottom });
        }
        if matches!(command, Command::Alerts) {
            command = Command::Toggle(Screen::Alerts, Part::Usual);
        }
        match command {
            Command::Switch(signal) => self.switch(signal),
            Command::SnapChanged(change) => self.snap(*change),
            Command::DesktopMenu(menu) => {
                if !self.locked && !self.trouble && self.state.settings.instead && self.state.settings.desktop_menu {
                    self.close(Screen::Desktop);
                    self.close(Screen::Preview);
                    self.state.desktop = Some(std::sync::Arc::from(menu));
                    self.open(Screen::Desktop, Part::Usual, None);
                    if !self.state.is_open(Screen::Desktop) {
                        self.state.desktop = None;
                    }
                }
            }
            Command::Shortcut(shortcut) => self.shortcut(shortcut),
            Command::Open(screen, part) => self.open(screen, part, origin),
            Command::Toggle(screen, part) => {
                // A shortcut names no monitor. The pointer does.
                if origin.is_none()
                    && let Some(monitor) = self.frames.pointed()
                    && let Some(place) = self.sites.iter().position(|site| site.room.monitor == monitor)
                {
                    self.home = place;
                }
                // Asked for on another monitor, a screen comes over instead of closing.
                let place = origin.map_or(self.home, |origin| origin.site);
                let here = self.sites.get(place).map(|site| site.room.monitor);
                let shown = self
                    .screen(screen)
                    .filter(|pane| pane.is_open())
                    .filter(|pane| here.is_none_or(|here| here == pane.shown.room.monitor))
                    .map(|pane| pane.shown.part);
                if shown == Some(part) { self.close(screen) } else { self.open(screen, part, origin) }
            }
            Command::Close(screen) => self.close(screen),
            Command::CloseAll => self.leave_all(),
            Command::Menu(_) => {
                let anchor = origin.and_then(|origin| origin.anchor);
                if anchor.is_none() || self.closed_menu != anchor {
                    self.state.apply(&command);
                    self.open(Screen::Menu, Part::Usual, origin);
                }
            }
            Command::Hint(ref hint) => {
                let busy = self
                    .panes
                    .iter()
                    .any(|pane| pane.is_open() && matches!(pane.shown.screen, Some(Screen::Menu | Screen::Desktop)));
                // Two bars can show the same app. Its preview follows the new bar, and a delayed
                // leave from the old bar must not dismiss the new preview.
                let shown = self.screen(Screen::Preview).filter(|pane| pane.is_open()).map(|pane| pane.shown.room);
                let from = origin.and_then(|o| self.sites.get(o.site));
                let elsewhere = shown.zip(from).is_some_and(|(room, site)| room.monitor != site.room.monitor);
                let known = self.state.hint == *hint
                    && !elsewhere
                    && shown.is_some_and(|room| room.anchor == origin.and_then(|o| o.anchor));
                match hint {
                    Some(_) if busy || known => {}
                    Some(_) => {
                        self.state.apply(&command);
                        self.open(Screen::Preview, Part::Usual, origin);
                    }
                    None if elsewhere && origin.is_some_and(|o| o.anchor.is_none()) => {}
                    None => {
                        self.state.apply(&command);
                        self.close(Screen::Preview);
                    }
                }
            }
            Command::Say(_) => {
                self.state.apply(&command);
                self.open(Screen::Notice, Part::Usual, None);
            }
            Command::Banner(alert) => {
                if !self.locked
                    && !tsuta_shell::system::quiet::is_busy()
                    && self.sites.get(self.home).is_some_and(|site| !site.covered)
                {
                    // Leave message text in the inbox, not in the notice or accessibility history.
                    let message = words::either("새 알림", "New notification");
                    self.state.notice =
                        if alert.name.trim().is_empty() { message.to_owned() } else { format!("{}  ·  {message}", alert.name) };
                    if alert.inbox && self.state.settings.notification_shortcuts {
                        self.state.notice.push_str("  ·  Win+N");
                    }
                    self.open(Screen::Notice, Part::Usual, None);
                }
            }
            Command::DragThings(ids) => {
                let things = self.state.drawer.iter().filter(|item| ids.contains(&item.id)).cloned().collect();
                self.frames.drag(things);
            }
            Command::ReadScreen => {
                self.close(Screen::Moments);
                self.open(Screen::Select, Part::Usual, origin);
            }
            Command::ReadArea(area) => {
                if let Some(site) = self.sites.get(origin.map_or(self.home, |origin| origin.site)) {
                    let pixels = site.pixels(area);
                    self.queue.push_back((Command::ReadPixels(pixels), None));
                }
            }
            Command::ShowMoment(_) | Command::DismissMoment => {
                // A prompt also ends by itself, and the next one must not take the keys from another program.
                let asked = matches!(command, Command::ShowMoment(_));
                let reply = self.engine.carry_out(&mut self.state, command);
                self.take_over(reply);
                if self.state.moments.front().is_none() {
                    self.close(Screen::Moments)
                } else if !self.state.is_open(Screen::Moments) {
                    self.open(Screen::Moments, Part::Usual, origin)
                }
                let shown = |pane: &&Pane<F::Frame>| pane.is_open() && pane.shown.screen == Some(Screen::Moments);
                if asked && let Some(pane) = self.panes.iter().find(shown) {
                    self.frames.focus(&pane.frame);
                }
            }
            Command::Quit => self.ended = true,
            _ => {
                if matches!(command, Command::PasteClip(_)) {
                    self.engine.destination(self.frames.recipient());
                    for index in 0..self.panes.len() {
                        if self.panes[index].manners.focus {
                            if matches!(self.panes[index].phase, Phase::Leaving(_)) {
                                self.put_away(index)
                            } else {
                                self.leave(index, false);
                            }
                        }
                    }
                }
                let display = matches!(command, Command::VolumeBy(_));
                let reply = self.engine.carry_out(&mut self.state, command);
                self.take_over(reply);
                if display {
                    self.open(Screen::Volume, Part::Usual, origin);
                }
            }
        }
    }

    /// What an engine said.
    pub fn take_over(&mut self, reply: Reply) {
        self.queue.extend(reply.commands.into_iter().map(|command| (command, None)));
        for what in reply.changed {
            if what == What::Settings {
                self.follow_theme();
            }
            if what == What::Language {
                self.make_anew();
            }
            self.tell(what);
        }
    }

    /// Takes over what the engines reported.
    pub fn news(&mut self) {
        let reply = self.engine.take(&mut self.state);
        self.take_over(reply);
        self.settle();
    }

    pub fn minute(&mut self, now: tsuta_index::Moment) {
        if self.state.now != now {
            self.state.now = now;
            let reply = self.engine.minute(&mut self.state);
            self.tell(What::Clock);
            self.take_over(reply);
            self.settle();
        }
    }

    fn tell(&mut self, what: What) {
        if what == What::Settings && !(self.state.settings.instead && self.state.settings.snap) {
            self.stop_splitting();
        }
        if what == What::Settings && !(self.state.settings.instead && self.state.settings.desktop_menu) {
            self.close(Screen::Desktop);
        }
        if matches!(what, What::Windows | What::Settings) {
            self.allow_switching();
            if what == What::Windows {
                self.refresh_switch();
            }
        }
        match self.work.told.iter_mut().find(|(known, _)| *known == what) {
            Some((_, count)) => *count += 1,
            None => self.work.told.push((what, 1)),
        }
        for pane in self.panes.iter_mut().filter(|pane| pane.is_open()) {
            pane.shown.ask(&self.state, &mut self.canvas, |panel, cx| panel.changed(what, cx));
        }
    }

    /// Windows has another theme, or transparency was switched.
    pub fn windows_look(&mut self, dark: bool, glass: bool) {
        let ground = if glass { Ground::Glass } else { Ground::Solid };
        self.windows_dark = dark;
        if self.state.ground != ground {
            self.state.ground = ground;
            self.make_anew();
        }
        self.follow_theme();
        self.settle();
    }

    fn follow_theme(&mut self) {
        let dark = match self.state.settings.theme {
            ThemeChoice::Follow => self.windows_dark,
            choice => choice == ThemeChoice::Dark,
        };
        // Commands change the colours at once, so the panels show which ones they still have.
        let old = self.panes.iter().any(|pane| pane.shown.dark != dark);
        self.state.dark = dark;
        self.engine.windows_colours(&self.state);
        if old {
            self.make_anew();
        }
    }

    /// All layers and pictures again, after a change of colours.
    fn make_anew(&mut self) {
        for pane in &mut self.panes {
            pane.shown.layers(&self.state, &mut self.canvas);
            (pane.paint, pane.backdrop) = (Some(Paint::All), None);
        }
    }

    /// Goes on with another device after the old one was lost.
    pub fn change_device(&mut self, device: Device) -> Result<()> {
        // Layers cannot change their device, so the windows are made again. Open screens close.
        self.stop_splitting();
        for mut pane in std::mem::take(&mut self.panes) {
            self.last_words(&mut pane);
        }
        layers::forget_device();
        self.canvas = assets::canvas(device)?;
        self.trouble = false;
        let sites = std::mem::take(&mut self.sites);
        self.set_sites(sites);
        Ok(())
    }

    // Pointer and keys.

    pub fn pointer(&mut self, number: u64, pointer: Pointer, mods: Mods) {
        let Some(index) = self.at(number) else { return };
        let is_bar = self.panes[index].is_bar();
        if is_bar {
            self.pointed = pointer != Pointer::Leave;
        }
        if let Pointer::Down(at, ..) = pointer {
            self.closed_menu = None;
            let within = is_bar || self.panes[index].shown.panel.holds(at);
            for other in 0..self.panes.len() {
                let pane = &self.panes[other];
                let above = if within { other > index } else { true };
                let stays = is_bar && pane.shown.screen != Some(Screen::Menu);
                if pane.is_open() && pane.manners.leaves && above && !stays {
                    if pane.shown.screen == Some(Screen::Menu) {
                        self.closed_menu = pane.shown.room.anchor;
                    }
                    self.leave(other, true);
                }
            }
            let open = self.panes.iter().filter(|pane| is_bar && pane.is_open() && pane.manners.leaves);
            self.pressed_with = open.map(|pane| (pane.number, pane.opened)).collect();
        }
        let ends = is_bar && matches!(pointer, Pointer::Up(..));
        if self.panes[index].is_open() {
            self.panes[index].shown.pointer(&self.state, &mut self.canvas, pointer, mods);
        }
        // A screen that waits for something from another window outlasts the way there. A press that goes nowhere
        // closes it like the others.
        let nowhere = self.panes[index].shown.orders.commands.is_empty();
        if is_bar && nowhere && matches!(pointer, Pointer::Up(_, Button::Left)) {
            for other in 0..self.panes.len() {
                let pane = &self.panes[other];
                if pane.is_open() && pane.manners.focus && !pane.manners.leaves {
                    self.leave(other, true);
                }
            }
        }
        self.settle();
        if ends && !self.pressed_with.is_empty() {
            // The button of an open screen has closed it by now, or shows another part of it.
            for (number, opened) in std::mem::take(&mut self.pressed_with) {
                if let Some(index) = self.at(number).filter(|index| self.panes[*index].opened == opened) {
                    self.leave(index, true);
                }
            }
            self.settle();
        }
    }

    /// Returns whether anybody used the key.
    pub fn key(&mut self, number: u64, key: Key, mods: Mods) -> bool {
        let Some(index) = self.at(number).filter(|index| self.panes[*index].is_open()) else { return false };
        let pressed = self.panes[index].shown.key(&self.state, &mut self.canvas, key, mods);
        if pressed == Pressed::Unused && key == Key::Letter('D') && mods.ctrl && !mods.alt && !mods.shift {
            let command = if self.panes[index].shown.screen == Some(Screen::Drawer)
                && let Some(clip) = self.state.clips.iter().max_by_key(|c| c.copied)
            {
                Command::AddClip(clip.id)
            } else {
                Command::Open(Screen::Drawer, Part::Usual)
            };
            self.command(command);
            return true;
        }
        match &pressed {
            Pressed::Leave => self.leave(index, true),
            Pressed::Copy(text) => self.queue.push_back((Command::CopyText(text.clone()), None)),
            Pressed::Paste => self.frames.paste(number),
            Pressed::Done | Pressed::Unused => {}
        }
        self.settle();
        pressed != Pressed::Unused
    }

    /// Calls a function of the panel for typing, see [Shown::letters], [Shown::compose] and [Shown::commit].
    pub fn write(&mut self, number: u64, write: impl FnOnce(&mut Shown, &State, &mut Canvas) -> bool) -> bool {
        let Some(index) = self.at(number).filter(|index| self.panes[*index].is_open()) else { return false };
        let used = write(&mut self.panes[index].shown, &self.state, &mut self.canvas);
        self.settle();
        used
    }

    pub fn pasted(&mut self, number: u64, text: &str) {
        self.write(number, |shown, state, canvas| shown.paste(state, canvas, text));
    }

    /// The result of [Orders::work].
    pub fn done(&mut self, number: u64, result: Box<dyn Any + Send>) {
        if let Some(index) = self.at(number) {
            self.panes[index].shown.ask(&self.state, &mut self.canvas, |panel, cx| panel.done(result, cx));
            self.settle();
        }
    }

    /// The panel of the topmost window that takes keys.
    pub fn focused(&self) -> Option<u64> {
        self.panes.iter().rfind(|pane| pane.is_open() && pane.manners.focus).map(|pane| pane.number)
    }

    // Time and painting.

    /// Carries out everything the panels asked for.
    pub fn settle(&mut self) {
        if tsuta_shell::desktop::active() {
            tsuta_shell::system::quiet::availability(
                self.locked,
                self.state.tidying.sharing,
                self.sites.get(self.home).is_some_and(|site| site.covered),
                self.state.quiet,
            );
        }
        // Two panels that answer each other for ever would keep the program busy, so there is an end.
        for _ in 0..200 {
            for index in 0..self.panes.len() {
                self.take_orders(index);
            }
            let Some((command, origin)) = self.queue.pop_front() else { break };
            self.run(command, origin);
        }
        for pane in self.panes.iter_mut().filter(|pane| pane.is_seen()) {
            if pane.shown.stops_ime() {
                self.frames.stop_ime(&pane.frame);
            }
        }
        self.attend();
    }

    fn take_orders(&mut self, index: usize) {
        let pane = &mut self.panes[index];
        let orders = std::mem::take(&mut pane.shown.orders);
        pane.shown.cursor = orders.cursor.or(pane.shown.cursor);
        pane.paint = match (pane.paint, orders.paint) {
            (known, None) => known,
            (None, new) => new,
            (Some(Paint::Only(one)), Some(Paint::Only(other))) => Some(Paint::Only(one.and(other))),
            _ => Some(Paint::All),
        };
        if let Some(wake) = orders.wake {
            pane.wake = Some(pane.wake.map_or(wake, |known| known.min(wake)));
        }
        let number = pane.number;
        let monitor = pane.shown.room.monitor;
        // A menu that opens another one stays where it is.
        let own = (pane.shown.screen == Some(Screen::Menu)).then_some(pane.shown.room.anchor).flatten();
        let anchor = orders.anchor.map(|area| area.moved(pane.shown.area.x, pane.shown.area.y)).or(own);
        let site = self.sites.iter().position(|site| site.room.monitor == monitor).unwrap_or(0);
        for job in orders.jobs {
            self.frames.work(number, job);
        }
        if orders.paste && pane.is_open() && pane.shown.request_paste() {
            self.frames.paste(number);
        }
        if orders.moved && pane.is_open() {
            self.place(index, false);
        }
        if orders.keyboard && self.panes[index].is_open() {
            self.frames.focus(&self.panes[index].frame);
        }
        if orders.close {
            self.leave(index, true);
        }
        let origin = Some(Origin { site, anchor });
        // Shell_NotifyIconGetRect can arrive as soon as the callback is posted.
        if self.panes[index].shown.screen == Some(Screen::Tray)
            && let Some(area) = anchor
            && let Some(site) = self.sites.get(site)
        {
            for command in &orders.commands {
                if let Command::Tray(TrayWish::Press(id) | TrayWish::Double(id) | TrayWish::Menu(id)) = command {
                    self.queue.push_back((Command::Tray(TrayWish::Row(id.clone(), site.pixels(area))), origin));
                }
            }
        }
        let find = self.panes[index].shown.screen == Some(Screen::Sheet);
        self.queue.extend(orders.commands.into_iter().map(|command| {
            let tidy = find && matches!(command, Command::Open(Screen::Tidy, _));
            (command, if tidy { None } else { origin })
        }));
    }

    /// The next time something has to happen by itself.
    pub fn next_wake(&self) -> Option<Instant> {
        let now = layers::now();
        let pane = |pane: &Pane<F::Frame>| match pane.phase {
            Phase::Open => pane.wake,
            Phase::Leaving(until) => Some(until),
            Phase::Hidden(rest) => rest.left(now).map(|left| now + left),
        };
        self.panes.iter().filter_map(pane).chain(self.warm.left(now).map(|left| now + left)).min()
    }

    /// Everything whose time has come.
    pub fn wake(&mut self) {
        let now = layers::now();
        for index in (0..self.panes.len()).rev() {
            let pane = &mut self.panes[index];
            match pane.phase {
                Phase::Open if pane.wake.is_some_and(|wake| wake <= now) => {
                    pane.wake = None;
                    pane.shown.ask(&self.state, &mut self.canvas, |panel, cx| panel.woke(cx));
                }
                Phase::Leaving(until) if until <= now => {
                    self.put_away(index);
                    self.note_open();
                }
                Phase::Hidden(rest) if rest.left(now) == Some(Duration::ZERO) => {
                    let pane = self.panes.remove(index);
                    self.drop_pane(pane);
                }
                _ => {}
            }
        }
        // While another panel is open its own end starts the time again.
        if self.warm.is_over(now) && !self.is_busy() {
            self.engine.rest(&mut self.state);
            self.canvas.cool();
            self.canvas.device.trim();
            give_back();
        }
        self.settle();
    }

    /// Paints every panel that changed and whose last picture is on its way.
    pub fn paint(&mut self) {
        for index in 0..self.panes.len() {
            let pane = &self.panes[index];
            if self.waits_to_paint(pane) && self.frames.is_ready(&pane.frame) {
                self.draw(index);
            }
        }
    }

    pub fn waits_to_paint(&self, pane: &Pane<F::Frame>) -> bool {
        let own_monitor =
            matches!(pane.shown.screen, Some(Screen::Switcher | Screen::Snap | Screen::SnapPicker | Screen::Desktop));
        pane.is_seen() && pane.paint.is_some() && (self.is_looked_at() || own_monitor)
    }

    fn draw(&mut self, index: usize) {
        let pane = &mut self.panes[index];
        let Some(change) = pane.paint.take() else { return };
        let _hold = tsuta_index::hold_first_build();
        self.work.pictures += 1;
        let (shown, state) = (&mut pane.shown, &self.state);
        shown.dark = state.dark;
        // Landing consists entirely of layers. A blank swap chain could span several 4K monitors.
        if matches!(shown.screen, Some(Screen::Landing | Screen::SnapPlate | Screen::Peek)) {
            return;
        }
        let scale = shown.scale;
        let mut paint = |canvas: &mut Canvas, area: Rect| shown.paint(state, canvas, area);
        let drawn = self.frames.draw(&mut pane.frame, &mut self.canvas, scale, change, &mut paint);
        if drawn.is_err() {
            pane.paint = Some(Paint::All);
            self.trouble = true;
            return;
        }
        if pane.manners.focus
            && let Some(caret) = pane.shown.caret()
        {
            self.frames.ime(&pane.frame, caret, scale);
        }
        if change == Paint::All {
            let glass = state.ground == Ground::Glass;
            let backdrop = if glass { pane.shown.backdrop(state) } else { Backdrop::None };
            if pane.backdrop.as_ref() != Some(&backdrop) {
                self.trouble |= self.frames.shape(&mut pane.frame, &self.canvas, state.desk(), &backdrop).is_err();
                pane.backdrop = Some(backdrop);
            }
        }
    }

    /// What the pointer looks like over a panel.
    pub fn cursor(&self, number: u64) -> Cursor {
        self.pane(number).and_then(|pane| pane.shown.cursor).unwrap_or_default()
    }

    /// Steps of the examples that only a panel knows.
    pub fn demo(&mut self, screen: Option<Screen>, step: &str) -> bool {
        let Some(index) = self.panes.iter().position(|pane| pane.shown.screen == screen) else { return false };
        let known = self.panes[index].shown.ask(&self.state, &mut self.canvas, |panel, cx| panel.demo(step, cx));
        self.settle();
        known
    }

    /// Which panel has something at this place of the monitor, and the place within it.
    pub fn panel_at(&self, monitor: isize, at: Point) -> Option<(u64, Point)> {
        let there = |pane: &&Pane<F::Frame>| {
            pane.is_open() && !pane.manners.through && pane.shown.room.monitor == monitor && pane.shown.holds(at)
        };
        // A bar lies above the sheet that hangs from it.
        let bar = self.panes.iter().find(|pane| pane.is_bar() && there(pane));
        let pane = bar.or_else(|| self.panes.iter().rev().find(there))?;
        Some((pane.number, Point { x: at.x - pane.shown.area.x, y: at.y - pane.shown.area.y }))
    }

    /// A message that a key is taken by another program.
    pub fn key_taken(&mut self) {
        self.command(Command::Say(words::key_taken().to_owned()));
    }
}

/// Lets the heaps of the process give memory back that they only keep for later. After the start and after a large
/// screen that is several megabytes.
fn give_back() {
    let wish = HEAP_OPTIMIZE_RESOURCES_INFORMATION { Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, Flags: 0 };
    let size = size_of_val(&wish);
    let _ = unsafe { HeapSetInformation(None, HeapOptimizeResources, Some((&raw const wish).cast()), size) };
}
