//! Screen splitting. All positions are in physical screen pixels.

mod arrows;
mod drag;
mod hover;
mod layout;
mod native;
mod place;
mod pull;
mod resize;

pub use layout::{Plan, plans, zones};
pub(crate) use native::{allowed, recover};

use crate::monitors::monitor_of;
use crate::pump::{Ear, Listener, Pump, WM_OWN, WM_SEEN, Watch};
use crate::windows::process_of;
use crate::{Event, Monitor, Rect, Service, Sink, Trouble, WindowId, monitors, tidy};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Result;

/// A miniature zone and its hit rectangle in the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub plan: Plan,
    pub zone: usize,
    pub rect: Rect,
}

#[derive(Clone, Debug)]
pub enum SnapChange {
    HoverMaximize {
        window: WindowId,
        button: Rect,
        monitor: Monitor,
    },
    HoverEnded,
    /// Win+Z. Give the pane focus for its navigation keys.
    Ask {
        window: WindowId,
        monitor: Monitor,
    },
    /// Only on a change of screen, pane visibility or target.
    Drag {
        window: WindowId,
        monitor: Monitor,
        at: (i32, i32),
        /// Show the pane, without activation.
        pane: bool,
        /// Where to draw the glass plate. Includes edge and maximize gestures.
        target: Option<Rect>,
        /// Which miniature zone to light up when over the pane.
        over: Option<(Plan, usize)>,
    },
    DragEnded,
    /// Also sent after a fill. Stop offering windows when free is empty.
    Placed {
        window: WindowId,
        monitor: Monitor,
        plan: Plan,
        zone: usize,
        free: Vec<(usize, Rect)>,
        occupied: Vec<WindowId>,
    },
}

pub struct Snap(Pump<Engine>);

impl Snap {
    /// False while a full-screen program or one with more rights than ours owns the keyboard.
    pub fn active(&self) -> bool {
        listening()
    }

    pub(crate) fn start(
        home: PathBuf,
        standalone: bool,
        history: tidy::History,
        sink: Sink,
        trouble: Trouble,
    ) -> std::io::Result<Self> {
        let make = move |window| Engine::new(window, home, standalone, history, sink);
        Pump::start("screen splitting", Ear::Broadcasts, make, trouble).map(Snap)
    }

    /// Place a window from the pane. The monitor is Monitor::handle.
    pub fn choose(&self, window: WindowId, monitor: isize, plan: Plan, zone: usize) {
        self.0
            .run(move |engine| engine.choose(window, monitor, plan, zone, false));
    }

    /// Fill a free zone with a window from the picker.
    pub fn fill(&self, window: WindowId, monitor: isize, plan: Plan, zone: usize) {
        self.0
            .run(move |engine| engine.choose(window, monitor, plan, zone, true));
    }

    /// Update on open or layout change. Send None and an empty vector on close.
    pub fn pane(&self, rect: Option<Rect>, hits: Vec<Hit>) {
        self.0.run(move |engine| {
            engine.pane = rect;
            engine.hits = hits;
            if rect.is_none() {
                engine.hover.dismiss();
            }
        });
    }
}

const KEY: u32 = WM_OWN;
const RECHECK: u32 = WM_OWN + 1;
const REST: usize = 1;
const DRAG: usize = 2;

// The keyboard hook never waits for this thread or for a moving window.
static TARGET: AtomicIsize = AtomicIsize::new(0);
static KEYBOARD: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static CANCELLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn listening() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub(crate) fn escape() {
    CANCELLED.store(true, Ordering::Release);
}

pub(crate) fn keyboard(on: bool) {
    if KEYBOARD.swap(on, Ordering::AcqRel) != on {
        post(RECHECK, 0, WindowId(0));
    }
}

pub(crate) fn shortcut(key: VIRTUAL_KEY, window: WindowId) {
    post(KEY, key.0.into(), window);
}

fn post(message: u32, key: usize, window: WindowId) {
    let target = TARGET.load(Ordering::Acquire);
    if target != 0 {
        let _ = unsafe {
            PostMessageW(
                Some(HWND(target as *mut _)),
                message,
                WPARAM(key),
                LPARAM(window.0),
            )
        };
    }
}

fn cursor() -> Option<(i32, i32)> {
    let mut at = POINT::default();
    unsafe { GetCursorPos(&mut at) }.ok()?;
    Some((at.x, at.y))
}

fn inside(rect: Rect, (x, y): (i32, i32)) -> bool {
    (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
}

/// The innermost window here and the one it belongs to.
fn under((x, y): (i32, i32)) -> (HWND, HWND) {
    let part = unsafe { WindowFromPoint(POINT { x, y }) };
    (part, unsafe { GetAncestor(part, GA_ROOT) })
}

/// Nothing when the program is too busy to answer soon.
fn hit_test(window: HWND, (x, y): (i32, i32)) -> Option<u32> {
    let mut hit = 0;
    let at = (x as u16 as isize) | ((y as u16 as isize) << 16);
    let how = SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT;
    let (w, l) = (WPARAM(0), LPARAM(at));
    let done = unsafe { SendMessageTimeoutW(window, WM_NCHITTEST, w, l, how, 30, Some(&mut hit)) };
    (done.0 != 0).then_some(hit as u32)
}

struct Engine {
    window: HWND,
    sink: Sink,
    native: native::Native,
    history: tidy::History,
    _watch: Watch,
    location: Option<Watch>,
    front: WindowId,
    screen: Option<Rect>,
    covered: bool,
    hover: hover::Hover,
    pull: pull::Pull,
    pane: Option<Rect>,
    hits: Vec<Hit>,
    drag: Option<drag::Drag>,
    places: Vec<place::Placed>,
    /// A picker takes focus while the user may still be pressing Win+arrows.
    last: Option<WindowId>,
}

impl Engine {
    fn new(
        window: HWND,
        home: PathBuf,
        standalone: bool,
        history: tidy::History,
        sink: Sink,
    ) -> Result<Self> {
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH),
        ];
        let watch = Watch::new(window, 0, &ranges);
        if !watch.is_complete(ranges.len()) {
            return Err(E_FAIL.into());
        }
        let native = native::Native::begin(home, standalone)?;
        let mut engine = Self {
            window,
            sink,
            native,
            history,
            _watch: watch,
            location: None,
            front: WindowId(0),
            screen: None,
            covered: false,
            hover: hover::Hover::default(),
            pull: pull::Pull::default(),
            pane: None,
            hits: Vec::new(),
            drag: None,
            places: Vec::new(),
            last: None,
        };
        if !engine.look_again(false) {
            return Err(E_FAIL.into());
        }
        TARGET.store(window.0 as isize, Ordering::Release);
        engine.focus();
        Ok(engine)
    }

    fn tell(&self, change: SnapChange) {
        (self.sink)(Event::Snap(change));
    }

    fn use_ours(&mut self, active: bool) {
        if !active {
            ACTIVE.store(false, Ordering::Release);
            self.close_hover();
            self.cancel_drag();
        }
        if let Err(error) = self.native.switch(active) {
            ACTIVE.store(false, Ordering::Release);
            (self.sink)(Event::Refused {
                service: Service::Snap,
                error,
            });
            return;
        }
        ACTIVE.store(active, Ordering::Release);
    }

    fn focus(&mut self) {
        let front = unsafe { GetForegroundWindow() };
        let process = process_of(front);
        if process != std::process::id() && self.last != Some(front.into()) {
            self.last = None;
        }
        if self.front.handle() != front {
            self.close_hover();
            self.front = front.into();
            self.location = (process != 0 && process != std::process::id()).then(|| {
                let moved = EVENT_OBJECT_LOCATIONCHANGE;
                Watch::new(self.window, process, &[(moved, moved)])
            });
        }
        self.screen = monitors()
            .into_iter()
            .find(|m| m.handle == monitor_of(front))
            .map(|m| m.area);
        self.covered = self.covers();
        let active = KEYBOARD.load(Ordering::Acquire)
            && !self.covered
            && place::permitted(self.front)
            && !unsafe { SHQueryUserNotificationState() }
                .is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN);
        self.use_ours(active);
    }

    fn covers(&self) -> bool {
        let window = self.front.handle();
        !unsafe { IsZoomed(window) }.as_bool()
            && self
                .screen
                .is_some_and(|area| crate::bars::covers(window, area))
    }

    fn seen(&mut self, event: u32, window: WindowId) {
        match event {
            EVENT_SYSTEM_FOREGROUND => self.focus(),
            EVENT_SYSTEM_DESKTOPSWITCH => {
                self.cancel_drag();
                self.close_hover();
                self.last = None;
                self.focus();
            }
            EVENT_OBJECT_LOCATIONCHANGE if window == self.front && self.drag.is_none() => {
                if self.covers() != self.covered {
                    self.focus();
                }
            }
            EVENT_SYSTEM_MOVESIZESTART if self.native.active() => self.begin_drag(window),
            EVENT_SYSTEM_MOVESIZEEND => self.end_drag(window),
            _ => {}
        }
    }
}

impl Listener for Engine {
    fn message(&mut self, _: HWND, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match message {
            KEY if self.native.active() => self.arrow(VIRTUAL_KEY(w.0 as u16), WindowId(l.0)),
            RECHECK | WM_DISPLAYCHANGE => self.focus(),
            WM_SEEN => self.seen(w.0 as u32, WindowId(l.0)),
            WM_TIMER if w.0 == REST && self.native.active() && self.drag.is_none() => self.rest(),
            WM_TIMER if w.0 == DRAG => self.follow_drag(),
            WM_ENDSESSION if w.0 != 0 => self.use_ours(false),
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        TARGET.store(0, Ordering::Release);
        self.use_ours(false);
        let _ = unsafe { KillTimer(Some(self.window), REST) };
    }
}
