//! What can be done with the windows of other programs. None of this waits for the program.

use super::Action;
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Result;

pub(super) fn carry_out(action: Action, window: HWND) -> Result<()> {
    match action {
        Action::Bring => bring(window),
        Action::Minimize => minimize(window),
        Action::Close => command(window, SC_CLOSE),
        Action::Start => Ok(()),
    }
}

/// Windows allows this only shortly after the user did something with one of our own windows.
fn bring(window: HWND) -> Result<()> {
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        // A question of the program stands in front of its window and wants the keyboard.
        let popup = GetLastActivePopup(window);
        let front = if IsWindowVisible(popup).as_bool() {
            popup
        } else {
            window
        };
        let brought = SetForegroundWindow(front).as_bool();
        crate::desktop::trace(windows::core::w!("Tsuta.Win.BringWindow"), front.0 as u32);
        crate::desktop::trace(
            windows::core::w!("Tsuta.Win.BringResult"),
            if brought { 1 } else { 2 },
        );
        match brought {
            true => Ok(()),
            false => Err(E_FAIL.into()),
        }
    }
}

fn minimize(window: HWND) -> Result<()> {
    if unsafe { IsHungAppWindow(window) }.as_bool() {
        return unsafe { ShowWindowAsync(window, SW_FORCEMINIMIZE) }.ok();
    }
    command(window, SC_MINIMIZE)
}

/// The same message the menu of the window sends.
fn command(window: HWND, command: u32) -> Result<()> {
    unsafe {
        PostMessageW(
            Some(window),
            WM_SYSCOMMAND,
            WPARAM(command as usize),
            LPARAM(0),
        )
    }
}
