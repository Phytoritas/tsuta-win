//! Geometry for the current folder. Only group boundaries are stored, never one box per item.

use super::{Line, Lines};
use crate::geometry::Rect;

#[derive(Clone, Copy)]
struct Run {
    section: usize,
    first: usize,
    count: usize,
    top: f64,
    names: f64,
    bottom: f64,
}

pub struct Tiles {
    pub across: usize,
    pub width: f32,
    pub height: f32,
    pub content: f64,
    pub heading: f32,
    runs: Vec<Run>,
}

impl Tiles {
    pub fn new(width: f32, heading: f32, lines: &Lines) -> Self {
        let compact = heading <= 30.0;
        let across = ((width / if compact { 94.0 } else { 116.0 }) as usize).max(1);
        let height = if compact { 85.0 } else { 104.0 };
        let mut tiles = Self { across, width: width / across as f32, height, heading, content: 0.0, runs: Vec::new() };
        tiles.arrange(lines);
        tiles
    }

    pub fn arrange(&mut self, lines: &Lines) {
        self.runs.clear();
        self.content = 0.0;
        for part in &lines.parts {
            let top = self.content;
            let names = top + if part.has_heading { f64::from(self.heading) } else { 0.0 };
            let count = part.shown();
            let bottom = names + count.div_ceil(self.across) as f64 * f64::from(self.height);
            self.runs.push(Run { section: part.section, first: part.row, count, top, names, bottom });
            self.content = bottom;
        }
    }

    fn run(&self, row: usize) -> Option<Run> {
        let index = self.runs.partition_point(|run| run.first <= row).checked_sub(1)?;
        self.runs.get(index).copied().filter(|run| row - run.first < run.count)
    }

    fn offset(&self, run: Run, row: usize) -> (f32, f64) {
        let relative = row - run.first;
        let x = (relative % self.across) as f32 * self.width;
        let y = run.names + (relative / self.across) as f64 * f64::from(self.height);
        (x, y)
    }

    pub fn top(&self, row: usize) -> Option<f64> {
        Some(self.offset(self.run(row)?, row).1)
    }

    pub fn rect(&self, row: usize, area: Rect, scroll: f64) -> Option<Rect> {
        let (x, y) = self.offset(self.run(row)?, row);
        Some(Rect::new(area.x + x, area.y + (y - scroll) as f32, self.width, self.height).inset(3.0, 3.0))
    }

    /// Step by a visual row, keeping the horizontal position where the next group allows.
    pub fn vertical(&self, row: usize, down: bool) -> Option<usize> {
        let run = self.run(row)?;
        let (_, y) = self.offset(run, row);
        let next = if down {
            let edge = y + f64::from(self.height);
            let start = self.runs.partition_point(|run| run.bottom <= edge);
            self.runs[start..].iter().find(|run| run.count != 0)?
        } else {
            let end = self.runs.partition_point(|run| run.names < y);
            self.runs[..end].iter().rev().find(|run| run.count != 0)?
        };
        let target = if down { y + f64::from(self.height) } else { y - f64::from(self.height) };
        let line = ((target.min(next.bottom - f64::from(self.height)) - next.names) / f64::from(self.height)) as usize;
        let slot = line * self.across + (row - run.first) % self.across;
        Some(next.first + slot.min(next.count - 1))
    }

    pub fn section_at(&self, scroll: f64) -> Option<usize> {
        self.runs.get(self.runs.partition_point(|run| run.bottom <= scroll)).map(|run| run.section)
    }

    pub fn section_top(&self, section: usize) -> Option<f64> {
        self.runs.get(section).map(|run| run.top)
    }

    /// Both painting and box selection begin at the first intersecting row, even after a large jump.
    pub fn between(&self, start: f64, end: f64) -> impl Iterator<Item = (Line, f32, f64)> + '_ {
        let first = self.runs.partition_point(|run| run.bottom <= start);
        self.runs[first..].iter().take_while(move |run| run.top < end).flat_map(move |&run| {
            let heading = (run.names > run.top && run.names > start).then_some((Line::Heading(run.section), 0.0, run.top));
            let line = |at: f64| (at - run.names) / f64::from(self.height);
            let from = (line(start).floor() as usize * self.across).min(run.count);
            let to = (line(end).ceil() as usize * self.across).min(run.count);
            heading.into_iter().chain((run.first + from..run.first + to).map(move |row| {
                let (x, y) = self.offset(run, row);
                (Line::Row(row), x, y)
            }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_visible_tiles_do_not_require_a_walk_through_the_folder() {
        let tiles = Tiles::new(580., 36., &Lines::plain(10_000_003));
        assert_eq!(tiles.across, 5);
        let height = f64::from(tiles.height);
        let rows: Vec<_> = tiles.between(tiles.content - height, tiles.content).map(|(line, _, _)| line).collect();
        assert_eq!(rows, [Line::Row(10_000_000), Line::Row(10_000_001), Line::Row(10_000_002)]);
        assert_eq!(tiles.vertical(9_999_999, true), Some(10_000_002));
        assert_eq!(tiles.vertical(10_000_001, false), Some(9_999_996));
        assert_eq!(tiles.vertical(10_000_001, true), None);
        assert_eq!(tiles.vertical(0, false), None);
    }
}
