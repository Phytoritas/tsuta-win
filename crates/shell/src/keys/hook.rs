//! This thread has no other work. In particular it never waits for Explorer or Trellis.
use super::alt;
use super::press::{Act, Press, Shortcut, Take, clicked_since_down};
use crate::pump::{Ear, Listener, Pump, WM_OWN, WM_SEEN, Watch};
use crate::{Event, Sink, WindowId};
use std::cell::Cell;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Result;

const MASK: u32 = WM_OWN;
const START: u32 = WM_OWN + 1;
const TRELLIS: u32 = WM_OWN + 2;
const EXPLORER: u32 = WM_OWN + 3;
const INTERRUPTED: u32 = WM_OWN + 4;
const NOTIFICATIONS: u32 = WM_OWN + 5;
const QUICK_SETTINGS: u32 = WM_OWN + 6;
// Alt+Tab uses 7 through 10.
const CHECK_BAR: u32 = WM_OWN + 11;
const BAR: u32 = WM_OWN + 12;
pub(super) const RETURN_KEY: u32 = WM_OWN + 13;
const SNAP: u32 = WM_OWN + 14;
const TASKS: u32 = WM_OWN + 15;
const UNUSED: VIRTUAL_KEY = VIRTUAL_KEY(0xe8);
/// Marks our own input. Keyboard tools, remote sessions and the screen keyboard send keys as well, and those count.
pub(crate) const OWN: usize = 0x7473_7574;
const ACTIVATE: i32 = 1;
const RELEASE: usize = 2;
/// Windows opens its Start menu within this time after the key.
const HEARD: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy)]
struct State {
    window: HWND,
    take: Take,
    press: Press,
}
thread_local! {
    static STATE: Cell<Option<State>> = const { Cell::new(None) };
    /// Windows already saw a chord during this press, so its own Start stays closed.
    static MASKED: Cell<bool> = const { Cell::new(false) };
    static CHECKED: Cell<Option<HWND>> = const { Cell::new(None) };
    /// When the Win key was heard for the last time.
    static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
    static TASK_KEY: Cell<bool> = const { Cell::new(false) };
}

/// Ask Windows between Win down and the letter, outside the low-level callback.
fn check_front() {
    let front = unsafe { GetForegroundWindow() };
    let allowed = unsafe { SHQueryUserNotificationState() }.map_or_else(
        |_| crate::desktop::active(),
        |state| state != QUNS_RUNNING_D3D_FULL_SCREEN,
    ) && !crate::tidy::is_held(front.into());
    CHECKED.set(allowed.then_some(front));
}

fn same_front() -> bool {
    CHECKED.get() == Some(unsafe { GetForegroundWindow() })
}

/// Another window can come to the front between Win and the letter, for one when a panel opens or closes. The chord
/// would go to Windows then, so it is asked once more. The answer takes less than a millisecond.
fn ready_front() -> bool {
    same_front() || {
        check_front();
        same_front()
    }
}

fn ask_bar(window: HWND, shortcut: Shortcut) -> bool {
    ready_front()
        && alt::bar_ready(Some(shortcut.action))
        && unsafe {
            PostMessageW(
                Some(window),
                BAR,
                WPARAM(shortcut.code()),
                LPARAM(shortcut.time as isize),
            )
            .is_ok()
        }
}

fn return_key(key: VIRTUAL_KEY, time: u32) {
    if let Some(state) = STATE.get()
        && same_front()
        && state.press.still_held(key, time, |k| read(k) < 0)
    {
        emit(key);
    }
}

pub(super) fn read(key: VIRTUAL_KEY) -> i16 {
    unsafe { GetAsyncKeyState(key.0.into()) }
}

fn interrupt(mut state: State) {
    if state.press.alone().is_some() {
        state.press.interrupt();
        STATE.set(Some(state));
        let _ = unsafe { PostMessageW(Some(state.window), INTERRUPTED, WPARAM(0), LPARAM(0)) };
    }
}

unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(mut state) = STATE.get()
    {
        let event = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        let key = VIRTUAL_KEY(event.vkCode as u16);
        // Other tools use the same unused key to keep Start closed.
        if event.dwExtraInfo != OWN && key != UNUSED {
            let down = !event.flags.contains(LLKHF_UP);
            if key == VK_ESCAPE {
                if TASK_KEY.get() {
                    TASK_KEY.set(down);
                    return LRESULT(1);
                }
                if down
                    && super::TASKS.load(std::sync::atomic::Ordering::Acquire)
                    && read(VK_CONTROL) < 0
                    && read(VK_SHIFT) < 0
                    && [VK_MENU, VK_LWIN, VK_RWIN]
                        .into_iter()
                        .all(|key| read(key) >= 0)
                    && unsafe { PostMessageW(Some(state.window), TASKS, WPARAM(0), LPARAM(0)) }
                        .is_ok()
                {
                    TASK_KEY.set(true);
                    return LRESULT(1);
                }
            }
            if state.take.start && crate::desk_menu::key(key, down) {
                return LRESULT(1);
            }
            if down && key == VK_ESCAPE {
                crate::snap::escape();
            }
            state.take.snap = state.take.start && crate::snap::listening();
            crate::system::input::hear(key, down, event.flags.contains(LLKHF_EXTENDED));
            if matches!(key, VK_LWIN | VK_RWIN) {
                LAST.set(Some(Instant::now()));
            }
            let alone = state.press.alone().is_some();
            let act = state
                .press
                .key(state.take, key, down, event.time, |k| read(k) < 0);
            STATE.set(Some(state));
            let post = |message| unsafe {
                PostMessageW(Some(state.window), message, WPARAM(0), LPARAM(0)).is_ok()
            };
            if state.take.panels && down && matches!(key, VK_LWIN | VK_RWIN) && read(key) >= 0 {
                CHECKED.set(None);
                post(CHECK_BAR);
            }
            match act {
                Act::Mask => {
                    MASKED.set(false);
                    post(MASK);
                }
                Act::Start => {
                    // A short press on a busy PC ends before the message arrives. This is the last moment.
                    if !MASKED.get() {
                        MASKED.set(mask());
                    }
                    post(START);
                }
                Act::Explorer => {
                    post(EXPLORER);
                }
                Act::Trellis if post(TRELLIS) => return LRESULT(1),
                Act::Snap
                    if ready_front()
                        && unsafe {
                            PostMessageW(
                                Some(state.window),
                                SNAP,
                                WPARAM(key.0.into()),
                                LPARAM(GetForegroundWindow().0 as isize),
                            )
                            .is_ok()
                        } =>
                {
                    return LRESULT(1);
                }
                Act::Notifications
                    if ready_front() && alt::bar_ready(None) && post(NOTIFICATIONS) =>
                {
                    return LRESULT(1);
                }
                Act::QuickSettings
                    if ready_front() && alt::bar_ready(None) && post(QUICK_SETTINGS) =>
                {
                    return LRESULT(1);
                }
                Act::Shortcut(action)
                    if ask_bar(
                        state.window,
                        Shortcut {
                            action,
                            key,
                            time: event.time,
                        },
                    ) =>
                {
                    return LRESULT(1);
                }
                Act::Trellis
                | Act::Notifications
                | Act::QuickSettings
                | Act::Shortcut(_)
                | Act::Snap => {
                    state.press.pass(key);
                    STATE.set(Some(state));
                    post(INTERRUPTED);
                }
                Act::Cover => {
                    mask();
                }
                Act::Eat => return LRESULT(1),
                Act::Pass if alone && state.press.alone().is_none() => {
                    post(INTERRUPTED);
                }
                Act::Pass => {}
            }
            if state.take.start && alt::key(state.window, key, down, event) {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && matches!(
            w.0 as u32,
            WM_LBUTTONDOWN
                | WM_RBUTTONDOWN
                | WM_MBUTTONDOWN
                | WM_XBUTTONDOWN
                | WM_LBUTTONUP
                | WM_RBUTTONUP
                | WM_MBUTTONUP
                | WM_XBUTTONUP
        )
        && let Some(state) = STATE.get()
    {
        interrupt(state);
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// Windows sees a chord even when the user lets go of Win alone.
pub(super) fn mask() -> bool {
    emit(UNUSED)
}

pub(super) fn emit(code: VIRTUAL_KEY) -> bool {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                dwFlags: flags,
                dwExtraInfo: OWN,
                ..Default::default()
            },
        },
    };
    let keys = [key(Default::default()), key(KEYEVENTF_KEYUP)];
    let count = unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
    if count == 1 {
        unsafe { SendInput(&keys[1..], size_of::<INPUT>() as i32) };
    }
    count != 0
}

pub(super) struct Hook {
    window: HWND,
    target: WindowId,
    take: Take,
    keyboard: Option<HHOOK>,
    mouse: Option<HHOOK>,
    waiting: Option<u32>,
    shortcut: Option<Shortcut>,
    snap: Option<(VIRTUAL_KEY, WindowId)>,
    switches: Option<alt::SwitchKeys>,
    alt: alt::Watch,
    _desktop: Watch,
    sink: Sink,
}

impl Hook {
    pub fn start(
        take: Take,
        target: WindowId,
        sink: Sink,
        switches: Option<alt::SwitchKeys>,
    ) -> std::io::Result<Pump<Self>> {
        let told = sink.clone();
        let make = move |window| {
            let change = EVENT_SYSTEM_DESKTOPSWITCH;
            let front = EVENT_SYSTEM_FOREGROUND;
            // Every key of the PC waits for this thread, however busy the PC is.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
            let mut hook = Hook {
                window,
                target,
                take,
                keyboard: None,
                mouse: None,
                waiting: None,
                shortcut: None,
                snap: None,
                switches,
                alt: alt::Watch::default(),
                sink,
                _desktop: Watch::new(window, 0, &[(change, change), (front, front)]),
            };
            let _ = unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) };
            hook.renew(take);
            Ok(hook)
        };
        Pump::start("Win key", Ear::Broadcasts, make, move |error| {
            told(Event::Refused {
                service: crate::Service::Keys,
                error,
            });
        })
    }

    fn stop(&mut self) {
        self.alt.reset(self.window, &self.sink);
        STATE.set(None);
        TASK_KEY.set(false);
        CHECKED.set(None);
        MASKED.set(false);
        self.cancel();
        self.stop_mouse();
        if let Some(hook) = self.keyboard.take() {
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
    }

    fn stop_mouse(&mut self) {
        if let Some(hook) = self.mouse.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
                let _ = KillTimer(Some(self.window), RELEASE);
            }
        }
    }

    fn watch_mouse(&mut self) -> Result<()> {
        unsafe {
            let own = Some(GetModuleHandleW(None)?.into());
            self.mouse = Some(SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), own, 0)?);
            // A release on another desktop may never reach the keyboard hook.
            if SetTimer(Some(self.window), RELEASE, 1000, None) == 0 {
                return Err(windows::core::Error::from_thread());
            }
        }
        Ok(())
    }

    fn win_down(&mut self) {
        self.stop_mouse();
        // The release or a chord may already be queued behind MASK.
        let watching = STATE.get().and_then(|s| s.press.alone()).is_some();
        let ready = !watching || self.watch_mouse().is_ok();
        let clicked = clicked_since_down(read);
        MASKED.set(ready && (MASKED.get() || mask()) && !clicked);
        if !MASKED.get() {
            self.abandon();
        }
    }

    fn abandon(&mut self) {
        self.stop_mouse();
        MASKED.set(false);
        if let Some(mut state) = STATE.get() {
            state.press.interrupt();
            STATE.set(Some(state));
        }
    }

    fn listen(&mut self) -> Result<()> {
        self.stop();
        unsafe {
            let own = Some(GetModuleHandleW(None)?.into());
            self.keyboard = Some(SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), own, 0)?);
        }
        STATE.set(Some(State {
            window: self.window,
            take: self.take,
            press: Press::default(),
        }));
        if self.take.start {
            alt::install(self.window, self.switches.clone());
        }
        crate::system::input::hooked(true);
        crate::snap::keyboard(self.take.start);
        Ok(())
    }

    pub fn renew(&mut self, take: Take) {
        self.take = take;
        if let Err(error) = self.listen() {
            crate::snap::keyboard(false);
            self.stop();
            crate::system::input::hooked(false);
            (self.sink)(Event::Refused {
                service: crate::Service::Keys,
                error,
            });
        }
    }

    /// Windows keeps keys from this hook while a stronger program is in front, and may take away a hook that was once
    /// too slow. Then its own Start menu opens, and ours takes over from there.
    fn front_changed(&mut self, window: HWND) {
        let heard = LAST.get().is_some_and(|last| last.elapsed() < HEARD);
        if self.take.start && !heard && crate::windows::is_start(window) {
            self.renew(self.take);
            self.activate(START, None);
        }
    }

    fn cancel(&mut self) -> Option<u32> {
        let action = self.waiting.take()?;
        unsafe {
            let _ = UnregisterHotKey(Some(self.window), ACTIVATE);
            let _ = KillTimer(Some(self.window), ACTIVATE as usize);
        }
        Some(action)
    }

    /// A registered shortcut makes this process the recipient of the input. The hook alone does not.
    /// Only borrow the unused key for the duration of this press.
    fn activate(&mut self, action: u32, shortcut: Option<Shortcut>) {
        self.deliver();
        self.shortcut = shortcut;
        let modifiers = modifiers(action == alt::ARM || action == BAR);
        self.waiting = Some(action);
        let registered =
            unsafe { RegisterHotKey(Some(self.window), ACTIVATE, modifiers, UNUSED.0.into()) }
                .is_ok();
        if registered
            && mask()
            && unsafe { SetTimer(Some(self.window), ACTIVATE as usize, 80, None) } != 0
        {
            return;
        }
        if !registered && action != START && !MASKED.get() {
            mask();
        }
        self.deliver();
    }

    fn deliver(&mut self) {
        match self.cancel() {
            Some(SNAP) => {
                if let Some((key, window)) = self.snap.take() {
                    crate::snap::shortcut(key, window);
                }
            }
            Some(BAR) => {
                if let Some(shortcut) = self.shortcut.take()
                    && (!alt::bar_ready(Some(shortcut.action)) || !alt::send_shortcut(shortcut))
                {
                    return_key(shortcut.key, shortcut.time);
                }
            }
            Some(START) => (self.sink)(Event::Start),
            Some(NOTIFICATIONS) => (self.sink)(Event::Notifications),
            Some(QUICK_SETTINGS) => (self.sink)(Event::QuickSettings),
            Some(TRELLIS) => {
                let _ = unsafe {
                    PostMessageW(
                        Some(self.target.handle()),
                        super::OPEN,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
            }
            _ => {}
        }
    }
}

impl Listener for Hook {
    fn message(&mut self, _: HWND, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match message {
            TASKS => crate::desktop::open_tool("taskmgr.exe"),
            SNAP => {
                self.stop_mouse();
                self.deliver();
                self.snap = Some((VIRTUAL_KEY(w.0 as u16), WindowId(l.0)));
                self.activate(SNAP, None);
                MASKED.set(false);
            }
            CHECK_BAR if self.take.panels => check_front(),
            BAR => {
                self.stop_mouse();
                self.activate(BAR, Shortcut::from_code(w.0, l.0 as u32));
                MASKED.set(false);
            }
            RETURN_KEY => return_key(VIRTUAL_KEY(w.0 as u16), l.0 as u32),
            alt::CHECK => alt::check(),
            alt::ARM => {
                self.alt
                    .arm(self.window, &self.sink, w.0 as u32, l.0 as u32);
                self.activate(alt::ARM, None);
            }
            alt::CANCEL => self.alt.cancel(self.window, &self.sink, w.0 as u32),
            alt::DISARM => self.alt.disarm(self.window, w.0 as u32, l.0 != 0),
            WM_TIMER if w.0 == alt::TIMER => self.alt.tick(self.window, &self.sink),
            MASK if self.take.start => self.win_down(),
            START => {
                self.stop_mouse();
                if MASKED.take() {
                    self.activate(START, None);
                }
            }
            INTERRUPTED => self.stop_mouse(),
            EXPLORER => {
                self.stop_mouse();
                let _ = unsafe {
                    PostMessageW(
                        Some(self.target.handle()),
                        super::LEAVE,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
            }
            TRELLIS | NOTIFICATIONS | QUICK_SETTINGS
                if (message == TRELLIS && self.take.trellis)
                    || (message != TRELLIS && self.take.panels) =>
            {
                self.stop_mouse();
                self.activate(message, None);
                MASKED.set(false);
            }
            WM_TIMER if w.0 == RELEASE && self.mouse.is_some() => {
                let win = STATE.get().and_then(|s| s.press.alone());
                if win.is_none_or(|key| read(key) >= 0) {
                    self.abandon();
                }
            }
            WM_HOTKEY | WM_TIMER if w.0 == ACTIVATE as usize => self.deliver(),
            WM_SEEN if w.0 as u32 == EVENT_SYSTEM_FOREGROUND => {
                self.front_changed(HWND(l.0 as *mut _));
            }
            // Also replace a hook Windows silently removed after a timeout.
            WM_WTSSESSION_CHANGE | WM_SEEN => self.renew(self.take),
            WM_POWERBROADCAST
                if matches!(w.0 as u32, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) =>
            {
                self.renew(self.take)
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        crate::snap::keyboard(false);
        self.stop();
        crate::system::input::hooked(false);
        let _ = unsafe { WTSUnRegisterSessionNotification(self.window) };
    }
}

fn modifiers(all: bool) -> HOT_KEY_MODIFIERS {
    let mut held = HOT_KEY_MODIFIERS::default();
    if read(VK_LWIN) < 0 || read(VK_RWIN) < 0 {
        held |= MOD_WIN;
    }
    if all {
        for (key, flag) in [
            (VK_MENU, MOD_ALT),
            (VK_CONTROL, MOD_CONTROL),
            (VK_SHIFT, MOD_SHIFT),
        ] {
            if read(key) < 0 {
                held |= flag;
            }
        }
    }
    held
}

/// Another program got the click that opened a folder. An unused key comes to this window instead, and then
/// Windows lets this program bring Trellis to the front.
pub(crate) fn come_forward(window: HWND) -> bool {
    borrow_key(window, HOT_KEY_MODIFIERS::default(), 100)
}

pub(crate) fn menu_focus(window: HWND) {
    borrow_key(window, modifiers(true), 20);
}

fn borrow_key(window: HWND, modifiers: HOT_KEY_MODIFIERS, patience: u64) -> bool {
    const TURN: i32 = 2;
    if unsafe { RegisterHotKey(Some(window), TURN, modifiers, UNUSED.0.into()) }.is_err() {
        return false;
    }
    let end = Instant::now() + Duration::from_millis(patience);
    let mut message = MSG::default();
    let mut arrived = false;
    let mut waits = mask();
    while waits && !arrived {
        let left = end.saturating_duration_since(Instant::now()).as_millis() as u32;
        unsafe {
            MsgWaitForMultipleObjects(None, false, left, QS_HOTKEY);
            let own = Some(window);
            arrived = PeekMessageW(&mut message, own, WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool();
        }
        waits = left > 0;
    }
    let _ = unsafe { UnregisterHotKey(Some(window), TURN) };
    arrived
}
