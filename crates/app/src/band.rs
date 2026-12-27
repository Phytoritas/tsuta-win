//! Choosing files by pulling a rectangle over them.

use crate::app::{App, Grab};
use crate::geometry::{Glide, Point, Rect};
use crate::lines::{Line, Lines, Tiles};
use crate::model::Selection;
use std::borrow::Cow;

/// The rectangle while the mouse button is held.
pub struct Band {
    /// The pane and its column. None stands for the search results.
    pub place: Option<(usize, usize)>,
    /// Where it began, measured from the start of the list including what is scrolled away.
    from: (f32, f64),
    /// Where the mouse is.
    to: Point,
    /// What was chosen before and takes part. Whatever the band touches changes sides.
    pub kept: Selection,
    /// The mouse has moved far enough to mean it.
    pulled: bool,
}

/// The names of a column or of the search results.
struct List<'a> {
    area: Rect,
    lines: Cow<'a, Lines>,
    tiles: Option<&'a Tiles>,
    scroll: &'a mut Glide,
    selection: &'a mut Selection,
    /// How high a line is.
    row: f32,
}

impl App {
    fn list(&mut self, place: Option<(usize, usize)>) -> Option<List<'_>> {
        let row = self.row_height();
        match place {
            Some((pane, column)) => {
                let shown = self.tab_mut().panes[pane].columns.get_mut(column)?;
                let lines = Cow::Borrowed(&shown.lines);
                Some(List {
                    area: shown.area,
                    lines,
                    tiles: shown.tiles.as_ref(),
                    scroll: &mut shown.scroll,
                    selection: &mut shown.selection,
                    row,
                })
            }
            None => {
                let find = self.find.as_mut()?;
                let lines = Cow::Owned(Lines::plain(find.found.len()));
                let row = find.row;
                Some(List { area: find.area, lines, tiles: None, scroll: &mut find.scroll, selection: &mut find.selection, row })
            }
        }
    }

    /// Whether the press hit an icon or a name, which can be dragged. The rest of a row is free.
    pub fn pressed_name(&self) -> bool {
        self.press.is_some_and(|press| self.names.iter().any(|name| name.contains(press.at)))
    }

    /// Notes where the button went down. Moving the mouse from there pulls the band.
    pub fn begin_band(&mut self, place: Option<(usize, usize)>, keep: bool) {
        let Some(at) = self.press.map(|press| press.at).filter(|_| self.choosing.is_none()) else {
            return;
        };
        let Some(list) = self.list(place) else { return };
        let from = (at.x - list.area.x, f64::from(at.y - list.area.y) + list.scroll.at);
        let kept = if keep { list.selection.clone() } else { Selection::default() };
        self.band = Some(Band { place, from, to: at, kept, pulled: false });
        self.grab(Grab::Band);
    }

    pub fn stretch_band(&mut self, to: Point, far: bool) {
        if let Some(band) = &mut self.band {
            band.to = to;
            band.pulled |= far;
            self.choose_band();
        }
    }

    pub fn is_pulling(&self) -> bool {
        self.band.as_ref().is_some_and(|band| band.pulled)
    }

    /// Chooses what lies between the start of the band and the mouse.
    fn choose_band(&mut self) {
        let Some(band) = self.band.take_if(|band| band.pulled) else {
            return;
        };
        let mut changed = false;
        if let Some(list) = self.list(band.place) {
            let row_height = f64::from(list.row);
            let x = band.to.x - list.area.x;
            let y = f64::from(band.to.y - list.area.y) + list.scroll.at;
            let beside = band.from.0.max(x) < 0.0 || band.from.0.min(x) > list.area.w;
            let next = if beside {
                band.kept.clone()
            } else if let Some(tiles) = list.tiles {
                let (left, right) = (band.from.0.min(x), band.from.0.max(x));
                let (top, bottom) = (band.from.1.min(y), band.from.1.max(y));
                let rows = tiles.between(top, bottom).filter_map(|(line, x, y)| {
                    let Line::Row(row) = line else { return None };
                    (x + 3.0 <= right
                        && x + tiles.width - 3.0 >= left
                        && y + 3.0 <= bottom
                        && y + f64::from(tiles.height) - 3.0 >= top)
                        .then_some(row)
                });
                band.kept.changed_rows(rows, y < band.from.1 || y == band.from.1 && x < band.from.0)
            } else {
                band.kept.changed_between(band.from.1 / row_height, y / row_height, &list.lines)
            };
            changed = *list.selection != next;
            *list.selection = next;
        }
        self.band = Some(band);
        if changed {
            self.choice_changed(true);
        }
    }

    /// Scrolls while the mouse is held above or below the list, the further away the faster.
    pub fn scroll_band(&mut self, seconds: f64) -> bool {
        let Some((place, to)) = self.band.as_ref().filter(|band| band.pulled).map(|band| (band.place, band.to)) else {
            return false;
        };
        let Some(list) = self.list(place) else {
            return false;
        };
        let beyond = f64::from((to.y - list.area.bottom()).max(0.0) + (to.y - list.area.y).min(0.0));
        let content = list.tiles.map_or(list.lines.count() as f64 * f64::from(list.row), |tiles| tiles.content);
        let most = (content - f64::from(list.area.h)).max(0.0);
        let at = (list.scroll.at + beyond * (8.0 + 0.6 * beyond.abs()) * seconds).clamp(0.0, most);
        let scrolls = beyond != 0.0 && at != list.scroll.at;
        if scrolls {
            *list.scroll = Glide::still(at);
        }
        self.choose_band();
        scrolls
    }

    /// The button went up. The next column and the preview follow what was chosen.
    /// Returns false when the mouse had not moved.
    pub fn end_band(&mut self) -> bool {
        let Some(band) = self.band.take().filter(|band| band.pulled) else {
            return false;
        };
        match band.place {
            Some((pane, column)) => self.follow_choice(pane, column),
            None => self.choice_changed(false),
        }
        true
    }

    /// The rectangle as it lies in the window.
    pub fn band_area(&mut self) -> Option<Rect> {
        let band = self.band.as_ref().filter(|band| band.pulled)?;
        let (place, from, to) = (band.place, band.from, band.to);
        let list = self.list(place)?;
        let (x, y) = (list.area.x + from.0, list.area.y + (from.1 - list.scroll.at) as f32);
        Some(Rect::new(x.min(to.x), y.min(to.y), (x - to.x).abs(), (y - to.y).abs()))
    }
}
