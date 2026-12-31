//! A visit to Windows notifications. Geometry is shared by drawing, keyboard navigation and accessibility.
mod month;
mod paint;
#[cfg(test)]
mod tests;

use super::moments::ago;
use crate::{
    panel::*,
    parts,
    state::{Command, State, What},
    updates::{self, Version},
    words::{self, either},
};
use std::time::{Duration, Instant};
use tsuta_shell::system::{
    alerts::{Alert, Key as Id, Problem, Wish},
    quiet::Quiet,
};
use tsuta_ui::{
    canvas::{Align, Canvas},
    desk::{BELOW_BAR, BUTTON_RADIUS},
    geometry::{Point, Rect},
    icons::Icon,
    layers::Motion,
    motion::Curve,
};

/// So long a step that cleared something can be taken back. A pointer on the button makes it wait.
const UNDO: Duration = Duration::from_secs(6);
/// The line at the lower edge that offers it.
const FOOT: f32 = 46.;
/// The news of a version above the notifications, with the gap below it.
const NEWS: f32 = 104.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Quiet,
    Clear,
    Access,
    Retry,
    Undo,
    /// The page that tells about the new version.
    Page,
    Skip,
    Open(Id),
    Remove(Id),
    /// Everything of the app that this one belongs to.
    Group(Id),
    /// The calendar goes on or back by so many months.
    Turn(i64),
    Today,
    Day(tsuta_index::Date),
    /// The appointments of the chosen day.
    Plans,
}

impl Act {
    fn row(self) -> Option<Id> {
        match self {
            Self::Open(id) | Self::Remove(id) | Self::Group(id) => Some(id),
            _ => None,
        }
    }
    fn label(self, s: &State) -> &'static str {
        match self {
            Self::Quiet if s.quiet == Quiet::Off => either("방해 금지 꺼짐", "Do not disturb off"),
            Self::Quiet => either("방해 금지 켜짐", "Do not disturb on"),
            Self::Clear => either("모두 지우기", "Clear all"),
            Self::Access if s.alerts.problem == Some(Problem::Unspecified) => either("권한 요청", "Allow"),
            Self::Access => either("권한 설정", "Settings"),
            Self::Retry => either("다시 시도", "Try again"),
            Self::Undo => words::take_back(),
            Self::Page => words::update_page(),
            Self::Skip => words::update_skip(),
            Self::Remove(_) => either("알림 지우기", "Dismiss notification"),
            Self::Group(_) => either("이 앱 알림 모두 지우기", "Clear all from this app"),
            Self::Open(_) => either("앱 열기", "Open app"),
            Self::Turn(..0) => either("이전 달", "Previous month"),
            Self::Turn(_) => either("다음 달", "Next month"),
            Self::Today => words::today(),
            Self::Day(_) | Self::Plans => words::calendar(),
        }
    }
}

/// Stands above the first notification of an app, with the widths of its name and of the number behind it.
struct Head {
    name: f32,
    count: usize,
    number: f32,
}

struct Row {
    key: Id,
    head: Option<Head>,
    y: f32,
    h: f32,
}

#[derive(Default)]
pub struct Alerts {
    /// All of it, and the part with the notifications.
    whole: Rect,
    pane: Rect,
    month: month::Month,
    rows: Vec<Row>,
    /// The widths of the two buttons under the news of a version.
    news: Option<[f32; 2]>,
    dy: f32,
    scroll: f32,
    limit: f32,
    hover: Option<Act>,
    pressed: Option<Act>,
    /// Pressed with the middle button, which clears.
    middle: Option<Act>,
    focus: Option<Act>,
    /// Where the pointer is. The list moves under it when something goes.
    at: Option<Point>,
    /// What the last step cleared, in words, with their width.
    note: Option<(String, f32)>,
    held: usize,
    due: Option<Instant>,
    begun: bool,
    sharing: bool,
}

fn app(a: &Alert) -> &str {
    if a.name.is_empty() { either("알림을 보낸 앱", "Sending app") } else { &a.name }
}

fn title(a: &Alert) -> &str {
    if a.title.is_empty() { either("새 알림", "New notification") } else { &a.title }
}

fn same_app(one: &Alert, other: &Alert) -> bool {
    one.app == other.app && (!one.app.is_empty() || one.name == other.name)
}

/// What a step has cleared.
fn cleared(step: &[Alert]) -> String {
    let count = step.len();
    let of_one = step.first().filter(|first| step.iter().all(|a| same_app(first, a))).map(app);
    match (of_one, words::is_korean()) {
        _ if count == 1 => either("알림을 지웠어요", "Notification dismissed").into(),
        (Some(app), true) => format!("{app} 알림 {count}개를 지웠어요"),
        (Some(app), false) => format!("{count} from {app} cleared"),
        (None, true) => format!("알림 {count}개를 지웠어요"),
        (None, false) => format!("{count} notifications cleared"),
    }
}

/// What stands above the notifications, and whether the user has just skipped it.
fn version(s: &State) -> Option<(Version, bool)> {
    let skipped = s.updates.just_skipped().filter(|_| !s.tidying.sharing);
    s.new_version().map(|version| (version, false)).or(skipped.map(|version| (version, true)))
}

fn message(s: &State) -> Option<(&'static str, Option<Act>)> {
    let inbox = &s.alerts;
    if s.tidying.sharing {
        return Some((
            either("화면을 공유하는 동안 알림을 숨겨요.", "Notifications stay hidden while you share your screen."),
            None,
        ));
    }
    if !inbox.rows.is_empty() {
        return None;
    }
    Some(match inbox.problem {
        Some(Problem::Unspecified | Problem::Access) => {
            (either("Windows에서 알림을 읽을 권한이 필요해요.", "Allow notification access in Windows."), Some(Act::Access))
        }
        Some(Problem::Read) => (either("알림을 불러오지 못했어요.", "Couldn’t load notifications."), Some(Act::Retry)),
        _ if !inbox.held.is_empty() => (either("알림을 모두 지웠어요.", "All notifications cleared."), Some(Act::Undo)),
        _ if inbox.pending.is_some() => (either("알림을 불러오고 있어요.", "Loading notifications…"), None),
        _ if inbox.cleared => (either("알림을 모두 지웠어요.", "All notifications cleared."), None),
        _ => (either("지금은 알림이 없어요.", "You’re all caught up."), None),
    })
}

impl Alerts {
    /// So much lies between the head and the notifications.
    fn above(&self) -> f32 {
        if self.news.is_some() { NEWS } else { 0. }
    }

    fn list(&self) -> Rect {
        let (p, above) = (self.pane, self.above());
        let foot = if self.note.is_some() { FOOT } else { 0. };
        Rect::new(p.x + 8., p.y + 53. + above, p.w - 16., (p.h - 64. - above - foot).max(0.))
    }

    /// The plate with the news of a version.
    fn card(&self) -> Rect {
        Rect::new(self.pane.x + 10., self.pane.y + 57., self.pane.w - 20., NEWS - 10.)
    }

    fn area(&self, row: &Row) -> Rect {
        let list = self.list();
        Rect::new(list.x, list.y + row.y - self.scroll, list.w, row.h)
    }

    fn dismiss(r: Rect) -> Rect {
        Rect::new(r.right() - 34., r.y + 1., 26., 26.)
    }

    fn chip(&self, row: Rect) -> Rect {
        Rect::new(self.pane.x + 14., row.y - 33., 28., 28.)
    }

    /// Clears an app. It stands behind the name, because the next heading comes to where the last notification of an
    /// app was, and another click there should not clear a whole app.
    fn sweep(&self, row: Rect, head: &Head) -> Rect {
        let chip = self.chip(row);
        Rect::new(chip.right() + 9. + head.name + head.number + 4., chip.y + 2., 24., 24.)
    }

    /// The button that takes the last step back. It stays on the left for the same reason.
    fn undo(&self) -> Option<Rect> {
        let (_, width) = self.note.as_ref()?;
        Some(Rect::new(self.pane.x + 14. + width + 10., self.pane.bottom() - 38., 80., 28.))
    }

    fn buttons(&self, s: &State) -> Vec<(Act, Rect)> {
        let p = self.pane;
        let mut right = p.right() - 14.;
        let mut head = vec![];
        if let Some((_, action)) = message(s) {
            if let Some(a) = action {
                head.push((a, Rect::new(right - 80., p.y + 62. + self.above(), 80., 28.)))
            }
        } else {
            head.push((Act::Clear, Rect::new(right - 80., p.y + 10., 80., 28.)));
            right -= 88.;
        }
        let width = if words::is_korean() { 108. } else { 142. };
        head.insert(0, (Act::Quiet, Rect::new(right - width, p.y + 10., width, 28.)));
        if let (Some([page, skip]), Some((_, false))) = (self.news, version(s)) {
            let card = self.card();
            let first = Rect::new(card.x + 41., card.bottom() - 38., page, 28.);
            head.extend([(Act::Page, first), (Act::Skip, Rect::new(first.right() + 8., first.y, skip, first.h))]);
        }
        head.extend(self.undo().map(|area| (Act::Undo, area)));
        head
    }

    fn hit(&self, s: &State, at: Point) -> Option<Act> {
        if let Some(act) = self.month.hit(s, at) {
            return Some(act);
        }
        if let Some((a, _)) = self.buttons(s).into_iter().find(|(_, r)| r.contains(at)) {
            return Some(a);
        }
        if message(s).is_some() || !self.list().contains(at) {
            return None;
        }
        self.rows.iter().find_map(|row| {
            let area = self.area(row);
            if row.head.as_ref().is_some_and(|head| self.sweep(area, head).contains(at)) {
                Some(Act::Group(row.key))
            } else if !area.contains(at) {
                None
            } else if Self::dismiss(area).contains(at) {
                Some(Act::Remove(row.key))
            } else {
                Some(Act::Open(row.key))
            }
        })
    }

    fn invoke(&mut self, a: Act, cx: &mut Cx) {
        let inbox = &cx.state.alerts;
        let known = |key| inbox.rows.iter().find(|row| row.key == key);
        let waits = matches!(a, Act::Access | Act::Retry) && inbox.pending.is_some();
        if a != Act::Quiet && (cx.state.tidying.sharing || waits) || a.row().is_some_and(|key| known(key).is_none()) {
            return;
        }
        let keys = |wanted: &dyn Fn(&Alert) -> bool| inbox.rows.iter().filter(|a| wanted(a)).map(|a| a.key).collect();
        let command = match a {
            Act::Turn(_) | Act::Today | Act::Day(_) => {
                match a {
                    Act::Turn(months) => {
                        let month = self.month.turn(months, cx.state);
                        cx.send(Command::Calendar(crate::calendars::Action::Month(month)));
                    }
                    Act::Day(date) => self.month.pick(date, cx.state),
                    _ => self.month.forget(),
                }
                cx.orders.place_again();
                return cx.orders.repaint();
            }
            Act::Plans => Command::Open(crate::screens::Screen::Sheet, crate::state::Part::Calendar),
            Act::Quiet => Command::AlertSettings,
            Act::Clear => Command::DismissAlerts(keys(&|_| true)),
            Act::Open(id) => Command::Alert(Wish::Open(id, None)),
            Act::Remove(id) => Command::DismissAlerts(vec![id]),
            Act::Group(id) => Command::DismissAlerts(keys(&|a| known(id).is_some_and(|first| same_app(first, a)))),
            Act::Undo => Command::RestoreAlerts,
            Act::Page => Command::Updates(updates::Wish::Open),
            Act::Skip => Command::Updates(updates::Wish::Skip),
            Act::Access => Command::AlertAccess,
            Act::Retry => Command::Alert(Wish::Read),
        };
        cx.send(command);
    }

    fn reveal(&mut self) {
        if let Some(key) = self.focus.and_then(Act::row)
            && let Some(row) = self.rows.iter().find(|r| r.key == key)
        {
            let top = row.y - if row.head.is_some() { 37. } else { 0. };
            self.scroll = self.scroll.max(row.y + row.h - self.list().h).min(top).clamp(0., self.limit);
        }
    }
}

impl Panel for Alerts {
    fn place(&mut self, room: &Room, s: &State, c: &mut Canvas) -> Rect {
        let free = room.free();
        let w = 376f32.min(free.w - 16.);
        let mut y = 0.;
        self.rows.clear();
        self.note = None;
        self.news = version(s).map(|_| [Act::Page, Act::Skip].map(|a| c.width(a.label(s), parts::bold(12.5)).ceil() + 24.));
        if message(s).is_none() {
            let style = parts::fact(s.dark);
            let all = &s.alerts.rows;
            for (i, a) in all.iter().enumerate() {
                let head = (i == 0 || !same_app(&all[i - 1], a)).then(|| {
                    let count = all[i..].iter().take_while(|other| same_app(a, other)).count();
                    let number = if count > 1 { c.width(&count.to_string(), parts::small(s.dark)).ceil() + 7. } else { 0. };
                    let name = c.width(app(a), parts::bold(13.)).ceil().min(w - 85. - number);
                    Head { name, count, number }
                });
                if head.is_some() {
                    y += 37.;
                }
                let body = if a.body.is_empty() {
                    0.
                } else {
                    c.paragraph_height(&a.body, w - 68., style).min(2. * style.line_height()).ceil()
                };
                let h = 32. + body;
                self.rows.push(Row { key: a.key, head, y, h });
                y += h;
            }
            self.note = s.alerts.held.last().map(|step| {
                let words = cleared(step);
                let width = c.width(&words, style).ceil().min(w - 28. - 80. - 10. - 34.);
                (words, width)
            });
        }
        let foot = if self.note.is_some() { FOOT } else { 0. };
        // A low monitor has room for the notifications only.
        let above = self.above();
        let below = Some(self.month.height(s)).filter(|below| free.h - 16. - below >= 260. + above).unwrap_or(0.);
        let upper = ((y + 64. + foot).clamp(106., 504.) + above).min(free.h - 16. - below);
        let h = upper + below;
        let mut frame = room.beside_bar(w, h, BELOW_BAR);
        frame.x = (room.anchor.map_or(free.right(), |r| r.right()).min(free.right() - 8.) - w).max(free.x + 8.);
        self.dy = if room.at_bottom { 8. } else { -8. };
        let window = parts::around(frame);
        self.whole = parts::inner(Rect { x: 0., y: 0., ..window });
        self.pane = Rect { h: self.whole.h - below, ..self.whole };
        self.month.area = Rect { y: self.pane.bottom(), h: below, ..self.whole };
        self.limit = (y - self.list().h).max(0.);
        self.scroll = self.scroll.min(self.limit);
        self.reveal();
        // The next one lies under the pointer now and can be cleared without moving it.
        if let Some(at) = self.at.filter(|_| !room.at_bottom) {
            self.hover = self.hit(s, at);
        }
        window
    }
    fn holds(&self, at: Point) -> bool {
        self.whole.contains(at)
    }
    fn backdrop(&self, v: &View) -> Backdrop {
        parts::pane_backdrop(v)
    }
    fn opened(&mut self, cx: &mut Cx) {
        self.hover = None;
        self.pressed = None;
        self.middle = None;
        self.focus = None;
        self.at = None;
        (self.held, self.due) = (0, None);
        self.scroll = 0.;
        self.month.forget();
        if !self.begun || cx.stage.all.opacity(cx.now) < 0.001 {
            cx.stage.all.move_to(Point { x: 0., y: self.dy }, Motion::AT_ONCE);
            cx.stage.all.fade_to(0., Motion::AT_ONCE);
        }
        self.begun = true;
        self.sharing = cx.state.tidying.sharing;
        let arrive = Motion::new(180, Curve::SETTLE);
        cx.stage.all.move_to(Point::default(), arrive);
        cx.stage.all.fade_to(1., arrive);
        cx.send(Command::VisitAlerts(true));
        cx.orders.repaint();
    }
    fn closing(&mut self, cx: &mut Cx) -> Duration {
        cx.send(Command::VisitAlerts(false));
        let leave = Motion::new(130, Curve::LEAVE);
        cx.stage.all.move_to(Point { x: 0., y: self.dy }, leave);
        cx.stage.all.fade_to(0., leave);
        Duration::from_millis(130)
    }
    fn changed(&mut self, what: What, cx: &mut Cx) {
        match what {
            What::Tidying if self.sharing != cx.state.tidying.sharing => {
                self.sharing = cx.state.tidying.sharing;
                self.focus = None;
                self.hover = None;
                self.pressed = None;
                self.middle = None;
                cx.send(Command::VisitAlerts(!self.sharing));
                cx.orders.place_again();
                cx.orders.repaint();
            }
            What::Alerts | What::Updates | What::Language => {
                self.hover = None;
                self.pressed = None;
                self.middle = None;
                let inbox = &cx.state.alerts;
                let stays = |id| inbox.rows.iter().any(|a| a.key == id);
                if self.focus.and_then(Act::row).is_some_and(|id| !stays(id)) {
                    let first = self.rows.iter().position(|r| !stays(r.key)).unwrap_or_default();
                    self.focus = inbox.rows.get(first).or_else(|| inbox.rows.last()).map(|a| Act::Open(a.key));
                }
                if !matches!(version(cx.state), Some((_, false))) {
                    self.focus = self.focus.filter(|a| !matches!(a, Act::Page | Act::Skip));
                }
                let held = inbox.held.len();
                if held == 0 {
                    self.due = None;
                    self.focus = self.focus.filter(|a| *a != Act::Undo);
                } else if held != self.held {
                    self.due = Some(cx.now + UNDO);
                    cx.orders.wake_at(cx.now + UNDO);
                }
                self.held = held;
                cx.orders.place_again();
                cx.orders.repaint();
            }
            What::Notes | What::Calendars | What::Clock => {
                cx.orders.place_again();
                cx.orders.repaint();
            }
            What::Quiet | What::Icons => cx.orders.repaint(),
            _ => {}
        }
    }
    fn paint(&mut self, c: &mut Canvas, _: Rect, v: &View) {
        self.draw(c, v);
        let over = |act| {
            let hover = self.hover == Some(act);
            (hover, hover && self.pressed == Some(act), self.focus == Some(act))
        };
        self.month.draw(c, v, over);
    }
    fn woke(&mut self, cx: &mut Cx) {
        let Some(due) = self.due else { return };
        if cx.now < due {
            cx.orders.wake_at(due);
        } else if [self.hover, self.focus].contains(&Some(Act::Undo)) {
            self.due = Some(cx.now + UNDO / 4);
            cx.orders.wake_at(cx.now + UNDO / 4);
        } else {
            self.due = None;
            cx.send(Command::ForgetAlerts);
        }
    }
    fn pointer(&mut self, pointer: Pointer, _: Mods, cx: &mut Cx) {
        let old = (self.hover, self.pressed, self.focus, self.scroll);
        self.at = match pointer {
            Pointer::Leave => None,
            Pointer::Move(at) | Pointer::Down(at, ..) | Pointer::Up(at, _) | Pointer::Wheel(at, _) => Some(at),
        };
        self.hover = self.at.and_then(|at| self.hit(cx.state, at));
        match pointer {
            Pointer::Down(_, Button::Left, _) => {
                self.pressed = self.hover;
                self.focus = None;
            }
            Pointer::Up(_, Button::Left) => {
                if let Some(a) = self.pressed.take()
                    && self.hover == Some(a)
                {
                    self.invoke(a, cx)
                }
            }
            Pointer::Down(_, Button::Middle, _) => self.middle = self.hover,
            Pointer::Up(_, Button::Middle) => match (self.middle.take(), self.hover) {
                (Some(Act::Group(id)), Some(Act::Group(over))) if id == over => self.invoke(Act::Group(id), cx),
                (Some(Act::Open(id) | Act::Remove(id)), Some(Act::Open(over) | Act::Remove(over))) if id == over => {
                    self.invoke(Act::Remove(id), cx)
                }
                _ => {}
            },
            Pointer::Leave => (self.pressed, self.middle) = (None, None),
            Pointer::Wheel(at, amount) => {
                self.focus = None;
                self.scroll = (self.scroll - amount * 50.).clamp(0., self.limit);
                self.hover = self.hit(cx.state, at);
            }
            _ => {}
        }
        if self.hover.is_some() {
            cx.orders.cursor(Cursor::Hand)
        }
        if old != (self.hover, self.pressed, self.focus, self.scroll) {
            cx.orders.repaint()
        }
    }
    fn key(&mut self, key: Key, mods: Mods, cx: &mut Cx) -> bool {
        let mut controls: Vec<_> = self.buttons(cx.state).into_iter().map(|(a, _)| a).collect();
        let rows = message(cx.state).is_none() && !self.rows.is_empty();
        if rows {
            let undo = controls.pop_if(|a| *a == Act::Undo);
            for row in &self.rows {
                controls.extend(row.head.is_some().then_some(Act::Group(row.key)));
                controls.extend([Act::Open(row.key), Act::Remove(row.key)])
            }
            controls.extend(undo);
        }
        controls.extend(self.month.controls(cx.state).into_iter().map(|(a, _)| a));
        let at = controls.iter().position(|a| Some(*a) == self.focus);
        let n = controls.len();
        let chosen = self.focus.and_then(Act::row).and_then(|key| self.rows.iter().position(|r| r.key == key));
        match key {
            Key::Escape => cx.orders.close(),
            Key::Enter | Key::Space => {
                if let Some(i) = at {
                    self.invoke(controls[i], cx)
                } else if self.focus.is_none() && rows {
                    self.invoke(Act::Open(self.rows[0].key), cx)
                }
            }
            Key::Delete => {
                if let Some(id) = self.focus.and_then(Act::row) {
                    self.invoke(if mods.shift { Act::Group(id) } else { Act::Remove(id) }, cx)
                }
            }
            Key::Letter('Z') if mods.ctrl && !cx.state.alerts.held.is_empty() => self.invoke(Act::Undo, cx),
            Key::Tab | Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End | Key::PageUp | Key::PageDown => {
                let last = self.rows.len().saturating_sub(1);
                let row = match key {
                    _ if !rows => None,
                    Key::Home => Some(0),
                    Key::End => Some(last),
                    Key::PageUp | Key::PageDown => {
                        let delta = if key == Key::PageDown { self.list().h } else { -self.list().h };
                        let y = chosen.map_or(self.scroll, |i| self.rows[i].y);
                        Some(self.rows.partition_point(|r| r.y < y + delta).min(last))
                    }
                    Key::Up => Some(chosen.map_or(0, |i| i.checked_sub(1).unwrap_or(last))),
                    Key::Down => Some(chosen.map_or(0, |i| if i == last { 0 } else { i + 1 })),
                    _ => None,
                };
                self.focus = Some(match row {
                    Some(i) => Act::Open(self.rows[i].key),
                    None if key == Key::Home => controls[0],
                    None if key == Key::End => controls[n - 1],
                    None if matches!(key, Key::Left | Key::Up | Key::PageUp) || key == Key::Tab && mods.shift => {
                        controls[(at.unwrap_or(0) + n - 1) % n]
                    }
                    None => controls[at.map_or(0, |i| (i + 1) % n)],
                });
                self.at = None;
                self.hover = None;
                self.pressed = None;
                self.reveal();
                cx.orders.repaint();
            }
            _ => return false,
        }
        true
    }
    fn names(&self, v: &View) -> Vec<Named> {
        let mut names = self.descriptions(v);
        names.extend(self.month.names(v.state));
        names
    }
}
