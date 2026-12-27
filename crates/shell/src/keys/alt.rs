//! The hook owns the deadline and the mouse watch. Neither survives the press.
use super::hook::{emit, mask, read};
use super::press::{Shortcut, WinKey};
use super::switch::{Modifiers, Press, Switch, SwitchAction as Action};
use crate::pump::WM_OWN;
use crate::{Event, Mailbox, Sink, WindowId};
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::*;

pub(super) const CHECK: u32 = WM_OWN + 7;
pub(super) const ARM: u32 = WM_OWN + 8;
pub(super) const CANCEL: u32 = WM_OWN + 9;
pub(super) const DISARM: u32 = WM_OWN + 10;
pub(super) const TIMER: usize = 3;
const DELAY: u32 = 110;

#[derive(Clone)]
pub struct SwitchKeys(Arc<Link>);

struct Link {
    mail: Mailbox,
    window: WindowId,
    message: u32,
    ready: AtomicBool,
    bar: AtomicU32,
    hook: AtomicIsize,
    current: AtomicU32,
    serial: AtomicU32,
}

impl SwitchKeys {
    pub fn new(mail: Mailbox, window: WindowId, message: u32) -> Self {
        Self(Arc::new(Link {
            mail,
            window,
            message,
            ready: AtomicBool::default(),
            bar: AtomicU32::default(),
            hook: AtomicIsize::default(),
            current: AtomicU32::default(),
            serial: AtomicU32::default(),
        }))
    }

    pub fn enable(&self, on: bool) {
        if self.0.ready.swap(on, Relaxed) != on {
            crate::desktop::trace(
                windows::core::w!("Tsuta.Win.AltReady"),
                if on { 1 } else { 2 },
            );
        }
    }

    /// Zero leaves all chords to Windows. One means the bar can open but has no programs.
    pub fn enable_bar(&self, programs: Option<usize>) {
        self.0
            .bar
            .store(programs.map_or(0, |n| 1 + n.min(10) as u32), Relaxed);
    }

    pub fn failed_shortcut(&self, shortcut: Shortcut) {
        let hook = WindowId(self.0.hook.load(Relaxed));
        if hook.0 != 0 {
            let _ = unsafe {
                PostMessageW(
                    Some(hook.handle()),
                    super::hook::RETURN_KEY,
                    WPARAM(usize::from(shortcut.key.0)),
                    LPARAM(shortcut.time as isize),
                )
            };
        }
    }

    pub fn current(&self, session: u32) -> bool {
        session != 0 && self.0.current.load(Relaxed) == session
    }

    /// A click ending one press must not end another already in the queue.
    pub fn end(&self, session: u32) {
        self.finish(session, false);
    }

    /// If making the pane failed after a successful post, return the chord
    /// on the input thread, only while the same press is still held.
    pub fn failed(&self, session: u32) {
        self.finish(session, true);
    }

    fn finish(&self, session: u32, failed: bool) {
        if self
            .0
            .current
            .compare_exchange(session, 0, Relaxed, Relaxed)
            .is_ok()
        {
            let hook = WindowId(self.0.hook.load(Relaxed));
            if hook.0 != 0 {
                let _ = unsafe {
                    PostMessageW(
                        Some(hook.handle()),
                        DISARM,
                        WPARAM(session as usize),
                        LPARAM(failed as isize),
                    )
                };
            }
        }
    }

    fn send(&self, event: Switch) -> bool {
        self.0
            .mail
            .try_post(self.0.window, self.0.message, Event::Switch(event))
    }

    fn begin(&self) -> u32 {
        let mut id = self.0.serial.fetch_add(1, Relaxed).wrapping_add(1);
        if id == 0 {
            id = self.0.serial.fetch_add(1, Relaxed).wrapping_add(1);
        }
        self.0.current.store(id, Relaxed);
        id
    }
}

thread_local! {
    static LINK: RefCell<Option<SwitchKeys>> = const { RefCell::new(None) };
    static ALT: RefCell<Press> = RefCell::default();
    static CHECKED: Cell<Option<HWND>> = const { Cell::new(None) };
}

pub(super) fn bar_ready(action: Option<WinKey>) -> bool {
    LINK.with_borrow(|link| {
        let Some(link) = link else { return false };
        let count = link.0.bar.load(Relaxed) as usize;
        match action {
            Some(WinKey::Program(i) | WinKey::NewWindow(i) | WinKey::Menu(i)) => count > i + 1,
            _ => count > 0,
        }
    })
}

pub(super) fn send_shortcut(shortcut: Shortcut) -> bool {
    LINK.with_borrow(|link| {
        let Some(link) = link else { return false };
        let event = match shortcut.action {
            WinKey::Desktop(number) => Event::Desktop(number),
            _ => Event::Shortcut(shortcut),
        };
        link.0.mail.try_post(link.0.window, link.0.message, event)
    })
}

/// Ask the shell between Alt down and Tab, outside the keyboard callback.
pub(super) fn check() {
    let front = unsafe { GetForegroundWindow() };
    let allowed = unsafe { SHQueryUserNotificationState() }.map_or_else(
        |_| crate::desktop::active(),
        |state| state != QUNS_RUNNING_D3D_FULL_SCREEN,
    );
    CHECKED.set(allowed.then_some(front));
}

/// A window that came to the front after Alt went down is asked about at once.
fn allowed() -> bool {
    let same = || CHECKED.get() == Some(unsafe { GetForegroundWindow() });
    same() || {
        check();
        same()
    }
}

pub(super) fn install(window: HWND, keys: Option<SwitchKeys>) {
    if let Some(before) = LINK.replace(keys.clone()) {
        before.0.hook.store(0, Relaxed);
    }
    if let Some(link) = keys {
        link.0.hook.store(window.0 as isize, Relaxed);
    }
    ALT.replace(Press::default());
    CHECKED.set(None);
}

pub(super) fn key(window: HWND, key: VIRTUAL_KEY, down: bool, event: &KBDLLHOOKSTRUCT) -> bool {
    LINK.with_borrow(|link| {
        let Some(link) = link else { return false };
        let send = |what, id: u32| unsafe {
            PostMessageW(
                Some(window),
                what,
                WPARAM(id as usize),
                LPARAM(event.time as isize),
            )
            .is_ok()
        };
        let ready = link.0.ready.load(Relaxed);
        if ready && down && matches!(key, VK_MENU | VK_LMENU | VK_RMENU) {
            CHECKED.set(None);
            send(CHECK, 0);
        }
        let mut opened = false;
        let taken = ALT.with_borrow_mut(|press| {
            if !link.current(press.active) {
                press.active = 0;
            }
            let held = if down && (press.active != 0 || matches!(key, VK_TAB | VK_OEM_3)) {
                Modifiers {
                    alt: event.flags.contains(LLKHF_ALTDOWN) || read(VK_MENU) < 0,
                    shift: read(VK_SHIFT) < 0,
                    ctrl: read(VK_CONTROL) < 0,
                    win: read(VK_LWIN) < 0 || read(VK_RWIN) < 0,
                }
            } else {
                Modifiers::default()
            };
            let begin = || {
                if ready && allowed() { link.begin() } else { 0 }
            };
            press.key(key, down, held, begin, |notice| {
                let id = notice.session;
                opened = notice.action.begins();
                if (!opened || send(ARM, id)) && link.send(notice) {
                    if notice.action.ends() {
                        link.end(id);
                    }
                    return true;
                }
                link.end(id);
                if !opened {
                    send(CANCEL, id);
                }
                false
            })
        });
        // Mask before the real Alt release, even if drawing is busy. If Windows
        // refuses our input, do not take the chord in front of that program.
        if taken && opened && !mask() {
            let id = ALT.with_borrow_mut(|press| press.pass(key));
            link.end(id);
            send(CANCEL, id);
            return false;
        }
        taken
    })
}

unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && matches!(
            w.0 as u32,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        )
    {
        let at = unsafe { (*(l.0 as *const MSLLHOOKSTRUCT)).pt };
        LINK.with_borrow(|link| {
            if let Some(link) = link {
                let session = ALT.with_borrow(|press| press.active);
                if link.current(session) {
                    link.send(Switch {
                        session,
                        action: Action::Click(at.x, at.y),
                    });
                }
            }
        });
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

#[derive(Default)]
pub(super) struct Watch {
    session: u32,
    began: u32,
    mouse: Option<HHOOK>,
}

impl Watch {
    fn stop(&mut self, window: HWND) {
        if let Some(hook) = self.mouse.take() {
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
        if self.session != 0 {
            let _ = unsafe { KillTimer(Some(window), TIMER) };
            self.session = 0;
        }
    }

    pub fn disarm(&mut self, window: HWND, session: u32, failed: bool) {
        if self.session == session {
            self.stop(window);
        }
        let (active, stay, windows) = ALT.with_borrow_mut(|press| {
            let active = press.active == session;
            press.end(session);
            (active, press.stay, press.windows)
        });
        if failed
            && active
            && read(VK_MENU) < 0
            && (read(VK_CONTROL) < 0) == stay
            && read(VK_LWIN) >= 0
            && read(VK_RWIN) >= 0
            && CHECKED.get() == Some(unsafe { GetForegroundWindow() })
        {
            emit(if windows { VK_OEM_3 } else { VK_TAB });
        }
    }

    fn fail(&mut self, window: HWND, sink: &Sink, session: u32) {
        self.disarm(window, session, true);
        self.cancel(window, sink, session);
    }

    pub fn cancel(&mut self, window: HWND, sink: &Sink, session: u32) {
        if self.session == session {
            self.stop(window);
        }
        if session != 0 {
            ALT.with_borrow_mut(|press| press.end(session));
            LINK.with_borrow(|keys| {
                if let Some(keys) = keys {
                    keys.end(session);
                }
            });
            sink(Event::Switch(Switch {
                session,
                action: Action::Cancel,
            }));
        }
    }

    pub fn reset(&mut self, window: HWND, sink: &Sink) {
        self.stop(window);
        let session = ALT.with_borrow(|press| press.active);
        self.cancel(window, sink, session);
        install(window, None);
    }

    pub fn arm(&mut self, window: HWND, sink: &Sink, session: u32, began: u32) {
        self.stop(window);
        self.session = session;
        self.began = began;
        self.tick(window, sink);
    }

    pub fn tick(&mut self, window: HWND, sink: &Sink) {
        let session = self.session;
        let (current, stay) = ALT.with_borrow(|p| (p.active, p.stay));
        if current != session || session == 0 {
            self.stop(window);
            return;
        }
        let live = LINK.with_borrow(|k| {
            k.as_ref()
                .is_some_and(|k| k.current(session) && k.0.ready.load(Relaxed))
        });
        if !live || (!stay && read(VK_MENU) >= 0) {
            self.cancel(window, sink, session);
            return;
        }
        if self.mouse.is_some() {
            return;
        }
        let left = DELAY.saturating_sub(unsafe { GetTickCount() }.wrapping_sub(self.began));
        let show = stay || left == 0;
        if unsafe { SetTimer(Some(window), TIMER, if show { 150 } else { left }, None) } == 0 {
            self.fail(window, sink, session);
        } else if show {
            self.mouse = unsafe {
                GetModuleHandleW(None)
                    .and_then(|module| {
                        SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), Some(module.into()), 0)
                    })
                    .ok()
            };
            if self.mouse.is_none() {
                self.fail(window, sink, session);
            } else {
                sink(Event::Switch(Switch {
                    session,
                    action: Action::Show,
                }));
            }
        }
    }
}
