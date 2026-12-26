//! The mouse hook lives only over the desktop. A raw mouse notification wakes us on the way in.
use super::{BACK, CLICK, INTERRUPT, KEY, LEAVE};
use crate::keys::OWN;
use crate::windows::process_of;
use std::cell::Cell;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Surface {
    shell: HWND,
    root: HWND,
    view: HWND,
    list: HWND,
}

impl Surface {
    pub fn find() -> Option<Self> {
        unsafe {
            let shell = GetShellWindow();
            if shell.is_invalid() {
                return None;
            }
            let mut root = shell;
            loop {
                if process_of(root) == process_of(shell)
                    && let Ok(view) = FindWindowExW(Some(root), None, w!("SHELLDLL_DefView"), None)
                    && let Ok(list) = FindWindowExW(Some(view), None, w!("SysListView32"), None)
                {
                    return Some(Self {
                        shell,
                        root,
                        view,
                        list,
                    });
                }
                // Slideshows can move the icon view from Progman to a WorkerW.
                let after = (root != shell).then_some(root);
                root = FindWindowExW(None, after, w!("WorkerW"), None).ok()?;
            }
        }
    }

    pub fn has(self, window: HWND) -> bool {
        !window.is_invalid() && [self.shell, self.root, self.view, self.list].contains(&window)
    }

    pub fn at(self, pt: POINT) -> bool {
        self.has(unsafe { WindowFromPoint(pt) })
    }

    /// Also over a pane of ours that is in front. From there the pointer is on the desktop at the next move.
    pub fn near(self, pt: POINT) -> bool {
        let under = unsafe { WindowFromPoint(pt) };
        self.has(under) || ours(under)
    }

    pub fn current(self) -> bool {
        unsafe { GetShellWindow() == self.shell && GetAncestor(self.list, GA_ROOT) == self.root }
    }

    pub fn native(self, point: Option<(i32, i32)>) {
        unsafe {
            let target = if IsWindowVisible(self.list).as_bool() {
                self.list
            } else {
                self.view
            };
            let _ = SetForegroundWindow(self.root);
            let packed = point.map_or(-1, |(x, y)| (x & 0xffff | y << 16) as isize);
            let _ = PostMessageW(
                Some(target),
                WM_CONTEXTMENU,
                WPARAM(target.0 as usize),
                LPARAM(packed),
            );
        }
    }
}

// Keyboard messages already pass through the bar's keyboard hook.
static TARGET: AtomicIsize = AtomicIsize::new(0);
static LIST: AtomicIsize = AtomicIsize::new(0);
static VIEW: AtomicIsize = AtomicIsize::new(0);
static ROOT: AtomicIsize = AtomicIsize::new(0);
static SHELL: AtomicIsize = AtomicIsize::new(0);
thread_local! {
    static TAKEN: Cell<Option<VIRTUAL_KEY>> = const { Cell::new(None) };
    static WATCH: Cell<Option<Mouse>> = const { Cell::new(None) };
}

pub(super) fn listen(window: HWND, desktop: Option<Surface>) {
    if let Some(desktop) = desktop {
        LIST.store(desktop.list.0 as isize, Ordering::Relaxed);
        VIEW.store(desktop.view.0 as isize, Ordering::Relaxed);
        ROOT.store(desktop.root.0 as isize, Ordering::Relaxed);
        SHELL.store(desktop.shell.0 as isize, Ordering::Relaxed);
        TARGET.store(window.0 as isize, Ordering::Release);
    } else {
        TARGET.store(0, Ordering::Release);
    }
}

fn held(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.0.into()) < 0 }
}

fn ours(window: HWND) -> bool {
    !window.is_invalid()
        && window == unsafe { GetForegroundWindow() }
        && process_of(window) == std::process::id()
}

pub(crate) fn key(key: VIRTUAL_KEY, down: bool) -> bool {
    if !matches!(key, VK_APPS | VK_F10) {
        return false;
    }
    if TAKEN.get() == Some(key) {
        if !down {
            TAKEN.set(None);
        }
        return true;
    }
    let target = TARGET.load(Ordering::Acquire);
    if target == 0
        || !down
        || held(VK_SHIFT) != (key == VK_F10)
        || [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .into_iter()
            .any(held)
    {
        return false;
    }
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // Leave menu keys alone while editing a name or using a native popup.
    if unsafe { GetGUIThreadInfo(0, &mut info) }.is_err()
        || !info.hwndMenuOwner.is_invalid()
        || info.hwndFocus.is_invalid()
        || ![&SHELL, &ROOT, &VIEW, &LIST]
            .iter()
            .any(|handle| handle.load(Ordering::Relaxed) == info.hwndFocus.0 as isize)
    {
        return false;
    }
    if post(HWND(target as *mut _), KEY, POINT::default()) {
        TAKEN.set(Some(key));
        return true;
    }
    false
}

fn post(window: HWND, message: u32, pt: POINT) -> bool {
    unsafe {
        PostMessageW(
            Some(window),
            message,
            WPARAM(pt.x as usize),
            LPARAM(pt.y as isize),
        )
        .is_ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Press {
    Free,
    Held(POINT),
    Returning { from: POINT, up: bool },
}

#[derive(Clone, Copy)]
struct Mouse {
    window: HWND,
    desktop: Surface,
    distance: POINT,
    press: Press,
}

fn dragged(from: POINT, to: POINT, distance: POINT) -> bool {
    from.x.abs_diff(to.x) >= distance.x as u32 || from.y.abs_diff(to.y) >= distance.y as u32
}

impl Press {
    fn take(
        &mut self,
        message: u32,
        pt: POINT,
        distance: POINT,
        here: bool,
        shift: bool,
        mut tell: impl FnMut(u32, POINT),
    ) -> bool {
        let up = message == WM_RBUTTONUP;
        match *self {
            Press::Free if message == WM_RBUTTONDOWN && here && !shift => {
                *self = Press::Held(pt);
                true
            }
            Press::Free => {
                if message == WM_MOUSEMOVE && !here {
                    tell(LEAVE, pt);
                }
                false
            }
            Press::Held(from) => {
                if !here || dragged(from, pt, distance) {
                    *self = Press::Returning { from, up };
                    tell(BACK, pt);
                } else if up {
                    *self = Press::Free;
                    tell(CLICK, from);
                }
                up
            }
            Press::Returning { from, .. } => {
                if up {
                    *self = Press::Returning { from, up: true };
                }
                up
            }
        }
    }
}

unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && matches!(
            w.0 as u32,
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_RBUTTONUP
        )
        && let Some(mut watch) = WATCH.get()
    {
        let event = unsafe { &*(l.0 as *const MSLLHOOKSTRUCT) };
        if event.dwExtraInfo != OWN {
            let message = w.0 as u32;
            if matches!(message, WM_RBUTTONDOWN | WM_LBUTTONDOWN) {
                post(watch.window, INTERRUPT, event.pt);
            }
            let taken = watch.press.take(
                message,
                event.pt,
                watch.distance,
                watch.desktop.at(event.pt),
                message == WM_RBUTTONDOWN && held(VK_SHIFT),
                |what, at| {
                    if what != LEAVE || !ours(unsafe { WindowFromPoint(at) }) {
                        post(watch.window, what, at);
                    }
                },
            );
            WATCH.set(Some(watch));
            if taken {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

pub(super) fn cursor() -> Option<POINT> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }.ok()?;
    Some(pt)
}

/// Return the original down and the motion in a single batch so Explorer starts its own drag.
pub(super) fn give_back() {
    let Some(mut watch) = WATCH.get() else { return };
    let (from, up) = match watch.press {
        Press::Free => return,
        Press::Held(from) => (from, false),
        Press::Returning { from, up } => (from, up),
    };
    if !watch.desktop.at(from) {
        watch.press = Press::Free;
        WATCH.set(Some(watch));
        return;
    }
    // A physical release can be waiting by the time SendInput re-enters the hook.
    watch.press = Press::Returning { from, up };
    WATCH.set(Some(watch));
    let to = cursor().unwrap_or(from);
    unsafe {
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        let input = |pt: POINT, flags| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: absolute(pt.x, left, width),
                    dy: absolute(pt.y, top, height),
                    dwFlags: flags,
                    dwExtraInfo: OWN,
                    ..Default::default()
                },
            },
        };
        let move_to = MOUSEEVENTF_ABSOLUTE
            | MOUSEEVENTF_VIRTUALDESK
            | MOUSEEVENTF_MOVE
            | MOUSEEVENTF_MOVE_NOCOALESCE;
        // Sent buttons are the physical ones, before Windows swaps them for the left hand.
        let (press, release) = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
            (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
        } else {
            (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
        };
        let batch = [
            input(from, move_to),
            input(from, press),
            input(to, move_to),
            input(to, release),
        ];
        let count = if up { 4 } else { 3 };
        let sent = SendInput(&batch[..count], size_of::<INPUT>() as i32);
        let released = WATCH
            .get()
            .is_some_and(|m| matches!(m.press, Press::Returning { up: true, .. }));
        watch.press = Press::Free;
        WATCH.set(Some(watch));
        if released && (2..4).contains(&sent) {
            SendInput(&batch[3..], size_of::<INPUT>() as i32);
        }
    }
}

fn absolute(value: i32, start: i32, length: i32) -> i32 {
    let pixel = i64::from(value) - i64::from(start);
    ((pixel * 65536 + 32768) / i64::from(length.max(1))).clamp(0, 65535) as i32
}

pub(super) struct Hook(HHOOK);

impl Hook {
    pub fn start(window: HWND, desktop: Surface) -> Result<Self> {
        unsafe {
            let program = GetModuleHandleW(None)?;
            let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), Some(program.into()), 0)?;
            let distance = POINT {
                x: GetSystemMetrics(SM_CXDRAG).abs().max(1),
                y: GetSystemMetrics(SM_CYDRAG).abs().max(1),
            };
            WATCH.set(Some(Mouse {
                window,
                desktop,
                distance,
                press: Press::Free,
            }));
            Ok(Self(hook))
        }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        give_back();
        WATCH.set(None);
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// The bar's other raw input client listens only to the keyboard (usage 6).
pub(super) fn raw(window: Option<HWND>) -> Result<()> {
    let device = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 2,
        dwFlags: if window.is_some() {
            RIDEV_INPUTSINK
        } else {
            RIDEV_REMOVE
        },
        hwndTarget: window.unwrap_or_default(),
    };
    unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) }
}

/// A fast mouse may have sent several more packets. Only its current position matters here.
pub(super) fn gather() {
    unsafe {
        if GetQueueStatus(QS_RAWINPUT) >> 16 != 0 {
            let mut room = [RAWINPUT::default(); 32];
            let mut size = size_of_val(&room) as u32;
            GetRawInputBuffer(
                Some(room.as_mut_ptr()),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_desktop_click_opens_the_menu() {
        let from = POINT { x: -3, y: 800 };
        let near = POINT { x: -4, y: 801 };
        let distance = POINT { x: 4, y: 4 };
        for (here, shift, ours) in [
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            let mut press = Press::Free;
            let mut news = Vec::new();
            let mut tell = |what, at| news.push((what, at));
            assert_eq!(
                press.take(WM_RBUTTONDOWN, from, distance, here, shift, &mut tell),
                ours
            );
            assert_eq!(
                press.take(WM_RBUTTONUP, near, distance, true, false, &mut tell),
                ours
            );
            assert_eq!(
                news,
                if ours {
                    vec![(CLICK, from)]
                } else {
                    Vec::new()
                }
            );
            assert_eq!(press, Press::Free);
        }
    }

    #[test]
    fn a_quick_drag_returns_one_down_and_its_already_released_button() {
        let from = POINT { x: -10, y: 100 };
        let to = POINT { x: 10, y: 110 };
        let distance = POINT { x: 4, y: 4 };
        let mut press = Press::Free;
        let mut news = Vec::new();
        let mut tell = |what, at| news.push((what, at));
        assert!(press.take(WM_RBUTTONDOWN, from, distance, true, false, &mut tell));
        assert!(!press.take(WM_MOUSEMOVE, to, distance, true, false, &mut tell));
        assert_eq!(press, Press::Returning { from, up: false });
        assert!(press.take(WM_RBUTTONUP, to, distance, false, false, &mut tell));
        assert_eq!(press, Press::Returning { from, up: true });
        assert_eq!(news, [(BACK, to)]);
    }

    #[test]
    fn the_drag_distance_counts_in_both_directions() {
        let start = POINT { x: -111, y: 33 };
        let distance = POINT { x: 4, y: 5 };
        assert!(!dragged(start, POINT { x: -114, y: 37 }, distance));
        assert!(dragged(start, POINT { x: -115, y: 33 }, distance));
        assert!(dragged(start, POINT { x: -111, y: 38 }, distance));
    }

    #[test]
    fn a_drag_returns_to_the_same_pixel_on_a_left_hand_monitor() {
        for x in [-2560, -2559, -200, -1, 0, 1, 1919] {
            let dx = absolute(x, -2560, 4480);
            assert_eq!(dx * 4480 / 65536 - 2560, x);
        }
    }
}
