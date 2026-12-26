//! A right click on the live desktop, including its virtual items.

mod explorer;
mod input;
mod view;

use crate::pump::{Ear, Listener, Pump, WM_OWN, WM_SEEN, Watch};
use crate::system::clipboard::drag::trace;
use crate::windows::process_of;
use crate::{Event, Sink, Trouble};
use explorer::{Explorer, Request};
pub(crate) use input::key;
use input::{Hook, Surface, cursor};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Small,
    Medium,
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Name,
    Size,
    Type,
    Date,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub size: Size,
    pub sort: Sort,
    pub descending: bool,
    pub auto_arrange: bool,
    pub align: bool,
    pub icons: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// A filesystem path or the desktop-absolute parsing name of a virtual item.
    pub path: PathBuf,
    pub folder: bool,
    pub virtual_item: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    /// Physical screen coordinates. May be negative.
    pub at: (i32, i32),
    pub keyboard: bool,
    /// The user's Desktop folder, including redirection.
    pub folder: PathBuf,
    /// Empty on the background.
    pub items: Vec<Item>,
    pub view: View,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Size(Size),
    /// The second argument means descending.
    Sort(Sort, bool),
    AutoArrange(bool),
    Align(bool),
    Icons(bool),
    Refresh,
    SelectAll,
    Rename(PathBuf),
    /// Show the menu of Windows at the original screen position.
    Windows((i32, i32)),
}

pub struct DeskMenu {
    pump: Pump<Engine>,
    watching: Arc<AtomicBool>,
}

impl DeskMenu {
    pub(crate) fn start(sink: Sink, trouble: Trouble) -> std::io::Result<Self> {
        let explorer = Explorer::start()?;
        let watching = Arc::<AtomicBool>::default();
        let active = watching.clone();
        let make = move |window| Engine::new(window, sink, explorer, active);
        let pump = Pump::start("desktop menu", Ear::Broadcasts, make, trouble)?;
        Ok(Self { pump, watching })
    }

    /// Asks Explorer on a worker.
    pub fn act(&self, action: Action) {
        self.pump.run(move |engine| match action {
            Action::Windows(at) => {
                engine.explorer.stop_rename();
                engine.native(Some(at));
            }
            action => engine.ask(Request::Act(action)),
        });
    }

    /// True while the desktop has the mouse hook.
    pub fn watching(&self) -> bool {
        self.watching.load(Ordering::Acquire)
    }
}

const CLICK: u32 = WM_OWN;
const KEY: u32 = WM_OWN + 1;
const BACK: u32 = WM_OWN + 2;
const LEAVE: u32 = WM_OWN + 3;
const READY: u32 = WM_OWN + 4;
const INTERRUPT: u32 = WM_OWN + 5;
const CHECK: usize = 1;
const AGAIN: usize = 2;
const LIMIT: usize = 3;
const LISTEN: usize = 4;

struct Pending {
    answer: Receiver<Result<Option<Menu>>>,
    open: Option<Option<(i32, i32)>>,
    since: Instant,
}

struct Engine {
    window: HWND,
    sink: Sink,
    _watch: Watch,
    location: Option<Watch>,
    front: HWND,
    covered: bool,
    desktop: Option<Surface>,
    hook: Option<Hook>,
    raw: bool,
    /// A mouse can speak a thousand times a second. Away from the desktop one word in a while is enough.
    paused: bool,
    watching: Arc<AtomicBool>,
    taskbar_created: u32,
    pending: Option<Pending>,
    explorer: Explorer,
}

impl Engine {
    fn new(
        window: HWND,
        sink: Sink,
        explorer: Explorer,
        watching: Arc<AtomicBool>,
    ) -> Result<Self> {
        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH),
            (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
        ];
        let watch = Watch::new(window, 0, &ranges);
        if !watch.is_complete(ranges.len()) {
            return Err(E_FAIL.into());
        }
        let mut engine = Self {
            window,
            sink,
            explorer,
            watching,
            _watch: watch,
            front: HWND::default(),
            covered: true,
            location: None,
            raw: false,
            paused: false,
            desktop: None,
            hook: None,
            pending: None,
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        };
        engine.refresh();
        Ok(engine)
    }

    fn refresh(&mut self) {
        let desktop = Surface::find();
        if self.desktop != desktop {
            self.hook = None;
            self.desktop = desktop;
        }
        self.focus(true);
    }

    fn focus(&mut self, again: bool) {
        let front = unsafe { GetForegroundWindow() };
        if front != self.front {
            self.front = front;
            let process = process_of(front);
            self.location = (process != 0 && process != std::process::id()).then(|| {
                let moved = EVENT_OBJECT_LOCATIONCHANGE;
                Watch::new(self.window, process, &[(moved, moved)])
            });
        }
        self.covered = front.is_invalid()
            || full_screen(front)
            || unsafe { SHQueryUserNotificationState() }
                .is_ok_and(|state| state == QUNS_RUNNING_D3D_FULL_SCREEN);
        if self.covered {
            self.explorer.stop_rename();
            input::listen(self.window, None);
            self.stop(CHECK);
        } else {
            input::listen(self.window, self.desktop);
            // SetCursorPos and some remote pointers don't send raw input.
            unsafe { SetCoalescableTimer(Some(self.window), CHECK, 200, None, 40) };
        }
        self.point();
        if again {
            // A new foreground window can still report its old size.
            unsafe { SetTimer(Some(self.window), AGAIN, 175, None) };
        }
    }

    fn point(&mut self) {
        let here = self
            .desktop
            .filter(|desktop| !self.covered && cursor().is_some_and(|pt| desktop.near(pt)));
        if let Some(desktop) = here {
            if self.hook.is_none() {
                self.hook = Hook::start(self.window, desktop).ok();
                trace("desktop hook on");
            }
        } else if self.hook.take().is_some() {
            trace("desktop hook off");
        }
        let raw = !self.covered && self.hook.is_none() && !self.paused;
        if raw != self.raw && input::raw(raw.then_some(self.window)).is_ok() {
            self.raw = raw;
        }
        self.watching.store(self.hook.is_some(), Ordering::Release);
    }

    fn stop(&self, timer: usize) {
        let _ = unsafe { KillTimer(Some(self.window), timer) };
    }

    fn native(&self, at: Option<(i32, i32)>) {
        if !self.covered
            && let Some(desktop) = self.desktop
        {
            desktop.native(at);
        }
    }

    fn ask(&mut self, request: Request) {
        let open = match request {
            Request::Open(at, keyboard) => Some((!keyboard).then_some(at)),
            Request::Act(_) => None,
        };
        // A busy Explorer answers its own menu no sooner.
        let limit = match request {
            Request::Open(..) => 1000,
            Request::Act(Action::Rename(_)) => 3000,
            Request::Act(_) => 1500,
        };
        if let Some(answer) = self.explorer.ask(self.window, request, limit) {
            self.pending = Some(Pending {
                answer,
                open,
                since: Instant::now(),
            });
            unsafe { SetTimer(Some(self.window), LIMIT, limit, None) };
        } else if let Some(at) = open {
            trace("desktop menu while another is asked for");
            if let Some(pending) = &mut self.pending {
                pending.open = None;
            }
            self.native(at);
        }
    }

    fn done(&mut self, timeout: bool) {
        let Some(pending) = &self.pending else { return };
        let answer = pending.answer.try_recv();
        if matches!(answer, Err(TryRecvError::Empty)) && !timeout {
            return;
        }
        self.stop(LIMIT);
        let Some(pending) = self.pending.take() else {
            return;
        };
        if timeout && answer.is_err() {
            self.explorer.cancel();
        }
        if let Some(at) = pending.open
            && !self.covered
        {
            let time = pending.since.elapsed().as_millis();
            if let Ok(Ok(Some(menu))) = answer {
                trace(format_args!("desktop menu after {time} ms"));
                (self.sink)(Event::DeskMenu(menu));
            } else {
                let why = match answer {
                    Ok(Err(error)) => error.code().0,
                    _ => 0,
                };
                trace(format_args!("menu of Windows after {time} ms, {why:#x}"));
                self.native(at);
            }
        }
    }
}

fn full_screen(window: HWND) -> bool {
    unsafe {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        !IsZoomed(window).as_bool()
            && GetMonitorInfoW(monitor, &mut info).as_bool()
            && crate::bars::covers(window, info.rcMonitor.into())
    }
}

impl Listener for Engine {
    fn message(&mut self, _: HWND, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match message {
            WM_INPUT => {
                if self.raw {
                    input::gather();
                    // The shortest timer of Windows. No hand gets here and clicks within that time.
                    self.paused = unsafe { SetTimer(Some(self.window), LISTEN, 10, None) } != 0;
                    self.point()
                }
                return None;
            }
            WM_SEEN => match w.0 as u32 {
                EVENT_SYSTEM_FOREGROUND => self.focus(true),
                EVENT_SYSTEM_DESKTOPSWITCH => self.refresh(),
                EVENT_OBJECT_LOCATIONCHANGE if self.front.0 as isize == l.0 => {
                    if self.covered != full_screen(self.front) {
                        self.focus(false);
                    } else if !self.covered {
                        self.point();
                    }
                }
                EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE if !self.covered => self.point(),
                _ => {}
            },
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => self.refresh(),
            WM_TIMER if w.0 == CHECK => {
                if !self.desktop.is_some_and(Surface::current)
                    || self.front != unsafe { GetForegroundWindow() }
                {
                    self.refresh();
                } else {
                    self.point();
                }
            }
            WM_TIMER if w.0 == AGAIN => {
                self.stop(AGAIN);
                self.focus(false);
            }
            WM_TIMER if w.0 == LIMIT => self.done(true),
            WM_TIMER if w.0 == LISTEN => {
                self.stop(LISTEN);
                self.paused = false;
                self.point();
            }
            CLICK => self.ask(Request::Open((w.0 as i32, l.0 as i32), false)),
            INTERRUPT => self.explorer.stop_rename(),
            KEY => {
                let pt = cursor().unwrap_or_default();
                self.ask(Request::Open((pt.x, pt.y), true));
            }
            BACK => {
                input::give_back();
                self.point();
            }
            LEAVE => self.point(),
            READY => self.done(false),
            _ if message == self.taskbar_created => self.refresh(),
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        input::listen(self.window, None);
        if self.raw {
            let _ = input::raw(None);
        }
        self.hook = None;
        self.watching.store(false, Ordering::Release);
        for timer in [CHECK, AGAIN, LIMIT, LISTEN] {
            self.stop(timer);
        }
    }
}
