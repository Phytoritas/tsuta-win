//! Explorer owns the order. Only the documented desktop shortcuts change it.
mod registry;

use crate::WindowId;
use registry::Changes;
pub use registry::Watch;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::core::{GUID, Result};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Desktop {
    pub id: GUID,
    /// Empty for Windows' numbered, localised default.
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Desktops {
    pub order: Vec<Desktop>,
    /// Zero based. None while Explorer is between two changes.
    pub current: Option<usize>,
}

impl Desktops {
    fn index(&self, id: GUID) -> Option<usize> {
        self.order.iter().position(|entry| entry.id == id)
    }

    pub fn active(&self) -> Option<GUID> {
        Some(self.order.get(self.current?)?.id)
    }

    /// For the visible strip only. A pinned window can have no desktop of its own.
    pub fn counts(&self, windows: &[WindowId]) -> Result<Vec<usize>> {
        let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let manager: Result<IVirtualDesktopManager> =
            unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER) };
        let result = manager.map(|manager| {
            let mut counts = vec![0; self.order.len()];
            for window in windows {
                let id = unsafe { manager.GetWindowDesktopId(window.handle()) };
                if let Some(index) = id.ok().and_then(|id| self.index(id)).or_else(|| {
                    unsafe { manager.IsWindowOnCurrentVirtualDesktop(window.handle()) }
                        .ok()?
                        .as_bool()
                        .then_some(self.current)?
                }) {
                    counts[index] += 1;
                }
            }
            counts
        });
        if entered {
            unsafe { CoUninitialize() };
        }
        result
    }

    fn step(&self, target: GUID) -> Result<Option<VIRTUAL_KEY>> {
        let here = self.current.ok_or(E_FAIL)?;
        let to = self.index(target).ok_or(E_INVALIDARG)?;
        Ok(match here.cmp(&to) {
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Less => Some(VK_RIGHT),
            std::cmp::Ordering::Greater => Some(VK_LEFT),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// One based, as on the keyboard.
    Number(usize),
    Go(GUID),
    Add,
    Close(GUID),
}

/// Run on a worker. Each step waits for Explorer to report where it landed.
pub fn go_to(number: usize) -> Result<()> {
    change(Action::Number(number))
}

pub fn change(action: Action) -> Result<()> {
    static MOVING: Mutex<()> = Mutex::new(());
    let _guard = MOVING.try_lock().map_err(|_| E_FAIL)?;
    if crate::desktop::active() || std::env::var_os("TSUTA_HOME").is_some() {
        return Err(E_FAIL.into());
    }
    let changes = Changes::open()?;
    // Don't release the user's modifiers when this came from a physical Win+Ctrl+digit.
    let start = Instant::now();
    while held() {
        if start.elapsed() > Duration::from_millis(800) {
            return Err(E_FAIL.into());
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let mut desks = changes.read()?;
    let end = Instant::now() + Duration::from_secs(5);
    let to = match action {
        Action::Number(n) => {
            desks
                .order
                .get(n.checked_sub(1).ok_or(E_INVALIDARG)?)
                .ok_or(E_INVALIDARG)?
                .id
        }
        Action::Go(id) => id,
        Action::Add => {
            shortcut(VK_D)?;
            return changes
                .until(end, |now| now.order.len() > desks.order.len())
                .map(drop);
        }
        Action::Close(id) => {
            if desks.active() != Some(id) || desks.order.len() < 2 {
                return Err(E_INVALIDARG.into());
            }
            shortcut(VK_F4)?;
            return changes.until(end, |now| now.index(id).is_none()).map(drop);
        }
    };
    while let Some(key) = desks.step(to)? {
        let before = desks.active();
        if Instant::now() >= end {
            return Err(E_FAIL.into());
        }
        shortcut(key)?;
        desks = changes.until(end, |now| now.current.is_some() && now.active() != before)?;
    }
    Ok(())
}

fn held() -> bool {
    [VK_LWIN, VK_RWIN, VK_CONTROL, VK_MENU, VK_SHIFT]
        .into_iter()
        .any(|key| unsafe { GetAsyncKeyState(key.0.into()) } < 0)
}

fn shortcut(key: VIRTUAL_KEY) -> Result<()> {
    if held() || unsafe { GetAsyncKeyState(key.0.into()) } < 0 {
        return Err(E_FAIL.into());
    }
    let press = |vk, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: flags,
                dwExtraInfo: crate::keys::OWN,
                ..Default::default()
            },
        },
    };
    let down = |vk| press(vk, KEYBD_EVENT_FLAGS::default());
    let up = |vk| press(vk, KEYEVENTF_KEYUP);
    let extended = if matches!(key, VK_LEFT | VK_RIGHT) {
        KEYEVENTF_EXTENDEDKEY
    } else {
        KEYBD_EVENT_FLAGS::default()
    };
    let keys = [
        down(VK_LWIN),
        down(VK_LCONTROL),
        press(key, extended),
        press(key, extended | KEYEVENTF_KEYUP),
        up(VK_LCONTROL),
        up(VK_LWIN),
    ];
    let size = size_of::<INPUT>() as i32;
    let sent = unsafe { SendInput(&keys, size) } as usize;
    if sent != keys.len() {
        if sent > 0 {
            // Release just the keys that went down.
            unsafe { SendInput(&keys[sent.max(keys.len() - sent)..], size) };
        }
        return Err(E_FAIL.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(ids: &[u128], here: usize) -> Desktops {
        let order = ids
            .iter()
            .map(|n| Desktop {
                id: GUID::from_u128(*n),
                name: String::new(),
            })
            .collect();
        Desktops {
            order,
            current: Some(here),
        }
    }

    #[test]
    fn follow_the_destination_even_when_the_order_changes() {
        let target = GUID::from_u128(3);
        let first = order(&[1, 2, 3], 0);
        assert_eq!(first.step(target).unwrap(), Some(VK_RIGHT));
        assert_eq!(order(&[1, 2, 3], 1).step(target).unwrap(), Some(VK_RIGHT));
        assert_eq!(order(&[3, 2, 1], 1).step(target).unwrap(), Some(VK_LEFT));
        assert_eq!(order(&[3, 2, 1], 0).step(target).unwrap(), None);
        assert!(order(&[2, 1], 0).step(target).is_err());
        assert!(
            Desktops {
                current: None,
                ..first
            }
            .step(target)
            .is_err()
        );
    }
}
