//! Additional shell chords. The ordinary bar already handles Start, E, R,
//! S, V, A, N, number keys, snap and Alt+Tab.
use crate::windows::{Cloak, Facts, Start, Target, process_of, start_now, top_windows};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use windows::Win32::Foundation::*;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// The desktop and the shortcut service have separate message loops. Both
// post to the same Settings pane. Never run the pane while processing
// WM_COPYDATA, and never retain a mailbox past the life of its owner.
type OpenSettings = dyn Fn(&str) -> bool + Send + Sync;
static SETTINGS: Mutex<Option<Weak<OpenSettings>>> = Mutex::new(None);

pub fn on_settings(open: impl Fn(&str) -> bool + Send + Sync + 'static) -> Arc<OpenSettings> {
    let handle: Arc<OpenSettings> = Arc::new(open);
    *crate::pump::lock(&SETTINGS) = Some(Arc::downgrade(&handle));
    handle
}

pub(crate) fn offer_settings(uri: &str) -> bool {
    let callback = crate::pump::lock(&SETTINGS)
        .as_ref()
        .and_then(Weak::upgrade);
    callback.is_some_and(|accept| accept(uri))
}

const CHORDS: &[(HOT_KEY_MODIFIERS, VIRTUAL_KEY)] = &[
    (MOD_WIN, VK_D),
    (MOD_WIN, VK_M),
    (HOT_KEY_MODIFIERS(MOD_WIN.0 | MOD_SHIFT.0), VK_M),
    (MOD_WIN, VK_P),
    (MOD_WIN, VK_L),
    (HOT_KEY_MODIFIERS(MOD_WIN.0 | MOD_SHIFT.0), VK_S),
    (HOT_KEY_MODIFIERS(0), VK_SNAPSHOT),
    (MOD_WIN, VK_PAUSE),
    (MOD_WIN, VK_K),
];

pub(super) struct Keys {
    hidden: Vec<(HWND, u32)>,
    owner: HWND,
    registered: Vec<i32>,
}

impl Keys {
    pub fn register(owner: HWND) -> Self {
        let mut registered = Vec::new();
        for (index, &(modifiers, key)) in CHORDS.iter().enumerate() {
            let id = index as i32 + 1;
            let result =
                unsafe { RegisterHotKey(Some(owner), id, modifiers | MOD_NOREPEAT, key.0.into()) };
            if result.is_ok() {
                registered.push(id);
            }
        }
        Self {
            hidden: Vec::new(),
            owner,
            registered,
        }
    }

    pub fn perform(&mut self, id: usize) {
        if !self.registered.contains(&(id as i32)) {
            return;
        }
        let Some(&(modifiers, key)) = id.checked_sub(1).and_then(|i| CHORDS.get(i)) else {
            return;
        };
        match key {
            VK_D if !self.hidden.is_empty() => self.restore(),
            VK_M if modifiers.contains(MOD_SHIFT) => self.restore(),
            VK_D | VK_M => self.minimize(),
            VK_PAUSE => settings("ms-settings:about"),
            VK_P => open("DisplaySwitch.exe"),
            VK_K => settings("ms-settings:connectabledevices"),
            VK_L => {
                let _ = unsafe { LockWorkStation() };
            }
            VK_S | VK_SNAPSHOT => crate::keys::capture_shortcut(),
            _ => {}
        }
    }

    fn minimize(&mut self) {
        for window in top_windows() {
            let process = process_of(window);
            if process == std::process::id() || unsafe { IsIconic(window).as_bool() } {
                continue;
            }
            let facts = Facts::read(window, |_| false);
            let style = WINDOW_STYLE(unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32);
            if facts.counts()
                && facts.cloak == Cloak::None
                && style.contains(WS_MINIMIZEBOX)
                && unsafe { ShowWindowAsync(window, SW_SHOWMINNOACTIVE) }.as_bool()
            {
                self.hidden.push((window, process));
            }
        }
        let _ = unsafe { SetForegroundWindow(self.owner) };
    }

    fn restore(&mut self) {
        for (window, process) in self.hidden.drain(..).rev() {
            if process_of(window) == process && unsafe { IsIconic(window).as_bool() } {
                let _ = unsafe { ShowWindowAsync(window, SW_RESTORE) };
            }
        }
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        for id in &self.registered {
            let _ = unsafe { UnregisterHotKey(Some(self.owner), *id) };
        }
    }
}

fn settings(uri: &'static str) {
    if !offer_settings(uri) {
        open(uri);
    }
}

pub(crate) fn open(name: &'static str) {
    let _ = std::thread::Builder::new()
        .name("shell shortcut".into())
        .spawn(move || {
            let _apartment = crate::pump::Apartment::single();
            let path = if name.contains(':') {
                PathBuf::from(name)
            } else {
                let mut directory = [0u16; 260];
                let n = unsafe { GetSystemDirectoryW(Some(&mut directory)) } as usize;
                if n == 0 || n >= directory.len() {
                    return;
                }
                PathBuf::from(String::from_utf16_lossy(&directory[..n])).join(name)
            };
            let _ = start_now(&Start::from(Target::File(path)));
        });
}
