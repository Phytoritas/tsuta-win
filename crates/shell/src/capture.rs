//! A rectangle, visible window or monitor, selected in physical desktop pixels.

mod frame;
mod targets;
mod view;

use crate::Rect;
use crate::monitors::TruePixels;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::thread;
use view::View;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::UpdateWindow;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

/// Starts a snip without waiting on the caller. Repeated keys and clicks while one
/// is already open count as handled, including those routed by another shell process.
pub fn start() -> bool {
    launch(Mode::Area)
}

/// Highlights a visible window. Only a completed click copies its on-screen pixels.
pub fn start_window() -> bool {
    launch(Mode::Window)
}

/// Highlights the monitor under the pointer, including its taskbar.
pub fn start_screen() -> bool {
    launch(Mode::Screen)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Area,
    Window,
    Screen,
}

impl Mode {
    fn key(key: WPARAM) -> Option<Self> {
        match VIRTUAL_KEY(key.0 as u16) {
            VK_R => Some(Self::Area),
            VK_W => Some(Self::Window),
            VK_M => Some(Self::Screen),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Switch(Mode),
    Hint,
    Cancel,
}

fn launch(mode: Mode) -> bool {
    let only = match claim(w!(r"Local\Tsuta.Win.Capture")) {
        Ok(Some(only)) => only,
        Ok(None) => return true,
        Err(_) => return false,
    };
    thread::Builder::new()
        .name("capture".into())
        .spawn(move || {
            let _only = only;
            let _pixels = TruePixels::new();
            if let Err(problem) = snip(mode) {
                let message = match problem {
                    Problem::Screen => words(
                        w!("현재 화면을 캡처할 수 없습니다. 다시 시도해 주세요."),
                        w!("This screen couldn't be captured. Please try again."),
                    ),
                    Problem::Clipboard => words(
                        w!("선택한 영역을 클립보드에 복사하지 못했습니다. 다시 시도해 주세요."),
                        w!("Couldn't copy the selection to the clipboard. Please try again."),
                    ),
                };
                unsafe {
                    MessageBoxW(None, message, w!("Tsuta Win"), MB_OK | MB_ICONWARNING);
                }
            }
        })
        .is_ok()
}

// Only the lifetime of the named handle matters. No thread ever waits for its owner.
fn claim(name: PCWSTR) -> Result<Option<OwnedHandle>> {
    unsafe {
        let marker = CreateMutexW(None, false, name)?;
        let busy = GetLastError() == ERROR_ALREADY_EXISTS;
        let marker = OwnedHandle::from_raw_handle(marker.0);
        Ok((!busy).then_some(marker))
    }
}

fn words(ko: PCWSTR, en: PCWSTR) -> PCWSTR {
    if unsafe { GetUserDefaultUILanguage() } & 0x3ff == 0x12 {
        ko
    } else {
        en
    }
}

enum Problem {
    Screen,
    Clipboard,
}

impl From<windows::core::Error> for Problem {
    fn from(_: windows::core::Error) -> Self {
        Self::Screen
    }
}

fn desktop() -> Rect {
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

// GetCursorPos requires this thread's own desktop to be the input desktop.
// Never open or switch to another one, even if Windows has taken over for a prompt.
fn pointer() -> Result<POINT> {
    let mut at = POINT::default();
    unsafe { GetCursorPos(&mut at) }?;
    Ok(at)
}

fn snip(mode: Mode) -> std::result::Result<(), Problem> {
    if !unsafe {
        AreDpiAwarenessContextsEqual(
            GetThreadDpiAwarenessContext(),
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    }
    .as_bool()
    {
        return Err(Problem::Screen);
    }
    // Let a menu that launched the snip finish leaving the composited desktop.
    let _ = unsafe { DwmFlush() };
    let bounds = desktop();
    let Ok(at) = pointer() else {
        // No input desktop here. Do not leave even an error dialog waiting on it.
        return Ok(());
    };
    let view = View::new(bounds, at, mode)?;
    if pointer().is_err() || desktop() != bounds {
        return Ok(());
    }
    let class = Class::new()?;
    let window = class.show(&view, bounds)?;
    if let Some(selection) = window.select()? {
        window.hide();
        if pointer().is_ok() && desktop() == bounds {
            view.frame
                .copy(window.handle, selection)
                .map_err(|_| Problem::Clipboard)?;
        }
    }
    Ok(())
}

const CLASS: PCWSTR = w!("Tsuta.Win.Capture");
struct Class(HINSTANCE);

impl Class {
    fn new() -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_CROSS)?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                return Err(windows::core::Error::from_thread());
            }
            Ok(Self(instance))
        }
    }

    fn show<'a>(&'a self, view: &'a View, area: Rect) -> Result<Window<'a>> {
        unsafe {
            let handle = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS,
                words(w!("화면 캡처"), w!("Screen capture")),
                WS_POPUP,
                area.left,
                area.top,
                area.width(),
                area.height(),
                None,
                None,
                Some(self.0),
                None,
            )?;
            let window = Window { handle, view };
            let data = std::ptr::from_ref(view) as isize;
            SetWindowLongPtrW(handle, GWLP_USERDATA, data);
            if GetWindowLongPtrW(handle, GWLP_USERDATA) != data
                || SetTimer(Some(handle), 1, 50, None) == 0
            {
                return Err(E_FAIL.into());
            }
            SetWindowPos(
                handle,
                Some(HWND_TOPMOST),
                area.left,
                area.top,
                area.width(),
                area.height(),
                SWP_SHOWWINDOW,
            )?;
            let _ = SetForegroundWindow(handle);
            let mut actual = RECT::default();
            GetWindowRect(handle, &mut actual)?;
            if Rect::from(actual) != area {
                return Err(E_FAIL.into());
            }
            UpdateWindow(handle).ok()?;
            Ok(window)
        }
    }
}

impl Drop for Class {
    fn drop(&mut self) {
        let _ = unsafe { UnregisterClassW(CLASS, Some(self.0)) };
    }
}

struct Window<'a> {
    handle: HWND,
    view: &'a View,
}

impl Window<'_> {
    fn detach(&self) {
        unsafe {
            if SetWindowLongPtrW(self.handle, GWLP_USERDATA, 0) != 0 {
                let _ = KillTimer(Some(self.handle), 1);
                if GetCapture() == self.handle {
                    let _ = ReleaseCapture();
                }
            }
        }
    }

    fn hide(&self) {
        self.detach();
        let _ = unsafe { ShowWindow(self.handle, SW_HIDE) };
    }

    fn select(&self) -> Result<Option<Rect>> {
        let mut msg = MSG::default();
        let mut anchor = None;
        // Windows can decline activation until the first click. Esc must still
        // dismiss the overlay, and moving to a different app must not leave it up.
        let front = unsafe { GetForegroundWindow() };
        while !self.view.cancelled.get() {
            let next = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
            if next < 0 {
                return Err(windows::core::Error::from_thread());
            }
            if next == 0 || self.view.cancelled.get() {
                break;
            }
            if msg.hwnd != self.handle {
                unsafe { DispatchMessageW(&msg) };
                continue;
            }
            // MSG.pt is the position at the time of the event, in signed desktop
            // coordinates. Do not sample a later cursor position or unpack 16-bit x/y.
            let mode = self.view.mode.get();
            if msg.message == WM_KEYDOWN
                && anchor.is_none()
                && let Some(chosen) = Mode::key(msg.wParam)
            {
                self.view.change(self.handle, chosen, None, msg.pt);
                continue;
            }
            match msg.message {
                WM_TIMER => unsafe {
                    let now = GetForegroundWindow();
                    if (now != front && now != self.handle)
                        || GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0
                        || pointer().is_err()
                    {
                        break;
                    }
                },
                WM_LBUTTONDOWN if anchor.is_none() => unsafe {
                    match self.view.tool(msg.pt) {
                        Some(Tool::Switch(chosen)) => {
                            self.view.change(self.handle, chosen, None, msg.pt);
                            continue;
                        }
                        Some(Tool::Cancel) => break,
                        Some(Tool::Hint) => continue,
                        None => {}
                    }
                    if mode != Mode::Area
                        && self.view.targets.selected(mode, None, msg.pt).is_none()
                    {
                        continue;
                    }
                    SetCapture(self.handle);
                    if GetCapture() != self.handle || GetForegroundWindow() != self.handle {
                        break;
                    }
                    anchor = Some(msg.pt);
                    self.view.change(self.handle, mode, anchor, msg.pt);
                },
                WM_MOUSEMOVE => {
                    self.view.change(self.handle, mode, anchor, msg.pt);
                }
                WM_LBUTTONUP => {
                    if let Some(from) = anchor {
                        if unsafe {
                            GetCapture() != self.handle || GetForegroundWindow() != self.handle
                        } || self.view.cancelled.get()
                            || (mode != Mode::Area && self.view.tool(msg.pt).is_some())
                        {
                            break;
                        }
                        return Ok(self.view.targets.selected(mode, Some(from), msg.pt));
                    }
                }
                _ => unsafe {
                    DispatchMessageW(&msg);
                },
            }
        }
        if self.view.failed.get() {
            Err(E_FAIL.into())
        } else {
            Ok(None)
        }
    }
}

impl Drop for Window<'_> {
    fn drop(&mut self) {
        self.detach();
        let _ = unsafe { DestroyWindow(self.handle) };
    }
}

fn dismisses(message: u32, wparam: WPARAM) -> bool {
    match message {
        WM_KEYDOWN | WM_SYSKEYDOWN => wparam.0 == VK_ESCAPE.0 as usize,
        WM_ACTIVATE => (wparam.0 & 0xffff) == WA_INACTIVE as usize,
        WM_ACTIVATEAPP => wparam.0 == 0,
        WM_RBUTTONDOWN | WM_KILLFOCUS | WM_CANCELMODE | WM_CAPTURECHANGED | WM_CLOSE
        | WM_DPICHANGED | WM_DISPLAYCHANGE | WM_ENDSESSION | WM_DESTROY => true,
        _ => false,
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Window borrows View until after it clears this slot and destroys the HWND.
    // Only shared references cross callbacks, including reentrant activation messages.
    unsafe {
        let data = GetWindowLongPtrW(window, GWLP_USERDATA) as *const View;
        if let Some(view) = data.as_ref() {
            match message {
                WM_PAINT => {
                    if view.paint(window).is_err() {
                        view.failed.set(true);
                        view.cancelled.set(true);
                    }
                    return LRESULT(0);
                }
                WM_ERASEBKGND => return LRESULT(1),
                _ if dismisses(message, wparam) => {
                    view.cancelled.set(true);
                    if message == WM_DESTROY {
                        PostQuitMessage(0);
                    }
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}

/// Half-open rectangle relative to the frozen frame, including on left and upper monitors.
fn selection(bounds: Rect, from: POINT, to: POINT) -> Option<Rect> {
    let area = Rect {
        left: from.x.min(to.x),
        top: from.y.min(to.y),
        right: from.x.max(to.x),
        bottom: from.y.max(to.y),
    }
    .shared(&bounds);
    (!area.is_empty()).then(|| area.moved(-bounds.left, -bounds.top))
}

#[cfg(test)]
mod tests;
