//! The small panel under a part of the bar. It shows the windows of a program as they are right now, or a few words.

use crate::panel::*;
use crate::parts::{self, fact, touch};
use crate::screens::{Screen, switcher};
use crate::state::{App, Command, Hint, Open, Part, State, What};
use crate::words;
use std::time::{Duration, Instant};
use tsuta_shell::Rect as Pixels;
use tsuta_shell::windows::Thumbnail;
use tsuta_ui::canvas::{Align, Canvas, Style, Weight};
use tsuta_ui::desk::{BELOW_BAR, ROW_RADIUS};
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::icons::Icon;
use tsuta_ui::layers::Motion;
use tsuta_ui::motion::Curve;

mod peek;
pub(crate) use peek::Peek;
#[cfg(test)]
mod tests;

const EDGE: f32 = 8.0;
const TILE: f32 = 212.0;
const TITLE: f32 = 34.0;
const PICTURE: f32 = 126.0;
const CLOSE: f32 = 24.0;
const PAGER: f32 = 28.0;
const DWELL: Duration = Duration::from_millis(170);
const FOLLOW: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Window(usize),
    Close(usize),
    Page(bool),
}

#[derive(Default)]
pub struct Preview {
    /// The windows that are shown, in order.
    windows: Vec<Open>,
    key: Option<String>,
    first: usize,
    total: usize,
    wheel: f32,
    words: String,
    /// Live pictures that Windows draws into ours.
    pictures: Vec<Option<Thumbnail>>,
    over: Option<Hit>,
    pressed: Option<(Hit, Button)>,
    deadline: Option<Instant>,
    showing: Option<Part>,
}

impl Preview {
    fn app(state: &State) -> Option<&App> {
        match state.hint.as_ref()? {
            Hint::App(key) => state.app(key),
            Hint::Words(_) => None,
        }
    }

    /// Only the visible group needs live DWM thumbnails.
    fn read(&mut self, state: &State, width: f32) {
        let most = (((width - 40.0) / TILE) as usize).max(1);
        let app = Self::app(state);
        if self.key.as_deref() != app.map(|app| app.key.as_str()) {
            self.key = app.map(|app| app.key.clone());
            self.first = 0;
            self.wheel = 0.0;
        }
        self.total = app.map_or(0, |app| app.windows.len());
        self.first = self.first.min(self.total.saturating_sub(most));
        self.windows = app.map_or(Vec::new(), |app| app.windows.iter().skip(self.first).take(most).cloned().collect());
        self.words = match &state.hint {
            Some(Hint::Words(words)) => words.clone(),
            Some(Hint::App(key)) => state.app(key).map_or(String::new(), |app| app.name.clone()),
            None => std::mem::take(&mut self.words),
        };
        // Slack often puts the workspace first, leaving its name outside a
        // narrow tile. Format the visible copies only, not the stored titles.
        if self.words == "Slack" {
            for open in &mut self.windows {
                let title = open.caption(Some(&self.words));
                let detail = [" - Slack", " | Slack", " — Slack", " – Slack"]
                    .into_iter()
                    .find_map(|suffix| title.strip_suffix(suffix))
                    .unwrap_or(title)
                    .trim();
                if detail.is_empty() || detail.eq_ignore_ascii_case("slack") {
                    open.title.clone_from(&self.words);
                } else if !detail.starts_with("Slack ") {
                    open.title = format!("Slack · {detail}");
                }
            }
        }
    }

    fn tile(&self, index: usize, area: Rect) -> Rect {
        let pane = parts::inner(area);
        Rect::new(pane.x + EDGE + index as f32 * TILE, pane.y + EDGE, TILE, TITLE + PICTURE + 8.0)
    }

    fn picture_area(tile: Rect) -> Rect {
        Rect::new(tile.x + 8.0, tile.y + TITLE, tile.w - 16.0, PICTURE)
    }

    fn close_area(tile: Rect) -> Rect {
        Rect::new(tile.right() - 6.0 - CLOSE, tile.y + 5.0, CLOSE, CLOSE)
    }

    fn size(&self) -> (f32, f32) {
        let extra = if self.total > self.windows.len() { PAGER } else { 0.0 };
        (TILE * self.windows.len() as f32 + EDGE * 2.0, TITLE + PICTURE + 8.0 + EDGE * 2.0 + extra)
    }

    fn page_button(area: Rect, forward: bool) -> Rect {
        let pane = parts::inner(area);
        let x = pane.center().x + if forward { 51.0 } else { -51.0 - PAGER };
        Rect::new(x, pane.bottom() - EDGE - PAGER, PAGER, PAGER)
    }

    fn hit(&self, at: Point, area: Rect) -> Option<Hit> {
        for index in 0..self.windows.len() {
            let tile = self.tile(index, area);
            if tile.contains(at) {
                return Some(if Self::close_area(tile).contains(at) { Hit::Close(index) } else { Hit::Window(index) });
            }
        }
        if self.total > self.windows.len() {
            for forward in [false, true] {
                if Self::page_button(area, forward).contains(at) {
                    return Some(Hit::Page(forward));
                }
            }
        }
        None
    }

    /// Asks Windows for the live pictures and puts them in their places.
    fn show_pictures(&mut self, cx: &Cx) {
        self.pictures.clear();
        if cx.window.0 == 0 || cx.state.tidying.sharing {
            return;
        }
        for (index, open) in self.windows.iter().enumerate() {
            let place = Self::picture_area(self.tile(index, cx.area));
            let pixel = |length: f32| (length * cx.scale).round() as i32;
            let place = Pixels::new(pixel(place.x), pixel(place.y), pixel(place.w), pixel(place.h));
            let picture = open.here.then(|| Thumbnail::new(cx.window, open.id).ok()).flatten().filter(|picture| {
                picture
                    .size()
                    .is_ok_and(|size| size.0 >= 64 && size.1 >= 48 && picture.place(Thumbnail::fitted(size, place), 1.0).is_ok())
            });
            self.pictures.push(picture);
        }
    }

    fn stop(&mut self, cx: &mut Cx) {
        self.deadline = None;
        if self.showing.take().is_some() {
            cx.send(Command::Close(Screen::Peek));
        }
    }

    fn point_to(&mut self, over: Option<Hit>, cx: &mut Cx) {
        if self.over != over {
            self.stop(cx);
            self.over = over;
            if matches!(over, Some(Hit::Window(_))) && self.pressed.is_none() && !cx.state.tidying.sharing {
                self.deadline = Some(cx.now + DWELL);
                cx.wake_in(DWELL);
            }
            cx.orders.repaint();
        }
    }

    fn turn(&mut self, by: isize, at: Point, cx: &mut Cx) {
        let first = self.first.saturating_add_signed(by).min(self.total.saturating_sub(self.windows.len()));
        if first == self.first {
            return;
        }
        self.point_to(None, cx);
        self.first = first;
        self.read(cx.state, cx.room.work.w);
        self.show_pictures(cx);
        self.point_to(self.hit(at, cx.area), cx);
        cx.orders.repaint();
    }
}

impl Panel for Preview {
    fn place(&mut self, room: &Room, state: &State, canvas: &mut Canvas) -> Rect {
        self.read(state, room.work.w);
        let (width, height) = match self.windows.len() {
            0 => (canvas.width(&self.words, fact(state.dark)).min(320.0) + 24.0, 32.0),
            _ => self.size(),
        };
        parts::around(room.beside_bar(width, height, BELOW_BAR))
    }

    fn manners(&self) -> Manners {
        Manners::QUIET
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        parts::pane_backdrop(view)
    }

    fn opened(&mut self, cx: &mut Cx) {
        self.stop(cx);
        self.over = None;
        self.pressed = None;
        self.show_pictures(cx);
        if self.pictures.iter().all(Option::is_none) {
            cx.stage.all.fade_to(0.0, Motion::AT_ONCE);
            cx.stage.all.fade_to(1.0, Motion::new(110, Curve::EVEN));
        } else {
            // The live pictures do not fade with ours, so everything comes at once.
            cx.stage.all.fade_to(1.0, Motion::AT_ONCE);
        }
        cx.orders.repaint();
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        self.stop(cx);
        self.key = None;
        self.pressed = None;
        self.over = None;
        let live = self.pictures.iter().any(Option::is_some);
        self.pictures.clear();
        if live {
            return Duration::ZERO;
        }
        cx.stage.all.fade_to(0.0, Motion::new(90, Curve::EVEN));
        Duration::from_millis(90)
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        if what == What::Tidying && cx.state.tidying.sharing {
            self.stop(cx);
            self.pictures.clear();
            cx.send(Command::Hint(None));
        }
        if what == What::Windows && matches!(cx.state.hint, Some(Hint::App(_))) {
            let total = self.total;
            let before = std::mem::take(&mut self.windows);
            self.read(cx.state, cx.room.work.w);
            let identity = |open: &Open| (open.id, open.process);
            let same = before.iter().map(identity).eq(self.windows.iter().map(identity));
            if !same || total != self.total {
                self.pressed = None;
                self.point_to(None, cx);
                cx.orders.place_again();
                if self.windows.is_empty() {
                    cx.send(Command::Hint(None));
                }
            }
            if !same || before.iter().map(|w| w.minimized).ne(self.windows.iter().map(|w| w.minimized)) {
                self.show_pictures(cx);
            }
            if total != self.total || before != self.windows {
                cx.orders.repaint();
            }
        }
    }

    fn woke(&mut self, cx: &mut Cx) {
        let Some(when) = self.deadline else { return };
        if when > cx.now {
            cx.orders.wake_at(when);
            return;
        }
        self.deadline = None;
        let target = match self.over {
            Some(Hit::Window(i)) if cx.state.hint_held && !cx.state.tidying.sharing && self.pressed.is_none() => {
                self.windows.get(i).filter(|w| w.here)
            }
            _ => None,
        };
        let part = target.and_then(|open| {
            let (monitor, frame, minimized) = Thumbnail::location(open.id, open.process, &cx.state.tidying.monitors)?;
            Some(Part::Peek { window: open.id, monitor, frame, minimized })
        });
        let Some(part) = part else {
            self.stop(cx);
            return;
        };
        if self.showing != Some(part) {
            self.stop(cx);
            self.showing = Some(part);
            cx.send(Command::Open(Screen::Peek, part));
        }
        self.deadline = Some(cx.now + FOLLOW);
        cx.wake_in(FOLLOW);
    }

    fn paint(&mut self, canvas: &mut Canvas, _: Rect, view: &View) {
        parts::floating(canvas, view);
        let desk = view.desk;
        if self.windows.is_empty() {
            let area = parts::inner(view.area).inset(8.0, 0.0);
            canvas.text(&self.words, area, fact(view.state.dark).aligned(Align::Center), desk.ink);
            return;
        }
        for (index, open) in self.windows.iter().enumerate() {
            let tile = self.tile(index, view.area);
            let over = matches!(self.over, Some(Hit::Window(i) | Hit::Close(i)) if i == index);
            touch(canvas, tile, ROW_RADIUS, over, over && self.pressed.is_some(), view);
            let title = open.caption(Some(&self.words));
            let end = if over { CLOSE + 14.0 } else { 10.0 };
            let screens = &view.state.tidying.monitors;
            let mut left = tile.x + 10.0;
            if screens.len() > 1 && screens.iter().any(|screen| screen.handle == open.monitor) {
                let map = Rect::new(left, tile.y + 9.0, 32.0, 16.0);
                switcher::monitors(canvas, screens, open.monitor, map, desk.accent);
                left = map.right() + 5.0;
            }
            let line = Rect::new(left, tile.y, tile.right() - left - end, TITLE);
            let style = if open.active { Style::new(12.5, Weight::Bold) } else { fact(view.state.dark) };
            canvas.text(title, line, style, if open.minimized { desk.ink_soft } else { desk.ink });
            if over {
                parts::sign(canvas, Icon::Close, Self::close_area(tile).inset(5.5, 5.5), desk.ink);
            }
            let picture = Self::picture_area(tile);
            // Some programs and some minimized windows have no usable image.
            if self.pictures.get(index).is_none_or(Option::is_none) {
                canvas.round(picture, 6.0, desk.fill);
                if let Some(app) = Self::app(view.state) {
                    switcher::icon(canvas, view, app, picture.centered(40.0, 40.0));
                }
            }
            if open.minimized {
                canvas.round(Rect::new(tile.center().x - 9.0, tile.bottom() - 5.0, 18.0, 2.0), 1.0, desk.ink_soft);
            }
        }
        if self.total > self.windows.len() {
            let prev = Self::page_button(view.area, false);
            let next = Self::page_button(view.area, true);
            let line = Rect::new(prev.right(), prev.y, next.x - prev.right(), PAGER);
            let range = format!("{}–{} / {}", self.first + 1, self.first + self.windows.len(), self.total);
            canvas.text(&range, line, parts::small(view.state.dark).aligned(Align::Center), desk.ink_soft);
            for (forward, button, icon, enabled) in [
                (false, prev, Icon::Back, self.first > 0),
                (true, next, Icon::Forward, self.first + self.windows.len() < self.total),
            ] {
                let over = enabled && self.over == Some(Hit::Page(forward));
                touch(canvas, button, ROW_RADIUS, over, over && self.pressed.is_some(), view);
                parts::sign(canvas, icon, button.inset(7.0, 7.0), if enabled { desk.ink } else { desk.ink_faint });
            }
        }
    }

    fn pointer(&mut self, pointer: Pointer, _: Mods, cx: &mut Cx) {
        match pointer {
            Pointer::Move(at) => {
                if !cx.state.hint_held {
                    cx.send(Command::HoldHint);
                }
                self.point_to(self.hit(at, cx.area), cx);
            }
            Pointer::Down(at, button, _) => {
                self.stop(cx);
                self.over = self.hit(at, cx.area);
                self.pressed = self.over.map(|hit| (hit, button));
                cx.orders.repaint();
            }
            Pointer::Up(at, button) => {
                let pressed = self.pressed.take();
                cx.orders.repaint();
                let Some(hit) = self.hit(at, cx.area).filter(|hit| pressed == Some((*hit, button))) else { return };
                match (hit, button) {
                    (Hit::Close(i), Button::Left | Button::Middle) | (Hit::Window(i), Button::Middle) => {
                        cx.send(Command::CloseWindow(self.windows[i].id));
                    }
                    (Hit::Window(i), Button::Left) => {
                        cx.send(Command::Hint(None));
                        cx.send(Command::Bring(self.windows[i].id));
                    }
                    (Hit::Page(forward), Button::Left) => {
                        let count = self.windows.len() as isize;
                        self.turn(if forward { count } else { -count }, at, cx);
                    }
                    _ => {}
                }
            }
            Pointer::Leave => {
                self.pressed = None;
                self.point_to(None, cx);
                cx.send(Command::Hint(None));
            }
            Pointer::Wheel(at, notches) => {
                if self.pressed.is_none() && self.total > self.windows.len() {
                    self.wheel += notches;
                    let steps = self.wheel.trunc();
                    self.wheel -= steps;
                    self.turn(-steps as isize, at, cx);
                }
            }
        }
    }

    fn holds(&self, at: Point) -> bool {
        // The shadow lets the pointer through to the bar.
        let (width, height) = self.size();
        let pane = Rect::new(0.0, 0.0, width, height);
        let window = parts::around(pane);
        let pane = pane.moved(-window.x, -window.y);
        !self.windows.is_empty() && pane.inset(-6.0, -6.0).contains(at)
    }

    fn names(&self, view: &View) -> Vec<Named> {
        let name = |(index, open): (usize, &Open)| Named {
            area: self.tile(index, view.area),
            name: open.caption(Some(&self.words)).to_owned(),
            role: Role::Button,
        };
        let mut items: Vec<_> = self.windows.iter().enumerate().map(name).collect();
        if self.total > self.windows.len() {
            for (forward, label) in
                [(false, words::either("이전 창", "Previous windows")), (true, words::either("다음 창", "Next windows"))]
            {
                items.push(Named { area: Self::page_button(view.area, forward), name: label.into(), role: Role::Button });
            }
        }
        items
    }
}
