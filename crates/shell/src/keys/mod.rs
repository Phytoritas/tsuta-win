//! Follows the bar settings and the choices Trellis announces with SHCNE_ASSOCCHANGED.
mod alt;
mod hook;
mod press;
mod switch;

pub use alt::SwitchKeys;
pub use press::{Shortcut, WinKey};
pub use switch::{Switch, SwitchAction};

use crate::bars::Mode;
use crate::browser::Dialogs;
use crate::explorer::{Explorer, Place, Trellis, cabinet};
use crate::pump::{Ear, Listener, Pump, WM_OWN, WM_SEEN};
use crate::windows::{Windows, trellis_path};
use crate::workspace::link::{Owned, TrellisLink};
use crate::{Event, Service, Sink, Trouble};
use hook::Hook;
pub(crate) use hook::OWN;
pub(crate) use hook::{come_forward, menu_focus};
use press::Take;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const OPEN: u32 = WM_OWN;
const CHANGED: u32 = WM_OWN + 1;
const LEAVE: u32 = WM_OWN + 2;
const OPENED: u32 = WM_OWN + 3;
static TASKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) struct Keys {
    pump: Pump<Keeper>,
    folders: Arc<AtomicIsize>,
}

impl Keys {
    pub fn start(
        home: std::path::PathBuf,
        mode: Mode,
        panels: bool,
        switches: Option<SwitchKeys>,
        link: Option<Arc<Mutex<TrellisLink>>>,
        sink: Sink,
        trouble: Trouble,
    ) -> std::io::Result<Self> {
        let folders = Arc::<AtomicIsize>::default();
        let target = folders.clone();
        let make = move |window| {
            let only = unsafe { CreateMutexW(None, false, w!("Local\\Tsuta Win shortcuts"))? };
            let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            let only = Owned(only);
            if exists {
                return Err(ERROR_ALREADY_EXISTS.to_hresult().into());
            }
            let mut keeper = Keeper {
                window,
                home,
                mode,
                panels,
                switches,
                sink,
                link,
                trellis: None,
                explorer: None,
                dialogs: None,
                folders: target,
                hook: None,
                taskbar: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
                registered: Vec::new(),
                changes: 0,
                _only: only,
            };
            keeper.begin();
            Ok(keeper)
        };
        let pump = Pump::start("folder shortcuts", Ear::Broadcasts, make, trouble)?;
        Ok(Keys { pump, folders })
    }

    pub fn follow(&self, windows: &Windows) {
        let folders = self.folders.clone();
        windows.watch_new(move |id| {
            let target = folders.load(Ordering::Relaxed);
            if target != 0 && cabinet(id.handle()) {
                // The time in the shell's queue counts too.
                let when = WPARAM(unsafe { GetMessageTime() } as u32 as usize);
                let target = HWND(target as *mut _);
                let _ = unsafe { PostMessageW(Some(target), OPENED, when, LPARAM(id.0)) };
            }
        });
    }

    pub fn set_mode(&self, mode: Mode) {
        self.pump.run(move |keeper| {
            keeper.mode = mode;
            keeper.read();
        });
    }

    pub fn set_panels(&self, panels: bool) {
        self.pump.run(move |keeper| {
            keeper.panels = panels;
            keeper.read();
        });
    }
}

struct Keeper {
    window: HWND,
    home: std::path::PathBuf,
    mode: Mode,
    panels: bool,
    switches: Option<SwitchKeys>,
    sink: Sink,
    link: Option<Arc<Mutex<TrellisLink>>>,
    trellis: Option<Trellis>,
    explorer: Option<Explorer>,
    dialogs: Option<Dialogs>,
    folders: Arc<AtomicIsize>,
    hook: Option<Pump<Hook>>,
    taskbar: u32,
    registered: Vec<i32>,
    changes: u32,
    _only: Owned,
}

impl Keeper {
    fn begin(&mut self) {
        if crate::desktop::active() {
            use windows::Win32::UI::Input::KeyboardAndMouse::*;
            for (id, key) in [(1, VK_TAB), (2, VK_X), (3, VK_I)] {
                // TaskbarCreated can be broadcast more than once. Retrying a
                // working registration would give a misleading failure report.
                if self.registered.contains(&id) {
                    continue;
                }
                let result = unsafe {
                    RegisterHotKey(Some(self.window), id, MOD_WIN | MOD_NOREPEAT, key.0.into())
                };
                if result.is_ok() {
                    self.registered.push(id);
                }
                if key == VK_I {
                    crate::desktop::trace(
                        w!("Tsuta.Win.SettingsKey"),
                        result.as_ref().err().map_or(1, |e| e.code().0 as u32),
                    );
                }
            }
        }
        unsafe {
            if self.changes != 0 {
                let _ = SHChangeNotifyDeregister(self.changes);
            }
            self.changes = SHChangeNotifyRegister(
                self.window,
                SHCNRF_ShellLevel | SHCNRF_NewDelivery,
                SHCNE_ASSOCCHANGED.0 as i32,
                CHANGED,
                1,
                &SHChangeNotifyEntry {
                    fRecursive: true.into(),
                    ..Default::default()
                },
            );
        }
        self.explorer = None;
        self.read();
    }

    fn read(&mut self) {
        let tasks = tsuta_takeover::tool_enabled(tsuta_takeover::Tool::Tasks);
        TASKS.store(tasks, Ordering::Release);
        let mut take = Take {
            start: self.mode == Mode::Instead || crate::desktop::active(),
            snap: false,
            panels: (self.mode == Mode::Instead || crate::desktop::active()) && self.panels,
            trellis: false,
            folders: false,
        };
        self.trellis = None;
        if let Some(program) = trellis_path()
            && let Some(name) = program.to_str()
        {
            (take.folders, take.trellis) = choices(name, value);
            take.trellis |= crate::desktop::active();
            if take.folders
                && (self.dialogs.as_ref().is_none_or(|d| d.program != program)
                    || !crate::desktop::active() && !crate::bars::taskbar::watcher_alive())
                && crate::file_window::prepare(&self.home)
            {
                self.dialogs = Dialogs::watch(self.window, program.clone());
            }
            self.trellis = Some(Trellis::new(program, self.link.clone()));
        }
        if !take.folders {
            self.dialogs = None;
            self.folders.store(0, Ordering::Relaxed);
            self.explorer = None;
        } else if self.explorer.is_none() {
            self.folders
                .store(self.window.0 as isize, Ordering::Relaxed);
            self.explorer = Some(Explorer::new(self.window));
        }
        if !take.start && !take.trellis && !take.folders && !tasks {
            self.hook = None;
        } else if let Some(hook) = &self.hook {
            hook.run(move |hook| hook.renew(take));
        } else {
            match Hook::start(
                take,
                self.window.into(),
                self.sink.clone(),
                self.switches.clone(),
            ) {
                Ok(hook) => self.hook = Some(hook),
                Err(error) => (self.sink)(Event::Refused {
                    service: Service::Keys,
                    error: error.into(),
                }),
            }
        }
    }
}

impl Listener for Keeper {
    fn message(&mut self, _: HWND, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match message {
            WM_HOTKEY if w.0 == 1 && crate::desktop::active() => (self.sink)(Event::TaskView),
            WM_HOTKEY if w.0 == 2 && crate::desktop::active() => (self.sink)(Event::SystemMenu),
            // Even with bar shortcuts off, the replacement desktop owns Win+I.
            WM_HOTKEY if w.0 == 3 && crate::desktop::active() => {
                (self.sink)(Event::Shortcut(Shortcut {
                    action: WinKey::Settings,
                    key: windows::Win32::UI::Input::KeyboardAndMouse::VK_I,
                    time: unsafe { GetMessageTime() as u32 },
                }));
            }
            OPEN => {
                self.trellis.as_ref()?.open(&Place::Home);
            }
            LEAVE => self.explorer.as_mut()?.leave_next(),
            CHANGED => unsafe {
                let mut items = std::ptr::null_mut();
                let mut event = 0;
                let locked = SHChangeNotification_Lock(
                    HANDLE(w.0 as *mut _),
                    l.0 as u32,
                    Some(&mut items),
                    Some(&mut event),
                );
                if !locked.is_invalid() {
                    let _ = SHChangeNotification_Unlock(locked);
                    if let Some(dialogs) = &mut self.dialogs {
                        dialogs.associations_changed();
                    }
                    self.read();
                }
            },
            WM_SEEN => {
                let id = crate::WindowId(l.0);
                let event = w.0 as u32;
                if matches!(
                    event,
                    EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_SYSTEM_FOREGROUND
                ) && cabinet(id.handle())
                {
                    self.explorer.as_mut()?.announced(
                        id,
                        unsafe { GetMessageTime() as u32 },
                        self.trellis.as_ref()?,
                    );
                } else if let Some(dialogs) = &mut self.dialogs {
                    dialogs.event(event, id);
                }
            }
            OPENED => self.explorer.as_mut()?.opened(
                crate::WindowId(l.0),
                w.0 as u32,
                self.trellis.as_ref()?,
            ),
            WM_TIMER => self.explorer.as_mut()?.timer(w.0, self.trellis.as_ref()?),
            _ if self.taskbar != 0 && message == self.taskbar => self.begin(),
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
        for id in &self.registered {
            let _ = unsafe { UnregisterHotKey(Some(self.window), *id) };
        }
        self.folders.store(0, Ordering::Relaxed);
        if self.changes != 0 {
            let _ = unsafe { SHChangeNotifyDeregister(self.changes) };
        }
    }
}

/// The two choices can also be changed separately in Trellis.
fn choices(program: &str, read: impl Fn(&str, &str) -> Option<String>) -> (bool, bool) {
    let folders = ["Directory", "Drive"].into_iter().all(|class| {
        let key = format!(r"Software\Classes\{class}\shell");
        let verb = format!(r"{key}\Tsuta.Trellis");
        read(&key, "").as_deref() == Some("Tsuta.Trellis")
            && read(&verb, "").as_deref() == Some("Tsuta Trellis")
            && read(&verb, "MultiSelectModel").as_deref() == Some("Single")
            && read(&format!(r"{verb}\command"), "") == Some(format!("\"{program}\" \"%1\""))
    });
    let e = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command";
    let shortcut = read(e, "") == Some(format!("\"{program}\" --new-tab"))
        && read(e, "DelegateExecute").as_deref() == Some("");
    (folders, shortcut)
}

pub(crate) fn value(key: &str, name: &str) -> Option<String> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let read = |data, size| unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            data,
            Some(size),
        )
        .ok()
    };
    let mut size = 0;
    read(None, &mut size).ok()?;
    if size > 128 * 1024 {
        return None;
    }
    let mut letters = vec![0u16; (size as usize).div_ceil(2)];
    read(Some(letters.as_mut_ptr().cast()), &mut size).ok()?;
    letters.truncate(size as usize / 2);
    String::from_utf16(letters.strip_suffix(&[0])?).ok()
}

#[test]
fn the_switches_belong_to_this_copy_and_work_apart() {
    let program = r"C:\Test\tsuta-trellis.exe";
    for (folders, e) in [(false, false), (false, true), (true, false), (true, true)] {
        let read = |path: &str, name: &str| {
            if path.contains("CLSID") {
                e.then(|| {
                    if name.is_empty() {
                        format!("\"{program}\" --new-tab")
                    } else {
                        String::new()
                    }
                })
            } else {
                folders.then(|| {
                    if path.ends_with("command") {
                        format!("\"{program}\" \"%1\"")
                    } else if name == "MultiSelectModel" {
                        "Single".into()
                    } else if path.ends_with("Tsuta.Trellis") {
                        "Tsuta Trellis".into()
                    } else {
                        "Tsuta.Trellis".into()
                    }
                })
            }
        };
        assert_eq!(choices(program, read), (folders, e));
        assert_eq!(choices(r"D:\Test\tsuta-trellis.exe", read), (false, false));
    }
}
