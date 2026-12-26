//! Deliver a copy only to the window that asked for the panel.
use crate::{WindowId, tidy::is_held, windows::process_of};
use std::{thread::sleep, time::Duration};
use windows::Win32::{
    Foundation::HWND,
    System::DataExchange::{GetClipboardOwner, GetOpenClipboardWindow},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::GetForegroundWindow},
};

/// The window comes to the front in its own time, and others read a changed clipboard at once.
const LOOKS: u32 = 15;
const BETWEEN: Duration = Duration::from_millis(40);

#[derive(Clone, Copy, Debug, Default)]
pub struct Destination {
    window: WindowId,
    process: u32,
}

impl Destination {
    pub fn remember(front: HWND) -> Self {
        Self {
            window: front.into(),
            process: process_of(front),
        }
    }

    pub fn window(self) -> Option<HWND> {
        let window = self.window.handle();
        (self.process != 0
            && self.process != std::process::id()
            && self.process == process_of(window))
        .then_some(window)
    }

    /// Waits a short while until the window can take the keys.
    pub(super) fn ready(self, owner: HWND) -> bool {
        (0..LOOKS).take_while(|_| self.window().is_some()).any(|_| {
            sleep(BETWEEN);
            self.can_take(owner)
        })
    }

    fn can_take(self, owner: HWND) -> bool {
        if is_held(self.window) {
            return false;
        }
        unsafe {
            // A user-held modifier must not turn this into a different shortcut.
            [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_V]
                .into_iter()
                .all(|key| GetAsyncKeyState(key.0.into()) >= 0)
                && GetClipboardOwner().ok() == Some(owner)
                && GetOpenClipboardWindow().is_err()
                && self.window() == Some(GetForegroundWindow())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paste {
    Sent,
    Copied,
    Failed,
}

pub(super) fn deliver(
    write: impl FnOnce() -> bool,
    ready: impl FnOnce() -> bool,
    send: impl FnOnce() -> bool,
) -> Paste {
    if !write() {
        Paste::Failed
    } else if ready() && send() {
        Paste::Sent
    } else {
        Paste::Copied
    }
}

pub(super) fn keys() -> bool {
    let key = |w_vk, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: w_vk,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let keys = [
        key(VK_CONTROL, Default::default()),
        key(VK_V, Default::default()),
        key(VK_V, KEYEVENTF_KEYUP),
        key(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    let size = size_of::<INPUT>() as i32;
    let count = unsafe { SendInput(&keys, size) };
    if (1..4).contains(&count) {
        let release = if count == 2 { 2 } else { 3 };
        unsafe {
            SendInput(&keys[release..], size);
        }
    }
    count == 4
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refused_gone_and_blocked_leave_a_copy() {
        assert_eq!(
            deliver(|| true, || false, || panic!("window gone")),
            Paste::Copied
        );
        assert_eq!(deliver(|| true, || true, || false), Paste::Copied);
        assert_eq!(deliver(|| false, || panic!(), || panic!()), Paste::Failed);
        assert_eq!(deliver(|| true, || true, || true), Paste::Sent);
    }
}
