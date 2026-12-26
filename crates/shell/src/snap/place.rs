//! Keep the size before the first split across repeated placements of one window.

use super::{Engine, Plan, SnapChange, zones};
use crate::monitors::monitor_of;
use crate::tidy::{self, Before, Smallest};
use crate::windows::{self as apps, Facts, Process, process_of, seen_frame, top_windows};
use crate::{Event, Monitor, Rect, WindowId, monitors, pixels};
use std::sync::LazyLock;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Windows moves the windows of programs with at most our own rights for us. Native splitting stays for the others,
/// and for those we cannot look into. Without the consent prompts of Windows every program has the same rights.
pub(super) fn permitted(window: WindowId) -> bool {
    static OWN: LazyLock<u32> =
        LazyLock::new(|| unsafe { tidy::strength(GetCurrentProcess()) }.unwrap_or(0));
    Process::open(process_of(window.handle()))
        .and_then(|p| unsafe { tidy::strength(p.0) }.ok())
        .is_some_and(|level| level <= *OWN)
}

pub(super) fn movable(window: WindowId) -> bool {
    let handle = window.handle();
    let style = unsafe { GetWindowLongPtrW(handle, GWL_STYLE) } as u32;
    process_of(handle) != std::process::id()
        && style & (WS_CHILD.0 | WS_DISABLED.0) == 0
        && Facts::read(handle, |_| false).counts()
        && permitted(window)
}

pub(super) fn resizable(window: WindowId) -> bool {
    let style = unsafe { GetWindowLongPtrW(window.handle(), GWL_STYLE) } as u32;
    style & WS_THICKFRAME.0 != 0
}

#[derive(Clone, Copy)]
pub(super) struct Original {
    pub frame: Rect,
    pub dpi: u32,
    pub screen: isize,
}

impl Original {
    fn read(window: WindowId, screen: &Monitor) -> Option<Self> {
        let handle = window.handle();
        let frame = if unsafe { IsIconic(handle).as_bool() || IsZoomed(handle).as_bool() } {
            tidy::normal(window, screen)?
        } else {
            seen_frame(handle)?
        };
        Some(Self {
            frame,
            dpi: screen.dpi,
            screen: screen.handle,
        })
    }

    pub fn size(self, dpi: u32) -> (i32, i32) {
        (
            scaled(self.frame.width(), self.dpi, dpi),
            scaled(self.frame.height(), self.dpi, dpi),
        )
    }

    pub fn on(self, monitor: &Monitor) -> Rect {
        let (width, height) = self.size(monitor.dpi);
        let work = monitor.work;
        if self.screen == monitor.handle {
            Rect::new(self.frame.left, self.frame.top, width, height).kept_in(&work)
        } else {
            Rect::new(
                work.left + (work.width() - width) / 2,
                work.top + (work.height() - height) / 2,
                width,
                height,
            )
            .kept_in(&work)
        }
    }
}

fn scaled(value: i32, from: u32, to: u32) -> i32 {
    (f64::from(value) * f64::from(to) / f64::from(from.max(1))).round() as i32
}

pub(super) fn minimum(min: Smallest, from: u32, to: u32) -> Smallest {
    Smallest {
        width: scaled(min.width, from, to),
        height: scaled(min.height, from, to),
    }
}

pub(super) fn fitted(rect: Rect, monitor: &Monitor, min: Smallest) -> Rect {
    let area = monitor.work.inset(pixels(tidy::GAP, monitor.dpi));
    let width = rect.width().max(min.width);
    let height = rect.height().max(min.height);
    Rect::new(rect.left, rect.top, width, height).kept_in(&area)
}

pub(super) struct Start {
    pub before: Before,
    pub original: Original,
}

#[derive(Clone, Copy)]
pub(super) struct Placed {
    pub window: WindowId,
    pub process: u32,
    pub monitor: isize,
    pub frame: Rect,
    pub original: Original,
    pub plan: Plan,
    pub zone: usize,
}

pub(super) fn near(a: Rect, b: Rect) -> bool {
    [
        a.left - b.left,
        a.top - b.top,
        a.right - b.right,
        a.bottom - b.bottom,
    ]
    .iter()
    .all(|v| v.abs() <= 3)
}

impl Placed {
    pub fn same(self) -> bool {
        let handle = self.window.handle();
        process_of(handle) == self.process && monitor_of(handle) == self.monitor
    }

    pub fn still_there(self) -> bool {
        let handle = self.window.handle();
        self.same()
            && !unsafe { IsIconic(handle).as_bool() || IsZoomed(handle).as_bool() }
            && seen_frame(handle).is_some_and(|frame| near(frame, self.frame))
    }
}

impl Engine {
    pub(super) fn remembered(&self, window: WindowId) -> Option<Placed> {
        self.places
            .iter()
            .copied()
            .find(|p| p.window == window && p.still_there())
    }

    pub(super) fn start(
        &self,
        window: WindowId,
        screen: &Monitor,
        all: &[Monitor],
    ) -> Option<Start> {
        let before = Before::of(window, all)?;
        let original = self
            .remembered(window)
            .map(|place| place.original)
            .or_else(|| Original::read(window, screen))?;
        Some(Start { before, original })
    }

    pub(super) fn record(&self, before: Vec<Before>, failed: Option<WindowId>) {
        (self.sink)(Event::Tidy(tidy::record(&self.history, before, failed)));
    }

    pub(super) fn choose(
        &mut self,
        window: WindowId,
        handle: isize,
        plan: Plan,
        zone: usize,
        fill: bool,
    ) {
        if !self.native.active() || !movable(window) {
            if self.native.active() {
                self.record(Vec::new(), Some(window));
            }
            return;
        }
        self.close_hover();
        let all = monitors();
        let Some(monitor) = all.iter().find(|m| m.handle == handle) else {
            return;
        };
        if fill && monitor_of(window.handle()) != handle {
            return;
        }
        let source = all
            .iter()
            .find(|m| m.handle == monitor_of(window.handle()))
            .unwrap_or(monitor);
        let Some(start) = self.start(window, source, &all) else {
            return;
        };
        self.place(window, monitor, plan, zone, start);
    }

    pub(super) fn place(
        &mut self,
        window: WindowId,
        monitor: &Monitor,
        plan: Plan,
        zone: usize,
        start: Start,
    ) {
        let frames = zones(monitor, plan);
        let Some(&frame) = frames.get(zone) else {
            return;
        };
        if !start.before.is_same() || !movable(window) {
            self.record(Vec::new(), Some(window));
            return;
        }
        let current = monitor_of(window.handle());
        let from = if current == monitor.handle {
            monitor.dpi
        } else {
            monitors()
                .into_iter()
                .find(|m| m.handle == current)
                .map_or(monitor.dpi, |m| m.dpi)
        };
        let min = minimum(tidy::smallest(window), from, monitor.dpi);
        let wanted = fitted(frame, monitor, min);
        if tidy::put(window, wanted, monitor).is_err() {
            self.record(Vec::new(), Some(window));
            return;
        }
        self.record(vec![start.before], None);
        let Some(actual) = seen_frame(window.handle()) else {
            return;
        };
        self.places.retain(|p| p.window != window && p.same());
        let placed = Placed {
            window,
            process: process_of(window.handle()),
            monitor: monitor.handle,
            frame: actual,
            original: start.original,
            plan,
            zone,
        };
        self.places.push(placed);
        self.last = Some(window);
        let _ = apps::bring_now(window);
        let mut free: Vec<_> = frames
            .into_iter()
            .enumerate()
            .filter(|(i, r)| *i != zone && r.shared(&actual).is_empty())
            .collect();
        let mut occupied = vec![window];
        // Tidy and a previous session can already have filled a cell.
        for handle in top_windows() {
            if free.is_empty() {
                break;
            }
            if handle == window.handle()
                || unsafe { IsIconic(handle).as_bool() || IsZoomed(handle).as_bool() }
                || monitor_of(handle) != monitor.handle
                || !Facts::read(handle, |_| false).counts()
            {
                continue;
            }
            let Some(seen) = seen_frame(handle) else {
                continue;
            };
            let known = self.places.iter().any(|p| {
                p.window.handle() == handle
                    && p.process == process_of(handle)
                    && near(seen, p.frame)
            });
            let count = free.len();
            free.retain(|&(_, frame)| {
                !near(frame, seen) && !(known && !seen.shared(&frame).is_empty())
            });
            if free.len() < count {
                occupied.push(handle.into());
            }
        }
        self.tell(SnapChange::Placed {
            window,
            monitor: monitor.clone(),
            plan,
            zone,
            free,
            occupied,
        });
    }
}

#[test]
fn minima_can_grow_back_from_the_bottom_right_at_another_dpi() {
    let monitor = super::layout::screen(Rect::new(-1920, 42, 1920, 1038), 144);
    let min = minimum(
        Smallest {
            width: 700,
            height: 450,
        },
        96,
        144,
    );
    let frame = fitted(zones(&monitor, Plan::Quarters)[3], &monitor, min);
    assert_eq!(frame, Rect::new(-1068, 387, 1050, 675));
}
