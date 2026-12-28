//! Keeps a strip free for our bar at the upper edge of every monitor. The strips belong to small hidden windows
//! of this thread, so the thread that draws never has to wait for Explorer.

mod space;
pub(crate) mod taskbar;

pub use space::{same_strip, strip};
pub use taskbar::{
    give_back as give_back_taskbar, recover as recover_taskbar, watch_taskbar_if_asked,
};

use crate::monitors::monitor_of;
use crate::pump::{Ear, Listener, Pump, WM_OWN, WM_SEEN, Watch, lock};
use crate::system::tray::{Host, Link};
use crate::tidy::whole_window;
use crate::windows::process_of;
use crate::{Event, Monitor, Rect, Sink, Trouble, WindowId, monitors};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

/// Explorer sends this to the small windows, and they pass it on.
const WM_BAR: u32 = WM_OWN;
const CLASS: PCWSTR = w!("Tsuta Shell Strip");
/// Several messages come for one change of the monitors.
const MONITORS: usize = 1;
const MONITORS_AFTER: u32 = 250;
const COVER: usize = 2;
const COVER_WAIT: Duration = Duration::from_millis(96);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Our bar stands at the upper edge and the taskbar of Windows stays as it is.
    #[default]
    Beside,
    /// The taskbar of Windows is hidden as long as this runs.
    Instead,
}

#[derive(Clone, Debug)]
pub struct BarOptions {
    /// The height of the bar at 96 dots per inch.
    pub height: i32,
    pub mode: Mode,
}

/// The monitors are named as in Monitor.
#[derive(Clone, Debug)]
pub enum BarChange {
    /// Initial placement is done. It is safe to ask Explorer to change colours.
    Ready,
    /// The bar belongs here, in pixels of the screen.
    Placed { monitor: Monitor, area: Rect },
    /// The monitor was taken away.
    Gone { monitor: String },
    /// A program fills the monitor, so the bar steps back, or comes again.
    Covered { monitor: String, covered: bool },
    /// Explorer started again. The strips are reserved again already.
    ExplorerIsBack,
    /// The taskbar of Windows could not be replaced and stays.
    TaskbarStays,
}

pub struct Bars {
    pump: Pump<Keeper>,
    mode: Arc<Mutex<Option<Mode>>>,
}

impl Bars {
    pub(crate) fn start(
        options: BarOptions,
        home: &Path,
        tray: Link,
        sink: Sink,
        trouble: Trouble,
    ) -> std::io::Result<Bars> {
        let home = home.to_owned();
        let mode = Arc::new(Mutex::new(Some(Mode::Beside)));
        let active = mode.clone();
        let make = move |window| Keeper::new(window, options, home, tray, sink, active);
        Pump::start("bars", Ear::Broadcasts, make, trouble).map(|pump| Bars { pump, mode })
    }

    pub fn set_height(&self, height: i32) {
        self.pump.run(move |keeper| {
            keeper.options.height = height;
            keeper
                .strips
                .iter_mut()
                .for_each(|strip| strip.area = Rect::default());
            keeper.place_all();
        });
    }

    pub fn set_mode(&self, mode: Mode) {
        self.pump.run(move |keeper| keeper.set_mode(mode));
    }

    /// The drawing thread has already waited for display changes to settle.
    pub fn refresh(&self) {
        self.pump.run(Keeper::recover_monitors);
    }
}

impl Drop for Bars {
    fn drop(&mut self) {
        // The listener may be waiting for Explorer. Reveal its windows now.
        if lock(&self.mode).take() == Some(Mode::Instead) && !crate::desktop::active() {
            taskbar::show(&taskbar::windows_of_taskbar(), true);
        }
    }
}

struct Strip {
    window: HWND,
    monitor: Monitor,
    area: Rect,
    /// The part of it that Explorer keeps free for us. A hidden taskbar can hold the rest.
    reserved: Rect,
    covered_by: Option<HWND>,
    cover: Cover,
}

/// Focus can pass through a maximized dialog for just one frame. Settle
/// each display separately, without delaying a change on another monitor.
#[derive(Default)]
struct Cover {
    announced: bool,
    due: Option<Instant>,
}

impl Cover {
    fn changed(&mut self, covered: bool, now: Instant) -> bool {
        if self.announced == covered {
            self.due = None;
            return false;
        }
        if now < *self.due.get_or_insert(now + COVER_WAIT) {
            return false;
        }
        self.announced = covered;
        self.due = None;
        true
    }
}

struct Keeper {
    window: HWND,
    options: BarOptions,
    home: PathBuf,
    sink: Sink,
    explorer_started: u32,
    strips: Vec<Strip>,
    check_work: bool,
    taskbar: Option<Watch>,
    tray: Link,
    host: Option<Host>,
    mode: Arc<Mutex<Option<Mode>>>,
    _watch: Watch,
}

impl Keeper {
    fn new(
        window: HWND,
        options: BarOptions,
        home: PathBuf,
        tray: Link,
        sink: Sink,
        active: Arc<Mutex<Option<Mode>>>,
    ) -> Result<Keeper> {
        make_class()?;
        if !crate::desktop::active() {
            taskbar::recover(&home);
        }
        let front = (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND);
        let mode = options.mode;
        let mut keeper = Keeper {
            window,
            options: BarOptions {
                mode: Mode::Beside,
                ..options
            },
            home,
            sink,
            explorer_started: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            strips: Vec::new(),
            check_work: false,
            taskbar: None,
            tray,
            host: None,
            mode: active,
            _watch: Watch::new(window, 0, &[front]),
        };
        keeper.set_mode(mode);
        keeper.follow_monitors();
        if keeper.replacing() && !crate::desktop::active() {
            taskbar::stay_hidden(|| keeper.replacing());
        }
        keeper.tell(BarChange::Ready);
        Ok(keeper)
    }

    fn tell(&self, change: BarChange) {
        (self.sink)(Event::Bars(change));
    }

    fn recover_monitors(&mut self) {
        self.check_work = false;
        self.follow_monitors();
        if crate::desktop::active() {
            crate::system::tray::recover_work();
        }
    }

    fn follow_monitors(&mut self) {
        let now = monitors();
        if now.is_empty() {
            return;
        }
        let old: Vec<Monitor> = self
            .strips
            .iter()
            .map(|strip| strip.monitor.clone())
            .collect();
        let (changed, gone) = space::difference(&old, &now);
        self.strips
            .retain(|strip| !gone.contains(&strip.monitor.name));
        for monitor in gone {
            self.tell(BarChange::Gone { monitor });
        }
        for monitor in changed {
            match self
                .strips
                .iter_mut()
                .find(|strip| strip.monitor.name == monitor.name)
            {
                Some(strip) => {
                    strip.monitor = monitor.clone();
                    strip.area = Rect::default();
                }
                None => self.strips.extend(Strip::new(self.window, monitor.clone())),
            }
        }
        self.place_all();
        if self.replacing() {
            if !crate::desktop::active() {
                taskbar::show(&taskbar::windows_of_taskbar(), false);
            }
            self.start_host();
        }
    }

    fn place_all(&mut self) {
        if self.strips.is_empty() {
            return;
        }
        let hidden = self.kept();
        for index in 0..self.strips.len() {
            self.place(index, &hidden);
        }
    }

    fn kept(&self) -> Vec<Rect> {
        match self.options.mode {
            Mode::Instead if !crate::desktop::active() => taskbar::kept_places(),
            Mode::Instead => Vec::new(),
            Mode::Beside => Vec::new(),
        }
    }

    fn place(&mut self, index: usize, hidden: &[Rect]) {
        let height = self.options.height;
        let Some(strip) = self.strips.get_mut(index) else {
            return;
        };
        let before = strip.area;
        strip.place(height, hidden);
        if strip.area != before {
            let (monitor, area) = (strip.monitor.clone(), strip.area);
            self.tell(BarChange::Placed { monitor, area });
        }
    }

    /// A program that fills one monitor stays there while the user works on another one.
    fn look_for_cover(&mut self) {
        let front = unsafe { GetForegroundWindow() };
        let monitor = (!front.is_invalid()).then(|| monitor_of(front));
        let now = Instant::now();
        let mut changes = Vec::new();
        for strip in &mut self.strips {
            let candidate = match monitor == Some(strip.monitor.handle) {
                true => Some(front),
                false => strip.covered_by,
            };
            let covered = candidate.filter(|window| covers(*window, strip.monitor.area));
            if strip.cover.changed(covered.is_some(), now) {
                let monitor = strip.monitor.name.clone();
                changes.push(BarChange::Covered {
                    monitor,
                    covered: covered.is_some(),
                });
            }
            strip.covered_by = covered;
        }
        if let Some(due) = self.strips.iter().filter_map(|strip| strip.cover.due).min() {
            let ms = (due - now).as_millis() as u32;
            unsafe { SetTimer(Some(self.window), COVER, ms.max(1), None) };
        }
        changes.into_iter().for_each(|change| self.tell(change));
    }

    fn replacing(&self) -> bool {
        *lock(&self.mode) == Some(Mode::Instead)
    }

    fn start_host(&mut self) {
        // Finish the initial appbar reservations before asking clients to register again.
        if self.host.is_none() && !self.strips.is_empty() && self.replacing() {
            self.host = Host::start(self.tray.clone()).ok();
        }
    }

    fn set_mode(&mut self, mode: Mode) {
        if crate::desktop::active() {
            self.options.mode = Mode::Instead;
            *lock(&self.mode) = Some(Mode::Instead);
            return;
        }
        if self.options.mode == mode {
            return;
        }
        {
            let mut current = lock(&self.mode);
            let Some(active) = current.as_mut() else {
                return;
            };
            *active = mode;
        }
        self.options.mode = mode;
        if mode == Mode::Beside {
            self.taskbar = None;
            taskbar::show(&taskbar::windows_of_taskbar(), true);
            self.host = None;
            taskbar::restore(&self.home);
        } else if taskbar::hide(&self.home, || self.replacing()).is_ok() {
            self.watch_taskbar();
        } else {
            if let Some(active) = lock(&self.mode).as_mut() {
                *active = Mode::Beside;
            }
            self.options.mode = Mode::Beside;
            taskbar::restore(&self.home);
            self.tell(BarChange::TaskbarStays);
        }
        // Explorer only tells of a new place when the taskbar gives its own free.
        self.place_all();
        self.start_host();
    }

    /// Explorer shows its taskbar again now and then.
    fn watch_taskbar(&mut self) {
        let shown = (EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW);
        let process = taskbar::windows_of_taskbar()
            .first()
            .map(|window| process_of(*window));
        self.taskbar = process.map(|process| Watch::new(self.window, process, &[shown]));
    }

    fn explorer_is_back(&mut self) {
        if crate::desktop::active() {
            self.tray.check_order();
            return;
        }
        self.tray.refresh();
        if self.options.mode == Mode::Beside {
            taskbar::restore(&self.home);
        }
        taskbar::replace(self.options.mode, || self.replacing());
        for strip in &mut self.strips {
            strip.announce();
            strip.area = Rect::default();
        }
        self.follow_monitors();
        if self.options.mode == Mode::Instead {
            self.watch_taskbar();
        }
        self.tell(BarChange::ExplorerIsBack);
    }

    fn heard_from_explorer(&mut self, what: u32, strip: HWND) {
        match what {
            ABN_FULLSCREENAPP => self.look_for_cover(),
            ABN_STATECHANGE => self.place_all(),
            ABN_POSCHANGED => {
                if let Some(index) = self.strips.iter().position(|known| known.window == strip) {
                    self.place(index, &self.kept());
                }
            }
            _ => {}
        }
    }
}

impl Listener for Keeper {
    fn message(
        &mut self,
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        match message {
            WM_BAR => self.heard_from_explorer(wparam.0 as u32, HWND(lparam.0 as *mut _)),
            WM_SEEN if wparam.0 as u32 == EVENT_OBJECT_SHOW => {
                let shown = HWND(lparam.0 as *mut _);
                if self.replacing() && taskbar::windows_of_taskbar().contains(&shown) {
                    taskbar::show(&[shown], false);
                    self.tray.check_order();
                    // Hide all bars before waiting on a new monitor's work area.
                    unsafe { SetTimer(Some(window), MONITORS, MONITORS_AFTER, None) };
                }
            }
            WM_SEEN => {
                self.tray.check_order();
                self.look_for_cover();
            }
            WM_POWERBROADCAST
                if matches!(
                    wparam.0 as u32,
                    PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND
                ) =>
            {
                self.check_work = true;
                unsafe { SetTimer(Some(window), MONITORS, MONITORS_AFTER, None) };
                return None;
            }
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => {
                // Reapplying a transient reservation broadcasts WM_SETTINGCHANGE itself.
                self.check_work |= message != WM_SETTINGCHANGE;
                unsafe { SetTimer(Some(window), MONITORS, MONITORS_AFTER, None) };
                return None;
            }
            WM_TIMER if wparam.0 == COVER => {
                let _ = unsafe { KillTimer(Some(window), COVER) };
                self.look_for_cover();
            }
            WM_TIMER => {
                let _ = unsafe { KillTimer(Some(window), wparam.0) };
                if self.check_work {
                    self.recover_monitors();
                } else {
                    self.follow_monitors();
                }
            }
            WM_ENDSESSION if wparam.0 != 0 => self.set_mode(Mode::Beside),
            message if message == self.explorer_started => self.explorer_is_back(),
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        if crate::desktop::active() {
            self.strips.clear();
            self.host = None;
            return;
        }
        self.taskbar = None;
        if self.options.mode == Mode::Instead {
            taskbar::show(&taskbar::windows_of_taskbar(), true);
        }
        self.host = None;
        taskbar::restore(&self.home);
        self.strips.clear();
    }
}

impl Strip {
    fn new(owner: HWND, monitor: Monitor) -> Option<Strip> {
        let window = unsafe {
            let program = GetModuleHandleW(None).ok()?;
            let style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let own = Some(program.into());
            let window = CreateWindowExW(
                style, CLASS, None, WS_POPUP, 0, 0, 0, 0, None, None, own, None,
            )
            .ok()?;
            SetWindowLongPtrW(window, GWLP_USERDATA, owner.0 as isize);
            window
        };
        let strip = Strip {
            window,
            monitor,
            area: Rect::default(),
            reserved: Rect::default(),
            covered_by: None,
            cover: Cover::default(),
        };
        strip.announce();
        Some(strip)
    }

    fn message(&self, message: u32, area: Rect) -> Rect {
        let mut about = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.window,
            uCallbackMessage: WM_BAR,
            uEdge: ABE_TOP,
            rc: area.into(),
            ..Default::default()
        };
        crate::system::tray::appbar(message, &mut about);
        about.rc.into()
    }

    fn announce(&self) {
        self.message(ABM_NEW, Rect::default());
    }

    fn place(&mut self, height: i32, hidden: &[Rect]) {
        let wanted = strip(&self.monitor, height);
        let kept = space::kept(self.monitor.area, hidden);
        let (mut area, mut reserved) =
            space::place(wanted, kept, |place| self.message(ABM_QUERYPOS, place));
        if (area, reserved) != (self.area, self.reserved) {
            let granted = self.message(ABM_SETPOS, reserved);
            // The bar of another program can have taken the place since the question.
            if granted.top > reserved.top {
                area = space::settled(wanted, granted);
                reserved = area;
                self.message(ABM_SETPOS, reserved);
            }
            (self.area, self.reserved) = (area, reserved);
        }
    }
}

impl Drop for Strip {
    fn drop(&mut self) {
        self.message(ABM_REMOVE, Rect::default());
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

pub(crate) fn covers(window: HWND, monitor: Rect) -> bool {
    let mut letters = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut letters) };
    let class = String::from_utf16_lossy(&letters[..length.max(0) as usize]);
    let shown = unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() };
    shown
        && whole_window(WindowId::from(window))
            .is_some_and(|area| space::covers(area, &class, monitor))
        && !crate::file_window::covered(window)
}

fn make_class() -> Result<()> {
    static MADE: Once = Once::new();
    let program = unsafe { GetModuleHandleW(None) }?;
    MADE.call_once(|| {
        let class = WNDCLASSW {
            lpfnWndProc: Some(pass_on),
            hInstance: program.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        unsafe { RegisterClassW(&class) };
    });
    Ok(())
}

unsafe extern "system" fn pass_on(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if message == WM_BAR {
            let owner = HWND(GetWindowLongPtrW(window, GWLP_USERDATA) as *mut _);
            let _ = PostMessageW(Some(owner), WM_BAR, wparam, LPARAM(window.0 as isize));
            return LRESULT(0);
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::TestFolder;
    use std::sync::Arc;
    use std::sync::mpsc::channel;

    #[test]
    fn short_focus_changes_do_not_hide_or_reshow_the_bar() {
        let mut first = Cover::default();
        let mut second = Cover::default();
        let now = Instant::now();
        assert!(!first.changed(true, now));
        assert!(!second.changed(true, now));
        assert!(!first.changed(false, now + COVER_WAIT / 2));
        assert!(first.due.is_none());
        assert!(!second.changed(true, now + COVER_WAIT / 2));
        assert!(second.changed(true, now + COVER_WAIT));
        assert!(!second.changed(false, now + COVER_WAIT * 2));
        assert!(!second.changed(true, now + COVER_WAIT * 2 + COVER_WAIT / 2));
        assert!(!second.changed(false, now + COVER_WAIT * 3));
        assert!(second.changed(false, now + COVER_WAIT * 4));
        assert!(!first.announced && !second.announced);
    }

    #[test]
    #[ignore = "reserves 46 pixels at the upper edge of every monitor for a second, which moves maximized windows"]
    fn every_monitor_gets_a_strip_and_loses_it_again() {
        let folder = TestFolder::new("bars");
        let before = monitors();
        let (tell, told) = channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = tell.send(event);
        });
        let options = BarOptions {
            height: 46,
            mode: Mode::Beside,
        };
        let bars = Bars::start(
            options,
            &folder.0,
            Link::default(),
            sink,
            Box::new(|error| panic!("{error}")),
        )
        .unwrap();
        for _ in &before {
            let event = told.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(matches!(event, Event::Bars(BarChange::Placed { .. })));
        }
        std::thread::sleep(Duration::from_secs(1));
        assert!(
            monitors()
                .iter()
                .zip(&before)
                .all(|(now, before)| now.work.top >= before.work.top + 40)
        );
        drop(bars);
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(monitors(), before);
    }
}
