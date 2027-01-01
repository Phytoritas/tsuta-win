//! A list of choices, opened with [Command::Menu] beside what was pressed.

use crate::panel::*;
use crate::parts::{self, body, fact, strong};
use crate::state::{Command, State, What};
use std::sync::Arc;
use std::time::Duration;
use trellis_files::api::Picture;
use tsuta_ui::canvas::{Canvas, Keep};
use tsuta_ui::desk::{BELOW_BAR, ROW_RADIUS};
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::icons::Icon;
use tsuta_ui::layers::Motion;
use tsuta_ui::motion::Curve;

#[derive(Clone, Debug, Default)]
pub struct Menu {
    pub items: Vec<Item>,
}

impl Menu {
    pub fn is_outputs(&self) -> bool {
        self.items.iter().any(|item| matches!(item.command, Some(Command::SoundSettings)))
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub text: String,
    pub icon: Option<Icon>,
    pub picture: Option<Arc<Picture>>,
    /// None for a line that only tells something.
    pub command: Option<Command>,
    pub ticked: bool,
    /// A line above separates it from the items before.
    pub apart: bool,
}

impl Item {
    pub fn new(text: impl Into<String>, icon: Option<Icon>, command: Command) -> Item {
        Item { text: text.into(), icon, picture: None, command: Some(command), ticked: false, apart: false }
    }

    pub fn note(text: impl Into<String>) -> Item {
        Item { text: text.into(), icon: None, picture: None, command: None, ticked: false, apart: false }
    }

    pub fn ticked(self, ticked: bool) -> Item {
        Item { ticked, ..self }
    }

    pub fn apart(self) -> Item {
        Item { apart: true, ..self }
    }
}

pub(crate) const ROW: f32 = 30.0;
pub(crate) const APART: f32 = 9.0;
pub(crate) const EDGE: f32 = 6.0;
pub(crate) const SIGN: f32 = 16.0;

#[derive(Default)]
pub struct Popup {
    items: Vec<Item>,
    jumps: crate::apps::Rows,
    question: Option<(usize, String)>,
    double: bool,
    /// The row under the pointer or chosen with the keys.
    at: Option<usize>,
    pressed: bool,
    first: usize,
    wheel: f32,
    pane: Rect,
}

impl Popup {
    /// The rows in the window.
    fn rows(&self, area: Rect) -> impl Iterator<Item = (usize, Rect)> {
        let pane = parts::inner(area);
        let mut y = pane.y + EDGE;
        self.items.iter().enumerate().skip(self.first).map_while(move |(index, item)| {
            if index != self.first && item.apart {
                y += APART;
            }
            let row = Rect::new(pane.x + EDGE, y, pane.w - EDGE * 2.0, ROW);
            y += ROW;
            // The window ends on a whole pixel, up to half a pixel before the last row.
            (y <= pane.bottom() - EDGE + 0.6).then_some((index, row))
        })
    }

    /// The first row of a page that ends with this one.
    fn above(&self, last: usize, height: f32) -> usize {
        let mut left = height - EDGE * 2.0 - ROW;
        let mut first = last;
        while first > 0 {
            left -= ROW + if self.items[first].apart { APART } else { 0.0 };
            if left < -0.1 {
                break;
            }
            first -= 1;
        }
        first
    }

    fn last_page(&self) -> usize {
        self.above(self.items.len().saturating_sub(1), self.pane.h)
    }

    fn row_at(&self, at: Point, area: Rect) -> Option<usize> {
        if !parts::inner(area).inset(0.0, 1.0).contains(at) {
            return None;
        }
        let (row, _) = self.rows(area).find(|(_, row)| row.contains(at))?;
        self.items[row].command.is_some().then_some(row)
    }

    fn point_to(&mut self, row: Option<usize>, cx: &mut Cx) {
        if self.at != row {
            self.question = None;
            self.at = row;
            cx.orders.repaint();
        }
    }

    fn choose(&mut self, cx: &mut Cx) {
        if let Some(at) = self.at
            && let Some(command) = self.items.get(at).and_then(|item| item.command.clone())
        {
            if let Some(question) = self.items[at].question(cx.state) {
                let next = (at, question);
                if self.question.as_ref() != Some(&next) {
                    self.question = Some(next);
                    cx.orders.repaint();
                    return;
                }
            }
            cx.send(command);
            cx.orders.close();
        }
    }

    fn caption(&self, index: usize) -> &str {
        match &self.question {
            Some((at, question)) if *at == index => question,
            _ => &self.items[index].text,
        }
    }

    /// The next row with a command, going round at the ends.
    fn step(&mut self, down: bool, cx: &mut Cx) {
        let count = self.items.len();
        let start = self.at.unwrap_or(if down { count.wrapping_sub(1) } else { 0 });
        let step = |by: usize| if down { (start + by) % count } else { (start + count * 2 - by) % count };
        let row = (1..=count).map(step).find(|row| self.items[*row].command.is_some());
        if let Some(index) = row {
            self.first = self.first.clamp(self.above(index, self.pane.h), index);
        }
        self.point_to(row, cx);
    }

    fn scroll_by(&mut self, notches: f32, at: Point, cx: &mut Cx) {
        self.wheel -= notches * 2.0;
        let rows = self.wheel.round() as isize;
        self.wheel -= rows as f32;
        let first = self.first.saturating_add_signed(rows).min(self.last_page());
        if first != self.first {
            self.question = None;
            self.first = first;
            self.at = self.row_at(at, cx.area);
            cx.orders.repaint();
        }
    }
}

impl Item {
    fn question(&self, state: &State) -> Option<String> {
        let Command::System(action) = self.command.as_ref()? else { return None };
        Some(format!("{}?   ·   {}", self.text, action.question(state)?))
    }
}

impl Panel for Popup {
    fn confirming(&self) -> bool {
        self.question.is_some()
    }

    fn place(&mut self, room: &Room, state: &State, canvas: &mut Canvas) -> Rect {
        self.items = if state.menu.is_outputs() { state.sounds.outputs_menu().items } else { self.jumps.menu(&state.menu) };
        let icons = self.items.iter().any(|item| item.icon.is_some() || item.ticked);
        let texts = self.items.iter().map(|item| {
            let text = item.question(state);
            canvas.width(text.as_deref().unwrap_or(&item.text), if item.ticked { strong() } else { body(state.dark) })
        });
        let width = texts.fold(0.0, f32::max).clamp(110.0, 320.0) + if icons { 56.0 } else { 32.0 } + EDGE * 2.0;
        let lines = self.items.iter().filter(|item| item.apart).count() as f32;
        let whole = self.items.len() as f32 * ROW + lines * APART + EDGE * 2.0;
        let height = whole.min(room.free().h - 16.0);
        let bar = room.bar.inset(-1.0, -1.0);
        let area = match room.anchor.filter(|anchor| !bar.contains(anchor.center())) {
            // Below what was pressed in a screen, or above it when there is no room.
            Some(anchor) => {
                let free = room.free();
                let below = anchor.bottom() + 4.0;
                let y = if below + height > free.bottom() - 8.0 { anchor.y - 4.0 - height } else { below };
                let x = anchor.x.min(room.work.right() - width - 8.0).max(room.work.x + 8.0);
                Rect::new(x, y.max(free.y + 8.0), width, height)
            }
            None => room.beside_bar(width, height, BELOW_BAR),
        };
        let window = parts::around(area);
        self.pane = area.moved(-window.x, -window.y);
        self.first = self.first.min(self.last_page());
        if let Some(at) = self.at.filter(|at| *at < self.items.len()) {
            self.first = self.first.clamp(self.above(at, self.pane.h), at);
        }
        window
    }

    fn manners(&self) -> Manners {
        Manners::MENU
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        parts::pane_backdrop(view)
    }

    fn opened(&mut self, cx: &mut Cx) {
        self.jumps.opened(cx);
        self.question = None;
        self.double = false;
        (self.at, self.first, self.pressed, self.wheel) = (None, 0, false, 0.0);
        let rise = if cx.room.at_bottom { 6.0 } else { -6.0 };
        cx.stage.all.move_to(Point { x: 0.0, y: rise }, Motion::AT_ONCE);
        cx.stage.all.fade_to(0.0, Motion::AT_ONCE);
        cx.stage.all.move_to(Point::default(), Motion::new(140, Curve::SETTLE));
        cx.stage.all.fade_to(1.0, Motion::new(110, Curve::EVEN));
        cx.orders.repaint();
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        self.jumps = Default::default();
        cx.stage.all.fade_to(0.0, Motion::new(90, Curve::EVEN));
        Duration::from_millis(90)
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        if what != What::Sounds || !cx.state.menu.is_outputs() {
            return;
        }
        let sounds = &cx.state.sounds;
        let devices = self.items.iter().filter_map(|item| match &item.command {
            Some(Command::Output(id)) => Some((id, item.ticked)),
            _ => None,
        });
        if devices.eq(sounds.outputs.iter().map(|d| (&d.id, sounds.output.as_ref() == Some(&d.id)))) {
            return;
        }
        // Unplugging a device must never transfer a press to another row.
        if self.pressed {
            cx.orders.close();
        } else {
            self.at = None;
            cx.orders.place_again();
            cx.orders.repaint();
        }
    }

    fn done(&mut self, result: Box<dyn std::any::Any + Send>, cx: &mut Cx) {
        // Never move a command from under a pressed button.
        if !self.pressed {
            let added = self.jumps.finished(result, cx);
            self.at = self.at.map(|index| index + added);
            if self.first > 0 {
                self.first += added;
            }
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, _: Rect, view: &View) {
        parts::floating(canvas, view);
        let desk = view.desk;
        let pane = parts::inner(view.area);
        let icons = self.items.iter().any(|item| item.icon.is_some() || item.ticked);
        canvas.clipped(pane.inset(1.0, 1.0), |canvas| {
            let last = self.last_page();
            if last > 0 {
                let track = pane.inset(0.0, EDGE);
                let height = (track.h * (self.items.len() - last) as f32 / self.items.len() as f32).max(10.0);
                let y = track.y + (track.h - height) * self.first as f32 / last as f32;
                canvas.round(Rect::new(pane.right() - 5.0, y, 2.5, height), 1.25, desk.ink_faint.fade(0.65));
            }
            for (index, row) in self.rows(view.area) {
                let item = &self.items[index];
                if index != self.first && item.apart {
                    canvas.fill(Rect::new(row.x + 6.0, row.y - APART / 2.0 - 0.5, row.w - 12.0, 1.0), desk.line);
                }
                let hovered = self.at == Some(index);
                parts::touch(canvas, row, ROW_RADIUS, hovered, hovered && self.pressed, view);
                let sign = Rect::new(row.x + 10.0, row.y + (ROW - SIGN) / 2.0, SIGN, SIGN);
                match (&item.picture, item.icon) {
                    _ if item.ticked => parts::sign(canvas, Icon::Check, sign, desk.accent),
                    (Some(picture), _) => canvas.app_icon(picture, sign),
                    (_, Some(icon)) => {
                        if let Some(picture) = item.command.as_ref().and_then(|c| crate::session::tool_picture(c, view.state)) {
                            canvas.emblem(picture, sign, 1.);
                        } else {
                            parts::sign(canvas, icon, sign, desk.ink);
                        }
                    }
                    _ => {}
                }
                let left = if icons { 35.0 } else { 11.0 };
                let (style, ink) = match item.command {
                    Some(_) if item.ticked => (strong(), desk.ink),
                    Some(Command::App(crate::apps::Wish::Open { .. })) => (body(view.state.dark).keeping(Keep::Ends), desk.ink),
                    Some(_) => (body(view.state.dark), desk.ink),
                    None => (fact(view.state.dark), desk.ink_faint),
                };
                canvas.text(self.caption(index), Rect::new(row.x + left, row.y, row.w - left - 8.0, row.h), style, ink);
            }
        });
    }

    fn pointer(&mut self, pointer: Pointer, _: Mods, cx: &mut Cx) {
        match pointer {
            Pointer::Move(at) => self.point_to(self.row_at(at, cx.area), cx),
            Pointer::Down(at, Button::Left, clicks) => {
                self.double = clicks > 1 && self.question.is_some();
                self.pressed = true;
                self.point_to(self.row_at(at, cx.area), cx);
                cx.orders.repaint();
            }
            Pointer::Up(at, _) => {
                // A menu can also be used by pressing, moving and letting go.
                self.at = self.row_at(at, cx.area);
                self.pressed = false;
                if !std::mem::take(&mut self.double) {
                    self.choose(cx);
                }
            }
            Pointer::Wheel(at, notches) => self.scroll_by(notches, at, cx),
            Pointer::Leave => self.point_to(None, cx),
            _ => {}
        }
    }

    fn holds(&self, at: Point) -> bool {
        // The shadow can span the entire bar when it is at the bottom.
        self.pane.contains(at)
    }

    fn key(&mut self, key: Key, _: Mods, cx: &mut Cx) -> bool {
        match key {
            Key::Down => self.step(true, cx),
            Key::Up => self.step(false, cx),
            Key::Enter | Key::Space => self.choose(cx),
            _ => return false,
        }
        true
    }

    fn names(&self, view: &View) -> Vec<Named> {
        self.rows(view.area)
            .map(|(index, area)| {
                let item = &self.items[index];
                Named {
                    area,
                    name: self.caption(index).to_owned(),
                    role: if item.command.is_some() { Role::Entry(item.ticked) } else { Role::Text },
                }
            })
            .collect()
    }
}

#[test]
fn the_output_menu_follows_hotplug_and_never_transfers_a_press() {
    use crate::screens::Screen;
    use crate::shown::Shown;
    use crate::state::Part;
    use tsuta_ui::layers::Stage;

    let _turn = crate::words::speak(trellis_words::Language::English);
    let mut state = crate::demo::state(false);
    state.menu = state.sounds.outputs_menu();
    let mut canvas = Canvas::new(tsuta_ui::graphics::Device::quick().unwrap()).unwrap();
    let screen = Rect::new(0., 0., 1280., 720.);
    let room = Room { screen, work: screen, bar: Rect { h: tsuta_ui::desk::BAR_HEIGHT, ..screen }, ..Room::default() };
    let stage = Stage::without_window(&canvas.device, 1.);
    let mut shown = Shown::new(Some(Screen::Menu), Box::<Popup>::default(), stage, room, 1., Part::Usual);
    shown.place(&state, &mut canvas);
    shown.ask(&state, &mut canvas, |p, cx| p.opened(cx));
    state.sounds.outputs.push(tsuta_shell::system::sound::Output { id: "usb".into(), name: "USB".into() });
    shown.ask(&state, &mut canvas, |p, cx| p.changed(What::Sounds, cx));
    assert!(shown.orders.moved);
    shown.place(&state, &mut canvas);
    let names = shown.panel.names(&shown.view(&state));
    assert_eq!(names[0].role, Role::Entry(true));
    assert_eq!(names[1].name, "USB");
    let at = names[1].area.center();
    shown.pointer(&state, &mut canvas, Pointer::Down(at, Button::Left, 1), Mods::default());
    state.sounds.outputs.pop();
    shown.ask(&state, &mut canvas, |p, cx| p.changed(What::Sounds, cx));
    assert!(shown.orders.close && shown.orders.commands.is_empty());
}

#[test]
fn the_shadow_of_a_menu_passes_clicks_to_either_bar() {
    let _turn = crate::words::speak(trellis_words::Language::Korean);
    let mut state = crate::demo::state(false);
    state.menu.items = vec![Item::note("Menu")];
    let mut canvas = Canvas::new(tsuta_ui::graphics::Device::quick().unwrap()).unwrap();
    let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
    for at_bottom in [false, true] {
        let bar = Rect::new(0.0, if at_bottom { 862.0 } else { 0.0 }, screen.w, 38.0);
        let room = Room { screen, work: screen, bar, at_bottom, ..Room::default() };
        let mut menu = Popup::default();
        let window = menu.place(&room, &state, &mut canvas);
        let at = Point { x: 800.0, y: if at_bottom { 880.0 } else { 35.0 } };
        assert!(window.contains(at) && bar.contains(at));
        assert!(!menu.holds(Point { x: at.x - window.x, y: at.y - window.y }));
        assert!(menu.holds(menu.pane.center()));
    }
}
#[test]
fn a_long_menu_shows_whole_rows_all_the_way_to_quit() {
    let _turn = crate::words::speak(trellis_words::Language::Korean);
    let mut state = crate::demo::state(false);
    state.menu = crate::bar::own_menu(&state);
    let mut canvas = Canvas::new(tsuta_ui::graphics::Device::quick().unwrap()).unwrap();
    let screen = Rect::new(0.0, 0.0, 1280.0, 720.0);
    let bar = Rect { h: tsuta_ui::desk::BAR_HEIGHT, ..screen };
    let room = Room { screen, work: screen, bar, ..Room::default() };
    let mut menu = Popup::default();
    let window = menu.place(&room, &state, &mut canvas);
    assert_eq!(menu.rows(window).count(), menu.items.len());
    for _ in 0..12 {
        state.menu.items.insert(0, Item::new("Menu", None, Command::Quit).apart());
    }
    let window = menu.place(&room, &state, &mut canvas);
    let pane = parts::inner(window);
    assert!(menu.last_page() > 0);
    for first in 0..=menu.last_page() {
        menu.first = first;
        for (index, row) in menu.rows(window) {
            assert!(row.y >= pane.y + EDGE && row.bottom() <= pane.bottom() - EDGE);
            if menu.items[index].command.is_some() {
                assert_eq!(menu.row_at(row.center(), window), Some(index));
            }
        }
    }
    assert_eq!(menu.rows(window).last().unwrap().0, menu.items.len() - 1);
}
