//! Follows the program windows. Windows tells about every change, so nothing is asked again and again.

use super::rules::Facts;
use super::{Call, Entry, List, Program, WindowChange};
use crate::counts::{Woke, woke};
use crate::monitors::monitor_of;
use crate::pump::{Ear, Listener, Pump, WM_SEEN, Watch, lock};
use crate::{Trouble, WindowId};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Result, w};

const SEEN: [(u32, u32); 4] = [
    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
    (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
];

/// Programs name themselves shortly after their window appears.
const YOUNG: usize = 1;
const YOUTH: u32 = 400;
/// A terminal may change its title ten times a second. Nobody reads that fast.
const TITLES: usize = 2;
const TITLE_PAUSE: Duration = Duration::from_millis(500);
/// Between two flashes Windows sends the same message as for a new title.
const CALM: usize = 3;
const CALM_AFTER: u32 = 1_500;

/// Windows sends this when a window went to another monitor. Known to its headers, but not to the crate.
const HSHELL_MONITORCHANGED: u32 = 16;
const HIGH: u32 = 0x8000;

type Frames = (Option<Watch>, Box<dyn Fn(WindowId) + Send>);

pub(crate) type Tell = Box<dyn Fn(WindowChange) + Send>;

pub(crate) struct Tracker {
    window: HWND,
    shell_hook: u32,
    list: Arc<Mutex<List>>,
    tell: Tell,
    desktops: OnceCell<Option<IVirtualDesktopManager>>,
    young: Vec<WindowId>,
    renamed: HashMap<WindowId, Instant>,
    late: HashSet<WindowId>,
    /// Somebody reads the titles now.
    titles: bool,
    calming: Vec<WindowId>,
    frames: Option<Frames>,
    pub(super) opened: Option<Box<dyn Fn(WindowId) + Send>>,
    _watch: Watch,
    visibility: Option<Watch>,
    browser: crate::desktop::DefaultBrowser,
}

impl Tracker {
    pub fn start(
        list: Arc<Mutex<List>>,
        tell: Tell,
        trouble: Trouble,
    ) -> std::io::Result<Pump<Tracker>> {
        Pump::start(
            "windows",
            Ear::Broadcasts,
            |window| Tracker::new(window, list, tell),
            trouble,
        )
    }

    fn new(window: HWND, list: Arc<Mutex<List>>, tell: Tell) -> Result<Tracker> {
        let shell_hook = unsafe {
            RegisterShellHookWindow(window).ok()?;
            RegisterWindowMessageW(w!("SHELLHOOK"))
        };
        let watch = Watch::new(window, 0, &SEEN);
        if !watch.is_complete(SEEN.len()) {
            return Err(windows::core::Error::from_thread());
        }
        let mut tracker = Tracker {
            window,
            shell_hook,
            list,
            tell,
            desktops: OnceCell::new(),
            young: Vec::new(),
            renamed: HashMap::new(),
            late: HashSet::new(),
            titles: true,
            calming: Vec::new(),
            frames: None,
            opened: None,
            _watch: watch,
            browser: Default::default(),
            // A shell notification can precede WS_VISIBLE or never arrive.
            // As the shell, we cannot delegate a missed Alt+Tab to Explorer.
            visibility: crate::desktop::active()
                .then(|| Watch::new(window, 0, &[(EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE)])),
        };
        for window in top_windows() {
            tracker.refresh(window, false);
        }
        tracker.follow_active();
        (tracker.tell)(WindowChange::Ready);
        Ok(tracker)
    }

    /// Looks at the window again and tells what changed.
    fn refresh(&mut self, window: HWND, identify: bool) {
        let id = WindowId::from(window);
        let known = lock(&self.list).get(id).cloned();
        let facts = Facts::read(window, |window| self.is_here(window));
        if !facts.counts() {
            return self.forget(id);
        }
        let program = match &known {
            Some(entry) if !identify => entry.program.clone(),
            known => {
                let program = Program::of(window);
                let same = known.as_ref().filter(|entry| *entry.program == program);
                same.map(|entry| entry.program.clone())
                    .unwrap_or_else(|| self.shared(program))
            }
        };
        let title = title(window);
        let called = lock(&self.list).answer(|call| call.window == id).is_some();
        let entry = Entry {
            window: id,
            process: super::program::process_of(window),
            program,
            title: known
                .as_ref()
                .map(|entry| &entry.title)
                .filter(|known| ***known == *title)
                .cloned()
                .unwrap_or(title.into()),
            minimized: unsafe { IsIconic(window) }.as_bool(),
            flashing: known.as_ref().map_or(called, |entry| entry.flashing),
            here: facts.cloak != super::rules::Cloak::Elsewhere,
            monitor: monitor_of(window),
        };
        if known.is_none() {
            self.young.push(id);
            unsafe { SetTimer(Some(self.window), YOUNG, YOUTH, None) };
        }
        self.renamed.insert(id, Instant::now());
        let change = lock(&self.list).put(entry);
        change.into_iter().for_each(&self.tell);
    }

    /// Many windows of one program share its description.
    fn shared(&self, program: Program) -> Arc<Program> {
        let list = lock(&self.list);
        let same = list.entries.iter().find(|entry| *entry.program == program);
        same.map(|entry| entry.program.clone())
            .unwrap_or_else(|| Arc::new(program))
    }

    fn forget(&mut self, window: WindowId) {
        self.renamed.remove(&window);
        self.late.remove(&window);
        let (change, was_active) = {
            let mut list = lock(&self.list);
            (list.remove(window), list.active == Some(window))
        };
        change.into_iter().for_each(&self.tell);
        if was_active {
            self.follow_active();
        }
    }

    fn follow_active(&mut self) {
        self.foreground(unsafe { GetForegroundWindow() });
    }

    fn foreground(&mut self, front: HWND) {
        let main = unsafe { GetAncestor(front, GA_ROOTOWNER) };
        let list = &self.list;
        let shown = [front, main]
            .map(WindowId::from)
            .into_iter()
            .find(|id| lock(list).get(*id).is_some());
        let changes = lock(&self.list).activate(shown);
        if self.visibility.is_some() {
            let entry = lock(&self.list).get(front.into()).cloned();
            self.browser.focus(entry.as_ref());
        }
        changes.into_iter().for_each(&self.tell);
    }

    fn redrawn(&mut self, window: HWND) {
        let id = WindowId::from(window);
        let calls = {
            let list = lock(&self.list);
            list.get(id).is_some_and(|entry| entry.flashing)
                || list.calls.iter().any(|call| call.window == id)
        };
        if calls {
            self.calming.push(id);
            unsafe { SetTimer(Some(self.window), CALM, CALM_AFTER, None) };
        }
        if !self.titles {
            self.late.insert(id);
        } else if self
            .renamed
            .get(&id)
            .is_some_and(|last| last.elapsed() < TITLE_PAUSE)
        {
            if self.late.is_empty() {
                unsafe {
                    SetTimer(
                        Some(self.window),
                        TITLES,
                        TITLE_PAUSE.as_millis() as u32,
                        None,
                    )
                };
            }
            self.late.insert(id);
        } else {
            self.refresh(window, false);
        }
    }

    /// Reads the titles that changed meanwhile, or only notes from now on which ones do.
    pub fn follow_titles(&mut self, on: bool) {
        if on && !self.titles {
            self.read_late();
        }
        self.titles = on;
    }

    fn read_late(&mut self) {
        for id in std::mem::take(&mut self.late) {
            self.refresh(id.handle(), false);
        }
    }

    fn flash(&mut self, window: WindowId, on: bool) {
        self.calming.retain(|calming| *calming != window);
        if lock(&self.list).get(window).is_none() {
            return self.call(window, on);
        }
        let change = {
            let mut list = lock(&self.list);
            let entry = list
                .get(window)
                .filter(|entry| entry.flashing != on && list.active != Some(window));
            entry.cloned().and_then(|entry| {
                list.put(Entry {
                    flashing: on,
                    ..entry
                })
            })
        };
        change.into_iter().for_each(&self.tell);
    }

    /// A program that waits beside the clock calls from a window it has hidden.
    fn call(&mut self, window: WindowId, on: bool) {
        let known = |call: &Call| call.window == window;
        let change = if !on {
            lock(&self.list).answer(known)
        } else if lock(&self.list).calls.iter().any(known) {
            None
        } else {
            let program = self.shared(Program::of(window.handle()));
            lock(&self.list).call(Call {
                window,
                process: super::program::process_of(window.handle()),
                program,
            })
        };
        change.into_iter().for_each(&self.tell);
    }

    fn is_here(&self, window: HWND) -> bool {
        let make =
            || unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER) }.ok();
        let manager = self.desktops.get_or_init(make).as_ref();
        let here = manager
            .and_then(|manager| unsafe { manager.IsWindowOnCurrentVirtualDesktop(window) }.ok());
        here.is_none_or(|here| here.as_bool())
    }

    fn hooked(&mut self, code: u32, window: HWND) {
        match code {
            HSHELL_WINDOWCREATED => {
                if let Some(tell) = &self.opened {
                    tell(window.into());
                }
                self.refresh(window, false);
            }
            HSHELL_WINDOWDESTROYED => {
                self.forget(window.into());
                self.call(window.into(), false);
            }
            HSHELL_MONITORCHANGED => self.refresh(window, false),
            HSHELL_REDRAW => self.redrawn(window),
            code if code == HSHELL_REDRAW | HIGH => self.flash(window.into(), true),
            code if code & !HIGH == HSHELL_WINDOWACTIVATED => self.follow_active(),
            _ => {}
        }
    }

    pub fn watch_frames(&mut self, tell: Option<Box<dyn Fn(WindowId) + Send>>) {
        self.frames = tell.map(|tell| {
            let shown = (EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW);
            (
                self.visibility
                    .is_none()
                    .then(|| Watch::new(self.window, 0, &[shown])),
                tell,
            )
        });
    }

    fn seen(&mut self, event: u32, window: HWND) {
        if let Some((_, tell)) = &self.frames
            && !matches!(
                event,
                EVENT_OBJECT_CLOAKED
                    | EVENT_SYSTEM_MINIMIZESTART
                    | EVENT_OBJECT_DESTROY
                    | EVENT_OBJECT_HIDE
            )
            && unsafe { GetAncestor(window, GA_ROOT) } == window
        {
            tell(window.into());
        }
        match event {
            EVENT_OBJECT_SHOW if self.visibility.is_some() => {
                if unsafe { GetAncestor(window, GA_ROOT) } == window {
                    self.refresh(window, false);
                    if unsafe { GetForegroundWindow() } == window {
                        self.foreground(window);
                    }
                }
            }
            EVENT_OBJECT_DESTROY => {
                if lock(&self.list).get(window.into()).is_some() {
                    self.forget(window.into());
                }
            }
            EVENT_OBJECT_SHOW => {}
            EVENT_SYSTEM_FOREGROUND if self.visibility.is_some() => {
                // Preserve A then B even if B is already in front by the
                // time the two out-of-context WinEvents reach this thread.
                if lock(&self.list).get(window.into()).is_none() {
                    self.refresh(window, false);
                }
                self.foreground(window);
                crate::desktop::trace(w!("Tsuta.Win.TrackerFront"), window.0 as u32);
            }
            EVENT_SYSTEM_FOREGROUND => self.follow_active(),
            EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED => self.refresh(window, false),
            _ if lock(&self.list).get(window.into()).is_some() => self.refresh(window, false),
            _ => {}
        }
    }

    fn timer(&mut self, which: usize) {
        let _ = unsafe { KillTimer(Some(self.window), which) };
        match which {
            YOUNG => std::mem::take(&mut self.young)
                .into_iter()
                .for_each(|id| self.refresh(id.handle(), true)),
            TITLES if self.titles => self.read_late(),
            CALM => std::mem::take(&mut self.calming)
                .into_iter()
                .for_each(|id| self.flash(id, false)),
            _ => {}
        }
    }
}

impl Listener for Tracker {
    fn message(
        &mut self,
        _: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        let window = HWND(lparam.0 as *mut _);
        match message {
            WM_SEEN => {
                woke(Woke::Window);
                self.seen(wparam.0 as u32, window);
            }
            WM_TIMER => {
                woke(Woke::Timer);
                self.timer(wparam.0);
            }
            message if message == self.shell_hook => {
                woke(Woke::Hook);
                self.hooked(wparam.0 as u32, window);
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        let _ = unsafe { DeregisterShellHookWindow(self.window) };
    }
}

/// Read from Windows itself, so a program that hangs cannot hold it up.
pub(crate) fn title(window: HWND) -> String {
    let mut letters = [0u16; 512];
    let length = unsafe { InternalGetWindowText(window, &mut letters) };
    String::from_utf16_lossy(&letters[..length.max(0) as usize])
}

pub(crate) fn top_windows() -> Vec<HWND> {
    unsafe extern "system" fn collect(window: HWND, place: LPARAM) -> BOOL {
        unsafe { (*(place.0 as *mut Vec<HWND>)).push(window) };
        true.into()
    }
    let mut found: Vec<HWND> = Vec::with_capacity(512);
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut found as isize)) };
    found
}
