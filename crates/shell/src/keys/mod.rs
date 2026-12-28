//! Follows the bar settings and the choices Trellis announces with SHCNE_ASSOCCHANGED.
mod alt;
mod front;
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
use front::Modifier;
pub(crate) use front::capture_allowed;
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
const CAPTURE: u32 = WM_OWN + 4;
const SHOW_TASKS: u32 = WM_OWN + 5;
const CHECK_WIN: u32 = WM_OWN + 6;
const CHECK_ALT: u32 = WM_OWN + 7;
const SETTINGS_RECEIVER: PCWSTR = w!("Tsuta.Win.SettingsReceiver");
static TASKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Both shortcut routes arrive here after foreground activation, off the input hook.
/// Recheck the foreground in case it changed while the request was in the queue.
pub(crate) fn capture_shortcut() {
    if capture_allowed() && !crate::capture::start() {
        crate::desktop::open_tool("ms-screenclip://capture/image?rectangle&user-agent=TsutaWin");
    }
}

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
        // Publish only after the listener is installed and can answer WM_COPYDATA.
        pump.run(|keeper| keeper.publish_settings());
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
            keeper.publish_settings();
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
    fn replaces_bar(&self) -> bool {
        self.mode == Mode::Instead || crate::desktop::active()
    }

    // Trials do not start Keys. When Tsuta owns the desktop, Progman answers instead.
    fn receives_settings(&self) -> bool {
        self.mode == Mode::Instead && !crate::desktop::active()
    }

    fn publish_settings(&self) {
        unsafe {
            if self.receives_settings() {
                let flag = Some(HANDLE(std::ptr::dangling_mut()));
                let _ = SetPropW(self.window, SETTINGS_RECEIVER, flag);
            } else {
                let _ = RemovePropW(self.window, SETTINGS_RECEIVER);
            }
        }
    }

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
        let start = self.replaces_bar();
        let mut take = Take {
            start,
            panels: start && self.panels,
            ..Take::default()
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
            WM_COPYDATA if self.receives_settings() => {
                // Copy the request while Windows still owns the buffer.
                let uri = unsafe { tsuta_takeover::settings::request(l) }?;
                return Some(LRESULT(crate::desktop::offer_settings(&uri) as isize));
            }
            CAPTURE if self.replaces_bar() => capture_shortcut(),
            CHECK_WIN if self.replaces_bar() => Modifier::Win.answer(self.hook.as_ref()?, w.0),
            CHECK_ALT if self.replaces_bar() => Modifier::Alt.answer(self.hook.as_ref()?, w.0),
            SHOW_TASKS => crate::desktop::open_tool("taskmgr.exe"),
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
        let _ = unsafe { RemovePropW(self.window, SETTINGS_RECEIVER) };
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
    // Recognize installations made before Win+E began opening a new window.
    let shortcut = read(e, "").is_some_and(|command| {
        ["--new-window", "--new-tab"]
            .iter()
            .any(|argument| command == format!("\"{program}\" {argument}"))
    }) && read(e, "DelegateExecute").as_deref() == Some("");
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

#[test]
fn win_e_accepts_both_exact_trellis_bindings_only() {
    let program = r"C:\Program Files\Tsuta\tsuta-trellis.exe";
    let enabled = |args: &str, delegate: Option<&str>| {
        choices(program, |path, name| {
            if !path.contains("CLSID") {
                return None;
            }
            match name {
                "" => Some(format!("\"{program}\" {args}")),
                "DelegateExecute" => delegate.map(str::to_owned),
                _ => None,
            }
        })
        .1
    };
    for args in ["--new-window", "--new-tab"] {
        assert!(enabled(args, Some("")));
        assert!(!enabled(args, None));
        assert!(!enabled(args, Some("another handler")));
    }
    for args in ["", "--new-window --tray", "--new-tab-extra", "--new"] {
        assert!(!enabled(args, Some("")));
    }
}
