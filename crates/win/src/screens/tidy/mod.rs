//! 창 정리. A board under the bar with layouts for the open windows. The small pictures show the real windows, pointing
//! at one shows the places over the screen, and pressing it puts the windows there.

mod desktops;
mod facts;
mod hands;
mod landing;
pub(super) mod layout;
mod monitors;
mod paint;
mod places;
mod plan;
mod small;
mod switch;

pub use landing::Landing;
pub use plan::pane;

use crate::panel::*;
use crate::parts;
use crate::screens::Screen;
use crate::state::{Command, State, What};
use crate::words;
use facts::{Facts, Known, Wall};
use plan::{COUNT, Part, Plan};
use small::{Live, Mini};
use std::any::Any;
use std::cell::RefCell;
use std::time::{Duration, Instant};
pub(super) use switch::Switch;
use tsuta_shell::tidy::Layout;
use tsuta_shell::{Monitor, Rect as Pixels, WindowId};
use tsuta_ui::canvas::Canvas;
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::layers::{Layer, Motion};
use tsuta_ui::motion::Curve;
use tsuta_ui::text_field::TextField;

const LAYOUTS: [Layout; COUNT] = [Layout::Halves, Layout::Wide, Layout::Columns, Layout::Middle];
const WIDE: usize = 1;
const MIDDLE: usize = 3;
/// The space between windows, as the engine keeps it.
const GAP: i32 = 12;
/// The board has come by then.
const OPENS: Duration = Duration::from_millis(180);
/// The living pictures come when the board stands still, because Windows does not move them along.
const LIVE_COMES: Duration = Duration::from_millis(120);
/// The mark goes to another layout.
const GLIDES: Motion = Motion::new(220, Curve::SETTLE);
const PICTURE: Duration = Duration::from_millis(16);
/// Windows need a moment to go to their places.
const SETTLED: Duration = Duration::from_millis(350);
/// How much of the width the main window can take in the wide layout.
const SHARES: (f32, f32) = (0.5, 0.8);
const STEP: f32 = 0.02;

thread_local! {
    /// The small wallpaper stays when the board is gone, so that the next one has it from the first picture on.
    static WALL: RefCell<Option<Wall>> = const { RefCell::new(None) };
}

#[derive(Default)]
pub struct Tidy {
    strip: desktops::Strip,
    open: bool,
    /// It was seen since its layers were made.
    begun: bool,
    /// The windows of the layouts, the main window first.
    windows: Vec<WindowId>,
    /// Those on top of all others, which no layout moves.
    pinned: Vec<WindowId>,
    /// Those of stronger programs, which stay where they are.
    held: Vec<WindowId>,
    /// The work area of the monitor with these windows, in pixels of the screen, and its resolution.
    work: Pixels,
    dpi: u32,
    /// Where the area begins that the places are shown in.
    origin: (i32, i32),
    /// The area on the monitor of the board, when it is known.
    area: Option<Rect>,
    monitors: Vec<Monitor>,
    selected: Option<String>,
    all: bool,
    /// Each monitor and the range of its windows in the pictures.
    groups: Vec<(Monitor, std::ops::Range<usize>)>,
    /// A window pressed in a small picture, before or during a drag.
    moving: Option<(WindowId, Point, bool)>,
    /// Whether the main window stands on the right side, and its share in the wide layout.
    main: (bool, Option<f32>),
    frames: [Vec<Pixels>; COUNT],
    /// Ignore answers that belong to a previous selection.
    request: u64,
    facts: Facts,
    chosen: Option<usize>,
    /// The layout that was used last, as the state had it.
    used: Option<Layout>,
    undo: usize,
    over: Option<Part>,
    pressed: Option<Part>,
    /// Chosen with the keys.
    focus: Option<Part>,
    /// The main window is being made larger or smaller.
    dragging: bool,
    /// The layout whose places are shown over the screen.
    shown: Option<usize>,
    live: Live,
    live_from: Option<Instant>,
    look_at: Option<Instant>,
    band: Option<Layer>,
    entries: Vec<Layer>,
    switches: Vec<Switch>,
    /// Where the pane is, for the question whether something lies at a place.
    shape: Option<Plan>,
    /// Takes the digits, which come as letters and not as keys. Stays empty.
    digits: TextField,
}

fn plan(view: &View) -> Plan {
    Plan::new(view.area)
}

fn name_of(layout: usize) -> &'static str {
    match layout {
        0 => words::either("반반 나누기", "Halves"),
        WIDE => words::either("넓게 펼치기", "Wide"),
        2 => words::either("세 칸 배치", "Columns"),
        _ => words::either("가운데로 모으기", "Centered"),
    }
}

fn share_words(share: f32) -> String {
    format!("{} {}%", words::either("주 창", "Main"), words::percent(share))
}

impl Tidy {
    /// Other windows, another side or another monitor. Everything that shows them is made anew.
    fn renew(&mut self, cx: &mut Cx) {
        self.reckon(&cx.view);
        if self.windows.is_empty() {
            self.choose(None, Motion::new(200, Curve::EVEN), cx);
        }
        self.draw_entries(cx);
        self.show_live(cx);
        cx.orders.repaint();
        self.turn(cx);
        if self.shown.is_some() {
            self.guide(true, cx);
        }
    }

    fn draw_entry(&self, index: usize, cx: &mut Cx) {
        let view = cx.view;
        if let Some(layer) = self.entries.get(index) {
            cx.stage.paint_again(layer, cx.canvas, |canvas| self.paint_entry(canvas, index, &view));
        }
    }

    fn draw_entries(&self, cx: &mut Cx) {
        (0..COUNT).for_each(|index| self.draw_entry(index, cx));
    }

    fn show_live(&mut self, cx: &Cx) {
        if self.live_from.is_none() || cx.window.0 == 0 {
            return;
        }
        let plan = plan(&cx.view);
        let of_entry = |index: usize| {
            let corner = plan.entry(index);
            let moved = move |mini: Mini| Mini {
                area: mini.area.moved(corner.x, corner.y),
                free: mini.free.moved(corner.x, corner.y),
                ..mini
            };
            self.minis(index, &plan).into_iter().map(moved)
        };
        let minis: Vec<Mini> = (0..COUNT).flat_map(of_entry).collect();
        self.live.show(cx.window, cx.scale, &minis);
    }

    fn choose(&mut self, layout: Option<usize>, motion: Motion, cx: &mut Cx) {
        let before = std::mem::replace(&mut self.chosen, layout);
        if let Some(band) = &self.band {
            if let Some(layout) = layout {
                let entry = plan(&cx.view).entry(layout);
                // It does not come from where it was seen long ago.
                let way = if before.is_some() { motion } else { Motion::AT_ONCE };
                band.move_to(Point { x: entry.x, y: entry.y }, way);
            }
            band.fade_to(
                if layout.is_some() { 1.0 } else { 0.0 },
                Motion { time: motion.time.min(Duration::from_millis(200)), ..motion },
            );
        }
        if before != layout {
            self.draw_entries(cx);
        }
    }

    fn turn(&self, cx: &Cx) {
        let motion = if self.begun { Motion::new(200, Curve::EVEN) } else { Motion::AT_ONCE };
        let pin = self.pin_target().map(|window| self.pinned.contains(&window));
        for (switch, on) in self.switches.iter().zip([pin, Some(cx.state.tidying.sharing)]) {
            switch.turn(on, motion);
        }
    }

    /// Asks Windows for the windows, the monitors and the wallpaper.
    fn look(&mut self, cx: &mut Cx) {
        if cx.window.0 == 0 {
            return;
        }
        let small = plan(&cx.view).small();
        let size = ((small.w * cx.scale).round() as u32, (small.h * cx.scale).round() as u32);
        let windows: Vec<WindowId> = self.windows.iter().chain(&self.pinned).chain(&self.held).copied().collect();
        self.request += 1;
        let request = self.request;
        let name = self.selected.clone();
        let known = WALL.with(|own| own.borrow().clone());
        cx.orders.work(move || facts::read(request, &windows, name, size, known.as_ref()));
    }

    fn look_soon(&mut self, cx: &mut Cx) {
        self.look_at = Some(cx.now + SETTLED);
        cx.wake_in(SETTLED);
    }

    // Parts.
}

impl Panel for Tidy {
    fn place(&mut self, room: &Room, state: &State, _: &mut Canvas) -> Rect {
        parts::around(plan::pane(room, &state.tidying.monitors, state.session.desktops.order.len()))
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        parts::pane_backdrop(view)
    }

    fn layers(&mut self, cx: &mut Cx) {
        let (view, plan) = (cx.view, plan(&cx.view));
        if self.open {
            self.read(&view);
        } else {
            self.start(&view);
        }
        let tidying = &view.state.tidying;
        (self.main, self.undo) = ((tidying.main_right, tidying.main_share), tidying.undo);
        if !self.begun {
            self.used = self.used_layout(view.state);
            self.chosen = LAYOUTS.iter().position(|layout| Some(*layout) == self.used && !self.windows.is_empty());
        }
        self.shape = Some(plan);
        self.reckon(&view);
        let (w, h) = plan.tile();
        let band = cx.stage.plate(w, h, layout::TILE_RADIUS, cx.desk.theme.open);
        cx.stage.above.add(&band);
        self.band = Some(band);
        self.entries.clear();
        for index in 0..COUNT {
            let layer = cx.stage.painted(cx.canvas, w, h, |canvas| self.paint_entry(canvas, index, &view));
            let entry = plan.entry(index);
            layer.move_to(Point { x: entry.x, y: entry.y }, Motion::AT_ONCE);
            cx.stage.above.add(&layer);
            self.entries.push(layer);
        }
        self.switches = (0..2).map(|row| Switch::new(plan.switch(row), cx)).collect();
        self.begun = false;
        self.turn(cx);
        self.choose(self.chosen, Motion::AT_ONCE, cx);
        self.begun = self.open;
        if !self.open {
            cx.stage.all.fade_to(0.0, Motion::AT_ONCE);
        }
    }

    fn opened(&mut self, cx: &mut Cx) {
        self.read_desktops(cx);
        self.start(&cx.view);
        self.main = (cx.state.tidying.main_right, cx.state.tidying.main_share);
        self.undo = cx.state.tidying.undo;
        self.reckon(&cx.view);
        self.recall(cx);
        self.draw_entries(cx);
        (self.open, self.begun) = (true, true);
        (self.over, self.pressed, self.focus, self.dragging, self.shown) = (None, None, None, false, None);
        parts::appear(cx.stage);
        self.turn(cx);
        cx.orders.repaint();
        self.look(cx);
        if cx.window.0 != 0 {
            self.live.clear();
            self.live_from = Some(cx.now + OPENS);
            cx.wake_in(OPENS);
        }
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        self.open = false;
        self.live.clear();
        (self.live_from, self.look_at, self.moving) = (None, None, None);
        self.request += 1;
        self.pressed = None;
        self.focus = None;
        self.over = None;
        if self.shown.take().is_some() {
            cx.send(Command::Close(Screen::Landing));
        }
        parts::vanish(cx.stage)
    }

    fn paint(&mut self, canvas: &mut Canvas, _: Rect, view: &View) {
        self.paint_pane(canvas, view);
    }

    fn pointer(&mut self, pointer: Pointer, _: Mods, cx: &mut Cx) {
        self.pointed(pointer, cx);
    }

    fn key(&mut self, key: Key, mods: Mods, cx: &mut Cx) -> bool {
        self.typed(key, mods, cx)
    }

    fn field(&mut self) -> Option<&mut TextField> {
        Some(&mut self.digits)
    }

    fn edited(&mut self, cx: &mut Cx) {
        let digits = std::mem::take(&mut self.digits);
        if let Some(layout) = digits.text().parse().ok().filter(|number| (1..=COUNT).contains(number)) {
            self.arrange(layout - 1, cx);
        }
    }

    fn names(&self, view: &View) -> Vec<Named> {
        self.named(view)
    }

    fn holds(&self, at: Point) -> bool {
        self.shape.is_none_or(|plan| plan.holds(at))
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        match what {
            What::VirtualDesktops => self.read_desktops(cx),
            What::Windows => {
                self.read_desktops(cx);
                if self.read(&cx.view) {
                    self.renew(cx);
                    self.look(cx);
                } else {
                    // The name of a program can have come.
                    cx.orders.repaint_area(plan(&cx.view).row(0));
                }
            }
            What::Icons => {
                self.draw_entries(cx);
                cx.orders.repaint_area(plan(&cx.view).row(0));
            }
            What::Tidying => self.tidying_changed(cx),
            What::Settings => cx.orders.repaint(),
            _ => {}
        }
    }

    fn woke(&mut self, cx: &mut Cx) {
        if self.look_at.is_some_and(|time| time <= cx.now) {
            self.look_at = None;
            self.look(cx);
        }
        if let Some(from) = self.live_from {
            if from <= cx.now {
                self.show_live(cx);
                let part = (cx.now - from).as_secs_f32() / LIVE_COMES.as_secs_f32();
                self.live.fade_to(part.min(1.0));
                if part < 1.0 {
                    cx.wake_in(PICTURE);
                }
            } else {
                cx.orders.wake_at(from);
            }
        }
        if let Some(time) = self.look_at {
            cx.orders.wake_at(time);
        }
    }

    fn done(&mut self, result: Box<dyn Any + Send>, cx: &mut Cx) {
        if result.is::<desktops::Counts>() {
            return self.counted(*result.downcast().unwrap(), cx);
        }
        let Ok(mut facts) = result.downcast::<Facts>() else { return };
        if facts.request != self.request {
            return;
        }
        let wall = facts.wall.take();
        let new_wall = wall.is_some();
        if new_wall {
            WALL.with(|own| *own.borrow_mut() = wall);
        }
        let known = std::mem::replace(&mut self.facts, *facts);
        self.reckon(&cx.view);
        let stands = (0..COUNT).filter(|layout| self.stands(*layout));
        let chosen = stands.min_by_key(|layout| Some(*layout) != self.chosen);
        if cx.state.tidying.windows.iter().any(|window| self.known(*window).is_some()) && chosen != self.chosen {
            self.choose(chosen, Motion::new(200, Curve::EVEN), cx);
        }
        if new_wall || known.windows != self.facts.windows {
            self.draw_entries(cx);
            self.show_live(cx);
        }
        if self.shown.is_some() {
            self.guide(true, cx);
        }
    }

    /// wall:file shows another desktop, windows:7,5 arranges these, held:2 and fixed:2 give the window with this number
    /// such a state.
    fn demo(&mut self, step: &str, cx: &mut Cx) -> bool {
        let (name, rest) = step.split_once(':').unwrap_or((step, ""));
        match name {
            "wall" => {
                let small = plan(&cx.view).small();
                let size = ((small.w * cx.scale) as u32, (small.h * cx.scale) as u32);
                let picture = std::fs::read(rest).ok().and_then(|bytes| crate::assets::decoded(&bytes, Some(size)).ok());
                let Some(picture) = picture else { return false };
                WALL.with(|own| *own.borrow_mut() = Some(Wall { picture, made_from: (rest.into(), None, size) }));
            }
            "held" | "fixed" => {
                let Ok(number) = rest.parse() else { return false };
                let part = |length: i32, part: f32| (length as f32 * part) as i32;
                let (w, h) = (self.work.width(), self.work.height());
                let place =
                    Pixels::new(self.work.left + part(w, 0.05), self.work.top + part(h, 0.4), part(w, 0.3), part(h, 0.45));
                let window = WindowId(number);
                self.facts.windows.push(Known { window, place, fixed: name == "fixed", ..Known::default() });
                if name == "held" {
                    self.windows.retain(|known| *known != window);
                    self.held.push(window);
                    self.renew(cx);
                }
            }
            "windows" => {
                self.windows = rest.split(',').filter_map(|number| number.parse().ok().map(WindowId)).collect();
                self.pinned.clear();
                self.renew(cx);
            }
            _ => return false,
        }
        self.draw_entries(cx);
        self.guide(true, cx);
        true
    }
}

impl Tidy {
    fn tidying_changed(&mut self, cx: &mut Cx) {
        let tidying = &cx.view.state.tidying;
        if self.monitors != tidying.monitors {
            self.moving = None;
            self.dragging = false;
            self.pressed = None;
            self.focus = None;
            self.over = None;
            self.guide(true, cx);
            cx.orders.place_again();
            self.read(&cx.view);
            self.recall(cx);
            self.renew(cx);
            self.look(cx);
            return;
        }
        let main = (tidying.main_right, tidying.main_share);
        let others = self.read(&cx.view);
        if (others || main != self.main) && !self.dragging {
            self.main = main;
            self.renew(cx);
        }
        if others {
            self.look(cx);
        }
        // Somebody else can have used a layout, for example the search line.
        let used = self.used_layout(cx.state);
        if used != self.used {
            self.used = used;
            let layout = LAYOUTS.iter().position(|layout| Some(*layout) == self.used && !self.windows.is_empty());
            if layout != self.chosen {
                self.choose(layout, GLIDES, cx);
            }
        }
        if tidying.undo != self.undo {
            let before = self.undo_entry();
            self.undo = tidying.undo;
            let entries = [before, self.undo_entry()];
            entries.into_iter().flatten().for_each(|index| self.draw_entry(index, cx));
        }
        self.turn(cx);
    }
}

#[cfg(test)]
mod tests;
