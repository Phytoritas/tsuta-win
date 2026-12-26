//! Follow a system move loop without installing a mouse hook.

use super::arrows::{corner, side};
use super::place::{self, Start};
use super::resize::Resize;
use super::{CANCELLED, DRAG, Engine, Hit, Plan, SnapChange, cursor, inside, zones};
use crate::monitors::monitor_of;
use crate::tidy::{self, Smallest};
use crate::windows::seen_frame;
use crate::{Monitor, Rect, WindowId, monitors, pixels};
use std::sync::atomic::Ordering;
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
    let top = y <= m.area.top + px(9);
    let left = x <= m.area.left + px(10);
    let right = x >= m.area.right - px(11);
    let bottom = y >= m.area.bottom - px(10);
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

pub(super) struct Drag {
    window: WindowId,
    all: Vec<Monitor>,
    start: Start,
    initial: Rect,
    dpi: u32,
    min: Smallest,
    held: (i32, i32),
    previous: Option<Selection>,
    resize: Option<Resize>,
    restore: bool,
    moved: bool,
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

    fn update(&mut self, engine: &mut Engine, at: (i32, i32)) {
        if let Some(resize) = self.resize.as_mut() {
            resize.follow(self.window);
            return;
        }
        let Some(monitor) = self.all.iter().find(|m| inside(m.area, at)) else {
            return;
        };
        if !self.moved
            && ((at.0 - self.held.0).abs().max((at.1 - self.held.1).abs()) >= pixels(5, self.dpi))
        {
            self.moved = true;
        }
        if self.restore && self.moved {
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
        let sizing = sizing(window, at);
        let placed = self.places.iter().copied().find(|p| {
            p.window == window
                && p.same()
                && if sizing {
                    // A fast resize can reach us after the first edge has already moved.
                    ((p.frame.left - frame.left).abs() <= 3
                        || (p.frame.right - frame.right).abs() <= 3)
                        && ((p.frame.top - frame.top).abs() <= 3
                            || (p.frame.bottom - frame.bottom).abs() <= 3)
                } else {
                    (p.frame.width() - frame.width()).abs() <= 3
                        && (p.frame.height() - frame.height()).abs() <= 3
                }
        });
        let resize = if sizing {
            let Some(p) = placed else { return };
            Some(Resize::new(p, &self.places, monitor, &all))
        } else {
            None
        };
        if let Some(p) = placed {
            start.original = p.original;
        }
        let restore = placed.is_some() || unsafe { IsZoomed(window.handle()) }.as_bool();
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
            resize,
            restore,
            moved: false,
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
            drag.update(self, at);
            self.drag = Some(drag);
            if !down() {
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
        if drag.resize.is_none() {
            self.tell(SnapChange::DragEnded);
        }
        Some(drag)
    }

    pub(super) fn cancel_drag(&mut self) {
        if let Some(drag) = self.take_drag() {
            if let Some(resize) = drag.resize {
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
        drag.update(self, at);
        self.drag = Some(drag);
        let drag = self.take_drag().unwrap();
        if !drag.start.before.is_same() {
            return;
        }
        if let Some(resize) = drag.resize {
            resize.finish(self, window, drag.start.before);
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
    fn restoring_after_drag_keeps_the_pointer_on_the_title() {
        let small = Rect::new(-1400, 100, 600, 800);
        let restored = held_frame(small, (-950, 119), (420, 220), (1000, 600), 144);
        assert_eq!(restored, Rect::new(-330, 201, 1000, 600));
    }
}
