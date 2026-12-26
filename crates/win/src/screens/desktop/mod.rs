//! The desktop and the selected icons. Extension commands arrive after the first picture.
mod layout;
mod rows;
#[cfg(test)]
mod tests;

use self::layout::List;
use self::rows::{Choice, rows};
use crate::panel::*;
use crate::state::{Command, State};
use std::sync::Arc;
use std::time::{Duration, Instant};
use trellis_actions::desktop;
use tsuta_shell::desk_menu::{Action, Menu};
use tsuta_ui::canvas::Canvas;
use tsuta_ui::desk::PANE_RADIUS;
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::layers::Motion;
use tsuta_ui::motion::Curve;

type At = (usize, usize);
struct Loaded {
    menu: Arc<Menu>,
    other: desktop::Menu,
    rows: Arc<[rows::Row]>,
}

#[derive(Default)]
pub struct Pane {
    menu: Option<Arc<Menu>>,
    lists: Vec<List>,
    other: Option<desktop::Menu>,
    waiting: Option<Loaded>,
    pressed: Option<At>,
    pointer: Option<Point>,
    hover: Option<(At, Instant)>,
    /// The corner of the window on the monitor.
    origin: Point,
    /// Where the pointer was on the monitor, and whether only keys were used since.
    rest: Option<Point>,
    still: bool,
    chosen: bool,
    load: bool,
}

fn request(menu: &Menu, window: isize) -> desktop::Request {
    desktop::Request {
        window,
        x: menu.at.0,
        y: menu.at.1,
        folder: menu.folder.clone(),
        paths: menu.items.iter().map(|i| i.path.clone()).collect(),
    }
}

impl Pane {
    fn loaded(&mut self, loaded: Loaded, cx: &mut Cx) {
        if self.menu.as_ref().is_none_or(|current| !Arc::ptr_eq(current, &loaded.menu)) || self.chosen {
            return;
        }
        if self.pressed.is_some() {
            self.waiting = Some(loaded);
            return;
        }
        let waiting = self.pointer.filter(|at| self.at(*at).is_none());
        self.replace(loaded.rows);
        self.other = Some(loaded.other);
        if let Some(at) = waiting {
            self.point(self.at(at), cx);
        }
        cx.orders.place_again();
        cx.orders.repaint();
    }

    // Built-in rows keep their places. New file types follow Folder and Shortcut.
    fn replace(&mut self, mut fresh: Arc<[rows::Row]>) {
        for list in &mut self.lists {
            list.rows = fresh;
            let Some(at) = list.at else { break };
            if !list.rows[at].enabled() {
                list.at = None;
                break;
            }
            let Choice::More(children) = &list.rows[at].choice else { break };
            fresh = children.clone();
        }
    }

    fn at(&self, at: Point) -> Option<At> {
        let (depth, list) = self.lists.iter().enumerate().rev().find(|(_, list)| list.area.contains(at))?;
        Some((depth, list.row_at(at)?))
    }

    fn shorten(&mut self, count: usize, cx: &mut Cx) {
        self.hover = None;
        if self.lists.len() > count {
            self.lists.truncate(count);
            cx.orders.place_again();
            cx.orders.repaint();
        }
    }

    fn visit(&mut self, (depth, index): At, keyboard: bool, cx: &mut Cx) {
        self.shorten(depth + 1, cx);
        let list = &mut self.lists[depth];
        list.at = Some(index);
        list.reveal();
        if let Choice::More(rows) = &list.rows[index].choice {
            let child = List::new(rows.clone(), keyboard);
            self.lists.push(child);
            cx.orders.place_again();
        }
        cx.orders.repaint();
    }

    fn choose(&mut self, at: At, keyboard: bool, cx: &mut Cx) {
        let (depth, index) = at;
        let Some(menu) = &self.menu else { return };
        match &self.lists[depth].rows[index].choice {
            Choice::None => return,
            Choice::More(_) => return self.visit(at, keyboard, cx),
            Choice::Run(command) => cx.send((**command).clone()),
            Choice::Verb(verb) => cx.send(Command::DesktopVerb(Box::new(request(menu, cx.window.0)), verb)),
            Choice::Other(id) => {
                if let Some(other) = self.other.take() {
                    cx.send(Command::DesktopChoice(Arc::new(other), *id, menu.at));
                } else {
                    cx.send(Command::DesktopAction(Action::Windows(menu.at)));
                }
            }
        }
        self.chosen = true;
        cx.orders.close();
    }

    fn point(&mut self, at: Option<At>, cx: &mut Cx) {
        if self.hover.map(|(known, _)| known) == at && at.is_some() {
            return;
        }
        self.hover = None;
        let Some((depth, row)) = at else {
            if self.pressed.is_none() && self.lists.last_mut().is_some_and(|list| list.at.take().is_some()) {
                cx.orders.repaint();
            }
            return;
        };
        let child = self.lists.len() > depth + 1;
        let list = &mut self.lists[depth];
        if list.at == Some(row) && child {
            return;
        }
        if !child && list.at != Some(row) {
            list.at = Some(row);
            cx.orders.repaint();
        }
        if self.pressed.is_none() && (child || matches!(list.rows[row].choice, Choice::More(_))) {
            let due = cx.now + Duration::from_millis(170);
            self.hover = Some(((depth, row), due));
            cx.orders.wake_at(due);
        }
    }

    fn scroll(&mut self, at: Point, notches: f32, cx: &mut Cx) {
        let Some(depth) = self.lists.iter().rposition(|list| list.area.contains(at)) else { return };
        let list = &mut self.lists[depth];
        list.wheel -= notches * 2.0;
        let step = list.wheel.round() as isize;
        list.wheel -= step as f32;
        let first = list.first.saturating_add_signed(step).min(list.last_page());
        if first != list.first {
            list.first = first;
            list.at = list.row_at(at);
            self.pressed = None;
            self.shorten(depth + 1, cx);
            cx.orders.repaint();
        }
    }

    /// Windows also tells of the pointer when a list opens or closes beneath it. Keys keep their place then.
    fn resting(&mut self, pointer: Pointer) -> bool {
        match pointer {
            Pointer::Move(at) => {
                let now = Point { x: at.x + self.origin.x, y: at.y + self.origin.y };
                let rest = *self.rest.get_or_insert(now);
                self.still &= (rest.x - now.x).abs() < 1.5 && (rest.y - now.y).abs() < 1.5;
                if !self.still {
                    self.rest = Some(now);
                }
            }
            Pointer::Leave => {}
            _ => self.still = false,
        }
        self.still
    }
}

impl Panel for Pane {
    fn place(&mut self, room: &Room, state: &State, canvas: &mut Canvas) -> Rect {
        let Some(menu) = state.desktop.clone() else { return Rect::default() };
        if self.menu.as_ref().is_none_or(|current| !Arc::ptr_eq(current, &menu)) {
            *self = Self::default();
            self.lists.push(List::new(rows(&menu, &[], state.dark, false), menu.keyboard));
            self.still = menu.keyboard;
            self.menu = Some(menu);
        }
        let free = room.free().inset(8.0, 8.0);
        let at = room.anchor.unwrap_or(free).center();
        let window = layout::place(&mut self.lists, free, at, canvas, state.dark);
        self.origin = Point { x: window.x, y: window.y };
        window
    }

    fn backdrop(&self, _: &View) -> Backdrop {
        Backdrop::Rounds(self.lists.iter().map(|list| (list.area, PANE_RADIUS)).collect())
    }

    fn opened(&mut self, cx: &mut Cx) {
        let Some(menu) = self.menu.clone() else { return };
        if cx.window.0 != 0 {
            // Make the window visible before even starting the other process.
            self.load = true;
            cx.wake_in(Duration::ZERO);
        } else {
            self.lists[0].rows = rows(&menu, &crate::demo::desktop_entries(&menu), cx.state.dark, false);
        }
        cx.stage.all.move_to(Point { x: 0.0, y: -5.0 }, Motion::AT_ONCE);
        cx.stage.all.fade_to(0.55, Motion::AT_ONCE);
        cx.stage.all.move_to(Point::default(), Motion::new(140, Curve::SETTLE));
        cx.stage.all.fade_to(1.0, Motion::new(110, Curve::EVEN));
        cx.orders.repaint();
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        self.menu = None;
        self.other = None;
        self.waiting = None;
        self.hover = None;
        self.load = false;
        self.lists.clear();
        if self.chosen {
            return Duration::ZERO;
        }
        cx.stage.all.fade_to(0.0, Motion::new(90, Curve::EVEN));
        Duration::from_millis(90)
    }

    fn done(&mut self, result: Box<dyn std::any::Any + Send>, cx: &mut Cx) {
        if let Ok(result) = result.downcast::<Option<Loaded>>()
            && let Some(loaded) = *result
        {
            self.loaded(loaded, cx);
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, _: Rect, view: &View) {
        for (depth, list) in self.lists.iter().enumerate() {
            let pressed = self.pressed.filter(|(d, _)| *d == depth).map(|(_, row)| row);
            list.paint(canvas, pressed, view);
        }
    }

    fn holds(&self, at: Point) -> bool {
        self.lists.iter().any(|list| list.area.inset(-2.0, 0.0).contains(at))
    }

    fn pointer(&mut self, pointer: Pointer, _: Mods, cx: &mut Cx) {
        if self.resting(pointer) {
            return;
        }
        self.pointer = if let Pointer::Move(at) = pointer { Some(at) } else { None };
        match pointer {
            Pointer::Move(at) => self.point(self.at(at), cx),
            Pointer::Leave => self.point(None, cx),
            Pointer::Wheel(at, notches) => self.scroll(at, notches, cx),
            Pointer::Down(at, Button::Left, _) => {
                self.hover = None;
                self.pressed = self.at(at);
                self.point(self.pressed, cx);
                cx.orders.repaint();
            }
            Pointer::Up(at, Button::Left) => {
                if let Some(hit) = self.pressed.take().filter(|hit| Some(*hit) == self.at(at)) {
                    self.choose(hit, false, cx);
                }
                cx.orders.repaint();
            }
            _ => {}
        }
        if self.pressed.is_none()
            && let Some(loaded) = self.waiting.take()
        {
            self.loaded(loaded, cx);
        }
    }

    fn woke(&mut self, cx: &mut Cx) {
        if std::mem::take(&mut self.load)
            && let Some(menu) = self.menu.clone()
        {
            let (window, dark) = (cx.window.0, cx.state.dark);
            cx.orders.work(move || {
                let other = desktop::read(&request(&menu, window)).ok()?;
                let rows = rows(&menu, &other.items, dark, desktop::can_paste_files());
                Some(Loaded { menu, other, rows })
            });
        }
        if let Some((at, due)) = self.hover {
            if due > cx.now {
                cx.orders.wake_at(due);
            } else {
                self.visit(at, false, cx);
            }
        }
    }

    fn key(&mut self, key: Key, mods: Mods, cx: &mut Cx) -> bool {
        self.hover = None;
        self.pressed = None;
        self.pointer = None;
        self.still = true;
        if let Some(loaded) = self.waiting.take() {
            self.loaded(loaded, cx);
        }
        let depth = self.lists.len().saturating_sub(1);
        let Some(list) = self.lists.last_mut() else { return false };
        let count = list.rows.len();
        let next = |down: bool, by: usize| {
            let start = list.at.unwrap_or(if down { count - 1 } else { 0 });
            if down { (start + by) % count } else { (start + count - by) % count }
        };
        let enabled = |i: &usize| list.rows[*i].enabled();
        let row = match key {
            Key::Left | Key::Right if list.at.is_some_and(|at| list.rows[at].tool) => {
                (1..=count).map(|n| next(key == Key::Right, n)).find(|&i| list.rows[i].tool && list.rows[i].enabled())
            }
            Key::Up | Key::Down if list.rows[0].tool => {
                let first = list.rows.iter().position(|row| !row.tool && row.enabled());
                let tool = list.rows.iter().position(|row| row.tool && row.enabled());
                let last = list.rows.iter().rposition(rows::Row::enabled);
                let on_tool = list.at.is_some_and(|at| list.rows[at].tool);
                match key {
                    Key::Down if list.at.is_none() || on_tool => first,
                    Key::Up if list.at.is_none() || on_tool => last,
                    Key::Up if list.at == first => tool.or(last),
                    Key::Down if list.at == last => tool.or(first),
                    _ => (1..=count).map(|n| next(key == Key::Down, n)).find(enabled),
                }
            }
            Key::Down | Key::Up | Key::Tab => {
                let down = key == Key::Down || key == Key::Tab && !mods.shift;
                (1..=count).map(|n| next(down, n)).find(enabled)
            }
            Key::Home | Key::PageUp => (0..count).find(enabled),
            Key::End | Key::PageDown => (0..count).rev().find(enabled),
            Key::Letter(c) => {
                let c = c.to_ascii_uppercase();
                let by_key = list.rows.iter().position(|row| row.enabled() && row.key == c);
                by_key.or_else(|| {
                    (1..=count)
                        .map(|n| next(true, n))
                        .find(|&i| list.rows[i].enabled() && list.rows[i].text.to_ascii_uppercase().starts_with(c))
                })
            }
            Key::Left | Key::Escape if depth > 0 => {
                self.shorten(depth, cx);
                return true;
            }
            Key::Right | Key::Enter | Key::Space => {
                if let Some(row) = list.at
                    && (key != Key::Right || matches!(list.rows[row].choice, Choice::More(_)))
                {
                    self.choose((depth, row), true, cx);
                }
                return true;
            }
            _ => return false,
        };
        if let Some(row) = row {
            list.at = Some(row);
            list.reveal();
            cx.orders.repaint();
        }
        true
    }

    fn names(&self, _: &View) -> Vec<Named> {
        self.lists.iter().flat_map(List::names).collect()
    }
}
