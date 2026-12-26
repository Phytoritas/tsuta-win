//! Follow a system move loop without installing a mouse hook.

use super::arrows::{corner, side};
use super::place::{self, Placed, Start};
use super::resize::Resize;
use super::{CANCELLED, DRAG, Engine, Hit, Plan, SnapChange, cursor, inside, zones};
use crate::monitors::monitor_of;
use crate::tidy::{self, Smallest};
use crate::windows::seen_frame;
use crate::{Monitor, Rect, WindowId, monitors, pixels};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropAt {
    Maximize,
    Zone(Plan, usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Selection {
    monitor: isize,
    pane: bool,
    target: Option<DropAt>,
}

fn select(m: &Monitor, at: (i32, i32), open: bool, pane: Option<Rect>, hits: &[Hit]) -> Selection {
    let (x, y) = at;
    let px = |n| pixels(n, m.dpi);
    let center = (m.work.left + m.work.right) / 2;
    let middle = (x - center).abs() <= px(180).min(m.work.width() / 3);
    // With a single monitor Windows keeps the pointer of a drag off the bars at its edges.
    let top = y <= m.work.top.max(m.area.top + px(9));
    let left = x <= m.work.left.max(m.area.left + px(10));
    let right = x >= (m.work.right - 1).min(m.area.right - px(11));
    let bottom = y >= (m.work.bottom - 1).min(m.area.bottom - px(10));
    let at_pane = open && pane.is_some_and(|rect| inside(rect.inset(-px(10)), at));
    // Keep a path open from the bar to the cells while the pane slides out.
    let show = at_pane || (middle && y <= m.work.top + px(if open { 232 } else { 20 }));
    let target = if show {
        hits.iter()
            .find(|hit| inside(hit.rect, at))
            .map(|hit| DropAt::Zone(hit.plan, hit.zone))
    } else if ((left || right) && (y <= m.work.top + px(54) || y >= m.work.bottom - px(54)))
        || ((top || bottom) && (x < m.area.left + px(54) || x >= m.area.right - px(54)))
    {
        let (plan, zone) = corner(m, x >= center, y >= (m.area.top + m.area.bottom) / 2);
        Some(DropAt::Zone(plan, zone))
    } else if left || right {
        let (plan, zone) = side(m, right);
        Some(DropAt::Zone(plan, zone))
    } else if top {
        Some(DropAt::Maximize)
    } else {
        None
    };
    Selection {
        monitor: m.handle,
        pane: show,
        target,
    }
}

fn down() -> bool {
    let key = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } == 0 {
        VK_LBUTTON
    } else {
        VK_RBUTTON
    };
    unsafe { GetAsyncKeyState(key.0.into()) < 0 }
}

fn sizing(window: WindowId, at: (i32, i32)) -> bool {
    let mut hit = 0;
    let l = (at.0 as u16 as isize) | ((at.1 as u16 as isize) << 16);
    unsafe {
        SendMessageTimeoutW(
            window.handle(),
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(l),
            SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
            20,
            Some(&mut hit),
        );
    }
    (HTLEFT..=HTBOTTOMRIGHT).contains(&(hit as u32))
}

/// Windows can draw only an outline until the button goes up, and a window at its smallest size stands still. Any
/// other window has followed the pointer by then.
const STILL: Duration = Duration::from_millis(300);

/// The first news of a fast drag comes when the pointer is already ahead of the window, often above its upper edge.
/// Only what the window does next tells a move from a change of size.
enum Way {
    Unsure,
    Move,
    /// None for a window that we did not place. Windows changes its size alone.
    Size(Option<Resize>),
}

fn resized(before: Rect, now: Rect) -> bool {
    (now.width() - before.width()).abs() > 3 || (now.height() - before.height()).abs() > 3
}

/// Whether it is a change of size, as soon as that shows.
fn sized(before: Rect, now: Rect) -> Option<bool> {
    if resized(before, now) {
        return Some(true);
    }
    let steps = (now.left - before.left)
        .abs()
        .max((now.top - before.top).abs());
    (steps > 4).then_some(false)
}

pub(super) struct Drag {
    window: WindowId,
    all: Vec<Monitor>,
    start: Start,
    initial: Rect,
    dpi: u32,
    min: Smallest,
    held: (i32, i32),
    previous: Option<Selection>,
    way: Way,
    placed: Option<Placed>,
    restore: bool,
    moved: bool,
    since: Instant,
}

fn held_frame(initial: Rect, held: (i32, i32), at: (i32, i32), size: (i32, i32), dpi: u32) -> Rect {
    let fraction =
        (f64::from(held.0 - initial.left) / f64::from(initial.width().max(1))).clamp(0.0, 1.0);
    let x = (f64::from(size.0) * fraction).round() as i32;
    let y = (held.1 - initial.top).clamp(1, pixels(44, dpi).max(1));
    Rect::new(at.0 - x, at.1 - y, size.0, size.1)
}

impl Drag {
    fn restored(&self, at: (i32, i32), monitor: &Monitor) -> Rect {
        let size = self.start.original.size(monitor.dpi);
        held_frame(self.initial, self.held, at, size, monitor.dpi)
    }

    fn decide(&mut self, engine: &Engine, far: i32, last: bool) {
        let Some(now) = seen_frame(self.window.handle()) else {
            return;
        };
        let size = match sized(self.initial, now) {
            Some(size) => size,
            None if far >= pixels(16, self.dpi) && self.since.elapsed() >= STILL => {
                sizing(self.window, self.held)
            }
            None if last && self.placed.is_some_and(|p| resized(p.frame, now)) => true,
            None => return,
        };
        self.moved = !size;
        self.way = if size {
            let resize = self.placed.and_then(|p| {
                let monitor = self.all.iter().find(|m| m.handle == p.monitor)?;
                Some(Resize::new(p, &engine.places, monitor, &self.all))
            });
            Way::Size(resize)
        } else {
            Way::Move
        };
    }

    fn update(&mut self, engine: &mut Engine, at: (i32, i32), last: bool) {
        let far = (at.0 - self.held.0).abs().max((at.1 - self.held.1).abs());
        if matches!(self.way, Way::Unsure) {
            self.decide(engine, far, last);
        }
        match &mut self.way {
            Way::Move => self.moved |= far >= pixels(5, self.dpi),
            Way::Size(Some(resize)) => resize.follow(self.window),
            _ => {}
        }
        if !self.moved {
            return;
        }
        let Some(monitor) = self.all.iter().find(|m| inside(m.area, at)) else {
            return;
        };
        if self.restore {
            let wanted = self.restored(at, monitor);
            if unsafe { IsZoomed(self.window.handle()) }.as_bool() {
                let _ = unsafe { ShowWindowAsync(self.window.handle(), SW_RESTORE) };
            } else if seen_frame(self.window.handle()).is_some_and(|now| !place::near(now, wanted))
            {
                let _ = tidy::nudge(self.window, wanted);
            }
        }
        let open = self
            .previous
            .is_some_and(|p| p.pane && p.monitor == monitor.handle);
        let selection = select(monitor, at, open, engine.pane, &engine.hits);
        if self.previous == Some(selection) {
            return;
        }
        self.previous = Some(selection);
        let mut over = None;
        let target = match selection.target {
            Some(DropAt::Maximize) => Some(monitor.work),
            Some(DropAt::Zone(plan, zone)) => {
                over = selection.pane.then_some((plan, zone));
                let min = place::minimum(self.min, self.dpi, monitor.dpi);
                zones(monitor, plan)
                    .get(zone)
                    .map(|r| place::fitted(*r, monitor, min))
            }
            None => None,
        };
        engine.tell(SnapChange::Drag {
            window: self.window,
            monitor: monitor.clone(),
            at,
            pane: selection.pane,
            target,
            over,
        });
    }
}

impl Engine {
    pub(super) fn begin_drag(&mut self, window: WindowId) {
        self.close_hover();
        self.cancel_drag();
        if !down() || !place::resizable(window) || !place::movable(window) {
            return;
        }
        CANCELLED.store(false, Ordering::Release);
        let Some(at) = cursor() else { return };
        let all = monitors();
        let current = monitor_of(window.handle());
        let Some(monitor) = all.iter().find(|m| m.handle == current) else {
            return;
        };
        let Some(mut start) = self.start(window, monitor, &all) else {
            return;
        };
        let Some(frame) = seen_frame(window.handle()) else {
            return;
        };
        let placed = self.places.iter().copied().find(|p| {
            p.window == window
                && p.same()
                // A fast drag can reach us after the window or one of its edges has already moved.
                && (!resized(p.frame, frame)
                    || ((p.frame.left - frame.left).abs() <= 3
                        || (p.frame.right - frame.right).abs() <= 3)
                        && ((p.frame.top - frame.top).abs() <= 3
                            || (p.frame.bottom - frame.bottom).abs() <= 3))
        });
        if let Some(p) = placed {
            start.original = p.original;
        }
        // A maximized window has no edges to pull, and Windows leaves it where it is.
        let zoomed = unsafe { IsZoomed(window.handle()) }.as_bool();
        let dpi = monitor.dpi;
        let min = tidy::smallest(window);
        self.drag = Some(Drag {
            window,
            all,
            start,
            initial: frame,
            dpi,
            min,
            held: at,
            previous: None,
            way: if zoomed { Way::Move } else { Way::Unsure },
            placed,
            restore: placed.is_some() || zoomed,
            moved: false,
            since: Instant::now(),
        });
        if unsafe { SetTimer(Some(self.window), DRAG, 16, None) } == 0 {
            self.cancel_drag();
        } else {
            self.follow_drag();
        }
    }

    pub(super) fn follow_drag(&mut self) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        let window = drag.window;
        if !CANCELLED.load(Ordering::Acquire)
            && drag.start.before.is_same()
            && let Some(at) = cursor()
        {
            drag.update(self, at, false);
            self.drag = Some(drag);
            let ours = |drag: &Drag| !matches!(drag.way, Way::Size(None));
            if !self.drag.as_ref().is_some_and(ours) {
                self.take_drag();
            } else if !down() {
                // Windows normally sends MOVESIZEEND first. The window may also have closed.
                self.end_drag(window);
            }
        } else {
            self.drag = Some(drag);
            self.cancel_drag();
        }
    }

    fn take_drag(&mut self) -> Option<Drag> {
        let drag = self.drag.take()?;
        let _ = unsafe { KillTimer(Some(self.window), DRAG) };
        self.pane = None;
        self.hits.clear();
        if matches!(drag.way, Way::Move) {
            self.tell(SnapChange::DragEnded);
        }
        Some(drag)
    }

    pub(super) fn cancel_drag(&mut self) {
        if let Some(drag) = self.take_drag() {
            if let Way::Size(Some(resize)) = drag.way {
                resize.cancel();
            }
            if drag.restore && drag.moved && drag.start.before.is_same() {
                let _ = drag.start.before.restore();
            }
        }
    }

    pub(super) fn end_drag(&mut self, window: WindowId) {
        if self.drag.as_ref().is_none_or(|d| d.window != window) {
            return;
        }
        if CANCELLED.load(Ordering::Acquire) || !place::movable(window) {
            self.cancel_drag();
            return;
        }
        let Some(at) = cursor() else {
            self.cancel_drag();
            return;
        };
        let mut drag = self.drag.take().unwrap();
        drag.update(self, at, true);
        self.drag = Some(drag);
        let drag = self.take_drag().unwrap();
        if !drag.start.before.is_same() {
            return;
        }
        if let Way::Size(resize) = drag.way {
            if let Some(resize) = resize {
                resize.finish(self, window, drag.start.before);
            }
            return;
        }
        let Some(monitor) = drag.all.iter().find(|m| inside(m.area, at)) else {
            return;
        };
        match drag.previous.and_then(|p| p.target) {
            Some(DropAt::Zone(plan, zone)) => self.place(window, monitor, plan, zone, drag.start),
            Some(DropAt::Maximize) => self.show(window, drag.start.before, SW_MAXIMIZE),
            None if drag.restore && drag.moved => {
                let frame = drag.restored(at, monitor);
                if tidy::put(window, frame, monitor).is_ok() {
                    self.places.retain(|p| p.window != window);
                    self.record(vec![drag.start.before], None);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout::screen;
    use super::*;

    #[test]
    fn the_plate_and_drop_agree_at_edges_and_on_the_way_to_the_pane() {
        use DropAt::*;
        use Plan::*;
        let mut m = screen(Rect::new(-1920, 40, 1920, 1040), 96);
        m.area.top = 0;
        let one = |x, y| select(&m, (x, y), false, None, &[]);
        assert_eq!(one(-1920, 0).target, Some(Zone(Quarters, 0)));
        assert_eq!(one(-1, 1079).target, Some(Zone(Quarters, 3)));
        assert_eq!(one(-1, 540).target, Some(Zone(Halves, 1)));
        assert_eq!(one(-1500, 0).target, Some(Maximize));
        assert_eq!(one(-1500, 40).target, Some(Maximize));
        assert_eq!(one(-1500, 41).target, None);
        assert!(one(-960, 0).pane);
        let hit = Hit {
            plan: Thirds,
            zone: 2,
            rect: Rect::new(-910, 130, 40, 54),
        };
        let preview = select(&m, (-900, 154), true, None, &[hit]);
        assert!(preview.pane);
        assert_eq!(preview.target, Some(Zone(Thirds, 2)));
        assert!(!one(-960, 200).pane);
    }

    #[test]
    fn a_quick_drag_is_judged_by_what_the_window_does() {
        let before = Rect::new(220, 210, 740, 460);
        assert_eq!(sized(before, before.moved(2, -3)), None);
        assert_eq!(sized(before, before.moved(40, -90)), Some(false));
        let mut pulled = before;
        pulled.top -= 90;
        assert_eq!(sized(before, pulled), Some(true));
        pulled.top = before.top;
        pulled.right -= 20;
        assert_eq!(sized(before, pulled), Some(true));
    }

    #[test]
    fn restoring_after_drag_keeps_the_pointer_on_the_title() {
        let small = Rect::new(-1400, 100, 600, 800);
        let restored = held_frame(small, (-950, 119), (420, 220), (1000, 600), 144);
        assert_eq!(restored, Rect::new(-330, 201, 1000, 600));
    }
}
