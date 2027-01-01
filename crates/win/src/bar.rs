//! The glass bar along the edge of the screen. The clock and load figures change in place.

use crate::apps;
use crate::menu::{Item as Entry, Menu};
use crate::panel::*;
use crate::parts::plain;
use crate::screens::{Screen, walls};
use crate::settings::ThemeChoice;
use crate::state::{App, Command, Hint, Look, Part, State, TrayIcon, What};
use crate::weather::CITIES;
use crate::words;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};
use trellis_words::Language;
use tsuta_shell::system::media::MediaWish;
use tsuta_shell::system::network::{Reach, Way};
use tsuta_shell::system::quiet::Quiet;
use tsuta_shell::system::tray::TrayWish;
use tsuta_ui::canvas::{Align, Canvas, Style, Weight};
use tsuta_ui::desk::{BAR_HEIGHT, BAR_RADIUS, bar_in};
use tsuta_ui::emblems::{Emblem, Tone};
use tsuta_ui::figures::{Figures, Number};
use tsuta_ui::geometry::{Color, Point, Rect};
use tsuta_ui::icons::Icon;
use tsuta_ui::layers::{Layer, Motion, Ring};
use tsuta_ui::motion::Curve;

/// Parts of the bar.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Piece {
    Weather,
    Song,
    PlayPause,
    Resume,
    Notes,
    Clips,
    Capture,
    Wall,
    /// Plays or pauses the sounds of the landscape.
    Scenery,
    /// Changes between light and dark.
    Theme,
    Start,
    /// By the key of the program.
    App(String),
    /// Programs there is no room for.
    Rest,
    Sharing,
    Processor,
    Memory,
    Graphics,
    /// The list of hidden and pinned icons.
    More,
    /// An icon of a program without a window, by its name in [State::tray].
    Tray(String),
    Desktop,
    Typing,
    Network,
    Bluetooth,
    Battery,
    Sound,
    Clock,
    Alerts,
}

struct Spot {
    piece: Piece,
    /// What reacts to the pointer.
    area: Rect,
    /// What is seen.
    body: Rect,
    /// Changes when it looks different.
    look: u64,
}

/// Before the first part and behind the last one.
const EDGE: f32 = 16.0;
const MIDDLE: f32 = BAR_HEIGHT / 2.0;
/// The plate under the pointer.
const PLATE: f32 = 28.0;
const PLATE_RADIUS: f32 = 7.0;
/// Between two groups on the left, and between those on the right.
const APART: f32 = 12.0;
const NEXT: f32 = 10.0;
/// Small signs, and from the middle of one to the next.
const SIGN: f32 = 15.5;
const PITCH: f32 = 29.0;
/// The icons of programs stand closer together, since there may be many of them.
const TRAY: f32 = 16.0;
const TRAY_PITCH: f32 = 22.0;
/// Programs. The steps between them shrink before one is left out.
const APP: f32 = 22.0;
const APP_TOP: f32 = 6.0;
const START_PITCH: f32 = 36.0;
const APP_PITCH: (f32, f32) = (26.0, 34.0);
/// They keep this far from both sides.
const FREE: f32 = 16.0;
/// Parts give way before fewer programs than this are seen.
const SEEN: usize = 10;
/// The line both rows of small text stand on.
const UPPER: f32 = 16.5;
const LOWER: f32 = 29.5;
/// The most that weather and song may take for their words.
const WEATHER: f32 = 64.0;
const TEMPERATURE: f32 = 40.0;
const TITLE: f32 = 108.0;
const COVER: f32 = 22.0;
const PLAY: f32 = 24.0;
const CLOCK: f32 = 68.0;
/// From one gauge to the next, with room for 100 %.
const GAUGE: f32 = 60.0;
const RING: Ring = Ring::new(7.25, 2.5, Color::rgb(0));
/// A gauge from here on is painted warm.
const FULL: f32 = 0.9;
/// The pointer rests so long before a preview comes, and is away so long before it goes.
const LINGER: Duration = Duration::from_millis(350);
const LEAVES: Duration = Duration::from_millis(250);
/// A window or a tray item can disappear and return in the same handoff.
/// Keep the existing hit targets until the new row survives this interval.
const ROW_WAIT: Duration = Duration::from_millis(150);
/// A program is moved, once the pointer went so far.
const DRAG: f32 = 6.0;
/// How often the bar can give something up to become narrower.
const LEAST: usize = 3;
/// One notch of the wheel.
const NOTCH: f32 = 0.02;

const GAUGES: [Piece; 3] = [Piece::Processor, Piece::Memory, Piece::Graphics];

/// What changes while nobody touches the bar. It lies above the painted picture, and Windows moves it, so that a new
/// minute or another load paints nothing.
struct Dials {
    small: Figures,
    large: Figures,
    gauges: Vec<Dial>,
    clock: Number,
}

struct Dial {
    ring: Layer,
    warm: bool,
    number: Number,
    /// The middle and how full the ring is.
    shown: Option<(Point, f32)>,
}

pub struct Bar {
    /// Only windows, clock and bell, for the other monitors.
    slim: bool,
    spots: Vec<Spot>,
    row_at: Option<Instant>,
    graphics_available: bool,
    melted: bool,
    pub(crate) buttons: apps::Buttons,
    hover: apps::Hover,
    /// Programs that did not fit.
    rest: Vec<String>,
    over: Option<Piece>,
    touch: Option<Layer>,
    dials: Option<Dials>,
    progress: Vec<(Piece, Layer)>,
    /// Where the touch lies and whether it is pressed.
    touched: Option<(Rect, bool)>,
    pressed: Option<(Piece, Button, u32)>,
    from: Point,
    moved: bool,
    /// When the preview should change to what is under the pointer.
    hint_at: Option<Instant>,
    /// Part of a notch that a touch pad has sent so far.
    turned: f32,
    watching: bool,
}

/// The leaf and its keyboard shortcuts open the same sheet.
pub fn start() -> Command {
    Command::Toggle(Screen::Sheet, Part::Usual)
}

impl Bar {
    pub fn new(slim: bool) -> Bar {
        Bar {
            slim,
            spots: Vec::new(),
            row_at: None,
            graphics_available: false,
            melted: false,
            buttons: apps::Buttons::default(),
            hover: apps::Hover::default(),
            rest: Vec::new(),
            over: None,
            touch: None,
            dials: None,
            progress: Vec::new(),
            touched: None,
            pressed: None,
            from: Point::default(),
            moved: false,
            hint_at: None,
            turned: 0.0,
            watching: false,
        }
    }

    pub fn spot(&self, piece: &Piece) -> Option<Rect> {
        self.spots.iter().find(|spot| spot.piece == *piece).map(|spot| spot.area)
    }

    /// App hit targets include uneven gaps. Keep their popups under the visible icons.
    fn anchor(&self, piece: &Piece) -> Option<Rect> {
        self.spots.iter().find(|spot| spot.piece == *piece).map(|spot| match piece {
            Piece::App(_) | Piece::Rest => spot.body,
            _ => spot.area,
        })
    }

    /// Every part with its place, for examples.
    pub fn pieces(&self) -> impl Iterator<Item = (&Piece, Rect)> {
        self.spots.iter().map(|spot| (&spot.piece, spot.area))
    }

    fn piece_at(&self, at: Point) -> Option<Piece> {
        self.spots.iter().find(|spot| spot.area.contains(at)).map(|spot| spot.piece.clone())
    }

    fn lay_out(&self, canvas: &mut Canvas, view: &View) -> (Vec<Spot>, Vec<String>) {
        let room = view.area;
        let apps = self.apps(view);
        let icons = if self.slim { Vec::new() } else { view.state.tray_pins() };
        // When it gets narrow, the parts that say the least go first.
        for less in 0.. {
            let mut parts = if self.slim { Vec::new() } else { left(canvas, view.state, less) };
            let begin = parts.last().map_or(room.x, |(_, body)| body.right()) + FREE;
            let lead = if self.slim { APP } else { APP + START_PITCH };
            let edge = |right: &[(Piece, Rect)]| right.first().map_or(room.right(), |(_, body)| body.x) - FREE;
            let mut right = self.right(canvas, view, less, &icons);
            // Keep every pin while there is room. On the narrowest layout
            // the rest are still reachable through the arrow.
            if less == LEAST && !self.slim {
                let needed = begin + lead + apps.len().min(SEEN).saturating_sub(1) as f32 * APP_PITCH.0;
                let missing = needed - edge(&right);
                if missing > 0.0 && !icons.is_empty() {
                    let keep = icons.len().saturating_sub((missing / TRAY_PITCH).ceil() as usize);
                    right = self.right(canvas, view, less, &icons[..keep]);
                }
            }
            let end = edge(&right);
            let half = (room.center().x - begin).min(end - room.center().x);
            let steps = apps.len().saturating_sub(1).max(1) as f32;
            let pitch = ((half * 2.0 - lead) / steps).floor().clamp(APP_PITCH.0, APP_PITCH.1);
            let fits = ((end - begin - lead) / pitch + 1.0).max(0.0) as usize;
            if less < LEAST && (fits < apps.len().min(SEEN) || end < begin + lead) {
                continue;
            }
            // One place is for the sign that opens the rest.
            let seen = if fits >= apps.len() { apps.len() } else { fits.saturating_sub(1) };
            let rest: Vec<String> = apps[seen..].iter().map(|app| app.key.clone()).collect();
            let shown = seen + usize::from(!rest.is_empty());
            let whole = if shown == 0 { APP } else { lead + pitch * (shown - 1) as f32 };
            let x = (room.center().x - whole / 2.0).round().min(end - whole).max(begin);
            let body = |x: f32| Rect::new(x, APP_TOP, APP, APP);
            parts.extend((!self.slim).then(|| (Piece::Start, body(x))));
            let apps = apps[..seen].iter().map(|app| Piece::App(app.key.clone()));
            let apps = apps.chain((!rest.is_empty()).then_some(Piece::Rest)).enumerate();
            parts.extend(apps.map(|(index, piece)| (piece, body(x + lead - APP + pitch * index as f32))));
            parts.extend(right);
            return (self.spots_of(parts, view), rest);
        }
        unreachable!("the narrowest bar is always taken")
    }

    /// Share small gaps between neighbours. Only the main bar has a control at the left edge.
    fn spots_of(&self, parts: Vec<(Piece, Rect)>, view: &View) -> Vec<Spot> {
        let bodies: Vec<Rect> = parts.iter().map(|(_, body)| *body).collect();
        let between = |one: Rect, other: Rect| ((other.x - one.right()) / 2.0).min(PLATE / 4.0);
        let spot = |(index, (piece, body)): (usize, (Piece, Rect))| {
            let left = body.x - view.area.x;
            let margin = if self.slim { left.min(PLATE / 4.0) } else { left };
            let before = index.checked_sub(1).map_or(margin, |before| between(bodies[before], body));
            let after = bodies.get(index + 1).map_or(view.area.right() - body.right(), |after| between(body, *after));
            let area = Rect::new(body.x - before, view.area.y, before + body.w + after, view.area.h);
            self.spot_of(piece, area, body, view)
        };
        parts.into_iter().enumerate().map(spot).collect()
    }

    /// From the end to the gauges, given from the left.
    fn right(&self, canvas: &mut Canvas, view: &View, less: usize, icons: &[&TrayIcon]) -> Vec<(Piece, Rect)> {
        let state = view.state;
        let around = |middle: f32, width: f32| Rect::new(middle - width / 2.0, 0.0, width, BAR_HEIGHT);
        let bell = view.area.right() - EDGE - SIGN / 2.0;
        let clock = Rect::new(bell - APART - 4.0 - CLOCK, 0.0, CLOCK, BAR_HEIGHT);
        let mut parts = vec![(Piece::Alerts, around(bell, SIGN)), (Piece::Clock, clock)];
        if self.slim {
            parts.reverse();
            return parts;
        }
        // The middle of the next sign.
        let mut x = clock.x - NEXT + 2.0 - SIGN / 2.0;
        parts.push((Piece::Sound, around(x, SIGN)));
        x -= PITCH;
        if state.power.as_ref().is_some_and(|power| power.battery.is_some()) {
            let words = 4.0 + canvas.width("100%", plain(10.5, state.dark));
            parts.push((Piece::Battery, Rect::new(x - SIGN / 2.0 - words, 0.0, SIGN + words, BAR_HEIGHT)));
            x -= PITCH + words;
        }
        if state.links.bluetooth.is_some() {
            parts.push((Piece::Bluetooth, around(x, SIGN)));
            x -= PITCH;
        }
        parts.push((Piece::Network, around(x, SIGN)));
        x -= PITCH;
        if let Some(typing) = typing(state) {
            parts.push((Piece::Typing, around(x, canvas.width(&typing, bold(12.5)).max(SIGN))));
            x -= PITCH;
        }
        if state.session.desktops.order.len() > 1 {
            parts.push((Piece::Desktop, around(x, 19.0)));
            x -= PITCH + 2.0;
        }
        x -= 4.0;
        for icon in icons.iter().rev() {
            parts.push((Piece::Tray(icon.id.clone()), around(x, TRAY)));
            x -= TRAY_PITCH;
        }
        if !icons.is_empty() {
            x -= 2.0;
        }
        // The group before begins a little behind the last sign.
        x += PITCH / 2.0;
        if state.hides_icons || !state.tray.is_empty() {
            parts.push((Piece::More, around(x - PITCH / 2.0, 13.0)));
            x -= PITCH;
        }
        x -= NEXT - 6.0;
        if state.settings.gauges && less < 1 {
            for piece in GAUGES.into_iter().rev().filter(|piece| gauge(piece, state).is_some()) {
                parts.push((piece, Rect::new(x - GAUGE + 8.0, 0.0, GAUGE - 10.0, BAR_HEIGHT)));
                x -= GAUGE;
            }
            x -= NEXT - 8.0;
        }
        if state.tidying.sharing {
            let width = 10.0 + 14.0 + 6.0 + canvas.width(words::sharing(), bold(12.0)) + 10.0;
            parts.push((Piece::Sharing, Rect::new(x - width, 0.0, width, BAR_HEIGHT)));
        }
        parts.reverse();
        parts
    }

    /// The programs of this bar.
    fn apps<'a>(&self, view: &View<'a>) -> Vec<&'a App> {
        let here = |app: &&App| !self.slim || app.windows.iter().any(|window| window.monitor == view.room.monitor);
        view.state.apps.iter().filter(here).collect()
    }

    fn spot_of(&self, piece: Piece, area: Rect, body: Rect, view: &View) -> Spot {
        let state = view.state;
        let mut look = DefaultHasher::new();
        let hash = &mut look;
        [body.x, body.w].map(f32::to_bits).hash(hash);
        match &piece {
            Piece::Weather => {
                weather_words(state).hash(hash);
                state.weather.as_ref().map(|weather| weather.now.sky.icon() as usize).hash(hash);
                self.is_lit(&piece, state).hash(hash);
            }
            Piece::Song => {
                let song = state.song.as_ref();
                song.map(|song| (&song.title, song.cover.as_ref().map(address))).hash(hash);
            }
            Piece::PlayPause => state.song.as_ref().map(|song| song.playing).hash(hash),
            Piece::Scenery => state.scenery.playing.hash(hash),
            Piece::App(key) => {
                if let Some(app) = state.app(key) {
                    (app.icon.as_ref().map(address), app.windows.len().min(1), app.is_active(), app.wants_attention()).hash(hash);
                }
            }
            Piece::Processor | Piece::Memory | Piece::Graphics => {
                (gauge(&piece, state).map(|gauge| gauge.name), self.is_lit(&piece, state)).hash(hash);
            }
            Piece::Typing => typing(state).hash(hash),
            Piece::Desktop => state.session.desktops.current.hash(hash),
            Piece::Network => (network(state) as usize, self.is_lit(&piece, state)).hash(hash),
            Piece::Bluetooth => (state.links.bluetooth, state.links.connected(), self.is_lit(&piece, state)).hash(hash),
            Piece::Battery => {
                let battery = state.power.as_ref().and_then(|power| power.battery.as_ref());
                battery.map(|battery| (battery.percent, battery.charging)).hash(hash);
            }
            Piece::Tray(id) => {
                tray(state, id).map(|icon| (address_of(&icon.look), icon.plain, icon.calls, icon.initial())).hash(hash);
            }
            Piece::More => (state.hidden_icons_call(), self.is_lit(&piece, state)).hash(hash),
            Piece::Sound => (state.sounds.muted, self.is_lit(&piece, state)).hash(hash),
            Piece::Clock => {
                let clock = Clock::of(state);
                (clock.before, clock.figures.len(), clock.after, clock.day, self.is_lit(&piece, state)).hash(hash);
            }
            Piece::Alerts => {
                (is_quiet(state), new_alerts(state), fresh_version(state), self.is_lit(&piece, state)).hash(hash);
            }
            _ => self.is_lit(&piece, state).hash(hash),
        }
        Spot { piece, area, body, look: look.finish() }
    }

    /// The ground of a part that is lit or touched.
    fn plate(spot: &Spot) -> Rect {
        let beside = match spot.piece {
            Piece::App(_) | Piece::Start | Piece::Rest => 3.0,
            Piece::Clock | Piece::PlayPause | Piece::Scenery => 0.0,
            Piece::Tray(_) => (TRAY_PITCH - TRAY) / 2.0,
            Piece::Processor | Piece::Memory | Piece::Graphics => 4.0,
            _ => 6.0,
        };
        Rect::new(spot.body.x - beside, MIDDLE - PLATE / 2.0, spot.body.w + beside * 2.0, PLATE)
    }

    /// Everything a part may cover.
    fn whole(spot: &Spot) -> Rect {
        around(spot.area, Self::plate(spot).inset(-2.0, 0.0))
    }

    /// Lays the touch over the part under the pointer. It is a layer, so pointing at the bar paints nothing.
    fn touch(&mut self, cx: &mut Cx) {
        let over = self.over.as_ref().filter(|piece| **piece != Piece::Sharing);
        let spot = over.and_then(|over| self.spots.iter().find(|spot| spot.piece == *over));
        let pressed = over.is_some_and(|over| self.pressed.as_ref().is_some_and(|(pressed, ..)| pressed == over));
        let wanted = spot.map(|spot| (Self::plate(spot), pressed));
        let Some(touch) = self.touch.as_ref().filter(|_| wanted != self.touched) else { return };
        if let Some((area, pressed)) = wanted {
            if self.touched.is_none_or(|(known, _)| known != area) {
                touch.move_to(Point { x: area.x, y: area.y }, Motion::AT_ONCE);
                touch.size_to(area.w, area.h, Motion::AT_ONCE);
            }
            let strength = if pressed { 1.0 } else { cx.desk.fill.a / cx.desk.fill_strong.a };
            touch.fade_to(strength, Motion::AT_ONCE);
        } else {
            touch.fade_to(0.0, Motion::new(120, Curve::EVEN));
        }
        self.touched = wanted;
    }

    /// Whether the screen behind a part is open.
    fn is_lit(&self, piece: &Piece, state: &State) -> bool {
        match piece {
            Piece::Resume => state.is_open(Screen::Resume),
            Piece::Alerts => state.is_open(Screen::Alerts),
            Piece::Network | Piece::Bluetooth => state.is_open(Screen::Connections),
            Piece::Processor | Piece::Memory | Piece::Graphics => state.is_open(Screen::Load),
            Piece::Sound => state.is_open(Screen::Menu) && state.menu.is_outputs(),
            Piece::Wall => state.is_open(Screen::Walls),
            Piece::Start => state.is_open(Screen::Sheet),
            _ => false,
        }
    }

    /// Lays out again and asks to paint what looks different now.
    fn settle(&mut self, cx: &mut Cx, live: bool) {
        let view = cx.view;
        let (spots, rest) = self.lay_out(cx.canvas, &view);
        let same_row = self.spots.len() == spots.len() && self.spots.iter().zip(&spots).all(|(a, b)| a.piece == b.piece);
        if live && !same_row && !self.spots.is_empty() {
            // Do not restart this clock on unrelated updates, or a stream
            // of events could keep an actual new window off the bar.
            let due = *self.row_at.get_or_insert(view.now + ROW_WAIT);
            if view.now < due {
                cx.orders.wake_at(due);
                return;
            }
        }
        self.row_at = None;
        if !same_row || self.spots.iter().zip(&spots).any(|(a, b)| a.area != b.area) {
            self.buttons.set(spots.iter().map(|spot| (&spot.piece, spot.area)), view.scale);
        }
        if !self.slim && view.state.settings.instead {
            let picture = |spot: &Spot| match &spot.piece {
                Piece::Tray(id) => Some((id.clone(), spot.body.centered(16.0, 16.0).moved(view.room.bar.x, view.room.bar.y))),
                _ => None,
            };
            let pinned = |spot: &&Spot| matches!(spot.piece, Piece::Tray(_));
            fn placement(spot: &Spot) -> (&Piece, Rect) {
                (&spot.piece, spot.body)
            }
            if self.spots.is_empty()
                || spots.iter().filter(pinned).map(placement).ne(self.spots.iter().filter(pinned).map(placement))
            {
                cx.send(Command::TrayPlaces(spots.iter().filter_map(picture).collect()));
            }
        }
        if same_row {
            for (old, new) in self.spots.iter().zip(&spots) {
                if old.look != new.look {
                    cx.orders.repaint_area(around(Self::whole(old), Self::whole(new)));
                }
            }
        } else {
            let differs =
                |one: &Spot, others: &[Spot]| !others.iter().any(|other| other.piece == one.piece && other.look == one.look);
            for area in spots.iter().filter(|spot| differs(spot, &self.spots)).map(Self::whole) {
                cx.orders.repaint_area(area);
            }
            for area in self.spots.iter().filter(|spot| differs(spot, &spots)).map(Self::whole) {
                cx.orders.repaint_area(area);
            }
        }
        (self.spots, self.rest) = (spots, rest);
        self.graphics_available = cx.state.graphics_available;
        self.touch(cx);
        self.turn_gauges(cx);
        self.turn_clock(cx);
        self.progress(cx);
    }

    /// One ring per visible program. Our work, and work whose program is hidden, belongs on Start.
    fn progress(&mut self, cx: &mut Cx) {
        let mut next = Vec::new();
        for spot in &self.spots {
            if !matches!(spot.piece, Piece::App(_) | Piece::Start) {
                continue;
            }
            let mut part = None;
            for running in &cx.state.moments.works {
                let piece = work_piece(cx.state, &self.spots, running);
                if piece == spot.piece {
                    let value = running.fraction().unwrap_or(0.18).max(0.01);
                    part = Some(part.map_or(value, |known: f32| known.min(value)));
                }
            }
            let Some(part) = part else { continue };
            let ring = if let Some(i) = self.progress.iter().position(|(piece, _)| *piece == spot.piece) {
                self.progress.swap_remove(i).1
            } else {
                // The dash is painted into the bar. Only its handover to or from a ring needs paint.
                cx.orders.repaint_area(Self::whole(spot));
                let ring = cx.stage.ring(Ring::new(12.0, 1.8, cx.desk.accent));
                cx.stage.above.add(&ring);
                ring
            };
            ring.move_to(spot.body.center(), Motion::AT_ONCE);
            ring.part_to(part, Motion::new(150, Curve::EVEN));
            next.push((spot.piece.clone(), ring));
        }
        for (piece, old) in self.progress.drain(..) {
            if let Some(spot) = self.spots.iter().find(|spot| spot.piece == piece) {
                cx.orders.repaint_area(Self::whole(spot));
            }
            cx.stage.above.remove(&old);
        }
        self.progress = next;
    }

    fn turn_gauges(&mut self, cx: &mut Cx) {
        let Some(dials) = self.dials.as_mut() else { return };
        let body = |piece: &Piece| self.spots.iter().find(|spot| spot.piece == *piece).map(|spot| spot.body);
        // While somebody watches, the numbers come every second and the rings glide.
        let motion = if self.watching { Motion::new(400, Curve::EVEN) } else { Motion::AT_ONCE };
        for (dial, piece) in dials.gauges.iter_mut().zip(&GAUGES) {
            let (Some(body), Some(gauge)) = (body(piece), gauge(piece, cx.state)) else {
                if dial.shown.take().is_some() {
                    dial.ring.fade_to(0.0, Motion::AT_ONCE);
                    dial.number.hide();
                }
                continue;
            };
            let warm = gauge.part >= FULL;
            if warm != dial.warm {
                cx.stage.above.remove(&dial.ring);
                dial.ring = cx.stage.ring(Ring { color: if warm { cx.desk.warm } else { cx.desk.accent }, ..RING });
                cx.stage.above.add(&dial.ring);
                (dial.warm, dial.shown) = (warm, None);
            }
            let middle = Point { x: body.x + 8.5, y: MIDDLE };
            if dial.shown.is_none_or(|(known, _)| known != middle) {
                dial.ring.move_to(middle, Motion::AT_ONCE);
            }
            if dial.shown.is_none_or(|(_, known)| known != gauge.part) {
                dial.ring.part_to(gauge.part, motion);
                // Its round ends would leave a dot.
                dial.ring.fade_to(if gauge.part > 0.0 { 1.0 } else { 0.0 }, Motion::AT_ONCE);
            }
            dial.shown = Some((middle, gauge.part));
            let place = on(LOWER, body.x + 22.0, 0.0, VALUE);
            dials.small.show(cx.stage, &mut dial.number, &gauge.number, Point { x: place.x, y: place.y });
        }
    }

    fn turn_clock(&mut self, cx: &mut Cx) {
        let Some(dials) = self.dials.as_mut() else { return };
        match self.spots.iter().find(|spot| spot.piece == Piece::Clock).map(|spot| spot.body) {
            Some(body) => {
                let clock = Clock::of(cx.state);
                let x = clock.begin(cx.canvas, body) + cx.canvas.width(&clock.before, bold(12.0));
                let place = on(UPPER, x, 0.0, bold(12.0));
                dials.large.show(cx.stage, &mut dials.clock, &clock.figures, Point { x: place.x, y: place.y });
            }
            None => dials.clock.hide(),
        }
    }

    fn minute(&mut self, cx: &mut Cx) {
        if let Some(index) = self.spots.iter().position(|spot| spot.piece == Piece::Clock) {
            let spot = &self.spots[index];
            let next = self.spot_of(Piece::Clock, spot.area, spot.body, &cx.view);
            if next.look != spot.look {
                cx.orders.repaint_area(Self::whole(spot));
                self.spots[index] = next;
            }
        }
        self.turn_clock(cx);
    }

    fn point_to(&mut self, piece: Option<Piece>, cx: &mut Cx) {
        if self.over == piece {
            return;
        }
        if let Some(Piece::Tray(id)) = &self.over {
            cx.send(Command::Tray(TrayWish::Leave(id.clone())));
        }
        if let Some(Piece::Tray(id)) = &piece {
            cx.send(Command::Tray(TrayWish::Hover(id.clone())));
        }
        self.over = piece;
        let gauges = matches!(self.over, Some(Piece::Processor | Piece::Memory | Piece::Graphics));
        if gauges != self.watching {
            self.watching = gauges;
            cx.send(Command::WatchLoad(gauges));
        }
        let wait = match self.over.as_ref().and_then(|piece| self.hint(piece, cx.state)) {
            // The next preview comes at once while one is there.
            Some(_) if cx.state.hint.is_some() => Duration::ZERO,
            Some(_) => LINGER,
            None => LEAVES,
        };
        self.hint_at = Some(cx.now + wait);
        cx.wake_in(wait);
        self.touch(cx);
    }

    fn hint(&self, piece: &Piece, state: &State) -> Option<Hint> {
        let words = match piece {
            Piece::App(key) => return Some(Hint::App(key.clone())),
            Piece::Start => format!("{}  Alt+Space", words::start()),
            Piece::Weather => return None,
            Piece::Song => {
                let song = state.song.as_ref()?;
                if song.artist.is_empty() { song.title.clone() } else { format!("{}  {}", song.title, song.artist) }
            }
            Piece::More => words::hidden_icons().to_owned(),
            Piece::Network if !state.network.name.is_empty() => state.network.name.clone(),
            Piece::Sound => match state.sounds.output_name() {
                Some(name) => format!("{name}  ·  {}", words::volume(state.sounds.volume, state.sounds.muted)),
                None => state.sounds.output_label(),
            },
            Piece::Resume | Piece::Sharing | Piece::Clock | Piece::Typing | Piece::Rest => return None,
            Piece::Processor | Piece::Memory | Piece::Graphics => {
                words::either("실행 중인 프로그램", "Running programs").to_owned()
            }
            other => self.name(other, state),
        };
        Some(Hint::Words(words))
    }

    fn click(&mut self, piece: &Piece, button: Button, clicks: u32, mods: Mods, cx: &mut Cx) {
        if matches!(piece, Piece::Tray(id) if tray(cx.state, id).is_none()) {
            return;
        }
        if let Some(area) = self.anchor(piece) {
            cx.orders.from(area);
        }
        self.hint_at = None;
        let sheet = |part| Command::Toggle(Screen::Sheet, part);
        let command = match (piece, button) {
            (Piece::App(key), _) => {
                let Some(app) = cx.state.app(key) else { return };
                match button {
                    Button::Left if mods.shift && mods.ctrl => Command::App(apps::Wish::Administrator(key.clone())),
                    Button::Left if mods.shift => Command::NewWindow(key.clone()),
                    Button::Left => press_app(app),
                    Button::Middle => Command::NewWindow(key.clone()),
                    Button::Right => Command::Menu(apps::menu(app)),
                }
            }
            (Piece::Alerts, Button::Right) => Command::AlertSettings,
            (Piece::Capture, Button::Right) => Command::Menu(apps::capture_menu()),
            (Piece::Desktop, _) => Command::Menu(crate::session::desktop_menu(&cx.state.session.desktops)),
            (Piece::Bluetooth, Button::Right) => Command::BluetoothSettings,
            (Piece::Network, Button::Right) => Command::NetworkSettings,
            (Piece::Sound, Button::Right) => Command::Mute(!cx.state.sounds.muted),
            (Piece::Scenery, Button::Right) => Command::Toggle(Screen::Sound, Part::Usual),
            (Piece::Theme, Button::Right) => Command::Menu(Menu { items: theme_choices(cx.state) }),
            (Piece::Tray(id), Button::Left | Button::Right) if tray(cx.state, id).is_some_and(TrayIcon::ejects) => {
                Command::Menu(crate::drives::menu())
            }
            (Piece::Tray(id), Button::Left) if clicks == 2 => Command::Tray(TrayWish::Double(id.clone())),
            (Piece::Tray(id), Button::Left) => Command::Tray(TrayWish::Press(id.clone())),
            (Piece::Tray(id), Button::Right) => Command::Tray(TrayWish::Menu(id.clone())),
            (_, Button::Right) => Command::Menu(own_menu(cx.state)),
            (_, Button::Middle) => return,
            (Piece::Weather, _) if cx.state.settings.city.is_none() => Command::Menu(city_menu(cx.state)),
            (Piece::Weather, _) => sheet(Part::Weather),
            (Piece::Song, _) => sheet(Part::Music),
            (Piece::PlayPause, _) => Command::Media(MediaWish::PlayPause),
            (Piece::Resume, _) => Command::Toggle(Screen::Resume, Part::Desks),
            (Piece::Notes, _) => sheet(Part::Notes),
            (Piece::Clips, _) => sheet(Part::Clips),
            (Piece::Capture, _) => Command::Capture,
            (Piece::Wall, _) => Command::Toggle(Screen::Walls, Part::Usual),
            (Piece::Scenery, _) => Command::PlayScenery(!cx.state.scenery.playing),
            (Piece::Theme, _) => Command::Theme(if cx.state.dark { ThemeChoice::Light } else { ThemeChoice::Dark }),
            (Piece::Start, _) => start(),
            (Piece::Rest, _) => Command::Menu(self.rest_menu(cx.state)),
            (Piece::Sharing, _) => Command::Share(false),
            (Piece::More, _) => Command::Toggle(Screen::Tray, Part::Usual),
            (Piece::Network, _) => Command::Toggle(Screen::Connections, Part::Usual),
            (Piece::Bluetooth, _) => Command::Toggle(Screen::Connections, Part::Bluetooth),
            (Piece::Sound, _) => Command::Menu(cx.state.sounds.outputs_menu()),
            (Piece::Clock, _) => sheet(Part::Calendar),
            (Piece::Alerts, _) => Command::Alerts,
            (Piece::Processor, _) => Command::Toggle(Screen::Load, Part::Processor),
            (Piece::Memory, _) => Command::Toggle(Screen::Load, Part::Memory),
            (Piece::Graphics, _) => Command::Toggle(Screen::Load, Part::Graphics),
            (Piece::Typing | Piece::Battery, _) => return,
        };
        cx.send(Command::Hint(None));
        cx.send(command);
    }

    /// While a pinned program is dragged, it changes places with the one under the pointer.
    fn drag(&mut self, at: Point, cx: &mut Cx) {
        let Some((Piece::App(key), Button::Left, _)) = &self.pressed else { return };
        self.moved |= (at.x - self.from.x).abs() > DRAG;
        let Some(Piece::App(other)) = self.piece_at(at).filter(|_| self.moved) else { return };
        let pin = |key: &str| cx.state.app(key).and_then(|app| app.pin);
        if let (Some(from), Some(to)) = (pin(key), pin(&other))
            && from != to
        {
            cx.send(Command::MovePin { from, to });
        }
    }

    fn rest_menu(&self, state: &State) -> Menu {
        let apps = self.rest.iter().filter_map(|key| state.app(key));
        Menu { items: apps.map(|app| Entry::new(&*app.name, None, press_app(app)).ticked(app.is_active())).collect() }
    }

    fn name(&self, piece: &Piece, state: &State) -> String {
        let plain = match piece {
            Piece::Weather => {
                let (degrees, name) = weather_words(state);
                return degrees.map_or(name.clone(), |degrees| format!("{degrees} {name}"));
            }
            Piece::Song => return state.song.as_ref().map_or(String::new(), |song| song.title.clone()),
            Piece::Scenery => return words::play_or_pause(&state.scenery.name(), state.scenery.playing),
            Piece::App(key) => return state.app(key).map_or(String::new(), |app| app.name.clone()),
            Piece::Processor | Piece::Memory | Piece::Graphics => {
                return gauge(piece, state).map_or(String::new(), |gauge| format!("{} {}", gauge.name, gauge.number));
            }
            Piece::Clock => {
                return format!("{} {}  {}", words::clock(state.now.minute), words::day_short(state.now.date), words::calendar());
            }
            Piece::Battery => {
                let battery = state.power.as_ref().and_then(|power| power.battery.as_ref());
                return format!("{} {}%", words::battery(), battery.map_or(0, |battery| battery.percent));
            }
            Piece::PlayPause if state.song.as_ref().is_some_and(|song| song.playing) => words::pause(),
            Piece::PlayPause => words::play(),
            Piece::Resume => words::resume(),
            Piece::Notes => words::notes(),
            Piece::Clips => words::clipboard(),
            Piece::Capture => words::capture(),
            Piece::Wall => words::change_wallpaper(),
            Piece::Theme if state.dark => words::to_light(),
            Piece::Theme => words::to_dark(),
            Piece::Start => words::start(),
            Piece::Desktop => {
                let desktops = &state.session.desktops;
                return crate::session::name(desktops, desktops.current.unwrap_or_default());
            }
            Piece::Tray(id) => return tray(state, id).map_or(String::new(), |icon| icon.name.clone()),
            Piece::Rest => words::menu(),
            Piece::More => words::hidden_icons(),
            Piece::Sharing => words::sharing(),
            Piece::Typing => words::typing(),
            Piece::Network => words::network(),
            Piece::Bluetooth => {
                let status = if state.links.connected() {
                    words::either("연결됨", "Connected")
                } else if state.links.bluetooth == Some(true) {
                    words::either("켜짐", "On")
                } else {
                    words::either("꺼짐", "Off")
                };
                return format!("Bluetooth  {status}");
            }
            Piece::Sound => return state.sounds.output_label(),
            Piece::Alerts => {
                let alerts = if new_alerts(state) { words::either("새 알림", "New notifications") } else { words::alerts() };
                let version = fresh_version(state).map(|version| format!(" · {}", words::version_new(version)));
                return format!("{alerts}{}", version.unwrap_or_default());
            }
        };
        plain.to_owned()
    }

    fn paint_spot(&self, canvas: &mut Canvas, spot: &Spot, view: &View) {
        let (state, desk, body) = (view.state, view.desk, spot.body);
        if self.is_lit(&spot.piece, state) {
            canvas.round(Self::plate(spot), PLATE_RADIUS, desk.theme.open);
        }
        // Words in one line that begin here and end with the part.
        let line = |x: f32| Rect::new(x, 0.0, body.right() - x + 3.0, BAR_HEIGHT);
        let first = body.x + SIGN / 2.0;
        match &spot.piece {
            Piece::Weather => {
                let icon = state.weather.as_ref().map_or(Icon::Sunny, |weather| weather.now.sky.icon());
                sign(canvas, icon, body.x + 9.0, 18.0, desk.ink);
                let x = body.x + 24.0;
                let (degrees, name) = weather_words(state);
                let Some(degrees) = degrees else {
                    canvas.text(&name, line(x), bold(12.0), desk.ink);
                    return;
                };
                let small = plain(10.0, state.dark);
                canvas.text(&degrees, on(UPPER, x, TEMPERATURE, bold(11.5)), bold(11.5), desk.ink);
                canvas.text(&name, on(LOWER, x, body.right() - x + 3.0, small), small, desk.ink_soft);
            }
            Piece::Song => {
                let Some(song) = &state.song else { return };
                let cover = Rect::new(body.x, MIDDLE - COVER / 2.0, COVER, COVER);
                match &song.cover {
                    Some(picture) => canvas.picture(picture, cover, 5.0, 1.0),
                    None => {
                        canvas.round(cover, 5.0, desk.fill_strong);
                        sign(canvas, Icon::Note, cover.center().x, 14.0, desk.ink);
                    }
                }
                if body.w > COVER {
                    canvas.text(&song.title, line(cover.right() + 6.0), bold(12.0), desk.ink);
                }
            }
            Piece::PlayPause => {
                let playing = state.song.as_ref().is_some_and(|song| song.playing);
                sign(canvas, if playing { Icon::Pause } else { Icon::PlayFull }, body.center().x, 14.0, desk.ink);
            }
            Piece::Resume => {
                sign(canvas, Icon::Flow, first, SIGN, desk.ink);
                if body.w > SIGN {
                    canvas.text(words::resume(), line(body.x + SIGN + 5.0), bold(12.0), desk.ink);
                }
            }
            Piece::Notes => sign(canvas, Icon::Edit, first, SIGN, desk.ink),
            Piece::Clips => sign(canvas, Icon::Clipboard, first, SIGN, desk.ink),
            Piece::Capture => sign(canvas, Icon::Capture, first, SIGN, desk.ink),
            Piece::Wall => sign(canvas, Icon::Picture, first, SIGN, desk.ink),
            Piece::Theme => sign(canvas, Icon::Theme, first, SIGN, desk.ink),
            Piece::Scenery => {
                let icon = if state.scenery.playing { Icon::Pause } else { Icon::PlayFull };
                sign(canvas, icon, body.center().x, 14.0, desk.ink);
            }
            Piece::Start => canvas.emblem(if state.dark { Emblem::MarkDusk } else { Emblem::Mark }, body, 1.0),
            Piece::App(key) => {
                let Some(app) = state.app(key) else { return };
                if app.is_trellis() {
                    canvas.emblem(Emblem::Folder(Tone::Jade), body, 1.0);
                } else if let Some(icon) = &app.icon {
                    canvas.app_icon(icon, body);
                } else {
                    canvas.round(body, 6.0, desk.fill_strong);
                    let first = app.name.chars().next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
                    canvas.text(&first, body, bold(12.0).aligned(Align::Center), desk.ink_soft);
                }
                let calls = app.wants_attention();
                if (calls || !app.windows.is_empty()) && !self.progress.iter().any(|(piece, _)| *piece == spot.piece) {
                    let width = if calls || app.is_active() { 12.0 } else { 5.0 };
                    let mark = Rect::new(body.center().x - width / 2.0, 31.0, width, 2.5);
                    canvas.round(mark, 1.25, if calls { desk.warm } else { desk.accent });
                }
            }
            Piece::Rest => {
                let icon = if view.room.at_bottom { Icon::Up } else { Icon::Down };
                sign(canvas, icon, body.center().x, SIGN, desk.ink_soft);
            }
            Piece::Sharing => {
                canvas.round(Rect::new(body.x, MIDDLE - 13.0, body.w, 26.0), PLATE_RADIUS, desk.chosen);
                sign(canvas, Icon::Computer, body.x + 17.0, 14.0, desk.chosen_ink);
                canvas.text(words::sharing(), line(body.x + 30.0), bold(12.0), desk.chosen_ink);
            }
            Piece::Processor | Piece::Memory | Piece::Graphics => {
                // The rest of it moves, see [Dials].
                let Some(gauge) = gauge(&spot.piece, state) else { return };
                let track = desk.ink.alpha(if state.dark { 0.17 } else { 0.13 });
                canvas.ring(Point { x: body.x + 8.5, y: MIDDLE }, RING.radius, RING.width, 0.0, track, desk.accent);
                let name = plain(9.0, state.dark);
                canvas.text(gauge.name, on(UPPER - 0.9, body.x + 22.0, 34.0, name), name, desk.ink_soft);
            }
            Piece::More => {
                let icon = if view.room.at_bottom { Icon::Up } else { Icon::Down };
                sign(canvas, icon, body.center().x, 13.0, desk.ink_soft);
                if state.hidden_icons_call() {
                    canvas.circle(Point { x: body.center().x + 5.5, y: MIDDLE - 5.5 }, 2.25, desk.accent);
                }
            }
            Piece::Tray(id) => {
                if let Some(icon) = tray(state, id) {
                    icon.draw(canvas, body.centered(TRAY, TRAY), view);
                }
            }
            Piece::Typing => {
                let words = typing(state).unwrap_or_default();
                canvas.text(&words, body.inset(-3.0, 0.0), bold(12.5).aligned(Align::Center), desk.ink);
            }
            Piece::Desktop => {
                let number = (state.session.desktops.current.unwrap_or_default() + 1).to_string();
                let area = body.centered(19.0, 15.5);
                canvas.outline(area, 3.5, 1.25, desk.ink_soft);
                let size = if number.len() > 2 { 8.0 } else { 10.5 };
                canvas.text(&number, area, bold(size).aligned(Align::Center), desk.ink);
            }
            Piece::Network => sign(canvas, network(state), first, SIGN, desk.ink),
            Piece::Bluetooth => {
                let on = state.links.bluetooth == Some(true);
                sign(canvas, Icon::Bluetooth, first, SIGN, if on { desk.ink } else { desk.ink_faint });
                if state.links.connected() {
                    canvas.circle(Point { x: first + 7., y: MIDDLE }, 2., desk.accent);
                } else if !on {
                    canvas.line(
                        Point { x: first - 7., y: MIDDLE - 7. },
                        Point { x: first + 7., y: MIDDLE + 7. },
                        1.3,
                        desk.ink_soft,
                    );
                }
            }
            Piece::Battery => {
                let Some(battery) = state.power.as_ref().and_then(|power| power.battery.as_ref()) else { return };
                let low = battery.percent <= 15 && !battery.charging;
                sign(canvas, Icon::Battery, first, SIGN, if low { desk.warm } else { desk.ink });
                let words = format!("{}%", battery.percent);
                canvas.text(&words, line(body.x + SIGN + 4.0), plain(10.5, state.dark), desk.ink_soft);
            }
            Piece::Sound => {
                let icon = if state.sounds.muted { Icon::SpeakerOff } else { Icon::Speaker };
                sign(canvas, icon, first, SIGN, desk.ink);
            }
            Piece::Clock => {
                let clock = Clock::of(state);
                let (x, large, small) = (clock.begin(canvas, body), bold(12.0), plain(10.5, state.dark));
                let after = x + canvas.width(&clock.before, large) + canvas.width(&clock.figures, large);
                canvas.text(&clock.before, on(UPPER, x, CLOCK, large), large, desk.ink);
                canvas.text(&clock.after, on(UPPER, after, CLOCK, large), large, desk.ink);
                canvas.text(
                    &clock.day,
                    on(LOWER, body.x, body.w, small.aligned(Align::Center)),
                    small.aligned(Align::Center),
                    desk.ink_soft,
                );
            }
            Piece::Alerts => {
                sign(canvas, if is_quiet(state) { Icon::BellOff } else { Icon::Bell }, first, SIGN, desk.ink);
                if new_alerts(state) {
                    canvas.round(Rect::new(first + 4., MIDDLE - 10., 6., 6.), 3., desk.accent);
                }
                if fresh_version(state).is_some() {
                    let area = Rect::new(first + 2., MIDDLE + 0.5, 9., 9.);
                    canvas.circle(area.center(), 5., desk.accent);
                    canvas.icon(Icon::Up, area.centered(8., 8.), 1.4, desk.ground);
                }
            }
        }
    }
}

fn work_piece(state: &State, spots: &[Spot], run: &crate::moments::Running) -> Piece {
    if let crate::moments::Id::Trellis(_) = run.id {
        let window = run.work.window as isize;
        let target = state
            .apps
            .iter()
            .find(|app| app.windows.iter().any(|w| w.id.0 == window))
            .or_else(|| state.apps.iter().find(|app| app.is_trellis()));
        if let Some(app) = target
            && let Some(spot) = spots.iter().find(|s| matches!(&s.piece,Piece::App(key) if *key==app.key))
        {
            return spot.piece.clone();
        }
    }
    Piece::Start
}

impl Panel for Bar {
    fn shortcut(&mut self, action: tsuta_shell::WinKey, cx: &mut Cx) -> bool {
        use tsuta_shell::WinKey;
        let (index, button) = match action {
            WinKey::Program(i) => (i, Button::Left),
            WinKey::NewWindow(i) => (i, Button::Middle),
            WinKey::Menu(i) => (i, Button::Right),
            _ => return false,
        };
        let Some(app) = self.apps(&cx.view).get(index).copied() else { return false };
        let piece = Piece::App(app.key.clone());
        if self.spot(&piece).is_none()
            && let Some(area) = self.anchor(&Piece::Rest)
        {
            cx.orders.from(area);
        }
        self.click(&piece, button, 1, Mods::default(), cx);
        true
    }

    fn place(&mut self, room: &Room, _: &State, _: &mut Canvas) -> Rect {
        room.bar
    }

    fn manners(&self) -> Manners {
        Manners::QUIET
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        if view.state.melts(view.room.monitor) {
            return Backdrop::None;
        }
        Backdrop::Rounds(vec![(bar_in(view.area), BAR_RADIUS)])
    }

    fn layers(&mut self, cx: &mut Cx) {
        self.spots.clear();
        self.progress.clear();
        let touch = cx.stage.plate(PLATE, PLATE, PLATE_RADIUS, cx.desk.fill_strong);
        touch.fade_to(0.0, Motion::AT_ONCE);
        cx.stage.above.add(&touch);
        (self.touch, self.touched) = (Some(touch), None);
        let (stage, desk) = (cx.stage, cx.desk);
        let small = Figures::new(stage, cx.canvas, VALUE, desk.ink);
        let large = Figures::new(stage, cx.canvas, bold(12.0), desk.ink);
        let dial = |_: &Piece| {
            let (ring, number) = (stage.ring(Ring { color: desk.accent, ..RING }), small.number(stage));
            ring.fade_to(0.0, Motion::AT_ONCE);
            stage.above.add(&ring);
            stage.above.add(number.layer());
            Dial { ring, warm: false, number, shown: None }
        };
        let gauges = if self.slim { Vec::new() } else { GAUGES.iter().map(dial).collect() };
        let clock = large.number(stage);
        stage.above.add(clock.layer());
        self.dials = Some(Dials { small, large, gauges, clock });
        self.melted = cx.state.melts(cx.room.monitor);
        self.settle(cx, false);
        cx.orders.repaint();
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        match what {
            What::Moments => self.progress(cx),
            // Only a card arriving or leaving can alter the row. Never bypass
            // the grace period for a pending change to the buttons.
            What::Load if self.row_at.is_none() && self.graphics_available == cx.state.graphics_available => self.turn_gauges(cx),
            What::Clock if self.row_at.is_none() => self.minute(cx),
            What::Settings => {
                self.settle(cx, false);
                cx.orders.repaint();
            }
            What::Screens => {
                let melted = cx.state.melts(cx.room.monitor);
                if melted != self.melted {
                    self.melted = melted;
                    cx.orders.repaint();
                }
                self.settle(cx, true);
            }
            What::Clock
            | What::VirtualDesktops
            | What::Windows
            | What::Icons
            | What::Song
            | What::Sounds
            | What::Network
            | What::Power
            | What::Input
            | What::Load
            | What::Tray
            | What::Alerts
            | What::Updates
            | What::Quiet
            | What::Weather
            | What::Scenery
            | What::Tidying => self.settle(cx, true),
            _ => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, area: Rect, view: &View) {
        if !view.state.melts(view.room.monitor) {
            canvas.bar_ground(view.area, view.desk, view.state.ground);
        }
        if self.spots.is_empty() {
            (self.spots, self.rest) = self.lay_out(canvas, view);
        }
        for spot in self.spots.iter().filter(|spot| !Self::whole(spot).overlap(area).is_empty()) {
            self.paint_spot(canvas, spot, view);
        }
    }

    fn pointer(&mut self, pointer: Pointer, mods: Mods, cx: &mut Cx) {
        match pointer {
            Pointer::Move(at) => {
                self.drag(at, cx);
                self.point_to(self.piece_at(at), cx);
            }
            Pointer::Down(at, button, clicks) => {
                self.over = self.piece_at(at);
                self.pressed = self.over.clone().map(|piece| (piece, button, clicks));
                (self.from, self.moved) = (at, false);
                self.touch(cx);
            }
            Pointer::Up(at, button) => {
                let pressed = self.pressed.take();
                self.over = self.piece_at(at);
                self.touch(cx);
                if let Some((piece, _, clicks)) =
                    pressed.filter(|(piece, first, _)| *first == button && !self.moved && self.over.as_ref() == Some(piece))
                {
                    self.click(&piece, button, clicks, mods, cx);
                } else if button == Button::Right && self.over.is_none() {
                    cx.orders.from(Rect::new(at.x, 0.0, 0.0, BAR_HEIGHT));
                    cx.send(Command::Menu(own_menu(cx.state)));
                }
            }
            Pointer::Wheel(at, notches) if matches!(self.piece_at(at), Some(Piece::Wall)) => {
                self.turned += notches;
                if self.turned.abs() >= 1.0 {
                    let forward = self.turned < 0.0;
                    self.turned = 0.0;
                    cx.send(Command::Hint(None));
                    walls::next(cx.state, forward).into_iter().for_each(|command| cx.send(command));
                }
            }
            Pointer::Wheel(at, notches) if matches!(self.piece_at(at), Some(Piece::Scenery)) => {
                self.turned += notches;
                let steps = self.turned.trunc();
                if steps != 0.0 {
                    self.turned -= steps;
                    let volume = walls::louder(&cx.state.scenery, steps);
                    if let Some(area) = self.spot(&Piece::Scenery) {
                        cx.orders.from(area);
                    }
                    cx.send(Command::SceneryVolume(volume));
                    cx.send(Command::Hint(Some(Hint::Words(format!("{} {volume}%", cx.state.scenery.name())))));
                }
            }
            Pointer::Wheel(at, notches) if matches!(self.piece_at(at), Some(Piece::Desktop)) => {
                let desktops = &cx.state.session.desktops;
                self.turned -= notches;
                let steps = self.turned.trunc() as isize;
                self.turned -= steps as f32;
                if let Some(here) = desktops.current
                    && steps != 0
                {
                    let to = here.saturating_add_signed(steps).min(desktops.order.len().saturating_sub(1));
                    if to != here
                        && let Some(desktop) = desktops.order.get(to)
                    {
                        cx.send(Command::Hint(None));
                        cx.send(Command::System(crate::session::Action::Desktop(tsuta_shell::desktops::Action::Go(desktop.id))));
                    }
                }
            }
            // Everywhere else the wheel turns the volume of the PC, and the display follows the pointer.
            Pointer::Wheel(at, notches) => {
                self.turned += notches;
                let steps = self.turned.trunc();
                if steps != 0.0 {
                    self.turned -= steps;
                    let sound = self.spot(&Piece::Sound).filter(|area| area.contains(at));
                    cx.orders.from(sound.unwrap_or(Rect::new(at.x, 0.0, 0.0, BAR_HEIGHT)));
                    cx.send(Command::Hint(None));
                    cx.send(Command::VolumeBy(steps * NOTCH));
                }
            }
            Pointer::Leave => {
                self.pressed = None;
                self.point_to(None, cx);
            }
        }
    }

    fn done(&mut self, result: Box<dyn std::any::Any + Send>, cx: &mut Cx) {
        if let Ok(over) = result.downcast::<apps::Over>() {
            self.over = over.0.clone().map(Piece::App);
            self.hint_at = None;
            self.touch(cx);
            if let Some(time) = self.hover.change(over.0, cx.now) {
                cx.orders.wake_at(time);
                cx.send(Command::Hint(None));
            }
        }
    }

    fn woke(&mut self, cx: &mut Cx) {
        if let Some(due) = self.row_at {
            if cx.now >= due {
                self.settle(cx, false);
            } else {
                cx.orders.wake_at(due);
            }
        }
        match self.hover.wake(cx.now) {
            Err(time) => cx.orders.wake_at(time),
            Ok(Some(key)) => {
                if let Some(app) = cx.state.app(&key).filter(|app| app.program.is_some())
                    && let Some(window) = apps::front(app)
                {
                    cx.send(Command::Bring(window));
                }
            }
            Ok(None) => {}
        }
        match self.hint_at {
            Some(time) if time > cx.now => cx.orders.wake_at(time),
            Some(_) => {
                self.hint_at = None;
                let piece = self.over.as_ref().filter(|_| self.pressed.is_none());
                let hint = piece.and_then(|piece| self.hint(piece, cx.state));
                if hint.is_none() && (cx.state.hint_held || cx.state.hint.is_none()) {
                    return;
                }
                if let Some(area) = piece.and_then(|piece| self.anchor(piece)) {
                    cx.orders.from(area);
                }
                cx.send(Command::Hint(hint));
            }
            None => {}
        }
    }

    fn names(&self, view: &View) -> Vec<Named> {
        let name = |spot: &Spot| Named { area: spot.area, name: self.name(&spot.piece, view.state), role: Role::Button };
        self.spots.iter().map(name).collect()
    }

    /// Hovers over a part, by its name in the state or by the key of a program, like hover:word.
    fn demo(&mut self, step: &str, cx: &mut Cx) -> bool {
        if let Some(which @ ("apps" | "crowded" | "empty")) = step.strip_prefix("menu:") {
            let Some(area) = self.anchor(&Piece::App("edge".into())) else { return false };
            cx.orders.from(area);
            cx.send(Command::Menu(apps::sample(cx.state, which)));
            return true;
        }
        let Some(wanted) = step.strip_prefix("hover:") else { return false };
        let piece = self.spots.iter().map(|spot| &spot.piece).find(|piece| match piece {
            Piece::App(key) => key == wanted,
            piece => format!("{piece:?}").eq_ignore_ascii_case(wanted),
        });
        let piece = piece.cloned();
        let found = piece.is_some();
        self.point_to(piece, cx);
        found
    }
}

fn address<T: ?Sized>(shared: &Arc<T>) -> usize {
    Arc::as_ptr(shared).cast::<()>() as usize
}

/// Something else to compare a picture by than its pixels.
fn address_of(look: &Look) -> usize {
    match look {
        Look::Icon(icon) => *icon as usize,
        Look::Picture(picture) => address(picture),
    }
}

fn tray<'a>(state: &'a State, id: &str) -> Option<&'a TrayIcon> {
    state.tray.iter().find(|icon| icon.id == id)
}

/// Weather, music and the tools. Without a song its place is free.
fn left(canvas: &mut Canvas, state: &State, less: usize) -> Vec<(Piece, Rect)> {
    // Keep a configured city's slot through loading, updates and outages.
    // A bar without a city only needs room for the setup label.
    let weather = if less >= LEAST {
        TEMPERATURE
    } else if state.settings.city.is_some() {
        WEATHER
    } else {
        canvas.width(words::weather(), bold(12.0))
    };
    // Each with its width and the space behind it.
    let mut sizes = vec![(Piece::Weather, 24.0 + weather, APART)];
    if let Some(song) = &state.song {
        let title = match less {
            0 => 6.0 + TITLE,
            LEAST.. => 0.0,
            _ => 6.0 + canvas.width(&song.title, bold(12.0)).min(TITLE),
        };
        // The slot of the sign has room at both sides already.
        sizes.extend([(Piece::Song, COVER + title, 4.0), (Piece::PlayPause, PLAY, APART - 4.0)]);
    }
    let sign = PITCH - SIGN;
    sizes.push(match less {
        ..2 => (Piece::Resume, SIGN + 5.0 + canvas.width(words::resume(), bold(12.0)), APART),
        _ => (Piece::Resume, SIGN, sign),
    });
    sizes.extend([Piece::Notes, Piece::Clips, Piece::Capture].map(|piece| (piece, SIGN, sign)));
    // A trial changes nothing of Windows.
    if state.starts.is_some() {
        sizes.extend([(Piece::Wall, SIGN, 4.0), (Piece::Scenery, PLAY, sign - 4.0)]);
    }
    if less < 2 {
        sizes.push((Piece::Theme, SIGN, sign));
    }
    let mut x = EDGE;
    let place = |(piece, width, behind): (Piece, f32, f32)| {
        let body = Rect::new(x, 0.0, width, BAR_HEIGHT);
        x += width + behind;
        (piece, body)
    };
    sizes.into_iter().map(place).collect()
}

const fn bold(size: f32) -> Style {
    Style::new(size, Weight::Bold).tabular()
}

/// The numbers of the gauges.
const VALUE: Style = Style::new(10.5, Weight::Semibold).tabular();

/// The box of a text that stands on this line.
fn on(line: f32, x: f32, width: f32, style: Style) -> Rect {
    Rect::new(x, line - style.size * 1.05, width, style.line_height())
}

/// A sign in the middle of the bar. Small ones keep a line that can be seen.
fn sign(canvas: &mut Canvas, icon: Icon, middle: f32, side: f32, color: Color) {
    let width = if icon == Icon::Pause { side * 0.125 } else { (side * 0.078).max(1.2) };
    canvas.icon(icon, Rect::new(middle - side / 2.0, MIDDLE - side / 2.0, side, side), width, color);
}

/// 7° and 서울 맑음, or only a word when there is no weather.
fn weather_words(state: &State) -> (Option<String>, String) {
    match &state.weather {
        Some(weather) => (Some(format!("{}°", weather.now.degrees)), format!("{} {}", weather.city, weather.now.sky.name())),
        None => (None, words::weather().to_owned()),
    }
}

/// The time with its figures apart from the words, and the day.
struct Clock {
    before: String,
    figures: String,
    after: String,
    day: String,
}

impl Clock {
    fn of(state: &State) -> Clock {
        let time = words::clock(state.now.minute);
        let is_figure = |letter: char| letter.is_ascii_digit() || letter == ':';
        let begin = time.find(is_figure).unwrap_or(time.len());
        let end = time.rfind(is_figure).map_or(begin, |place| place + 1);
        let part = |range: std::ops::Range<usize>| time[range].to_owned();
        Clock {
            before: part(0..begin),
            figures: part(begin..end),
            after: part(end..time.len()),
            day: words::day_short(state.now.date),
        }
    }

    /// Where the time begins, so that it stands in the middle.
    fn begin(&self, canvas: &mut Canvas, body: Rect) -> f32 {
        let width: f32 = [&self.before, &self.figures, &self.after].map(|text| canvas.width(text, bold(12.0))).iter().sum();
        body.x + (body.w - width) / 2.0
    }
}

/// A ring with its words.
struct Gauge {
    /// How full it is.
    part: f32,
    name: &'static str,
    number: String,
}

fn gauge(piece: &Piece, state: &State) -> Option<Gauge> {
    let load = state.load.as_ref();
    let (name, part) = match piece {
        Piece::Processor => (words::processor(), load.map(|load| load.processor)),
        Piece::Memory => (words::memory(), load.map(|load| load.memory_used as f32 / load.memory.max(1) as f32)),
        // An unmeasured GPU gets a dash, not a layout change.
        Piece::Graphics if !state.graphics_available => return None,
        _ => (words::graphics(), load.and_then(|load| load.graphics)),
    };
    let part = part.map(words::percent);
    let number = part.map_or("–".to_owned(), |percent| format!("{percent}%"));
    Some(Gauge { part: part.unwrap_or(0) as f32 / 100.0, name, number })
}

/// 가 or A, and for languages without the two states their short name.
fn typing(state: &State) -> Option<String> {
    let input = state.input.as_ref()?;
    Some(match input.hangul {
        Some(true) => "가".to_owned(),
        Some(false) => "A".to_owned(),
        None if input.language.starts_with("en") => "A".to_owned(),
        None => input.language.get(..2)?.to_uppercase(),
    })
}

fn network(state: &State) -> Icon {
    match (state.network.reach, state.network.way) {
        (Reach::Nothing, _) => Icon::Offline,
        (_, Way::Cable) => Icon::Cable,
        _ => Icon::Wifi,
    }
}

fn new_alerts(state: &State) -> bool {
    state.alerts.unread && !state.tidying.sharing
}

/// A newer version whose news nobody has seen yet.
fn fresh_version(state: &State) -> Option<crate::updates::Version> {
    state.new_version().filter(|_| state.updates.is_fresh())
}

fn is_quiet(state: &State) -> bool {
    state.tidying.sharing || state.quiet != Quiet::Off
}

/// One window comes to the front or goes away. Several take turns.
fn press_app(app: &App) -> Command {
    let windows = &app.windows;
    match (windows.iter().position(|window| window.active), windows.len()) {
        (_, 0) => Command::NewWindow(app.key.clone()),
        (Some(at), 1) => Command::Minimize(windows[at].id),
        (Some(at), count) => Command::Bring(windows[(at + 1) % count].id),
        (None, _) => {
            let first = windows.iter().find(|window| window.attention).or(windows.iter().find(|window| !window.minimized));
            Command::Bring(first.unwrap_or(&windows[0]).id)
        }
    }
}

fn theme_choices(state: &State) -> Vec<Entry> {
    let theme = |name, choice| Entry::new(name, None, Command::Theme(choice)).ticked(state.settings.theme == choice);
    let mut items = vec![
        theme(words::follow(), ThemeChoice::Follow),
        theme(words::light(), ThemeChoice::Light),
        theme(words::dark(), ThemeChoice::Dark),
    ];
    if state.starts.is_some() {
        let colours = state.settings.windows_colours;
        items.push(Entry::new(words::windows_colours(), None, Command::WindowsColours(!colours)).ticked(colours));
    }
    items
}

/// What can be chosen about Tsuta Win itself.
pub fn own_menu(state: &State) -> Menu {
    let share = state.tidying.sharing;
    let mut items = theme_choices(state);
    items.extend([
        Entry::new(words::language(), None, Command::Menu(language_menu(state))).apart(),
        Entry::new(words::gauges(), None, Command::Gauges(!state.settings.gauges)).ticked(state.settings.gauges).apart(),
        Entry::new(words::share(), None, Command::Share(!share)).ticked(share),
        Entry::new(words::drawer(), None, Command::Open(Screen::Drawer, Part::Usual)).apart(),
        Entry::new(words::read_screen(), None, Command::ReadScreen),
        Entry::new(words::recent_deeds(), None, Command::ShowMoment(crate::moments::Moment::Deeds)),
        Entry::new(words::tidy(), Some(Icon::Desktops), Command::Open(Screen::Tidy, Part::Usual)).apart(),
    ]);
    if state.trellis.is_some() {
        items.push(Entry::new(words::open_trellis(), Some(Icon::FolderLine), Command::OpenTrellis));
    }
    items.push(Entry::new(words::calendars(), Some(Icon::Calendar), Command::Open(Screen::Calendars, Part::Usual)));
    items.push(Entry::new(words::pick_city(), Some(Icon::Sunny), Command::Menu(city_menu(state))));
    if state.settings.city.is_some() {
        items.push(Entry::note(words::weather_source()));
    }
    for running in &state.moments.works {
        items.push(Entry::new(&running.work.title, None, Command::ShowMoment(crate::moments::Moment::Work(running.id))));
    }
    if let Some(starts) = state.starts {
        let instead = state.settings.instead;
        let wallpaper = state.settings.wallpaper;
        items.push(Entry::new(words::with_windows(), None, Command::StartWithWindows(!starts)).ticked(starts).apart());
        items.push(Entry::new(words::takeover(), Some(Icon::Windows), Command::Open(Screen::Takeover, Part::Usual)));
        if !tsuta_shell::desktop::active() {
            items.push(Entry::new(words::instead(), None, Command::Instead(!instead)).ticked(instead));
        }
        if instead {
            let on = state.settings.notification_shortcuts;
            items.push(Entry::new(words::notification_shortcuts(), None, Command::NotificationShortcuts(!on)).ticked(on));
            let grouped = state.settings.group_alt_tab;
            items.push(Entry::new(words::group_alt_tab(), None, Command::GroupAltTab(!grouped)).ticked(grouped));
            let snap = state.settings.snap;
            items.push(Entry::new(words::snap(), None, Command::Snap(!snap)).ticked(snap));
            let desktop = state.settings.desktop_menu;
            items.push(Entry::new(words::desktop_menu(), None, Command::UseDesktopMenu(!desktop)).ticked(desktop));
        }
        items.push(Entry::new(words::wallpaper(), None, Command::Wallpaper(!wallpaper)).ticked(wallpaper));
    }
    items.push(Entry::new(words::quit(), Some(Icon::Power), Command::Quit).apart());
    Menu { items }
}

fn language_menu(state: &State) -> Menu {
    let chosen = state.settings.language.as_deref();
    let known = Language::ALL.iter().map(|language| {
        let code = language.code();
        Entry::new(language.display_name(), None, Command::Speak(Some(code.to_owned()))).ticked(chosen == Some(code))
    });
    let follow = Entry::new(words::follow_language(), None, Command::Speak(None)).ticked(chosen.is_none());
    Menu { items: std::iter::once(follow).chain(known).collect() }
}

fn city_menu(state: &State) -> Menu {
    let chosen = state.settings.city.as_ref();
    let entry = |known: &crate::weather::Known| {
        let city = known.city();
        let ticked = chosen.is_some_and(|chosen| (chosen.latitude, chosen.longitude) == (city.latitude, city.longitude));
        Entry::new(known.name(), None, Command::City(Some(city))).ticked(ticked)
    };
    let mut items: Vec<Entry> = CITIES.iter().map(entry).collect();
    if chosen.is_some() {
        items.push(Entry::new(words::no_weather(), None, Command::City(None)).apart());
    }
    items.push(Entry::note(words::weather_source()));
    Menu { items }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;
    use crate::shown::Shown;
    use trellis_words::Language;
    use tsuta_shell::system::power::{Battery, PowerState};
    use tsuta_ui::graphics::Device;
    use tsuta_ui::layers::Stage;

    /// A bar over a screen of this width, and what it wants after these steps of the pointer.
    fn shown(state: &State, width: f32, slim: bool, canvas: &mut Canvas) -> Shown {
        let screen = Rect::new(0.0, 0.0, width, 900.0);
        let bar = Rect { h: BAR_HEIGHT, ..screen };
        let room = Room { screen, work: screen, bar, monitor: 1, ..Room::default() };
        let stage = Stage::without_window(&canvas.device, 1.0);
        let mut shown = Shown::new(None, Box::new(Bar::new(slim)), stage, room, 1.0, Part::Usual);
        shown.place(state, canvas);
        shown.layers(state, canvas);
        shown
    }

    fn laid_out(state: &State, width: f32, slim: bool, canvas: &mut Canvas) -> (Vec<Spot>, Vec<String>) {
        let shown = shown(state, width, slim, canvas);
        Bar::new(slim).lay_out(canvas, &shown.view(state))
    }

    #[test]
    fn the_windows_switch_sits_beside_the_theme_choices() {
        let _turn = crate::words::speak(Language::Korean);
        let mut state = demo::state(false);
        for on in [false, true] {
            let menu = own_menu(&state);
            let index = menu.items.iter().position(|item| item.text == words::windows_colours()).unwrap();
            assert_eq!(menu.items[index - 1].text, words::dark());
            let item = &menu.items[index];
            assert_eq!(item.ticked, on);
            assert!(matches!(item.command, Some(Command::WindowsColours(next)) if next != on));
            state.apply(item.command.as_ref().unwrap());
        }
        state.starts = None;
        assert!(!own_menu(&state).items.iter().any(|item| item.text == words::windows_colours()));
    }

    #[test]
    fn the_wheel_turns_the_volume_wherever_the_bar_has_nothing_else_to_turn() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let state = demo::state(false);
        for slim in [false, true] {
            let (spots, _) = laid_out(&state, 1920.0, slim, &mut canvas);
            let mut shown = shown(&state, 1920.0, slim, &mut canvas);
            for spot in &spots {
                let own = matches!(spot.piece, Piece::Wall | Piece::Scenery | Piece::Desktop);
                let at = spot.body.center();
                shown.orders = Orders::default();
                shown.ask(&state, &mut canvas, |panel, cx| panel.pointer(Pointer::Wheel(at, 0.5), Mods::default(), cx));
                assert!(!shown.orders.commands.iter().any(|command| matches!(command, Command::VolumeBy(_))));
                shown.ask(&state, &mut canvas, |panel, cx| panel.pointer(Pointer::Wheel(at, 0.5), Mods::default(), cx));
                let turned = shown.orders.commands.iter().any(|command| matches!(command, Command::VolumeBy(by) if *by == NOTCH));
                assert_eq!(turned, !own, "{:?}", spot.piece);
            }
        }
    }

    #[test]
    fn number_shortcuts_use_the_same_app_and_menu_anchor_as_a_click() {
        let _turn = words::speak(Language::Korean);
        use tsuta_shell::WinKey;
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let state = demo::state(false);
        let (spots, _) = laid_out(&state, 1920.0, false, &mut canvas);
        let mut shown = shown(&state, 1920.0, false, &mut canvas);
        assert!(state.apps.len() >= 10);
        for (index, app) in state.apps.iter().take(10).enumerate() {
            let piece = Piece::App(app.key.clone());
            let at = spots.iter().find(|spot| spot.piece == piece).unwrap().body.center();
            for (action, button) in [
                (WinKey::Program(index), Button::Left),
                (WinKey::NewWindow(index), Button::Middle),
                (WinKey::Menu(index), Button::Right),
            ] {
                shown.orders = Orders::default();
                shown.pointer(&state, &mut canvas, Pointer::Down(at, button, 1), Mods::default());
                shown.pointer(&state, &mut canvas, Pointer::Up(at, button), Mods::default());
                let clicked = std::mem::take(&mut shown.orders);
                assert!(shown.ask(&state, &mut canvas, |panel, cx| panel.shortcut(action, cx)));
                assert_eq!(clicked.anchor, shown.orders.anchor);
                assert_eq!(format!("{:?}", clicked.commands), format!("{:?}", shown.orders.commands));
            }
        }
        assert!(!shown.ask(&state, &mut canvas, |panel, cx| panel.shortcut(WinKey::Program(state.apps.len()), cx)));
    }

    #[test]
    fn only_a_replaced_bar_offers_notification_shortcuts() {
        let _turn = crate::words::speak(Language::Korean);
        let mut state = demo::state(false);
        let item = |state: &State| own_menu(state).items.into_iter().find(|item| item.text == words::notification_shortcuts());
        state.settings.instead = false;
        assert!(item(&state).is_none());
        state.settings.instead = true;
        for on in [true, false] {
            let switch = item(&state).unwrap();
            assert_eq!(switch.ticked, on);
            assert!(matches!(switch.command, Some(Command::NotificationShortcuts(next)) if next != on));
            state.apply(switch.command.as_ref().unwrap());
        }
    }

    #[test]
    fn splitting_follows_alt_tab_only_while_replacing_the_taskbar() {
        let _turn = crate::words::speak(Language::Korean);
        let mut state = demo::state(false);
        state.settings.instead = false;
        assert!(!own_menu(&state).items.iter().any(|item| item.text == words::snap()));
        assert!(!own_menu(&state).items.iter().any(|item| item.text == words::desktop_menu()));
        state.settings.instead = true;
        for on in [true, false] {
            let items = own_menu(&state).items;
            let i = items.iter().position(|item| item.text == words::group_alt_tab()).unwrap();
            let item = &items[i + 1];
            assert_eq!((item.text.as_str(), item.ticked), (words::snap(), on));
            assert!(matches!(item.command, Some(Command::Snap(next)) if next != on));
            state.apply(item.command.as_ref().unwrap());
            let menu = &items[i + 2];
            assert_eq!((menu.text.as_str(), menu.ticked), (words::desktop_menu(), on));
            assert!(matches!(menu.command, Some(Command::UseDesktopMenu(next)) if next != on));
            state.apply(menu.command.as_ref().unwrap());
        }
    }

    #[test]
    fn wallpaper_menu_follows_the_sound_switch() {
        let _turn = crate::words::speak(Language::Korean);
        let mut state = demo::state(false);
        for on in [false, true] {
            let item = own_menu(&state).items.into_iter().find(|item| item.text == words::wallpaper()).unwrap();
            assert_eq!(item.ticked, on);
            assert!(matches!(item.command, Some(Command::Wallpaper(next)) if next != on));
            state.apply(&item.command.unwrap());
        }
    }

    #[test]
    fn the_ring_follows_trellis_or_falls_back_to_start() {
        let state = demo::state_of(Some(Screen::Moments), Part::Usual, false);
        let mut running = state.moments.works[0].clone();
        let spot = Spot { piece: Piece::App(demo::TRELLIS.into()), area: Rect::default(), body: Rect::default(), look: 0 };
        let spots = std::slice::from_ref(&spot);
        assert_eq!(work_piece(&state, spots, &running), spot.piece);
        assert_eq!(work_piece(&state, &[], &running), Piece::Start);
        running.id = crate::moments::Id::Win(1);
        assert_eq!(work_piece(&state, spots, &running), Piece::Start);
    }

    #[test]
    fn the_dash_changes_only_when_the_ring_appears_or_goes() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state(false);
        let mut bar = shown(&state, 1600.0, false, &mut canvas);
        demo::moments(&mut state);
        for (ended, paint) in [(false, true), (false, false), (true, true), (true, false)] {
            if ended {
                state.moments.works.clear();
            }
            bar.orders.paint = None;
            bar.ask(&state, &mut canvas, |p, cx| p.changed(What::Moments, cx));
            assert_eq!(bar.orders.paint.is_some(), paint);
        }
    }

    #[test]
    fn short_lived_apps_and_tray_icons_do_not_move_buttons_or_redirect_clicks() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state(false);
        state.settings.instead = true;
        let mut shown = shown(&state, 1920.0, false, &mut canvas);
        let mut bar = Bar::new(false);
        shown.ask(&state, &mut canvas, |_, cx| bar.layers(cx));
        let start = bar.anchor(&Piece::Start).unwrap();
        let first = state.tray.remove(0);
        let missing = Piece::Tray(first.id.clone());
        let old = bar.anchor(&missing).unwrap();
        let now = Instant::now();
        shown.orders = Orders::default();
        shown.ask(&state, &mut canvas, |_, cx| {
            cx.view.now = now;
            bar.changed(What::Tray, cx);
            bar.click(&missing, Button::Left, 1, Mods::default(), cx);
        });
        assert_eq!(shown.orders.wake, Some(now + ROW_WAIT));
        assert!(shown.orders.commands.is_empty());
        assert_eq!(bar.anchor(&missing), Some(old));
        state.tray.insert(0, first);
        shown.ask(&state, &mut canvas, |_, cx| {
            cx.view.now = now + ROW_WAIT / 2;
            bar.changed(What::Tray, cx);
        });
        assert!(bar.row_at.is_none());
        assert!(shown.orders.paint.is_none());
        assert!(shown.orders.commands.is_empty());
        let app = state.apps.pop().unwrap();
        shown.ask(&state, &mut canvas, |_, cx| {
            cx.view.now = now;
            bar.changed(What::Windows, cx);
            cx.view.now = now + ROW_WAIT / 2;
            bar.changed(What::Clock, cx);
            bar.woke(cx);
        });
        assert_eq!(bar.anchor(&Piece::Start), Some(start));
        assert_eq!(bar.row_at, Some(now + ROW_WAIT));
        state.apps.push(app);
        shown.ask(&state, &mut canvas, |_, cx| bar.changed(What::Windows, cx));
        assert!(bar.row_at.is_none());
        assert_eq!(bar.anchor(&Piece::Start), Some(start));
        state.apps.pop();
        shown.ask(&state, &mut canvas, |_, cx| {
            cx.view.now = now;
            bar.changed(What::Windows, cx);
            cx.view.now = now + ROW_WAIT;
            bar.woke(cx);
        });
        assert_ne!(bar.anchor(&Piece::Start), Some(start));
        assert!(!shown.orders.commands.iter().any(|command| matches!(command, Command::TrayPlaces(_))));
    }

    #[test]
    fn clock_and_load_updates_match_a_full_layout_even_while_a_card_leaves() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state(false);
        let mut shown = shown(&state, 1920.0, false, &mut canvas);
        let (mut bar, mut full) = (Bar::new(false), Bar::new(false));
        shown.ask(&state, &mut canvas, |_, cx| {
            bar.layers(cx);
            full.layers(cx);
        });
        let start = Instant::now();
        for (step, (what, minute, gpu)) in [
            (What::Clock, 719, true),
            (What::Clock, 720, true),
            (What::Load, 720, false),
            (What::Clock, 721, false),
            (What::Load, 721, false),
            (What::Load, 721, false),
            (What::Load, 721, true),
            (What::Load, 721, true),
            (What::Load, 721, true),
        ]
        .into_iter()
        .enumerate()
        {
            state.now.minute = minute;
            state.graphics_available = gpu;
            if matches!(what, What::Load) {
                let load = state.load.as_mut().unwrap();
                load.graphics = gpu.then_some(0.5);
                load.processor = step as f32 / 8.;
            }
            shown.ask(&state, &mut canvas, |_, cx| {
                cx.view.now = start + ROW_WAIT / 2 * step as u32;
                *cx.orders = Orders::default();
                bar.changed(what, cx);
                let actual = std::mem::take(cx.orders);
                full.settle(cx, true);
                assert_eq!(actual.paint, cx.orders.paint);
                assert_eq!(actual.wake, cx.orders.wake);
                assert_eq!(bar.row_at, full.row_at);
                assert!(bar.pieces().eq(full.pieces()));
                let gauges = |bar: &Bar| bar.dials.as_ref().unwrap().gauges.iter().map(|d| d.shown).collect::<Vec<_>>();
                assert_eq!(gauges(&bar), gauges(&full));
            });
        }
    }

    #[test]
    fn a_missing_gpu_reading_does_not_move_the_cpu_memory_or_tray() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state(false);
        let sample = state.load.take().unwrap();
        let mut positions = |state: &State| {
            let (spots, _) = laid_out(state, 1920.0, false, &mut canvas);
            spots.into_iter().map(|s| (s.piece, s.body, s.area)).collect::<Vec<_>>()
        };
        let first = positions(&state);
        for graphics in [None, Some(0.17), None, Some(0.0)] {
            state.load = Some(tsuta_shell::system::load::LoadState { graphics, ..sample });
            let reading = gauge(&Piece::Graphics, &state).unwrap();
            assert_eq!(reading.number == "–", graphics.is_none());
            assert_eq!(first, positions(&state));
        }
        state.graphics_available = false;
        assert!(positions(&state).iter().all(|(piece, ..)| *piece != Piece::Graphics));
    }

    #[test]
    fn forecast_updates_do_not_shift_the_left_tools_or_their_hit_targets() {
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        for &language in Language::ALL {
            let _turn = words::speak(language);
            for width in [800.0, 1280.0, 1920.0] {
                let mut state = demo::state(false);
                let mut weather = state.weather.take().unwrap();
                let mut positions = |state: &State| {
                    let (spots, _) = laid_out(state, width, false, &mut canvas);
                    spots.into_iter().map(|s| (s.piece, s.body, s.area)).collect::<Vec<_>>()
                };
                let waiting = positions(&state);
                for (city, degrees) in [("A", 7), ("A much longer city name", -12)] {
                    weather.city = city.into();
                    weather.now.degrees = degrees;
                    state.weather = Some(weather);
                    assert_eq!(waiting, positions(&state));
                    weather = state.weather.take().unwrap();
                }
                assert_eq!(waiting, positions(&state));
            }
        }
    }

    #[test]
    fn changing_song_titles_and_battery_digits_keep_neighbours_in_place() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state(false);
        let mut positions = |title: &str, percent| {
            state.song.as_mut().unwrap().title = title.to_owned();
            let battery = Battery { percent, charging: false, left: None };
            state.power = Some(PowerState { battery: Some(battery), plugged: false, saving: false, screen_on: true });
            let (spots, _) = laid_out(&state, 1920.0, false, &mut canvas);
            spots.into_iter().map(|spot| (spot.piece, spot.body)).collect::<Vec<_>>()
        };
        assert_eq!(positions("A", 7), positions("A title that fills the entire available width", 100));
    }

    #[test]
    fn a_panel_on_another_monitor_does_not_repaint_the_entire_bar() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state(false);
        let mut shown = shown(&state, 1920.0, true, &mut canvas);
        shown.orders = Orders::default();
        state.melted = Some(2);
        state.open.push(Screen::Load);
        shown.ask(&state, &mut canvas, |panel, cx| panel.changed(What::Screens, cx));
        assert_eq!(shown.orders.paint, None);
        state.melted = Some(1);
        shown.ask(&state, &mut canvas, |panel, cx| panel.changed(What::Screens, cx));
        assert_eq!(shown.orders.paint, Some(Paint::All));
    }

    #[test]
    fn parts_never_touch_and_only_edge_controls_reach_the_corners() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state(false);
        for busy in [false, true] {
            if busy {
                state.tidying.sharing = true;
                let battery = Battery { percent: 100, charging: true, left: None };
                state.power = Some(PowerState { battery: Some(battery), plugged: true, saving: false, screen_on: true });
            }
            for width in [800.0, 1080.0, 1280.0, 1440.0, 1600.0, 1920.0, 2560.0, 3840.0] {
                for slim in [false, true] {
                    let (spots, rest) = laid_out(&state, width, slim, &mut canvas);
                    for pair in spots.windows(2) {
                        assert!(pair[0].body.right() < pair[1].body.x, "{width} {:?} {:?}", pair[0].piece, pair[1].piece);
                        assert!(pair[0].area.right() <= pair[1].area.x + 0.01, "{width} {:?}", pair[0].piece);
                    }
                    assert_eq!(spots.last().unwrap().area.right(), width);
                    if slim {
                        assert!(spots[0].body.x - spots[0].area.x <= PLATE / 4.0);
                    } else {
                        assert_eq!(spots[0].area.x, 0.0);
                    }
                    let seen = spots.iter().filter(|spot| matches!(spot.piece, Piece::App(_))).count();
                    if !slim {
                        assert_eq!(seen + rest.len(), state.apps.len());
                        assert!(width < 1280.0 || busy || rest.is_empty(), "{width} {}", rest.len());
                    }
                }
            }
        }
    }

    #[test]
    fn the_slim_bar_anchors_previews_to_the_painted_icons_and_leaves_empty_space_idle() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state(false);
        for keys in [&["edge"][..], &["word", "edge", "code"]] {
            demo::run(&mut state, keys);
            for width in [1280., 1920., 2560.] {
                let (spots, _) = laid_out(&state, width, true, &mut canvas);
                let mut shown = shown(&state, width, true, &mut canvas);
                let hover = |shown: &mut Shown, canvas: &mut Canvas, x| {
                    shown.orders = Orders::default();
                    shown.pointer(&state, canvas, Pointer::Move(Point { x, y: MIDDLE }), Mods::default());
                    tsuta_ui::layers::pass(LINGER);
                    shown.ask(&state, canvas, |panel, cx| panel.woke(cx));
                };
                hover(&mut shown, &mut canvas, width / 4.);
                assert!(shown.orders.commands.is_empty());
                for spot in spots.iter().filter(|spot| matches!(spot.piece, Piece::App(_))) {
                    hover(&mut shown, &mut canvas, spot.body.center().x);
                    assert!(matches!(shown.orders.commands.as_slice(), [Command::Hint(Some(Hint::App(_)))]));
                    assert_eq!(shown.orders.anchor.unwrap().center().x, spot.body.center().x);
                }
            }
        }
    }

    #[test]
    fn the_programs_stand_in_the_middle() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        for width in [1600.0, 1920.0, 2560.0] {
            let (spots, _) = laid_out(&demo::state(true), width, false, &mut canvas);
            let place = |piece: &dyn Fn(&Piece) -> bool| {
                let found = spots.iter().filter(|spot| piece(&spot.piece));
                found.map(|spot| spot.body).collect::<Vec<Rect>>()
            };
            let start = place(&|piece| *piece == Piece::Start)[0];
            let apps = place(&|piece| matches!(piece, Piece::App(_)));
            assert!(((start.x + apps.last().unwrap().right()) / 2.0 - width / 2.0).abs() <= 1.0);
            let step = apps[1].x - apps[0].x;
            assert_eq!(apps[0].x - start.x, START_PITCH);
            assert!(if width < 1920.0 { step >= 30.0 } else { step == APP_PITCH.1 }, "{width} {step}");
            assert_eq!(place(&|piece| matches!(piece, Piece::Tray(_))).len(), 6);
        }
    }

    #[test]
    fn the_tray_takes_the_space_the_other_programs_leave_it() {
        let _turn = crate::words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state(false);
        for icon in &mut state.tray {
            icon.promoted = true;
        }
        let (wide, _) = laid_out(&state, 1920.0, false, &mut canvas);
        assert_eq!(wide.iter().filter(|spot| matches!(spot.piece, Piece::Tray(_))).count(), state.tray.len());
        let (narrow, _) = laid_out(&state, 800.0, false, &mut canvas);
        assert!(narrow.windows(2).all(|pair| pair[0].body.right() < pair[1].body.x));
        assert!(narrow.iter().any(|spot| spot.piece == Piece::More));
    }

    #[test]
    fn app_modifiers_and_capture_buttons_keep_their_own_actions() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let state = demo::state(false);
        let (spots, _) = laid_out(&state, 1920.0, false, &mut canvas);
        let mut shown = shown(&state, 1920.0, false, &mut canvas);
        let mut press = |piece: Piece, button, mods| {
            let at = spots.iter().find(|spot| spot.piece == piece).unwrap().body.center();
            shown.pointer(&state, &mut canvas, Pointer::Down(at, button, 1), mods);
            shown.pointer(&state, &mut canvas, Pointer::Up(at, button), mods);
            std::mem::take(&mut shown.orders.commands).pop().unwrap()
        };
        let app = Piece::App("edge".into());
        let shift = Mods { shift: true, ..Mods::default() };
        let both = Mods { ctrl: true, ..shift };
        for (button, mods) in [(Button::Left, shift), (Button::Middle, Mods::default())] {
            assert!(matches!(press(app.clone(), button, mods), Command::NewWindow(key) if key == "edge"));
        }
        assert!(matches!(press(app, Button::Left, both), Command::App(apps::Wish::Administrator(key)) if key == "edge"));
        assert!(matches!(press(Piece::Capture, Button::Left, Mods::default()), Command::Capture));
        assert!(matches!(press(Piece::Capture, Button::Right, Mods::default()), Command::Menu(menu) if menu.items.len() == 5));
        assert!(matches!(press(Piece::Sound, Button::Right, Mods::default()), Command::Mute(on) if on != state.sounds.muted));
        let Command::Menu(menu) = press(Piece::Sound, Button::Left, Mods::default()) else { panic!() };
        assert!(menu.is_outputs());
        assert!(menu.items.iter().any(|i| matches!(i.command, Some(Command::Open(Screen::Sound, Part::Usual)))));
    }

    #[test]
    fn icons_of_other_programs_are_pressed_and_an_empty_place_has_the_menu() {
        let _turn = words::speak(Language::Korean);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let mut state = demo::state(false);
        let (spots, _) = laid_out(&state, 1920.0, false, &mut canvas);
        let middle = |piece: Piece| spots.iter().find(|spot| spot.piece == piece).unwrap().body.center();
        let id = state.tray[0].id.clone();
        let mut shown = shown(&state, 1920.0, false, &mut canvas);
        let mut press = |at: Point, button, count| {
            shown.pointer(&state, &mut canvas, Pointer::Down(at, button, count), Mods::default());
            shown.pointer(&state, &mut canvas, Pointer::Up(at, button), Mods::default());
            let commands = std::mem::take(&mut shown.orders.commands).into_iter();
            commands.filter(|command| !matches!(command, Command::Hint(_) | Command::WatchLoad(_))).collect::<Vec<_>>()
        };
        let at = middle(Piece::Tray(id.clone()));
        assert!(matches!(&press(at, Button::Left, 1)[..], [Command::Tray(TrayWish::Press(pressed))] if *pressed == id));
        assert!(matches!(&press(at, Button::Left, 2)[..], [Command::Tray(TrayWish::Double(pressed))] if *pressed == id));
        assert!(matches!(&press(at, Button::Right, 1)[..], [Command::Tray(TrayWish::Menu(pressed))] if *pressed == id));
        let arrow = middle(Piece::More);
        assert!(matches!(&press(arrow, Button::Left, 1)[..], [Command::Toggle(Screen::Tray, Part::Usual)]));
        for (piece, expected) in GAUGES.into_iter().zip([Part::Processor, Part::Memory, Part::Graphics]) {
            let clicks = press(middle(piece), Button::Left, 1);
            assert!(matches!(&clicks[..], [Command::Toggle(Screen::Load, part)] if *part == expected));
        }
        assert!(matches!(&press(Point { x: 600.0, y: 20.0 }, Button::Right, 1)[..], [Command::Menu(_)]));
        assert!(press(Point { x: 600.0, y: 20.0 }, Button::Left, 1).is_empty());
        state.hides_icons = false;
        state.tray.clear();
        let (spots, _) = laid_out(&state, 1920.0, false, &mut canvas);
        assert!(spots.iter().all(|spot| spot.piece != Piece::More));
    }
}
