//! The controller must run in the process which owns GetShellWindow. A
//! private STA keeps its COM work and shell hooks off the desktop thread.
use super::probe::note;
use super::virtual_keys::VirtualKeys;
use crate::pump::{Ear, Listener, Pump};
use crate::windows::process_of;
use std::io;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const BUILDER: GUID = GUID::from_u128(0xc71c41f1_ddad_42dc_a8fc_f5bfc61df957);
const IMMERSIVE: GUID = GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
const SHELL_HOOKS: GUID = GUID::from_u128(0x4624bd39_5fc3_44a8_a809_163a836e9031);

#[interface("1c56b3e4-e6ea-4ced-8a74-73b72c6bd435")]
unsafe trait IImmersiveShellBuilder: IUnknown {
    fn controller(&self, result: *mut Option<IImmersiveShellController>) -> HRESULT;
}

#[interface("d6948331-eaf5-4365-86ac-d8d1d03b4600")]
unsafe trait IImmersiveShellController: IUnknown {
    fn start(&self) -> HRESULT;
    fn stop(&self) -> HRESULT;
}

#[interface("914d9b3a-5e53-4e14-bbba-46062acb35a4")]
unsafe trait IImmersiveShellHookService: IUnknown {
    fn unused_register(&self) -> HRESULT;
    fn unused_unregister(&self) -> HRESULT;
    fn post(&self, w: WPARAM, l: LPARAM) -> HRESULT;
}

/// Opaque integers, not pointers. One means success, zero no response.
pub(super) fn report(name: PCWSTR, status: u32) {
    let desktop = unsafe { GetShellWindow() };
    if !desktop.is_invalid() && process_of(desktop) == std::process::id() {
        let _ = unsafe { SetPropW(desktop, name, Some(HANDLE(status as usize as _))) };
    }
}

pub(super) fn record<T>(name: PCWSTR, result: Result<T>) -> Result<T> {
    let status = result.as_ref().err().map_or(1, |e| e.code().0 as u32);
    report(name, status);
    if std::env::var_os("TSUTA_SHELL_PROBE").is_some() {
        // All names here are static, null-terminated property names.
        note(format_args!("{} 0x{status:08X}", unsafe { name.display() }));
    }
    result
}

fn connect() -> Result<IImmersiveShellController> {
    let desktop = unsafe { GetShellWindow() };
    if !super::running() || process_of(desktop) != std::process::id() {
        return Err(E_ACCESSDENIED.into());
    }
    unsafe {
        let builder: IImmersiveShellBuilder = record(
            w!("Tsuta.Win.Builder"),
            CoCreateInstance(&BUILDER, None, CLSCTX_INPROC_SERVER),
        )?;
        let mut controller = None;
        record(
            w!("Tsuta.Win.Controller"),
            builder.controller(&mut controller).ok(),
        )?;
        let controller = controller.ok_or(E_POINTER)?;
        note("calling controller Start");
        record(w!("Tsuta.Win.Start"), controller.start().ok())?;
        Ok(controller)
    }
}

fn provider() -> Result<IServiceProvider> {
    unsafe { CoCreateInstance(&IMMERSIVE, None, CLSCTX_LOCAL_SERVER) }
}

type GetWindow = unsafe extern "system" fn() -> HWND;
type SetWindow = unsafe extern "system" fn(HWND) -> BOOL;

/// Only claim the vacant task manager slot during a real shell session.
/// The task manager program is unrelated to this shell hook destination.
struct Taskman {
    window: HWND,
    get: GetWindow,
    set: SetWindow,
}

impl Taskman {
    fn claim(window: HWND) -> Result<Self> {
        unsafe {
            let user = GetModuleHandleW(w!("user32.dll"))?;
            let get = GetProcAddress(user, s!("GetTaskmanWindow")).ok_or(E_NOTIMPL)?;
            let set = GetProcAddress(user, s!("SetTaskmanWindow")).ok_or(E_NOTIMPL)?;
            let get = std::mem::transmute::<unsafe extern "system" fn() -> isize, GetWindow>(get);
            let set = std::mem::transmute::<unsafe extern "system" fn() -> isize, SetWindow>(set);
            if !get().is_invalid() || !set(window).as_bool() || get() != window {
                return Err(E_ACCESSDENIED.into());
            }
            Ok(Self { window, get, set })
        }
    }
}

impl Drop for Taskman {
    fn drop(&mut self) {
        unsafe {
            if (self.get)() == self.window {
                let _ = (self.set)(HWND::default());
            }
        }
    }
}

pub(super) struct Services {
    window: HWND,
    message: u32,
    keys: Option<VirtualKeys>,
    sink: Option<IImmersiveShellHookService>,
    controller: IImmersiveShellController,
    _taskman: Option<Taskman>,
}

impl Services {
    pub fn start() -> io::Result<Pump<Self>> {
        Pump::start("immersive shell", Ear::Broadcasts, Self::open, |e| {
            note(format_args!(
                "controller failed 0x{:08X}",
                e.code().0 as u32
            ));
            report(w!("Tsuta.Win.Immersive"), e.code().0 as u32)
        })
    }

    fn open(window: HWND) -> Result<Self> {
        note("starting shell hook window");
        let taskman = record(w!("Tsuta.Win.Taskman"), Taskman::claim(window)).ok();
        let message = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
        let controller = connect()?;
        let registered = unsafe { RegisterShellHookWindow(window).ok() };
        let mut keys = None;
        let mut sink = None;
        if let Ok(provider) = record(w!("Tsuta.Win.Provider"), provider()) {
            let hooks = registered.and_then(|_| unsafe { provider.QueryService(&SHELL_HOOKS) });
            sink = record(w!("Tsuta.Win.Hooks"), hooks).ok();
            keys = record(
                w!("Tsuta.Win.DesktopManager"),
                VirtualKeys::register(window, &provider),
            )
            .ok();
        }
        note("controller ready");
        report(w!("Tsuta.Win.Immersive"), 1);
        Ok(Self {
            window,
            message,
            keys,
            sink,
            controller,
            _taskman: taskman,
        })
    }
}

impl Listener for Services {
    fn message(&mut self, _: HWND, message: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        if message == WM_HOTKEY {
            return self.keys.as_ref()?.press(w, l);
        }
        if self.message == 0 || message != self.message {
            return None;
        }
        // Forward only notifications carrying values, never borrowed addresses.
        let code = w.0 as u32 & !HSHELL_HIGHBIT;
        let sink = self.sink.as_ref()?;
        if matches!(
            code,
            HSHELL_WINDOWCREATED
                | HSHELL_WINDOWDESTROYED
                | HSHELL_WINDOWACTIVATED
                | HSHELL_REDRAW
                | HSHELL_WINDOWREPLACED
                | HSHELL_WINDOWREPLACING
                | HSHELL_MONITORCHANGED
                | HSHELL_ACTIVATESHELLWINDOW
                | HSHELL_ENDTASK
                | HSHELL_LANGUAGE
        ) {
            unsafe {
                let _ = sink.post(w, l);
            }
        }
        Some(LRESULT(0))
    }
}

impl Drop for Services {
    fn drop(&mut self) {
        unsafe {
            let _ = DeregisterShellHookWindow(self.window);
            self.keys.take();
            self.sink.take();
            note("calling controller Stop");
            let _ = record(w!("Tsuta.Win.Stop"), self.controller.stop().ok());
        }
    }
}
