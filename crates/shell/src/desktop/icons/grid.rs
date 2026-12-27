//! Resolve only collisions on an aligned desktop. Positions are in the
//! current view's pixels, including the origin of each monitor's work area.
use crate::Rect;
use std::collections::HashMap;
use windows::Win32::Foundation::POINT;

struct Grid {
    area: Rect,
    step: POINT,
    cells: HashMap<(i32, i32), POINT>,
}

impl Grid {
    fn contains(&self, p: POINT) -> bool {
        (self.area.left..self.area.right).contains(&p.x)
            && (self.area.top..self.area.bottom).contains(&p.y)
    }

    fn cell(&self, p: POINT) -> (i32, i32) {
        (
            (p.x - self.area.left) / self.step.x,
            (p.y - self.area.top) / self.step.y,
        )
    }

    fn fits(&self, p: POINT) -> bool {
        let (col, row) = self.cell(p);
        if self.cells.contains_key(&(col, row)) {
            return false;
        }
        // Two points on opposite sides of a cell boundary can still be
        // almost coincident. Allow one pixel for fractional DPI rounding.
        for x in col - 1..=col + 1 {
            for y in row - 1..=row + 1 {
                if let Some(other) = self.cells.get(&(x, y))
                    && p.x.abs_diff(other.x) < (self.step.x - 1) as u32
                    && p.y.abs_diff(other.y) < (self.step.y - 1) as u32
                {
                    return false;
                }
            }
        }
        true
    }

    fn reserve(&mut self, p: POINT) {
        self.cells.insert(self.cell(p), p);
    }

    fn nearest(&self, p: POINT, start: POINT) -> Option<POINT> {
        let (dx, dy) = (self.step.x, self.step.y);
        let (col, row) = self.cell(p);
        let cols = self.area.width() / dx;
        let rows = self.area.height() / dy;
        if self.cells.len() >= (cols * rows) as usize {
            return None;
        }
        // Visit each ring once, trying cells in the same row first.
        for radius in 0..=cols.max(rows) {
            let candidate = |x, y| {
                let point = POINT {
                    x: start.x + x * dx,
                    y: start.y + y * dy,
                };
                self.fits(point).then_some(point)
            };
            for x in [col - radius, col + radius] {
                if !(0..cols).contains(&x) {
                    continue;
                }
                for distance in 0..=radius {
                    for y in [row - distance, row + distance] {
                        if (0..rows).contains(&y)
                            && let Some(point) = candidate(x, y)
                        {
                            return Some(point);
                        }
                    }
                }
            }
            for x in (col - radius).max(0)..=(col + radius).min(cols - 1) {
                for y in [row - radius, row + radius] {
                    if (0..rows).contains(&y)
                        && let Some(point) = candidate(x, y)
                    {
                        return Some(point);
                    }
                }
            }
        }
        None
    }
}

// Keep a group intact on a user drop. Never move a neighbour to make room.
pub(in crate::desktop) fn room_for_drop(
    area: Rect,
    step: POINT,
    fixed: &[POINT],
    targets: &[(i32, POINT, POINT)],
) -> bool {
    if step.x <= 1 || step.y <= 1 {
        return true;
    }
    let mut grid = Grid {
        area,
        step,
        cells: HashMap::new(),
    };
    for &p in fixed {
        if grid.contains(p) {
            grid.reserve(p);
        }
    }
    for &(_, _, p) in targets {
        if grid.contains(p) {
            if !grid.fits(p) {
                return false;
            }
            grid.reserve(p);
        }
    }
    true
}

pub(super) fn separate(area: Rect, step: POINT, fixed: &[POINT], targets: &mut [Option<POINT>]) {
    if area.is_empty() || step.x <= 1 || step.y <= 1 {
        return;
    }
    let mut grid = Grid {
        area,
        step,
        cells: HashMap::new(),
    };
    let mut order: Vec<_> = targets
        .iter_mut()
        .filter(|v| v.is_some_and(|p| grid.contains(p)))
        .collect();
    if order.is_empty() {
        return;
    }
    let mut start = None;
    for &p in fixed {
        if grid.contains(p) {
            grid.reserve(p);
            start.get_or_insert(p);
        }
    }
    order.sort_by_key(|point| point.map(|p| (p.x, p.y)));
    // Keep every healthy position before finding room for collisions.
    let mut displaced = Vec::new();
    for point in order {
        let Some(p) = *point else { continue };
        if grid.fits(p) {
            grid.reserve(p);
            start.get_or_insert(p);
        } else {
            displaced.push((point, p));
        }
    }
    let Some(anchor) = start else { return };
    let origin = POINT {
        x: area.left + (anchor.x - area.left) % step.x,
        y: area.top + (anchor.y - area.top) % step.y,
    };
    for (point, p) in displaced {
        // A full monitor is left to DefView. Do not steal a cell on another display.
        *point = grid.nearest(p, origin);
        if let Some(moved) = *point {
            grid.reserve(moved);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_import_uses_the_actual_grid_and_stays_on_the_middle_display() {
        let before: Vec<_> = (0..35)
            .map(|i| {
                Some(POINT {
                    x: 3840 + 9 + i / 18 * 76,
                    y: 2 + i % 18 * 110,
                })
            })
            .collect();
        let area = Rect::new(3840, 0, 3840, 2068);
        let mut after = before.clone();
        separate(area, POINT { x: 76, y: 110 }, &[], &mut after);
        assert_eq!(after, before);
        let step = POINT { x: 150, y: 150 };
        separate(area, step, &[], &mut after);
        for (i, point) in after.iter().enumerate() {
            let p = point.unwrap();
            assert!(area.contains(&Rect::new(p.x, p.y, 1, 1)));
            for other in after[..i].iter().flatten() {
                assert!((p.x - other.x).abs() >= step.x - 1 || (p.y - other.y).abs() >= step.y - 1);
            }
        }
        let mut again = after.clone();
        separate(area, step, &[], &mut again);
        assert_eq!(again, after);
    }

    #[test]
    fn a_group_drop_cannot_cover_a_neighbour_at_its_far_end() {
        let area = Rect::new(0, 0, 500, 300);
        let step = POINT { x: 100, y: 100 };
        let row = |x| POINT { x, y: 8 };
        let moves = [(0, row(5), row(105)), (1, row(105), row(205))];
        assert!(room_for_drop(area, step, &[row(305)], &moves));
        assert!(!room_for_drop(area, step, &[row(205)], &moves));
    }

    #[test]
    fn late_items_cannot_displace_a_neighbour_or_cross_displays() {
        let left = POINT { x: 8, y: 3 };
        let right = POINT { x: 108, y: 3 };
        let other = POINT { x: 208, y: 3 };
        let mut targets = [Some(left), Some(other), Some(right)];
        separate(
            Rect::new(0, 0, 200, 100),
            POINT { x: 100, y: 100 },
            &[left],
            &mut targets,
        );
        assert_eq!(targets, [None, Some(other), Some(right)]);
    }
}
