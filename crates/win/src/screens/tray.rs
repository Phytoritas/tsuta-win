//! The arrow beside the clock. A program's button and its pin are separate targets.

use crate::panel::*;
use crate::parts::{self, body, bold};
use crate::state::{Command, Look, State, TrayIcon, What};
use crate::words;
use std::time::Duration;
use tsuta_shell::system::tray::{REMOVAL, TrayWish};
use tsuta_ui::canvas::{Align, Canvas};
use tsuta_ui::desk::{BELOW_BAR, ROW_RADIUS};
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::icons::Icon;
use tsuta_ui::layers::Motion;

impl TrayIcon {
    /// Its menu belongs to Windows, so the bar shows one of its own.
    pub(crate) fn ejects(&self) -> bool {
        self.key.as_deref() == Some(REMOVAL)
    }

    pub(crate) fn initial(&self) -> Option<char> {
        matches!(self.look, Look::Icon(Icon::App)).then(|| self.name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?'))
    }

    /// The same picture on the bar and in the list, aligned to the pixel grid.
    pub(crate) fn draw(&self, canvas: &mut Canvas, area: Rect, view: &View) {
        let desk = view.desk;
        let area = Rect { x: canvas.snap(area.x), y: canvas.snap(area.y), ..area };
        match &self.look {
            Look::Picture(picture) if self.plain => canvas.stencil(picture, area, desk.ink),
            Look::Picture(picture) => canvas.app_icon(picture, area),
            Look::Icon(_) if let Some(letter) = self.initial() => {
                canvas.round(area, 4.0, desk.chosen);
                canvas.text(&letter.to_string(), area, bold(11.0).aligned(Align::Center), desk.chosen_ink);
            }
            Look::Icon(icon) => parts::sign(canvas, *icon, area, desk.ink_soft),
        }
        if self.calls {
            canvas.circle(Point { x: area.right() - 0.5, y: area.y + 1.0 }, 3.0, desk.accent);
        }
    }
}

const WIDTH: f32 = 308.0;
const ROW: f32 = 36.0;
const HEAD: f32 = 32.0;
const EDGE: f32 = 8.0;
const PIN: f32 = 38.0;

struct Row {
    /// None offers Explorer's own overflow when it hasn't made its buttons available yet.
    icon: Option<TrayIcon>,
    name: String,
    pinned: bool,
    top: f32,
}

impl Row {
    fn pin(&self) -> Option<&String> {
        self.icon.as_ref()?.key.as_ref()
    }

    fn verb(&self) -> &'static str {
        if self.pinned { words::unpin() } else { words::pin() }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Spot {
    row: usize,
    pin: bool,
}

#[derive(Default)]
pub struct Tray {
    rows: Vec<Row>,
    pane: Rect,
    hot: Option<Spot>,
    down: Option<(Spot, Button)>,
    clicks: u32,
    menu: Option<crate::glass::OutsideClick>,
    hovering: Option<String>,
    scroll: f32,
    height: f32,
}

impl Tray {
    fn arrange(&mut self, state: &State) {
        let pins = state.tray_pins();
        let hidden = state.tray.iter().filter(|icon| !pins.iter().any(|pin| pin.id == icon.id));
        let windows = state.hides_icons && state.tray.iter().all(|icon| icon.promoted);
        self.rows.clear();
        let mut y = EDGE;
        let mut add = |icon: Option<&TrayIcon>, pinned: bool| {
            if self.rows.last().is_none_or(|row| row.pinned != pinned) {
                y += HEAD;
            }
            let name = match icon {
                None => words::windows_tray().to_owned(),
                Some(icon) => icon.name.clone(),
            };
            self.rows.push(Row { icon: icon.cloned(), name, pinned, top: y });
            y += ROW;
        };
        for icon in hidden {
            add(Some(icon), false);
        }
        if windows {
            add(None, false);
        }
        for icon in pins {
            add(Some(icon), true);
        }
        self.height = y.max(EDGE + HEAD) + EDGE;
    }

    fn line(&self, row: &Row) -> Rect {
        Rect::new(self.pane.x + EDGE, self.pane.y + row.top - self.scroll, self.pane.w - 2.0 * EDGE, ROW)
    }

    fn targets(&self, row: &Row) -> (Rect, Rect) {
        let line = self.line(row);
        let pin = if row.pin().is_some() { PIN } else { 0.0 };
        (Rect { w: line.w - pin, ..line }, Rect { x: line.right() - pin, w: pin, ..line })
    }

    fn hit(&self, at: Point) -> Option<Spot> {
        if !self.pane.inset(0.0, EDGE).contains(at) {
            return None;
        }
        let row = self.rows.iter().position(|row| self.line(row).contains(at))?;
        Some(Spot { row, pin: self.targets(&self.rows[row]).1.contains(at) })
    }

    fn hover(&mut self, id: Option<String>, cx: &mut Cx) {
        if self.hovering == id {
            return;
        }
        if let Some(previous) = self.hovering.take() {
            cx.send(Command::Tray(TrayWish::Leave(previous)));
        }
        if let Some(id) = &id {
            cx.send(Command::Tray(TrayWish::Hover(id.clone())));
        }
        self.hovering = id;
    }

    fn choose(&mut self, spot: Spot, button: Button, cx: &mut Cx) {
        let Some(row) = self.rows.get(spot.row) else { return };
        if spot.pin {
            if button == Button::Left
                && let Some(key) = row.pin()
            {
                cx.send(Command::PinTray { key: key.clone(), pin: !row.pinned });
            }
            return;
        }
        if row.icon.as_ref().is_some_and(TrayIcon::ejects) && button != Button::Middle {
            cx.orders.from(self.line(row));
            cx.send(Command::Menu(crate::drives::menu()));
            cx.orders.close();
            return;
        }
        let wish = match (&row.icon, button) {
            (Some(icon), Button::Left) if self.clicks == 2 => TrayWish::Double(icon.id.clone()),
            (Some(icon), Button::Left) => TrayWish::Press(icon.id.clone()),
            (Some(icon), Button::Right) => TrayWish::Menu(icon.id.clone()),
            (None, Button::Left) => TrayWish::Hidden,
            _ => return,
        };
        // A callback is asynchronous. Keep the target available for a second click
        // and let the application taking the foreground dismiss the list.
        if row.icon.is_some() {
            cx.orders.from(Self::picture(self.line(row)));
        } else {
            cx.orders.from(self.line(row));
            cx.orders.close();
        }
        if matches!(wish, TrayWish::Menu(_)) {
            self.menu = crate::glass::OutsideClick::watch(cx.window);
        }
        cx.send(Command::Tray(wish));
    }

    fn picture(item: Rect) -> Rect {
        Rect::new(item.x + 10.0, item.center().y - 8.0, 16.0, 16.0)
    }

    fn scroll_by(&mut self, by: f32) {
        self.scroll = (self.scroll + by).clamp(0.0, (self.height - self.pane.h).max(0.0));
    }
}

impl Panel for Tray {
    fn place(&mut self, room: &Room, state: &State, _: &mut Canvas) -> Rect {
        self.arrange(state);
        let width = WIDTH.min(room.free().w - 16.0);
        let height = self.height.min(560.0).min(room.free().h - 16.0);
        let area = room.beside_bar(width, height, BELOW_BAR);
        let window = parts::around(area);
        self.pane = area.moved(-window.x, -window.y);
        self.scroll_by(0.0);
        (self.hot, self.down) = (None, None);
        window
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        parts::pane_backdrop(view)
    }

    fn opened(&mut self, cx: &mut Cx) {
        self.scroll = 0.0;
        self.menu = None;
        self.clicks = 0;
        cx.send(Command::Tray(TrayWish::Viewing(true)));
        cx.send(Command::Tray(TrayWish::Look));
        cx.stage.all.fade_to(0.0, Motion::AT_ONCE);
        parts::appear(cx.stage);
        cx.orders.repaint();
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        self.menu = None;
        self.hover(None, cx);
        cx.send(Command::Tray(TrayWish::Viewing(false)));
        parts::vanish(cx.stage)
    }

    fn defer_dismissal(&self) -> bool {
        // Custom menus need not run a Win32 menu loop, and a program can
        // activate several windows while showing or dismissing its popup.
        self.menu.is_some()
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        if matches!(what, What::Tray | What::Settings) {
            let before = std::mem::take(&mut self.rows);
            self.arrange(cx.state);
            let same =
                |a: &Row, b: &Row| a.pinned == b.pinned && a.icon.as_ref().map(|i| &i.id) == b.icon.as_ref().map(|i| &i.id);
            if what == What::Tray && before.len() == self.rows.len() && self.rows.iter().zip(&before).all(|(a, b)| same(a, b)) {
                for (row, old) in self.rows.iter().zip(&before) {
                    if row.name != old.name || !same_picture(row, old) {
                        cx.orders.repaint_area(self.line(row).overlap(self.pane));
                    }
                }
            } else {
                self.hover(None, cx);
                cx.orders.place_again();
                cx.orders.repaint();
            }
        }
    }

    fn holds(&self, at: Point) -> bool {
        self.pane.contains(at)
    }

    fn paint(&mut self, canvas: &mut Canvas, _: Rect, view: &View) {
        parts::floating(canvas, view);
        let desk = view.desk;
        let pane = self.pane.inset(0.0, EDGE);
        if self.rows.is_empty() {
            canvas.text(words::tray_missing(), pane.inset(18.0, 0.0), body(view.state.dark), desk.ink_soft);
        }
        canvas.clipped(pane, |canvas| {
            for (index, row) in self.rows.iter().enumerate() {
                let (item, pin) = self.targets(row);
                if index == 0 || self.rows[index - 1].pinned != row.pinned {
                    let head = Rect::new(item.x + 10.0, item.y - HEAD, item.w - 10.0, HEAD);
                    let title = if row.pinned { words::tray_pins() } else { words::hidden_icons() };
                    canvas.text(title, head, bold(12.5), desk.ink_soft);
                }
                if item.overlap(pane).is_empty() {
                    continue;
                }
                let touch = |canvas: &Canvas, area: Rect, pin| {
                    let spot = Spot { row: index, pin };
                    let pressed = self.down.is_some_and(|(down, _)| spot == down);
                    parts::touch(canvas, area, ROW_RADIUS, self.hot == Some(spot), pressed, view);
                };
                touch(canvas, item, false);
                let sign = Self::picture(item);
                if let Some(icon) = &row.icon {
                    icon.draw(canvas, sign, view);
                } else {
                    parts::sign(canvas, Icon::Right, sign, desk.ink);
                }
                let name = Rect::new(item.x + 38.0, item.y, item.w - 44.0, ROW);
                canvas.text(&row.name, name, body(view.state.dark), desk.ink);
                if row.pin().is_some() {
                    if row.pinned {
                        canvas.round(pin.centered(28.0, 28.0), ROW_RADIUS, desk.band);
                    }
                    touch(canvas, pin.centered(28.0, 28.0), true);
                    let color = if row.pinned { desk.accent } else { desk.ink_soft };
                    parts::sign(canvas, Icon::Pin, pin.centered(16.0, 16.0), color);
                }
            }
        });
        if self.height > self.pane.h {
            let scale = pane.h / (self.height - EDGE * 2.0);
            let thumb = Rect::new(pane.right() - 6.0, pane.y + self.scroll * scale, 3.0, pane.h * scale);
            canvas.round(thumb, 1.5, desk.ink_faint);
        }
    }

    fn pointer(&mut self, pointer: Pointer, _: Mods, cx: &mut Cx) {
        let before = (self.hot, self.down, self.scroll);
        match pointer {
            Pointer::Move(at) => self.hot = self.hit(at),
            Pointer::Down(at, button, clicks) => {
                self.clicks = clicks;
                self.menu = None;
                self.hot = self.hit(at);
                self.down = self.hot.map(|spot| (spot, button));
            }
            Pointer::Up(at, button) => {
                self.hot = self.hit(at);
                let down = self.down.take();
                if let Some(spot) = self.hot
                    && down == Some((spot, button))
                {
                    self.choose(spot, button, cx);
                }
            }
            Pointer::Wheel(at, lines) => {
                self.scroll_by(-lines * ROW * 2.0);
                self.hot = self.hit(at);
                self.down = None;
            }
            Pointer::Leave => (self.hot, self.down) = (None, None),
        }
        if matches!(pointer, Pointer::Move(_) | Pointer::Leave | Pointer::Wheel(..)) {
            let id = self.hot.filter(|spot| !spot.pin).and_then(|spot| Some(self.rows.get(spot.row)?.icon.as_ref()?.id.clone()));
            self.hover(id, cx);
        }
        if self.hot.is_some() {
            cx.orders.cursor(Cursor::Hand);
        }
        if before != (self.hot, self.down, self.scroll) {
            cx.orders.repaint();
        }
    }

    fn key(&mut self, key: Key, mods: Mods, cx: &mut Cx) -> bool {
        self.clicks = 0;
        self.menu = None;
        let count = self.rows.len();
        if count == 0 {
            return false;
        }
        let mut spot = self.hot.unwrap_or(Spot { row: 0, pin: false });
        match key {
            Key::Down => spot.row = self.hot.map_or(0, |_| (spot.row + 1) % count),
            Key::Up => spot.row = self.hot.map_or(count - 1, |_| (spot.row + count - 1) % count),
            Key::Home => spot.row = 0,
            Key::End => spot.row = count - 1,
            Key::Right => spot.pin = true,
            Key::Left => spot.pin = false,
            Key::Tab => {
                // A row without a pin is one stop.
                let last = if mods.shift { !spot.pin } else { spot.pin || self.rows[spot.row].pin().is_none() };
                let moves = self.hot.is_some() && last;
                if moves {
                    spot.row = if mods.shift { (spot.row + count - 1) % count } else { (spot.row + 1) % count };
                }
                spot.pin = if moves { mods.shift } else { self.hot.is_some() && !spot.pin };
            }
            Key::Enter | Key::Space => self.choose(spot, Button::Left, cx),
            _ => return false,
        }
        let row = &self.rows[spot.row];
        spot.pin &= row.pin().is_some();
        self.hot = Some(spot);
        let line = self.line(row);
        let pane = self.pane.inset(0.0, EDGE);
        self.scroll_by((line.bottom() - pane.bottom()).max(0.0) - (pane.y - line.y).max(0.0));
        cx.orders.repaint();
        true
    }

    fn names(&self, _: &View) -> Vec<Named> {
        let mut names = Vec::new();
        let pane = self.pane.inset(0.0, EDGE);
        for row in &self.rows {
            let (item, pin) = self.targets(row);
            if !item.overlap(pane).is_empty() {
                names.push(Named { area: item.overlap(pane), name: row.name.clone(), role: Role::Button });
                if row.pin().is_some() {
                    let name = format!("{} · {}", row.name, row.verb());
                    names.push(Named { area: pin.overlap(pane), name, role: Role::Switch(row.pinned) });
                }
            }
        }
        names
    }
}

fn same_picture(row: &Row, old: &Row) -> bool {
    match (&row.icon, &old.icon) {
        (Some(a), Some(b)) if (a.plain, a.calls) == (b.plain, b.calls) => match (&a.look, &b.look) {
            (Look::Picture(a), Look::Picture(b)) => std::sync::Arc::ptr_eq(a, b),
            (Look::Icon(a), Look::Icon(b)) => a == b,
            _ => false,
        },
        (None, None) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;
    use crate::settings::Settings;
    use crate::shown::Shown;
    use crate::state::Part;
    use trellis_words::Language;
    use tsuta_ui::graphics::Device;
    use tsuta_ui::layers::Stage;

    #[test]
    fn pin_order_and_explicit_unpins_survive_new_buttons_and_a_restart() {
        let _turn = crate::words::speak(Language::Korean);
        let mut state = demo::state(false);
        state.settings = serde_json::from_str::<Settings>(r#"{"future":42}"#).unwrap();
        let keys: Vec<_> = state.tray.iter().map(|i| i.key.clone().unwrap()).collect();
        for (index, pin) in [(8, true), (6, true), (0, false), (8, true)] {
            let key = keys[index].clone();
            assert_eq!(state.apply(&Command::PinTray { key, pin }), Some(What::Settings));
        }
        let saved = serde_json::to_string(&state.settings).unwrap();
        let mut state = demo::state(false);
        state.settings = serde_json::from_str(&saved).unwrap();
        state.tray[8].id = "replacement".into();
        state.tray[8].name = "new status".into();
        let pins = |s: &State| s.tray_pins().iter().map(|i| i.key.clone().unwrap()).collect::<Vec<_>>();
        let expected = [8, 6, 1, 2, 3, 4, 5].map(|i| keys[i].clone());
        assert_eq!(pins(&state), expected);
        let absent = state.tray.pop().unwrap();
        assert_eq!(pins(&state), expected[1..]);
        state.tray.push(absent);
        assert_eq!(pins(&state), expected);
        state.apply(&Command::PinTray { key: keys[8].clone(), pin: false });
        state.apply(&Command::PinTray { key: keys[8].clone(), pin: true });
        assert_eq!(&pins(&state)[..2], &[keys[6].clone(), keys[8].clone()]);
    }

    #[test]
    fn a_row_works_the_live_button_and_its_pin_only_changes_preferences() {
        let _turn = crate::words::speak(Language::Korean);
        let state = demo::state(false);
        let hidden = state.tray.iter().find(|i| !i.promoted).unwrap();
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let screen = Rect::new(0.0, 0.0, 1280.0, 720.0);
        let room =
            Room { screen, work: screen, bar: Rect { h: tsuta_ui::desk::BAR_HEIGHT, ..screen }, monitor: 1, ..Room::default() };
        let stage = Stage::without_window(&canvas.device, 1.0);
        let mut shown = Shown::new(None, Box::<Tray>::default(), stage, room, 1.0, Part::Usual);
        shown.place(&state, &mut canvas);
        let names = shown.ask(&state, &mut canvas, |panel, cx| panel.names(&cx.view));
        let mut click = |shown: &mut Shown, index: usize, button, clicks| {
            let at = names[index].area.center();
            shown.pointer(&state, &mut canvas, Pointer::Down(at, button, clicks), Mods::default());
            shown.pointer(&state, &mut canvas, Pointer::Up(at, button), Mods::default());
            assert!(!shown.orders.close);
            std::mem::take(&mut shown.orders.commands)
        };
        let pin = click(&mut shown, 1, Button::Left, 1);
        assert!(matches!(&pin[..], [Command::PinTray { key, pin: true }] if Some(key) == hidden.key.as_ref()));
        let press = click(&mut shown, 0, Button::Left, 1);
        assert!(matches!(&press[..], [Command::Tray(TrayWish::Press(id))] if id == &hidden.id));
        assert!(shown.orders.wake.is_none());
        let double = click(&mut shown, 0, Button::Left, 2);
        assert!(matches!(&double[..], [Command::Tray(TrayWish::Double(id))] if id == &hidden.id));
        let menu = click(&mut shown, 0, Button::Right, 1);
        assert!(matches!(&menu[..], [Command::Tray(TrayWish::Menu(id))] if id == &hidden.id));
        assert_eq!(shown.orders.anchor, Some(Tray::picture(names[0].area)));
        assert!(shown.panel.defer_dismissal());
        assert!(shown.orders.wake.is_none());
        assert!(!shown.orders.close);
        shown.pointer(&state, &mut canvas, Pointer::Leave, Mods::default());
        shown.ask(&state, &mut canvas, |panel, cx| panel.woke(cx));
        assert!(shown.panel.defer_dismissal());
        assert!(!shown.orders.close);
        shown.pointer(&state, &mut canvas, Pointer::Down(names[0].area.center(), Button::Left, 1), Mods::default());
        assert!(!shown.panel.defer_dismissal());
    }
}
