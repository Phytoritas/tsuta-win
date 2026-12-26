//! The places windows would land in, over the whole screen. The pointer goes through it to what is below.

use super::layout::*;
use super::small::icon;
use crate::panel::*;
use crate::parts;
use crate::state::{State, What};
use crate::words;
use std::cell::RefCell;
use std::time::Duration;
use tsuta_shell::WindowId;
use tsuta_ui::canvas::{Align, Canvas, Style};
use tsuta_ui::geometry::{Color, Point, Rect};
use tsuta_ui::layers::{Layer, Motion};
use tsuta_ui::motion::Curve;
use tsuta_ui::theme::Desk;

const COMES: Motion = Motion::new(160, Curve::EVEN);
const GOES: Motion = Motion::new(120, Curve::EVEN);
const MOVES: Motion = Motion::new(260, Curve::SETTLE);

/// Where one window would land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub window: WindowId,
    /// Scale of this monitor, relative to the board.
    pub zoom: f32,
    pub area: Rect,
    /// So many other windows lie exactly behind it.
    pub behind: usize,
    /// Windows does not let us move it, so it stays there.
    pub held: bool,
}

/// What the board wants to have shown. Both panels live on the same thread.
#[derive(Clone, Debug, Default)]
pub struct Places {
    /// The work area on the monitor of the board, which can also be that of another monitor beside it.
    pub area: Option<Rect>,
    /// Leave gaps and reserved edges between monitors clear.
    pub screens: Vec<Rect>,
    /// Within the area, those in front first.
    pub places: Vec<Place>,
    /// The board, when it covers a part of the area.
    pub board: Option<Rect>,
    /// Follows a hand, so nothing takes its time.
    pub at_once: bool,
}

thread_local! {
    static PLACES: RefCell<Places> = RefCell::default();
}

pub fn set(places: Places) {
    PLACES.with(|own| *own.borrow_mut() = places);
}

struct Plate {
    place: Place,
    /// The two plates, which let the windows below shine through a little.
    glass: Layer,
    outer: Layer,
    inner: Layer,
    words: Layer,
    width: f32,
}

#[derive(Default)]
pub struct Landing {
    plates: Vec<Plate>,
    open: bool,
    snap: bool,
}

/// The largest part of a place beside, over or under another area. None when nothing is left.
fn beside(place: Rect, other: Rect) -> Option<Rect> {
    let shared = place.overlap(other);
    if shared.w <= 0.0 || shared.h <= 0.0 {
        return Some(place);
    }
    let sides = [
        Rect { w: shared.x - place.x, ..place },
        Rect { x: shared.right(), w: place.right() - shared.right(), ..place },
        Rect { h: shared.y - place.y, ..place },
        Rect { y: shared.bottom(), h: place.bottom() - shared.bottom(), ..place },
    ];
    let fits = |side: &Rect| side.w >= PLACE_ICON + 8.0 && side.h >= PLACE_WORDS.1;
    sides.into_iter().filter(fits).max_by(|one, other| (one.w * one.h).total_cmp(&(other.w * other.h)))
}

/// Where the name of a place can be read, when these places lie over it and the board over all of them.
fn free(place: Rect, above: &[Place], board: Option<Rect>) -> Option<Rect> {
    let seen = above.iter().try_fold(place, |seen, above| beside(seen, above.area))?;
    let board = board.filter(|board| {
        let shared = seen.centered(PLACE_WORDS.0, PLACE_WORDS.1).overlap(*board);
        shared.w > 0.0 && shared.h > 0.0
    });
    board.map_or(Some(seen), |board| beside(seen, board))
}

/// The line and the ground of a place, the colours of an open row.
fn colours(desk: &Desk) -> (Color, Color) {
    let open = desk.theme.open;
    (desk.accent, desk.ground.mix(open.alpha(1.0), open.a))
}

impl Landing {
    pub(crate) fn snap() -> Self {
        Self { snap: true, ..Self::default() }
    }

    fn wanted(&self, view: &View) -> Places {
        if !self.snap {
            return PLACES.with(|own| own.borrow().clone());
        }
        let mut wanted = Places { at_once: true, ..Places::default() };
        if let Some(split) = &view.state.split
            && let Some(area) = split.plate(view.scale)
        {
            wanted.places.push(Place { window: split.window, zoom: 1.0, area, behind: 0, held: false });
        }
        wanted
    }

    /// Brings the plates to the wanted places. New windows get new plates.
    fn follow(&mut self, motion: Motion, cx: &mut Cx) {
        let wanted = self.wanted(cx);
        let known = self.plates.iter().map(|plate| (plate.place.window, plate.place.behind, plate.place.held, plate.place.zoom));
        let same = known.eq(wanted.places.iter().map(|place| (place.window, place.behind, place.held, place.zoom)));
        if !same {
            for plate in self.plates.drain(..) {
                cx.stage.above.remove(&plate.glass);
                cx.stage.above.remove(&plate.words);
            }
        }
        let motion = if same && !wanted.at_once { motion } else { Motion::AT_ONCE };
        for (index, place) in wanted.places.iter().enumerate().rev() {
            let zoom = place.zoom;
            let name = free(place.area, &wanted.places[..index], wanted.board);
            let seen = name.unwrap_or(place.area);
            let width = (seen.w - 16.0).clamp(PLACE_ICON * zoom, PLACE_WORDS.0 * zoom);
            if !same {
                let plate = make(*place, width, self.snap, cx);
                cx.stage.above.add(&plate.glass);
                cx.stage.above.add(&plate.words);
                self.plates.push(plate);
            }
            // Made from the last to the first one, and turned round below.
            let at = if same { index } else { self.plates.len() - 1 };
            let plate = &mut self.plates[at];
            if plate.width != width {
                let old = std::mem::replace(&mut plate.words, words_of(*place, width, self.snap, cx));
                plate.words.move_to(old.place(cx.now), Motion::AT_ONCE);
                cx.stage.above.remove(&old);
                cx.stage.above.add(&plate.words);
                plate.width = width;
            }
            plate.place = *place;
            let line = PLACE_RIM * zoom;
            let inner = place.area.inset(line, line);
            plate.outer.move_to(Point { x: place.area.x, y: place.area.y }, motion);
            plate.outer.size_to(place.area.w, place.area.h, motion);
            plate.inner.move_to(Point { x: inner.x, y: inner.y }, motion);
            plate.inner.size_to(inner.w.max(1.0), inner.h.max(1.0), motion);
            // The lines of places below this one would shine through it.
            let covers = wanted.places[index + 1..].iter().any(|below| {
                let shared = below.area.overlap(place.area);
                !below.held && shared.w > 1.0 && shared.h > 1.0
            });
            let opacity = if covers || self.snap { 1.0 } else { PLACE_COVERS };
            plate.glass.fade_to(if place.held { PLACE_HELD } else { opacity }, motion);
            let middle = seen.center();
            let height = PLACE_WORDS.1 * zoom;
            plate.words.fade_to(if name.is_some() { 1.0 } else { 0.0 }, motion);
            plate.words.move_to(Point { x: middle.x - width / 2.0, y: middle.y - height / 2.0 }, motion);
        }
        if !same {
            self.plates.reverse();
        }
    }
}

fn make(place: Place, width: f32, snap: bool, cx: &mut Cx) -> Plate {
    let zoom = place.zoom;
    let (line, ground) = colours(cx.desk);
    let (line, ground) = if place.held { (cx.desk.ink_faint, cx.desk.ground) } else { (line, ground) };
    let (w, h, border) = (place.area.w, place.area.h, PLACE_RIM * zoom);
    let glass = cx.stage.group();
    let outer = if snap {
        cx.stage.outline(w, h, PLACE_RADIUS * zoom, border, line)
    } else {
        cx.stage.plate(w, h, PLACE_RADIUS * zoom, line)
    };
    let ground = if snap { ground.alpha(0.42) } else { ground };
    let inner =
        cx.stage.plate((w - border * 2.0).max(1.0), (h - border * 2.0).max(1.0), (PLACE_RADIUS - PLACE_RIM) * zoom, ground);
    glass.add(&outer);
    glass.add(&inner);
    Plate { place, glass, outer, inner, words: words_of(place, width, snap, cx), width }
}

fn words_of(place: Place, width: f32, snap: bool, cx: &mut Cx) -> Layer {
    let zoom = place.zoom;
    let (state, ink, soft, dark) = (cx.view.state, cx.desk.ink, cx.desk.ink_soft, cx.desk.theme.dark);
    let desk = cx.view.desk;
    cx.stage.painted(cx.canvas, width, PLACE_WORDS.1 * zoom, |canvas| {
        let side = PLACE_ICON * zoom;
        let title = state.title(place.window);
        let style = Style { size: PLACE_NAME * zoom, ..parts::strong() }.aligned(Align::Center);
        // Leave the desktop visible under the drag target. Only the name needs a quiet background.
        let edge = if snap { 10.0 } else { 0.0 };
        if snap {
            let w = (canvas.width(title, style) + 2.0 * PADDING).max(96.0).min(width);
            let area = Rect::new((width - w) / 2.0, 0.0, w, PLACE_WORDS.1);
            canvas.round(area, PLACE_RADIUS, desk.ground.alpha(0.60));
            canvas.pane_ground(area, PLACE_RADIUS, desk, state.ground);
            canvas.bevel_rim(area, PLACE_RADIUS, desk);
        }
        icon(canvas, state, place.window, Rect::new((width - side) / 2.0, edge, side, side), ink);
        let (first, height) = (edge + side + PLACE_SPACE * zoom, PLACE_LINE * zoom);
        let line = Rect::new(edge, first, width - 2.0 * edge, height);
        let more = match (place.held, place.behind) {
            (true, _) => words::either("이 창은 그대로 있어요", "This window stays here").to_owned(),
            (_, 0) => String::new(),
            (_, count) if words::is_korean() => format!("외 창 {count}개"),
            (_, count) => format!("and {count} more"),
        };
        canvas.text(title, line, style, ink);
        if !more.is_empty() {
            let style = parts::plain(PLACE_MORE * zoom, dark).aligned(Align::Center);
            canvas.text(&more, line.moved(0.0, height * 0.9), style, soft);
        }
    })
}

impl Panel for Landing {
    fn place(&mut self, room: &Room, _: &State, _: &mut Canvas) -> Rect {
        if self.snap { room.screen } else { PLACES.with(|own| own.borrow().area).unwrap_or(room.work) }
    }

    /// Lies below the bar and the board.
    fn manners(&self) -> Manners {
        Manners { through: true, under_bar: true, ..Manners::QUIET }
    }

    fn layers(&mut self, cx: &mut Cx) {
        self.plates.clear();
        if self.snap {
            // No veil over the rest of the desktop while the user is dragging.
            self.follow(Motion::AT_ONCE, cx);
            return;
        }
        let mut screens = PLACES.with(|own| own.borrow().screens.clone());
        if screens.is_empty() {
            screens.push(cx.area);
        }
        for screen in screens {
            let veil = cx.stage.plate(screen.w, screen.h, 0.0, cx.desk.ground.alpha(VEIL));
            veil.move_to(Point { x: screen.x, y: screen.y }, Motion::AT_ONCE);
            cx.stage.above.add(&veil);
        }
        self.follow(Motion::AT_ONCE, cx);
        if !self.open {
            cx.stage.all.fade_to(0.0, Motion::AT_ONCE);
        }
    }

    fn opened(&mut self, cx: &mut Cx) {
        self.follow(if self.open { MOVES } else { Motion::AT_ONCE }, cx);
        self.open = true;
        cx.stage.all.fade_to(1.0, if self.snap { Motion::AT_ONCE } else { COMES });
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        self.open = false;
        if self.snap {
            return Duration::ZERO;
        }
        cx.stage.all.fade_to(0.0, GOES);
        GOES.time
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        if self.snap && what == What::Snap {
            self.follow(Motion::AT_ONCE, cx);
        }
    }

    fn paint(&mut self, _: &mut Canvas, _: Rect, _: &View) {}

    fn holds(&self, _: Point) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(area: Rect) -> Place {
        Place { window: WindowId(1), zoom: 1.0, area, behind: 0, held: false }
    }

    #[test]
    fn a_name_stands_where_nothing_covers_it() {
        let (main, side) = (Rect::new(400.0, 0.0, 800.0, 900.0), Rect::new(100.0, 100.0, 500.0, 700.0));
        assert_eq!(free(main, &[], None), Some(main));
        assert_eq!(free(side, &[place(main)], None), Some(Rect::new(100.0, 100.0, 300.0, 700.0)));
        assert_eq!(free(side, &[place(side)], None), None);
    }

    #[test]
    fn the_board_pushes_a_name_away_only_when_it_covers_it() {
        let board = Some(Rect::new(300.0, 0.0, 1000.0, 146.0));
        let (tall, low) = (Rect::new(400.0, 0.0, 800.0, 900.0), Rect::new(400.0, 0.0, 800.0, 300.0));
        assert_eq!(free(tall, &[], board), Some(tall));
        assert_eq!(free(low, &[], board), Some(Rect::new(400.0, 146.0, 800.0, 154.0)));
    }
}
