//! There is only one grid. The paint, the buttons read aloud and the shell all use its cells.
use super::*;
use crate::screens::tidy::layout::{PADDING, TILE_SPACE};
use tsuta_shell::snap::{Hit, plans, zones};
use tsuta_ui::desk::BELOW_BAR;

#[derive(Default)]
pub(super) struct Layout {
    pub bounds: Rect,
    pub pane: Rect,
    pub tiles: Vec<Rect>,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Copy)]
pub(super) struct Cell {
    pub tile: usize,
    pub plan: Plan,
    pub zone: usize,
    pub area: Rect,
}

impl Layout {
    pub fn new(split: &Split, room: &Room, scale: f32) -> Self {
        let free = room.free();
        let work = split.monitor.work;
        let plans = plans(&split.monitor);
        let (w, h) = if work.height() > work.width() { (58.0_f32, 88.0_f32) } else { (92.0, 56.0) };
        let across = if plans.len() == 4 { 2 } else { plans.len().clamp(1, 3) };
        let rows = plans.len().div_ceil(across).max(1);
        let fit = |size: f32, n: usize| (size - 2.0 * (PADDING + 8.0) + TILE_SPACE) / n as f32 - TILE_SPACE;
        let (w, h) = (w.min(fit(free.w, across)).max(1.0), h.min(fit(free.h, rows)).max(1.0));
        let span = |length, count| (length + TILE_SPACE) * count as f32 - TILE_SPACE;
        let width = span(w, across) + 2.0 * PADDING;
        let height = span(h, rows) + 2.0 * PADDING;
        let (middle, y) = match split.mode {
            Mode::Hover(button) => {
                let button = split.units(button, scale);
                let below = button.bottom() + BELOW_BAR;
                let above = button.y - BELOW_BAR - height;
                (button.center().x, if below + height <= free.bottom() || above < free.y { below } else { above })
            }
            Mode::Keys(window) => {
                let window = split.units(window, scale);
                (window.center().x, window.y + BELOW_BAR)
            }
            _ => (free.center().x, free.y + BELOW_BAR),
        };
        let x = (middle - width / 2.0).min(free.right() - width - 8.0).max(free.x + 8.0);
        let y = y.min(free.bottom() - height - BELOW_BAR).max(free.y + BELOW_BAR);
        let bounds = parts::around(Rect::new(x, y, width, height));
        let pane = parts::inner(Rect::new(0.0, 0.0, bounds.w, bounds.h));
        let mut tiles = Vec::new();
        let mut cells = Vec::new();
        for (tile, &plan) in plans.iter().enumerate() {
            let (row, col) = (tile / across, tile % across);
            let count = across.min(plans.len() - row * across);
            let x = pane.center().x - span(w, count) / 2.0 + col as f32 * (w + TILE_SPACE);
            let y = pane.y + PADDING + row as f32 * (h + TILE_SPACE);
            let area = Rect::new(x, y, w, h);
            tiles.push(area);
            let zones = zones(&split.monitor, plan);
            let Some(first) = zones.first() else { continue };
            // Divide the miniature at exactly the cuts of the full-sized layout. Paint a gap inside each hit area.
            let gap = first.left - work.left;
            let sx = w / (work.width() - gap) as f32;
            let sy = h / (work.height() - gap) as f32;
            for (zone, rect) in zones.into_iter().enumerate() {
                let x = area.x + (rect.left - work.left - gap) as f32 * sx;
                let y = area.y + (rect.top - work.top - gap) as f32 * sy;
                let area = Rect::new(x, y, (rect.width() + gap) as f32 * sx, (rect.height() + gap) as f32 * sy);
                cells.push(Cell { tile, plan, zone, area });
            }
        }
        Self { bounds, pane, tiles, cells }
    }

    pub fn report(&self, monitor: &Monitor, scale: f32) -> Command {
        // Shown snaps the origin of the window to whole pixels before placing it.
        let x = monitor.area.left + (self.bounds.x * scale).round() as i32;
        let y = monitor.area.top + (self.bounds.y * scale).round() as i32;
        let px = |v: f32| (v * scale).round() as i32;
        let screen = |area: Rect| Pixels {
            left: x + px(area.x),
            top: y + px(area.y),
            right: x + px(area.right()),
            bottom: y + px(area.bottom()),
        };
        let hit = |cell: &Cell| Hit { plan: cell.plan, zone: cell.zone, rect: screen(cell.area) };
        Command::SnapPane(Some(screen(self.pane)), self.cells.iter().map(hit).collect())
    }

    pub fn at(&self, at: Point) -> Option<usize> {
        self.cells.iter().position(|cell| cell.area.contains(at))
    }

    pub fn index(&self, selected: (Plan, usize)) -> Option<usize> {
        self.cells.iter().position(|cell| (cell.plan, cell.zone) == selected)
    }

    pub fn next(&self, current: usize, tile: Option<usize>, key: Key, back: bool) -> Option<usize> {
        let accepts = |cell: &&Cell| tile.is_none_or(|tile| tile == cell.tile);
        let first = self.cells.iter().position(|cell| accepts(&cell))?;
        let last = self.cells.iter().rposition(|cell| accepts(&cell))?;
        if !(first..=last).contains(&current) {
            return Some(first);
        }
        let center = self.cells[current].area.center();
        match key {
            Key::Home => Some(first),
            Key::End => Some(last),
            Key::Tab if back => Some(if current == first { last } else { current - 1 }),
            Key::Tab => Some(if current == last { first } else { current + 1 }),
            _ => {
                let distance = |(i, cell): (usize, &Cell)| {
                    let (dx, dy) = (cell.area.center().x - center.x, cell.area.center().y - center.y);
                    let (along, across) = match key {
                        Key::Left => (-dx, dy),
                        Key::Right => (dx, dy),
                        Key::Up => (-dy, dx),
                        Key::Down => (dy, dx),
                        _ => return None,
                    };
                    // A tall neighbour can have its centre well above the starting point.
                    (along > 1.0).then_some((i, along * along + 3.0 * across * across))
                };
                self.cells
                    .iter()
                    .enumerate()
                    .filter(|(_, cell)| accepts(cell))
                    .filter_map(distance)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i)
                    .or(Some(current))
            }
        }
    }
}
