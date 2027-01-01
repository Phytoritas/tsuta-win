//! A single flyout for both connections. Identity is stable across scans and
//! sorting. A press never transfers to the device that moved under the pointer.
mod layout;
mod paint;
mod quick;
#[cfg(test)]
mod tests;
use crate::{
    panel::*,
    parts,
    state::{Command, Part, State, What},
    words::either,
};
pub(super) use layout::network_info;
use layout::{Act, FOOT, HEAD, Layout};

/// A network or a device.
const ROW: f32 = 42.;
use std::time::{Duration, Instant};
use tsuta_shell::system::links::*;
use tsuta_ui::{
    canvas::Canvas,
    geometry::{Point, Rect},
    icons::Icon,
    layers::Motion,
    motion::Curve,
    text_field::TextField,
};

// Part is copyable. Carry a transient identity, not a scan index or the
// name shown on screen. This only expands a row and cannot pair or connect.
fn key<T: std::hash::Hash + ?Sized>(id: &T) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    let mut hash = DefaultHasher::new();
    id.hash(&mut hash);
    hash.finish()
}

pub(super) fn device_part(id: &str) -> Part {
    Part::PairedDevice(key(id))
}

pub(super) fn network_part(id: &NetworkId) -> Part {
    Part::WifiNetwork(key(id))
}

fn initial_target(part: Part, links: &Links) -> Option<Target> {
    fn unique(mut matches: impl Iterator<Item = Target>) -> Option<Target> {
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }
    match part {
        Part::PairedDevice(_) if links.bluetooth == Some(true) => {
            unique(links.paired.iter().filter(|d| device_part(&d.id) == part).map(|d| Target::Device(d.id.clone())))
        }
        Part::WifiNetwork(_) if links.wifi == Some(true) => {
            unique(links.networks.iter().filter(|n| network_part(&n.id) == part).map(|n| Target::Network(n.id.clone())))
        }
        _ => None,
    }
}

#[derive(Default)]
pub struct Connections {
    pane: Rect,
    layout: Layout,
    expanded: Option<Target>,
    focus: Option<Act>,
    /// The outline helps those who use the keys and is in the way of others.
    by_keys: bool,
    pressed: Option<Act>,
    monitors: bool,
    profiles: bool,
    reveal_for: Option<String>,
    dragged: Option<u8>,
    clients: Option<Instant>,
    hover: Option<Act>,
    secret: TextField,
    show: bool,
    confirm: bool,
    auto: bool,
    scroll: f32,
    follow: bool,
    bluetooth: bool,
    begun: bool,
    timeout: Option<(Target, Instant)>,
}
impl Connections {
    fn body(&self) -> Rect {
        Rect::new(self.pane.x, self.pane.y + HEAD, self.pane.w, (self.pane.h - HEAD - FOOT).max(0.))
    }
    fn close_button(&self) -> Rect {
        Rect::new(self.pane.right() - 37., self.pane.y + 6., 30., 30.)
    }
    fn at(&self, r: Rect) -> Rect {
        r.moved(self.pane.x, self.body().y - self.scroll)
    }
    fn hit(&self, at: Point) -> Option<Act> {
        if self.close_button().contains(at) {
            return Some(Act::Close);
        }
        for (action, _, _, area) in self.foot() {
            if area.contains(at) {
                return Some(action);
            }
        }
        if !self.body().contains(at) {
            return None;
        }
        self.layout
            .items
            .iter()
            .find(|i| {
                let rect = self.at(i.rect);
                match i.a {
                    Some(Act::Brightness(id)) => quick::track(rect, id).inset(-8., 0.).contains(at),
                    Some(Act::Volume) => quick::track(rect, None).inset(-8., 0.).contains(at),
                    _ => rect.contains(at),
                }
            })
            .and_then(|i| i.a.clone())
    }
    fn limit(&self) -> f32 {
        (self.layout.y - self.body().h).max(0.)
    }
    fn reveal(&mut self) {
        if let Some(focus) = &self.focus
            && let Some(i) = self.layout.items.iter().find(|i| i.a.as_ref() == Some(focus))
        {
            self.scroll = self.scroll.max(i.rect.bottom() - self.body().h).min(i.rect.y);
        }
        // An expanded row near the bottom should reveal its controls too.
        if let Some(t) = &self.expanded
            && self.focus.as_ref() == Some(&Act::Row(t.clone()))
            && let Some(index) = self.layout.items.iter().position(|i| i.a == self.focus)
        {
            let top = self.layout.items[index].rect.y;
            let bottom = self.layout.items[index + 1..]
                .iter()
                .take_while(|i| !matches!(i.a, Some(Act::Row(_) | Act::Discover | Act::Bluetooth)))
                .map(|i| i.rect.bottom())
                .last();
            if let Some(bottom) = bottom {
                self.scroll = self.scroll.max(bottom - self.body().h).min(top);
            }
        }
        self.scroll = self.scroll.clamp(0., self.limit());
    }
    fn clear(&mut self) {
        self.expanded = None;
        self.secret = TextField::default();
        self.show = false;
        self.confirm = false;
        self.auto = false;
    }
    fn activate(&mut self, act: Act, cx: &mut Cx) {
        let s = &cx.view.state.links;
        let expanded = self.expanded.clone();
        let net = match &expanded {
            Some(Target::Network(id)) => s.networks.iter().find(|n| n.id == *id),
            _ => None,
        };
        if act != Act::Forget {
            self.confirm = false;
        }
        if s.waiting.is_some()
            && !matches!(
                act,
                Act::Close
                    | Act::Settings
                    | Act::Page(_)
                    | Act::Mute
                    | Act::Outputs
                    | Act::Sounds
                    | Act::Password
                    | Act::Monitors
                    | Act::Accept
                    | Act::Cancel
                    | Act::Show
                    | Act::Field
                    | Act::Row(_)
                    | Act::Discover
            )
        {
            return;
        }
        let wish = match act {
            Act::Close => {
                cx.orders.close();
                return;
            }
            Act::Volume => return,
            Act::Outputs => {
                if let Some(item) = self.layout.items.iter().find(|item| item.a == Some(Act::Outputs)) {
                    cx.orders.from(self.at(item.rect));
                    cx.send(Command::Menu(cx.state.sounds.outputs_menu()));
                }
                return;
            }
            Act::Mute => return cx.send(Command::Mute(!cx.view.state.sounds.muted)),
            Act::Sounds => return cx.send(Command::Toggle(crate::screens::Screen::Sound, Part::Usual)),
            Act::Settings | Act::Page(_) | Act::Location | Act::System => {
                cx.send(match act {
                    Act::Location => Command::LocationSettings,
                    Act::System => Command::System(crate::session::Action::NativePage("network-wifi")),
                    Act::Page(page) => Command::Link(Wish::Settings(page)),
                    _ => Command::WindowsSettings,
                });
                cx.orders.close();
                return;
            }
            Act::Wifi => {
                if s.wifi != Some(true) {
                    self.bluetooth = false;
                }
                Some(Wish::Wifi(s.wifi != Some(true)))
            }
            Act::Bluetooth => {
                if s.bluetooth != Some(true) {
                    self.bluetooth = true;
                }
                Some(Wish::Bluetooth(s.bluetooth != Some(true)))
            }
            Act::List(bluetooth) => {
                self.clear();
                self.bluetooth = bluetooth;
                self.scroll = 0.;
                (!bluetooth && s.discovering).then_some(Wish::Discover(false))
            }
            Act::Airplane => s.airplane.map(|on| Wish::Airplane(!on)),
            Act::Hotspot => s.hotspot.as_ref().map(|spot| Wish::Hotspot(!spot.on)),
            Act::Password => {
                if self.reveal_for.take().is_none() {
                    self.reveal_for = s.hotspot.as_ref().map(|spot| spot.name.clone());
                }
                Some(Wish::Reveal(self.reveal_for.is_some()))
            }
            Act::Profiles => {
                self.profiles = !self.profiles;
                None
            }
            Act::Vpn(id) => s
                .vpns
                .iter()
                .find(|v| v.id == id && v.state != VpnState::Changing)
                .map(|v| Wish::Vpn(id, v.state != VpnState::Connected)),
            Act::Brightness(Some(_)) => None,
            Act::Monitors | Act::Brightness(None) => {
                self.monitors = !self.monitors;
                None
            }
            Act::Discover => {
                self.clear();
                Some(Wish::Discover(!s.discovering))
            }
            Act::Row(target) => {
                if s.challenge.is_some() {
                    return;
                }
                self.clear();
                self.focus = Some(Act::Row(target.clone()));
                if expanded.as_ref() != Some(&target) {
                    if let Target::Network(id) = &target
                        && let Some(n) = s.networks.iter().find(|n| n.id == *id)
                    {
                        self.auto = n.auto;
                        if !n.connected && !n.settings && !n.saved && n.secure {
                            self.focus = Some(Act::Field);
                        }
                    }
                    self.expanded = Some(target);
                }
                None
            }
            Act::Show => {
                self.show = !self.show;
                self.focus = Some(Act::Field);
                None
            }
            Act::Field => {
                self.focus = Some(Act::Field);
                None
            }
            Act::Auto => {
                self.auto = !self.auto;
                net.filter(|n| n.connected).map(|n| Wish::Auto(n.id.clone(), !n.auto))
            }
            Act::Forget if !self.confirm => {
                self.confirm = true;
                None
            }
            Act::Forget => {
                self.confirm = false;
                match expanded {
                    Some(Target::Network(id)) => Some(Wish::Forget(id)),
                    Some(Target::Device(id)) => Some(Wish::Unpair(id)),
                    _ => None,
                }
            }
            Act::Connect | Act::Disconnect => match expanded {
                Some(Target::Network(id)) if act == Act::Connect => Some(Wish::Connect(id, self.auto, self.secret.text().into())),
                Some(Target::Network(id)) => Some(Wish::Disconnect(id)),
                Some(Target::Device(id)) => Some(Wish::Audio(id, act == Act::Connect)),
                _ => None,
            },
            Act::Pair | Act::Accept | Act::Cancel => match expanded {
                Some(Target::Device(id)) if act == Act::Pair => Some(Wish::Pair(id)),
                Some(Target::Device(id)) => Some(Wish::Respond(id, (act == Act::Accept).then(|| self.secret.text().into()))),
                _ => None,
            },
        };
        if let Some(wish) = wish {
            if matches!(wish, Wish::Connect(..) | Wish::Respond(..) | Wish::Forget(_) | Wish::Unpair(_)) {
                self.secret = TextField::default();
                self.show = false;
            }
            cx.send(Command::Link(wish));
        }
        self.follow = true;
        cx.orders.place_again();
        cx.orders.repaint();
    }
    fn sync(&mut self, cx: &mut Cx) {
        let s = &cx.state.links;
        if let Some(spot) = s.hotspot.as_ref().filter(|spot| spot.on) {
            if self.reveal_for.as_ref() != Some(&spot.name)
                || (matches!(s.problem, Some((Target::Hotspot, _))) && spot.password.is_none())
            {
                self.reveal_for = None;
            }
            if self.clients.is_none() {
                let next = cx.now + Duration::from_secs(5);
                self.clients = Some(next);
                cx.orders.wake_at(next);
            }
        } else {
            self.clients = None;
            self.reveal_for = None;
        }
        if let Some(target) = &s.waiting {
            if self.timeout.as_ref().is_none_or(|(t, _)| t != target) {
                let end = cx.now + Duration::from_secs(60);
                self.timeout = Some((target.clone(), end));
                cx.orders.wake_at(end);
            }
            if s.challenge.is_some() && self.expanded.as_ref() != Some(target) {
                self.clear();
                self.expanded = Some(target.clone());
                self.follow = true;
            }
            if matches!(s.challenge, Some(Challenge::Compare(_) | Challenge::Display(_)))
                && !self.layout.items.iter().any(|i| i.a == Some(Act::Cancel))
            {
                self.focus = Some(Act::Cancel);
                self.follow = true;
            }
            if s.challenge == Some(Challenge::Enter)
                && self.focus != Some(Act::Field)
                && !self.layout.items.iter().any(|i| i.a == Some(Act::Field))
            {
                self.focus = Some(Act::Field);
                self.follow = true;
            }
        } else {
            self.timeout = None;
        }
        let gone = match &self.expanded {
            Some(Target::Network(id)) => !s.networks.iter().any(|n| &n.id == id),
            Some(Target::Device(id)) => s.bluetooth != Some(true) || !s.paired.iter().chain(&s.nearby).any(|d| &d.id == id),
            _ => false,
        };
        if gone {
            self.clear();
            self.focus = None;
        }
        cx.orders.place_again();
        cx.orders.repaint();
    }
    fn offset(&self, cx: &Cx) -> Point {
        Point { x: 0., y: if cx.room.at_bottom { 8. } else { -8. } }
    }
}
impl Panel for Connections {
    fn place(&mut self, room: &Room, state: &State, canvas: &mut Canvas) -> Rect {
        let free = room.free();
        let width = (free.w - 16.).clamp(1., 372.);
        self.layout = Layout::new(self, state, width, canvas);
        let height = (HEAD + FOOT + self.layout.y).min((free.h - 16.).clamp(1., 680.));
        let mut p = room.beside_bar(width, height, tsuta_ui::desk::BELOW_BAR);
        let right = room.anchor.map_or(free.right() - 8., |a| a.right());
        p.x = (right - width).min(free.right() - width - 8.).max(free.x + 8.);
        let window = parts::around(p);
        self.pane = parts::inner(Rect { x: 0., y: 0., ..window });
        if self.follow {
            self.reveal();
            self.follow = false;
        }
        self.scroll = self.scroll.clamp(0., self.limit());
        if self.focus == Some(Act::Field) && !self.layout.items.iter().any(|i| i.a == self.focus) {
            self.focus = self.expanded.clone().map(Act::Row);
            self.secret = TextField::default();
            self.show = false;
        }
        window
    }
    fn holds(&self, at: Point) -> bool {
        self.pane.contains(at)
    }
    fn backdrop(&self, v: &View) -> Backdrop {
        parts::pane_backdrop(v)
    }
    fn opened(&mut self, cx: &mut Cx) {
        self.clear();
        self.scroll = 0.;
        self.profiles = false;
        self.monitors = false;
        self.reveal_for = None;
        self.bluetooth = matches!(cx.part, Part::Bluetooth | Part::PairedDevice(_));
        self.focus = self.bluetooth.then_some(Act::Bluetooth);
        self.by_keys = false;
        if let Some(target) = initial_target(cx.part, &cx.state.links) {
            self.activate(Act::Row(target), cx);
        }
        if !self.begun || cx.stage.all.opacity(cx.now) < 0.001 {
            cx.stage.all.move_to(self.offset(cx), Motion::AT_ONCE);
            cx.stage.all.fade_to(0., Motion::AT_ONCE);
        }
        self.begun = true;
        let arrive = Motion::new(180, Curve::SETTLE);
        cx.stage.all.move_to(Point::default(), arrive);
        cx.stage.all.fade_to(1., arrive);
        cx.send(Command::Link(Wish::Open(true)));
        self.sync(cx);
    }
    fn closing(&mut self, cx: &mut Cx) -> Duration {
        self.clear();
        self.focus = None;
        self.hover = None;
        self.pressed = None;
        self.timeout = None;
        self.clients = None;
        self.reveal_for = None;
        cx.send(Command::Link(Wish::Open(false)));
        let leave = Motion::new(130, Curve::LEAVE);
        cx.stage.all.move_to(self.offset(cx), leave);
        cx.stage.all.fade_to(0., leave);
        Duration::from_millis(130)
    }
    fn changed(&mut self, what: What, cx: &mut Cx) {
        if matches!(what, What::Network | What::Sounds | What::Language) {
            self.sync(cx);
        }
    }
    fn woke(&mut self, cx: &mut Cx) {
        if let Some(next) = &mut self.clients {
            if cx.now >= *next {
                cx.send(Command::Link(Wish::Clients));
                *next = cx.now + Duration::from_secs(5);
            }
            cx.orders.wake_at(*next);
        }
        if let Some((t, end)) = &self.timeout {
            if cx.now >= *end {
                cx.send(Command::Link(Wish::Timeout(t.clone())));
                self.timeout = None;
            } else {
                cx.orders.wake_at(*end);
            }
        }
    }
    fn field(&mut self) -> Option<&mut TextField> {
        (self.focus == Some(Act::Field)).then_some(&mut self.secret)
    }
    fn paint(&mut self, c: &mut Canvas, _: Rect, v: &View) {
        self.draw(c, v);
    }
    fn names(&self, _: &View) -> Vec<Named> {
        let mut names = vec![Named { area: self.close_button(), name: either("닫기", "Close").into(), role: Role::Button }];
        for item in &self.layout.items {
            let r = self.at(item.rect).overlap(self.body());
            if !r.is_empty() {
                names.push(item.name(r));
            }
        }
        names.extend(self.foot().into_iter().map(|(_, _, name, area)| Named { area, name: name.into(), role: Role::Button }));
        names
    }
    fn pointer(&mut self, ptr: Pointer, _: Mods, cx: &mut Cx) {
        let at = match ptr {
            Pointer::Down(p, ..) | Pointer::Up(p, _) | Pointer::Move(p) => p,
            Pointer::Wheel(_, delta) => {
                self.scroll = (self.scroll - ROW * delta).clamp(0., self.limit());
                self.hover = None;
                self.pressed = None;
                cx.orders.repaint();
                return;
            }
            Pointer::Leave => {
                self.hover = None;
                self.pressed = None;
                cx.orders.repaint();
                return;
            }
        };
        let hit = self.hit(at);
        if hit.is_some() {
            cx.orders.cursor(if hit == Some(Act::Field) { Cursor::Text } else { Cursor::Hand });
        }
        if hit != self.hover {
            self.hover = hit.clone();
            cx.orders.repaint();
        }
        match ptr {
            Pointer::Down(_, Button::Left, _) => {
                self.dragged = None;
                self.pressed = hit.clone();
                self.focus = hit;
                self.by_keys = false;
                self.drag(at, cx);
                cx.orders.repaint();
            }
            Pointer::Move(_) if matches!(self.pressed, Some(Act::Brightness(_) | Act::Volume)) => self.drag(at, cx),
            Pointer::Up(_, Button::Left) => {
                self.drag(at, cx);
                let was = self.pressed.take();
                if hit == was
                    && !matches!(hit, Some(Act::Brightness(_) | Act::Volume))
                    && let Some(a) = hit
                {
                    self.activate(a, cx);
                }
                cx.orders.repaint();
            }
            _ => {}
        }
    }
    fn key(&mut self, key: Key, m: Mods, cx: &mut Cx) -> bool {
        if self.adjust(key, cx) {
            self.by_keys = true;
            return true;
        }
        if self.focus == Some(Act::Field) {
            match key {
                Key::Enter => {
                    if self.secret.composing().is_some() {
                        return false;
                    }
                    self.activate(if cx.state.links.challenge.is_some() { Act::Accept } else { Act::Connect }, cx);
                    return true;
                }
                Key::Letter('C' | 'X') if m.ctrl => return true,
                Key::Tab | Key::Up | Key::Down => {}
                _ => return false,
            }
        }
        self.by_keys = true;
        let mut order: Vec<_> = self.layout.items.iter().filter_map(|i| i.a.clone()).collect();
        order.extend(self.foot().map(|(act, _, _, _)| act));
        order.push(Act::Close);
        let index = order.iter().position(|a| Some(a) == self.focus.as_ref());
        let last = order.len() - 1;
        let next = match key {
            Key::Tab | Key::Down | Key::Up | Key::Left | Key::Right => {
                if matches!(key, Key::Up | Key::Left) || (key == Key::Tab && m.shift) {
                    index.filter(|n| *n > 0).map_or(last, |n| n - 1)
                } else {
                    index.filter(|n| *n < last).map_or(0, |n| n + 1)
                }
            }
            Key::Home => 0,
            Key::End => last - 1,
            Key::PageUp => index.unwrap_or(0).saturating_sub(6),
            Key::PageDown => (index.unwrap_or(0) + 6).min(last - 1),
            Key::Enter | Key::Space => {
                if let Some(n) = index {
                    self.activate(order[n].clone(), cx);
                }
                return true;
            }
            _ => return false,
        };
        self.focus = Some(order[next].clone());
        self.reveal();
        cx.orders.repaint();
        true
    }
}
