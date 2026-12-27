//! Reopen the nearest existing ancestor when a settings key is created or removed.
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateEventW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Owned, Result};

const CHANGED: u32 = WM_APP + 106;
const PANEL: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\HideDesktopIcons";
const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const POLICY: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies";

struct Key {
    _key: Owned<HKEY>,
    event: Owned<HANDLE>,
    timer: usize,
    root: HKEY,
    path: &'static str,
}

impl Key {
    fn watch(root: HKEY, path: &'static str, timer: usize) -> Result<Self> {
        let mut name = path;
        let mut key = Owned::default();
        unsafe {
            loop {
                let status = RegOpenKeyExW(root, &HSTRING::from(name), None, KEY_NOTIFY, &mut *key);
                if status.is_ok() {
                    break;
                }
                let Some((parent, _)) = name.rsplit_once('\\') else {
                    return Err(status.to_hresult().into());
                };
                name = parent;
            }
            let event = Owned::new(CreateEventW(None, false, false, None)?);
            let mut flags = REG_NOTIFY_CHANGE_NAME;
            if name == path {
                flags |= REG_NOTIFY_CHANGE_LAST_SET;
            }
            RegNotifyChangeKeyValue(
                *key,
                name == path && matches!(name, PANEL | POLICY),
                flags,
                Some(*event),
                true,
            )
            .ok()?;
            Ok(Self {
                _key: key,
                event,
                timer,
                root,
                path,
            })
        }
    }
}

pub(super) struct Changes {
    keys: Vec<Key>,
    handles: Vec<HANDLE>,
    registered: u32,
}

impl Changes {
    pub fn new(window: HWND, stop: HANDLE, refresh: usize, wallpaper: usize) -> Self {
        let keys: Vec<_> = [
            (HKEY_CURRENT_USER, PANEL, refresh),
            (HKEY_LOCAL_MACHINE, PANEL, refresh),
            (HKEY_CURRENT_USER, ADVANCED, refresh),
            (HKEY_CURRENT_USER, POLICY, refresh),
            (HKEY_LOCAL_MACHINE, POLICY, refresh),
            (HKEY_CURRENT_USER, r"Control Panel\Desktop", wallpaper),
            (HKEY_CURRENT_USER, r"Control Panel\Colors", wallpaper),
        ]
        .into_iter()
        .filter_map(|(root, path, timer)| Key::watch(root, path, timer).ok())
        .collect();
        let handles = std::iter::once(stop)
            .chain(keys.iter().map(|key| *key.event))
            .collect();
        let registered = unsafe {
            SHChangeNotifyRegister(
                window,
                SHCNRF_ShellLevel | SHCNRF_NewDelivery,
                SHCNE_ASSOCCHANGED.0 as i32,
                CHANGED,
                1,
                &SHChangeNotifyEntry {
                    fRecursive: true.into(),
                    ..Default::default()
                },
            )
        };
        Self {
            keys,
            handles,
            registered,
        }
    }

    pub fn wait(&mut self, window: HWND) -> bool {
        unsafe {
            loop {
                let wake = MsgWaitForMultipleObjectsEx(
                    Some(&self.handles),
                    u32::MAX,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
                let index = wake.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
                if index == self.handles.len() {
                    return true;
                }
                if index == 0 || index > self.handles.len() {
                    return false;
                }
                let old = &mut self.keys[index - 1];
                SetTimer(Some(window), old.timer, 75, None);
                if let Ok(next) = Key::watch(old.root, old.path, old.timer) {
                    self.handles[index] = *next.event;
                    *old = next;
                } else {
                    self.handles.remove(index);
                    self.keys.remove(index - 1);
                }
            }
        }
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        if self.registered != 0 {
            unsafe {
                let _ = SHChangeNotifyDeregister(self.registered);
            }
        }
    }
}

pub(super) fn changed(message: u32, w: WPARAM, l: LPARAM) -> bool {
    if message != CHANGED {
        return false;
    }
    unsafe {
        let mut items = std::ptr::null_mut();
        let mut event = 0;
        let locked = SHChangeNotification_Lock(
            HANDLE(w.0 as _),
            l.0 as u32,
            Some(&mut items),
            Some(&mut event),
        );
        if !locked.is_invalid() {
            let _ = SHChangeNotification_Unlock(locked);
            return event & SHCNE_ASSOCCHANGED.0 as i32 != 0;
        }
    }
    false
}
