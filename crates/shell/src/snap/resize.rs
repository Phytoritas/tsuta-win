//! Adjust the neighbouring edges from their initial positions, never from a rounded previous step.

use super::Engine;
use super::place::{self, Placed, near};
use crate::tidy::{self, Before, Smallest};
use crate::windows::seen_frame;
use crate::{Monitor, Rect, WindowId, pixels};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

fn joining(a: Rect, b: Rect, gap: i32) -> Option<Edge> {
    let close = |distance: i32| (distance - gap).abs() <= 3;
    if a.bottom.min(b.bottom) > a.top.max(b.top) {
        if close(a.left - b.right) {
            return Some(Edge::Left);
        }
        if close(b.left - a.right) {
            return Some(Edge::Right);
        }
    }
    if a.right.min(b.right) > a.left.max(b.left) {
        if close(a.top - b.bottom) {
            return Some(Edge::Top);
        }
        if close(b.top - a.bottom) {
            return Some(Edge::Bottom);
        }
    }
    None
}

struct Neighbour {
    window: WindowId,
    edge: Edge,
    frame: Rect,
    before: Before,
    least: Smallest,
    last: Rect,
}

impl Edge {
    fn limit(self, mut a: Rect, b: Rect, gap: i32, least: Smallest) -> Rect {
        match self {
            Self::Left => a.left = a.left.max(b.left + least.width + gap),
            Self::Right => a.right = a.right.min(b.right - least.width - gap),
            Self::Top => a.top = a.top.max(b.top + least.height + gap),
            Self::Bottom => a.bottom = a.bottom.min(b.bottom - least.height - gap),
        }
        a
    }

    fn beside(self, a: Rect, mut b: Rect, gap: i32) -> Rect {
        match self {
            Self::Left => b.right = a.left - gap,
            Self::Right => b.left = a.right + gap,
            Self::Top => b.bottom = a.top - gap,
            Self::Bottom => b.top = a.bottom + gap,
        }
        b
    }
}

pub(super) struct Resize {
    neighbours: Vec<Neighbour>,
    monitor: Monitor,
    gap: i32,
    frame: Rect,
    wanted: Rect,
}

impl Resize {
    pub fn new(placed: Placed, places: &[Placed], monitor: &Monitor, all: &[Monitor]) -> Self {
        let gap = pixels(tidy::GAP, monitor.dpi);
        let neighbours = places
            .iter()
            .filter_map(|p| {
                if p.window == placed.window || p.monitor != placed.monitor {
                    return None;
                }
                let edge = joining(placed.frame, p.frame, gap)?;
                if !p.still_there() || !place::resizable(p.window) || !place::movable(p.window) {
                    return None;
                }
                Some(Neighbour {
                    window: p.window,
                    edge,
                    frame: p.frame,
                    before: Before::of(p.window, all)?,
                    least: tidy::smallest(p.window),
                    last: p.frame,
                })
            })
            .collect();
        Self {
            neighbours,
            monitor: monitor.clone(),
            gap,
            frame: placed.frame,
            wanted: placed.frame,
        }
    }

    pub fn follow(&mut self, window: WindowId) {
        let Some(frame) = seen_frame(window.handle()) else {
            return;
        };
        let mut wanted = frame;
        for n in &self.neighbours {
            wanted = n.edge.limit(wanted, n.frame, self.gap, n.least);
        }
        if wanted.is_empty() {
            return;
        }
        self.wanted = wanted;
        if wanted != frame {
            let _ = tidy::nudge(window, wanted);
        }
        for n in &mut self.neighbours {
            let next = n.edge.beside(wanted, n.frame, self.gap);
            if next != n.last && n.before.is_same() && tidy::nudge(n.window, next).is_ok() {
                n.last = next;
            }
        }
    }

    pub fn cancel(self) {
        for n in self.neighbours {
            if n.last != n.frame && n.before.is_same() {
                let _ = n.before.restore();
            }
        }
    }

    pub fn finish(mut self, engine: &mut Engine, window: WindowId, initial: Before) {
        self.follow(window);
        let mut before = Vec::new();
        let mut keep = |id: WindowId, was: Rect, wanted: Rect, old: Before| {
            if !old.is_same() {
                return;
            }
            // The final asynchronous move may still be in the other thread's queue.
            if seen_frame(id.handle()).is_some_and(|now| !near(wanted, now)) {
                let _ = tidy::put(id, wanted, &self.monitor);
            }
            if let Some(now) = seen_frame(id.handle())
                && let Some(p) = engine.places.iter_mut().find(|p| p.window == id)
            {
                p.frame = now;
                if !near(was, now) {
                    before.push(old);
                }
            }
        };
        keep(window, self.frame, self.wanted, initial);
        for n in self.neighbours {
            if n.last != n.frame {
                keep(n.window, n.frame, n.last, n.before);
            }
        }
        if !before.is_empty() {
            engine.record(before, None);
        }
    }
}

#[test]
fn only_edges_with_a_common_length_move_and_the_smaller_neighbour_can_stop_the_drag() {
    let a = Rect::new(-1040, 40, 500, 500);
    let b = Rect::new(-522, 40, 500, 240);
    assert_eq!(joining(a, b, 18), Some(Edge::Right));
    assert_eq!(joining(a, b.moved(0, 518), 18), None);
    let mut pulled = a;
    pulled.right += 250;
    let size = Smallest {
        width: 400,
        height: 200,
    };
    let limited = Edge::Right.limit(pulled, b, 18, size);
    assert_eq!(limited.width(), 600);
    let beside = Edge::Right.beside(limited, b, 18);
    assert_eq!(beside.width(), 400);
    assert_eq!(beside.left - limited.right, 18);
    assert_eq!(
        Edge::Bottom.beside(a, b.moved(-518, 518), 18).top,
        a.bottom + 18
    );
}
