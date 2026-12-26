//! Puts windows in order, keeps one on top and hides our own windows from recordings.

mod layout;
mod place;

pub use layout::{Layout, Smallest, WIDE_SHARE, frames, frames_with};
pub(crate) use place::whole as whole_window;
pub(crate) use place::{Before, normal, nudge, put, strength, take_down};
pub use place::{is_held, smallest};

use crate::errands::Errands;
use crate::pump::lock;
use crate::{Event, Monitor, Rect, Sink, WindowId, monitors, pixels};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Result;

/// The space between two windows in the design.
pub(crate) const GAP: i32 = 12;
const UNDO_STEPS: usize = 20;

#[derive(Clone, Debug)]
pub enum TidyChange {
    /// The windows went to their places, except those that Windows did not let us move and those that are gone.
    Arranged {
        refused: Vec<WindowId>,
        gone: Vec<WindowId>,
        /// How many arrangements can be taken back now.
        left: usize,
    },
    /// The last arrangement was taken back. Tells how many are left to take back.
    Undone { left: usize },
    /// How the window stands now. Unchanged when Windows did not allow it.
    OnTop { window: WindowId, on: bool },
    /// Screen sharing mode, in which our own windows do not appear in recordings.
    Sharing(bool),
}

/// Which windows go where. The main window comes first.
#[derive(Clone, Debug)]
pub struct Order {
    pub layout: Layout,
    pub monitor: isize,
    pub main_right: bool,
    /// The part of the width for the main window in [Layout::Wide], or the usual one.
    pub main_share: Option<f32>,
    pub windows: Vec<WindowId>,
}

pub struct Tidy {
    sink: Sink,
    errands: Errands,
    before: History,
    on_top: Arc<Mutex<BTreeSet<WindowId>>>,
    sharing: bool,
    own: Vec<WindowId>,
}

/// Snap and Tidy share one undo stack, including the start of a pointer drag.
pub(crate) type History = Arc<Mutex<Vec<Vec<Before>>>>;

pub(crate) fn record(
    history: &History,
    before: Vec<Before>,
    failed: Option<WindowId>,
) -> TidyChange {
    let mut moved = Moved {
        before,
        ..Default::default()
    };
    if let Some(window) = failed {
        if exists(window) {
            moved.refused.push(window);
        } else {
            moved.gone.push(window);
        }
    }
    moved.remembered(history)
}

impl Tidy {
    pub(crate) fn history(&self) -> History {
        self.before.clone()
    }

    pub(crate) fn new(sink: Sink) -> Tidy {
        let errands = Errands::new("window places");
        Tidy {
            sink,
            errands,
            before: Arc::default(),
            on_top: Arc::default(),
            sharing: false,
            own: Vec::new(),
        }
    }

    /// Where the windows will go, for a preview. Asks the windows for their smallest size, so the answer comes
    /// on a worker.
    pub fn preview(&self, order: Order, answer: impl FnOnce(Vec<Rect>) + Send + 'static) {
        self.errands.run(move || {
            let places = target(&order).map(|(_, frames)| frames);
            answer(places.unwrap_or_default());
        });
    }

    pub fn arrange(&self, order: Order) {
        let (sink, before) = (self.sink.clone(), self.before.clone());
        self.errands.run(move || {
            let Some((monitor, frames)) = target(&order) else {
                return;
            };
            let places = order
                .windows
                .iter()
                .copied()
                .zip(frames)
                .collect::<Vec<_>>();
            let moved = move_all(&places, &monitor);
            stack(&order.windows);
            sink(Event::Tidy(moved.remembered(&before)));
        });
    }

    /// Applies one layout on each screen. A window that has since moved away stays there.
    pub fn arrange_each(&self, orders: Vec<(Monitor, Order)>) {
        let (sink, before) = (self.sink.clone(), self.before.clone());
        self.errands.run(move || {
            let mut together = Moved::default();
            for (saved, mut order) in orders {
                let Some(monitor) = monitors().into_iter().find(|one| one.name == saved.name)
                else {
                    continue;
                };
                order.windows.retain(|id| {
                    crate::monitors::monitor_of(id.handle()) == monitor.handle
                        && !unsafe { IsIconic(id.handle()) }.as_bool()
                });
                let frames = for_monitor(&order, &monitor);
                let places = order
                    .windows
                    .iter()
                    .copied()
                    .zip(frames)
                    .collect::<Vec<_>>();
                together.include(move_all(&places, &monitor));
                stack(&order.windows);
            }
            sink(Event::Tidy(together.remembered(&before)));
        });
    }

    /// Moves a window to the same relative place on another screen.
    pub fn send_to(&self, window: WindowId, from: Monitor, to: Monitor) {
        self.transfer(window, from, to, false);
    }

    /// Switch to a window on this screen. Finish its move before asking Windows to focus it.
    pub fn bring_here(&self, window: WindowId, from: Monitor, to: Monitor) {
        self.transfer(window, from, to, true);
    }

    fn transfer(&self, window: WindowId, from: Monitor, to: Monitor, bring: bool) {
        let (sink, before) = (self.sink.clone(), self.before.clone());
        self.errands.run(move || {
            let now = monitors();
            let Some(source) = now.iter().find(|one| one.name == from.name) else {
                return;
            };
            let Some(target) = now.iter().find(|one| one.name == to.name) else {
                return;
            };
            if crate::monitors::monitor_of(window.handle()) != source.handle {
                return;
            }
            let frame = if bring && unsafe { IsIconic(window.handle()) }.as_bool() {
                place::normal(window, source)
            } else {
                crate::windows::seen_frame(window.handle())
            };
            let Some(frame) = frame else {
                return;
            };
            let moved = move_all(
                &[(window, frame.carried(&source.work, &target.work))],
                target,
            );
            sink(Event::Tidy(moved.remembered(&before)));
            if bring && crate::windows::bring_now(window).is_err() {
                sink(Event::Windows(crate::windows::WindowChange::Refused {
                    action: crate::windows::Action::Bring,
                    window: Some(window),
                }));
            }
        });
    }

    /// Puts one window here, for example where it was dropped. Can be taken back like an arrangement.
    pub fn put(&self, window: WindowId, frame: Rect, monitor: isize) {
        let (sink, before) = (self.sink.clone(), self.before.clone());
        self.errands.run(move || {
            let Some(monitor) = monitors().into_iter().find(|one| one.handle == monitor) else {
                return;
            };
            let moved = move_all(&[(window, frame)], &monitor);
            sink(Event::Tidy(moved.remembered(&before)));
        });
    }

    /// Takes the last arrangement back.
    pub fn undo(&self) {
        let (sink, before) = (self.sink.clone(), self.before.clone());
        self.errands.run(move || {
            let (last, left) = {
                let mut steps = lock(&before);
                (steps.pop(), steps.len())
            };
            for window in last
                .unwrap_or_default()
                .iter()
                .filter(|window| window.is_same())
            {
                let _ = window.restore();
            }
            sink(Event::Tidy(TidyChange::Undone { left }));
        });
    }

    /// Keeps a window above all others except our own, or lets it go again.
    pub fn keep_on_top(&self, window: WindowId, on: bool) {
        let (sink, on_top) = (self.sink.clone(), self.on_top.clone());
        let own = self.own.clone();
        self.errands.run(move || {
            let _ = set_on_top(window, on);
            if on && let Some(lowest) = lowest_on_top(&own) {
                let _ = reorder(window, lowest.handle());
            }
            // The program does it when it has time.
            for _ in 0..10 {
                if is_on_top(window) == on {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let now = is_on_top(window);
            if on && now {
                lock(&on_top).insert(window);
            } else if !now {
                lock(&on_top).remove(&window);
            }
            sink(Event::Tidy(TidyChange::OnTop { window, on: now }));
        });
    }

    /// Names a window of our own that should disappear from recordings in screen sharing mode. Has to be
    /// called by the program that owns the window.
    pub fn add_own_window(&mut self, window: WindowId) -> Result<()> {
        self.own
            .retain(|known| unsafe { IsWindow(Some(known.handle())) }.as_bool());
        if !self.own.contains(&window) {
            self.own.push(window);
        }
        hide_from_capture(window, self.sharing)
    }

    pub fn is_sharing(&self) -> bool {
        self.sharing
    }

    /// Switches screen sharing mode.
    pub fn share(&mut self, on: bool) {
        self.sharing = on;
        for window in &self.own {
            let _ = hide_from_capture(*window, on);
        }
        (self.sink)(Event::Tidy(TidyChange::Sharing(on)));
    }
}

impl Drop for Tidy {
    fn drop(&mut self) {
        for window in std::mem::take(&mut *lock(&self.on_top)) {
            let _ = set_on_top(window, false);
        }
    }
}

fn target(order: &Order) -> Option<(Monitor, Vec<Rect>)> {
    let monitor = monitors()
        .into_iter()
        .find(|monitor| monitor.handle == order.monitor)?;
    let frames = for_monitor(order, &monitor);
    Some((monitor, frames))
}

fn for_monitor(order: &Order, monitor: &Monitor) -> Vec<Rect> {
    let smallest: Vec<Smallest> = order
        .windows
        .iter()
        .map(|window| place::smallest(*window))
        .collect();
    let gap = pixels(GAP, monitor.dpi);
    let (side, share) = (order.main_right, order.main_share);
    frames_with(order.layout, monitor.work, gap, side, share, &smallest)
}

#[derive(Default)]
struct Moved {
    /// Where the windows were that moved.
    before: Vec<Before>,
    refused: Vec<WindowId>,
    gone: Vec<WindowId>,
}

impl Moved {
    fn include(&mut self, other: Moved) {
        self.before.extend(other.before);
        self.refused.extend(other.refused);
        self.gone.extend(other.gone);
    }

    fn remembered(self, steps: &Mutex<Vec<Vec<Before>>>) -> TidyChange {
        let left = remember(steps, self.before);
        TidyChange::Arranged {
            refused: self.refused,
            gone: self.gone,
            left,
        }
    }
}

fn move_all(places: &[(WindowId, Rect)], monitor: &Monitor) -> Moved {
    let mut moved = Moved {
        before: Vec::new(),
        refused: Vec::new(),
        gone: Vec::new(),
    };
    let all = monitors();
    for &(window, frame) in places {
        let before = Before::of(window, &all);
        match (before, put(window, frame, monitor)) {
            (Some(before), Ok(())) => moved.before.push(before),
            _ if exists(window) => moved.refused.push(window),
            _ => moved.gone.push(window),
        }
    }
    moved
}

pub(crate) fn exists(window: WindowId) -> bool {
    unsafe { IsWindow(Some(window.handle())) }.as_bool()
}

/// The first window comes to the front of the others, without taking the keyboard.
fn stack(windows: &[WindowId]) {
    for window in windows.iter().rev() {
        let _ = reorder(*window, HWND_TOP);
    }
}

/// Returns how many steps can be taken back.
fn remember(before: &Mutex<Vec<Vec<Before>>>, step: Vec<Before>) -> usize {
    let mut steps = lock(before);
    if !step.is_empty() {
        if steps.len() == UNDO_STEPS {
            steps.remove(0);
        }
        steps.push(step);
    }
    steps.len()
}

fn set_on_top(window: WindowId, on: bool) -> Result<()> {
    reorder(window, if on { HWND_TOPMOST } else { HWND_NOTOPMOST })
}

/// The lowest of these windows that can be seen and lie on top of the usual ones.
fn lowest_on_top(windows: &[WindowId]) -> Option<WindowId> {
    let mut lowest = None;
    let mut next = unsafe { GetTopWindow(None) }.ok();
    while let Some(window) = next {
        if windows.iter().any(|own| own.handle() == window) {
            let own = WindowId::from(window);
            if unsafe { IsWindowVisible(window) }.as_bool() && is_on_top(own) {
                lowest = Some(own);
            }
        }
        next = unsafe { GetWindow(window, GW_HWNDNEXT) }.ok();
    }
    lowest
}

fn is_on_top(window: WindowId) -> bool {
    let style = unsafe { GetWindowLongPtrW(window.handle(), GWL_EXSTYLE) } as u32;
    style & WS_EX_TOPMOST.0 != 0
}

/// Windows 26300 reports success but leaves a window below when SWP_NOOWNERZORDER is missing.
fn reorder(window: WindowId, place: HWND) -> Result<()> {
    let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    unsafe { SetWindowPos(window.handle(), Some(place), 0, 0, 0, 0, how) }
}

/// Recordings and shared screens show what is behind the window. Works only for windows of this program.
pub fn hide_from_capture(window: WindowId, on: bool) -> Result<()> {
    let how = if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    unsafe { SetWindowDisplayAffinity(window.handle(), how) }
}

#[cfg(test)]
mod tests;
