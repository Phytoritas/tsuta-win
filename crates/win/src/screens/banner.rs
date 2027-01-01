//! A notification can be acted on without giving its window the keyboard.
//! Neither the drawing nor the accessibility tree receives the message text.
use super::Screen;
use crate::{
    panel::*,
    parts,
    state::{Command, State, What},
    words::{self, either},
};
use std::time::{Duration, Instant};
use tsuta_shell::system::{alerts::BannerSource, quiet::Quiet};
use tsuta_ui::{
    canvas::Canvas,
    geometry::{Point, Rect},
    icons::Icon,
};

const STAY: Duration = Duration::from_secs(7);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Open,
    Close,
}

#[derive(Default)]
pub(super) struct Pane {
    card: Rect,
    hover: Option<Action>,
    pressed: Option<Action>,
    until: Option<Instant>,
    opening: bool,
}

fn visible(state: &State) -> bool {
    !state.tidying.sharing && state.quiet == Quiet::Off && state.banner.is_some()
}

fn labels(state: &State) -> (&str, &'static str) {
    let name = state.banner.as_ref().map_or("", |alert| alert.name.trim());
    let title = if name.is_empty() { words::alerts() } else { name };
    (title, either("새 알림 열기", "Open new notification"))
}

impl Pane {
    fn actions(&self) -> [Rect; 2] {
        let card = self.card;
        let width = 48f32.min(card.w * 0.5);
        [Rect { w: card.w - width, ..card }, Rect::new(card.right() - width, card.y, width, card.h)]
    }

    fn hit(&self, at: Point) -> Option<Action> {
        let [open, close] = self.actions();
        if close.contains(at) { Some(Action::Close) } else { open.contains(at).then_some(Action::Open) }
    }
}

impl Panel for Pane {
    fn manners(&self) -> Manners {
        Manners::QUIET
    }

    fn place(&mut self, room: &Room, _: &State, _: &mut Canvas) -> Rect {
        let free = room.free();
        let width = (free.w - 24.).clamp(1., 360.);
        let pane = Rect::new(free.center().x - width / 2., free.y + 12., width, 72.);
        let window = parts::around(pane);
        self.card = parts::inner(Rect { x: 0., y: 0., ..window });
        window
    }

    fn holds(&self, at: Point) -> bool {
        self.card.contains(at)
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        parts::pane_backdrop(view)
    }

    fn opened(&mut self, cx: &mut Cx) {
        (self.hover, self.pressed, self.opening) = (None, None, false);
        self.until = Some(cx.now + STAY);
        cx.wake_in(STAY);
        parts::appear(cx.stage);
        cx.orders.repaint();
        if let Some(BannerSource::Balloon(callback)) = cx.state.banner.as_ref().map(|b| &b.source) {
            callback.shown();
        }
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        if !self.opening
            && let Some(BannerSource::Balloon(callback)) = cx.state.banner.as_ref().map(|b| &b.source)
        {
            callback.closed(self.until.is_none());
        }
        Duration::ZERO
    }

    fn changed(&mut self, _: What, cx: &mut Cx) {
        if !visible(cx.state)
            || cx.state.is_open(Screen::Alerts)
                && matches!(cx.state.banner.as_ref().map(|b| &b.source), Some(BannerSource::Toast { .. }))
        {
            cx.orders.close();
        }
    }

    fn woke(&mut self, cx: &mut Cx) {
        if self.hover.is_some() || self.pressed.is_some() {
            return;
        }
        if let Some(until) = self.until.filter(|until| *until > cx.now) {
            cx.orders.wake_at(until);
        } else {
            self.until = None;
            cx.orders.close();
        }
    }

    fn pointer(&mut self, pointer: Pointer, _: Mods, cx: &mut Cx) {
        if !visible(cx.state) {
            cx.orders.close();
            return;
        }
        let old = (self.hover, self.pressed);
        self.hover = match pointer {
            Pointer::Leave => None,
            Pointer::Move(at) | Pointer::Down(at, ..) | Pointer::Up(at, _) | Pointer::Wheel(at, _) => self.hit(at),
        };
        match pointer {
            Pointer::Down(_, Button::Left, _) => self.pressed = self.hover,
            Pointer::Leave => self.pressed = None,
            Pointer::Up(_, Button::Left) => {
                if let Some(action) = self.pressed.take()
                    && self.hover == Some(action)
                {
                    if action == Action::Open
                        && let Some(alert) = &cx.state.banner
                    {
                        self.opening = true;
                        cx.send(Command::OpenBanner(alert.clone()));
                    }
                    cx.orders.close();
                }
            }
            _ => {}
        }
        if self.hover.is_some() {
            cx.orders.cursor(Cursor::Hand);
        } else if old.0.is_some() || old.1.is_some() {
            self.until = Some(cx.now + STAY);
            cx.wake_in(STAY);
        }
        if old != (self.hover, self.pressed) {
            cx.orders.repaint();
        }
    }

    fn paint(&mut self, c: &mut Canvas, _: Rect, v: &View) {
        if !visible(v.state) {
            return;
        }
        parts::floating(c, v);
        let [open, close] = self.actions();
        let (title, action) = labels(v.state);
        for (area, act) in [(open.inset(5., 5.), Action::Open), (close.centered(34., 34.), Action::Close)] {
            let over = self.hover == Some(act);
            parts::touch(c, area, 9., over, over && self.pressed == Some(act), v);
        }
        let bell = Rect::new(open.x + 16., open.center().y - 11., 22., 22.);
        parts::sign(c, Icon::Bell, bell, v.desk.accent);
        let line = Rect::new(open.x + 52., open.y + 13., (open.w - 60.).max(0.), 22.);
        c.text(title, line, parts::strong(), v.desk.ink);
        c.text(action, line.moved(0., 23.), parts::body(v.state.dark), v.desk.ink_soft);
        parts::sign(c, Icon::Close, close.centered(15., 15.), v.desk.ink);
    }

    fn names(&self, v: &View) -> Vec<Named> {
        if !visible(v.state) {
            return Vec::new();
        }
        let [open, close] = self.actions();
        let (title, action) = labels(v.state);
        vec![
            Named { area: open, name: format!("{title}  ·  {action}"), role: Role::Button },
            Named { area: close, name: words::close().to_owned(), role: Role::Button },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo, shown::Shown, state::Part};
    use tsuta_shell::system::alerts::Banner;
    use tsuta_ui::{graphics::Device, layers::Stage};

    fn setup(bottom: bool) -> (Shown, Canvas, State) {
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state_of(None, Part::Usual, false);
        state.banner =
            Some(Banner { name: "Sender".into(), source: BannerSource::Toast { app: "Package!App".into(), key: None } });
        let screen = Rect::new(0., 0., 1280., 720.);
        let room = Room {
            screen,
            work: screen,
            bar: Rect::new(0., if bottom { 680. } else { 0. }, 1280., 40.),
            at_bottom: bottom,
            ..Default::default()
        };
        let stage = Stage::without_window(&canvas.device, 1.);
        let mut shown = Shown::new(Some(Screen::Banner), Screen::Banner.panel(), stage, room, 1., Part::Usual);
        shown.place(&state, &mut canvas);
        shown.ask(&state, &mut canvas, |p, cx| p.opened(cx));
        (shown, canvas, state)
    }

    #[test]
    fn banner_stays_at_top_without_focus_and_opens_the_sender_only_from_its_body() {
        for bottom in [false, true] {
            let (mut shown, mut canvas, state) = setup(bottom);
            let card = parts::inner(shown.area);
            assert_eq!(card.y, if bottom { 12. } else { 52. });
            assert_eq!(card.center().x, 640.);
            let manners = shown.panel.manners();
            assert!(!manners.focus && !manners.through);
            let names = shown.panel.names(&shown.view(&state));
            assert_eq!(names.len(), 2);
            assert!(names.iter().all(|n| n.role == Role::Button && !n.name.contains("Package!App")));
            let at = names[usize::from(bottom)].area.center();
            assert!(shown.panel.holds(at) && !shown.panel.holds(Point::default()));
            shown.pointer(&state, &mut canvas, Pointer::Down(at, Button::Left, 1), Mods::default());
            shown.pointer(&state, &mut canvas, Pointer::Up(at, Button::Left), Mods::default());
            assert!(shown.orders.close);
            if bottom {
                assert!(shown.orders.commands.is_empty());
            } else {
                assert!(matches!(shown.orders.commands.as_slice(),
                    [Command::OpenBanner(Banner { source: BannerSource::Toast { app, .. }, .. })] if app == "Package!App"));
            }
        }
    }

    #[test]
    fn banner_replacement_cancels_the_old_press_and_eventually_expires() {
        let (mut shown, mut canvas, mut state) = setup(false);
        let at = shown.panel.names(&shown.view(&state))[0].area.center();
        shown.pointer(&state, &mut canvas, Pointer::Down(at, Button::Left, 1), Mods::default());
        shown.ask(&state, &mut canvas, |p, cx| p.closing(cx));
        state.banner.as_mut().unwrap().source = BannerSource::Toast { app: "Another!App".into(), key: None };
        shown.ask(&state, &mut canvas, |p, cx| p.opened(cx));
        shown.pointer(&state, &mut canvas, Pointer::Up(at, Button::Left), Mods::default());
        assert!(!shown.orders.close && shown.orders.commands.is_empty());
        shown.pointer(&state, &mut canvas, Pointer::Leave, Mods::default());
        shown.ask(&state, &mut canvas, |p, cx| {
            cx.view.now += STAY;
            p.woke(cx)
        });
        assert!(shown.orders.close && shown.orders.commands.is_empty());
    }

    #[test]
    fn banner_pauses_on_hover_and_cancels_a_press_when_private() {
        let (mut shown, mut canvas, mut state) = setup(false);
        let at = shown.panel.names(&shown.view(&state))[0].area.center();
        shown.pointer(&state, &mut canvas, Pointer::Move(at), Mods::default());
        let due = shown.orders.wake.take().unwrap();
        shown.ask(&state, &mut canvas, |p, cx| {
            cx.view.now = due;
            p.woke(cx)
        });
        assert!(!shown.orders.close);
        shown.pointer(&state, &mut canvas, Pointer::Down(at, Button::Left, 1), Mods::default());
        state.tidying.sharing = true;
        shown.ask(&state, &mut canvas, |p, cx| p.changed(What::Tidying, cx));
        shown.pointer(&state, &mut canvas, Pointer::Up(at, Button::Left), Mods::default());
        assert!(shown.orders.close && shown.orders.commands.is_empty());
        assert!(shown.panel.names(&shown.view(&state)).is_empty());
    }
}
