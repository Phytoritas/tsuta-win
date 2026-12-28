//! The icon beside the clock. It stays while Trellis runs, so a hidden window can come back.

use std::cell::Cell;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

/// Posted to the window when something was done with the icon.
pub const WM_TRAY: u32 = WM_APP + 3;

/// The pictures in the program for a light and for a dark taskbar.
const ON_LIGHT: usize = 2;
const ON_DARK: usize = 3;
const USUAL: usize = 1;

/// The keyboard was used on the icon. Known to the headers of Windows, but not to the crate.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

pub struct Tray {
    window: HWND,
    icon: Cell<HICON>,
    registered: Cell<bool>,
}

/// What was done with the icon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Touch {
    Click,
    /// The menu belongs at this place of the screen.
    Menu(POINT),
}

/// An entry of the menu, or a line between two groups of them.
pub enum Line {
    Entry { id: u32, text: String, checked: bool },
    Between,
}

impl Tray {
    pub fn new(window: HWND) -> Tray {
        Tray { window, icon: Cell::default(), registered: Cell::new(false) }
    }

    /// Puts the icon there or brings it up to date. Returns false when there is no taskbar.
    pub fn show(&self) -> bool {
        let old = self.icon.replace(picture());
        let mut about = self.about(NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
        about.uCallbackMessage = WM_TRAY;
        about.hIcon = self.icon.get();
        write(&mut about.szTip, "Tsuta Trellis");
        about.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let tell = |message| unsafe { Shell_NotifyIconW(message, &about) }.as_bool();
        let modified = tell(NIM_MODIFY);
        let registered = modified || tell(NIM_ADD);
        if registered {
            // Also remove an added icon if negotiating its version failed.
            self.registered.set(true);
        }
        let shown = modified || registered && tell(NIM_SETVERSION);
        if !old.is_invalid() {
            let _ = unsafe { DestroyIcon(old) };
        }
        shown
    }

    pub fn remove(&self) {
        // Sibling windows never registered an icon. Avoid a synchronous round trip to the
        // taskbar both on their close and when the owner is dropped after its WM_CLOSE.
        if self.registered.take() {
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.about(NOTIFY_ICON_DATA_FLAGS(0))) };
        }
    }

    /// Tells about work that ended while the window was out of sight.
    pub fn tell(&self, text: &str) {
        let mut about = self.about(NIF_INFO);
        about.dwInfoFlags = NIIF_NONE | NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
        write(&mut about.szInfoTitle, "Tsuta Trellis");
        write(&mut about.szInfo, text);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &about) };
    }

    /// Reads what the message is about.
    pub fn touch(wparam: WPARAM, lparam: LPARAM) -> Option<Touch> {
        match lparam.0 as u32 & 0xFFFF {
            NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => Some(Touch::Click),
            WM_CONTEXTMENU => {
                let half = |bits: usize| i32::from((wparam.0 >> bits) as i16);
                Some(Touch::Menu(POINT { x: half(0), y: half(16) }))
            }
            _ => None,
        }
    }

    /// Shows the menu and returns what was chosen.
    pub fn ask(&self, at: POINT, lines: &[Line]) -> Option<u32> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            for (index, line) in lines.iter().enumerate() {
                let _ = match line {
                    Line::Between => AppendMenuW(menu, MF_SEPARATOR, 0, None),
                    Line::Entry { id, text, checked } => {
                        // An ampersand would underline the next letter.
                        let text = HSTRING::from(text.replace('&', "&&"));
                        let mark = if *checked { MF_CHECKED } else { MF_UNCHECKED };
                        AppendMenuW(menu, MF_STRING | mark, *id as usize, &text)
                    }
                };
                if index == 0 {
                    let _ = SetMenuDefaultItem(menu, 0, 1);
                }
            }
            // Otherwise the menu would stay open when the user clicks somewhere else.
            let _ = SetForegroundWindow(self.window);
            let how = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
            let chosen = TrackPopupMenuEx(menu, how.0, at.x, at.y, self.window, None).0;
            let _ = PostMessageW(Some(self.window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            u32::try_from(chosen).ok().filter(|chosen| *chosen != 0)
        }
    }

    fn about(&self, parts: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: parts,
            ..Default::default()
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        if !self.icon.get().is_invalid() {
            let _ = unsafe { DestroyIcon(self.icon.get()) };
        }
    }
}

/// Fills one of the fixed places for text and leaves room for the end mark.
fn write(place: &mut [u16], text: &str) {
    let mut most = place.len() - 1;
    let letters: Vec<u16> = text.encode_utf16().collect();
    if letters.len() > most && (0xD800..0xDC00).contains(&letters[most - 1]) {
        most -= 1;
    }
    let count = letters.len().min(most);
    place[..count].copy_from_slice(&letters[..count]);
    place[count] = 0;
}

fn picture() -> HICON {
    let mut light = 0u32;
    let mut size = 4;
    unsafe {
        let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let place = Some((&raw mut light).cast());
        let name = w!("SystemUsesLightTheme");
        let _ = RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, place, Some(&mut size));
        let program = GetModuleHandleW(None).ok().map(|program| HINSTANCE(program.0));
        let side = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem());
        let load = |number: usize| {
            let name = PCWSTR(std::ptr::without_provenance(number));
            LoadImageW(program, name, IMAGE_ICON, side, side, LR_DEFAULTCOLOR).ok().map(|icon| HICON(icon.0))
        };
        load(if light == 1 { ON_LIGHT } else { ON_DARK }).or_else(|| load(USUAL)).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_words_keep_whole_letters() {
        let mut place = [1u16; 6];
        write(&mut place, "가나");
        assert_eq!(place[..3], [0xAC00, 0xB098, 0]);
        write(&mut place, "abcd😀");
        assert_eq!(place, [97, 98, 99, 100, 0, 1]);
    }

    #[test]
    fn the_messages_of_the_icon_are_understood() {
        let word = |low: u32, high: u32| LPARAM((high << 16 | low) as isize);
        assert_eq!(Tray::touch(WPARAM(0), word(NIN_SELECT, 1)), Some(Touch::Click));
        let place = WPARAM((0xFFF6 << 16 | 20) as usize);
        assert_eq!(Tray::touch(place, word(WM_CONTEXTMENU, 1)), Some(Touch::Menu(POINT { x: 20, y: -10 })));
        assert_eq!(Tray::touch(WPARAM(0), word(WM_MOUSEMOVE, 1)), None);
    }
}
