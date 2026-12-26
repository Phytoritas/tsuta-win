//! With the splitting of Windows off nobody takes a maximized window down by its title, and no event tells of the
//! press. The timer looks for it, more often while the pointer moves near the top of such a window.

use super::{Engine, REST, drag, hit_test, place, under};
use crate::tidy;
use crate::{WindowId, pixels};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Time between two looks and how much later Windows may be, in milliseconds.
const SELDOM: (u32, u32) = (180, 24);
const OFTEN: (u32, u32) = (30, 8);

#[derive(Default)]
pub(super) struct Pull {
    at: (i32, i32),
    down: bool,
    over: Option<WindowId>,
    /// Where the button went down, until the window has told whether that is its title.
    pressed: Option<(i32, i32)>,
    held: Option<(i32, i32)>,
    often: bool,
}

impl Engine {
    pub(super) fn look_again(&self, often: bool) -> bool {
        let (time, late) = if often { OFTEN } else { SELDOM };
        unsafe { SetCoalescableTimer(Some(self.window), REST, time, None, late) != 0 }
    }

    pub(super) fn pull(&mut self, at: (i32, i32)) {
        let pull = &mut self.pull;
        let before = std::mem::replace(&mut pull.at, at);
        let down = drag::down();
        let first = !std::mem::replace(&mut pull.down, down) && down;
        if !down {
            pull.pressed = None;
            pull.held = None;
        }
        if first || (!down && before != at) {
            pull.over = near_top(if first { before } else { at });
        }
        if first {
            // The last look with the button still up was hardly anywhere else.
            pull.pressed = Some(before);
        }
        if let (Some(window), Some(pressed)) = (pull.over, pull.pressed)
            && let Some(title) = on_title(window, pressed)
        {
            pull.pressed = None;
            pull.held = title.then_some(pressed);
        }
        let often =
            pull.over.is_some() && (before != at || pull.pressed.is_some() || pull.held.is_some());
        if std::mem::replace(&mut pull.often, often) != often {
            self.look_again(often);
        }
        if let (Some(window), Some(held)) = (self.pull.over, self.pull.held) {
            let far = (at.0 - held.0).abs().max((at.1 - held.1).abs());
            if far >= pixels(5, unsafe { GetDpiForWindow(window.handle()) }.max(96)) {
                self.pull.held = None;
                self.grab(window, held);
            }
        }
    }
}

/// The maximized window here, when its title is not far.
fn near_top(at: (i32, i32)) -> Option<WindowId> {
    let (_, window) = under(at);
    let near = unsafe { IsZoomed(window) }.as_bool()
        && at.1
            < tidy::whole_window(window)?.top
                + pixels(220, unsafe { GetDpiForWindow(window) }.max(96));
    near.then(|| window.into())
}

/// Nothing while the window is too busy to answer.
fn on_title(window: WindowId, at: (i32, i32)) -> Option<bool> {
    let (part, whole) = under(at);
    // Tabs and other things that a program lets the user drag take the pointer for themselves.
    let free = || {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let thread = unsafe { GetWindowThreadProcessId(whole, None) };
        unsafe { GetGUIThreadInfo(thread, &mut info) }.is_ok() && info.hwndCapture.is_invalid()
    };
    if whole != window.handle() || !place::resizable(window) || !place::movable(window) {
        return Some(false);
    }
    Some(hit_test(part, at)? == HTCAPTION && free())
}
