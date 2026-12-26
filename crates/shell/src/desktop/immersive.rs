//! The per-user Shell setting doesn't run Shell Launcher's CustomShellHost.
//! Keep the optional, version-dependent Windows immersive controller in its
//! own process. A rejected Start or a crash here must not lose the desktop.
use super::watch;
use crate::windows::process_of;
use std::ffi::c_void;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{INFINITE, SetEvent, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub(super) struct Services {
    stop: watch::Event,
    child: Child,
}

impl Services {
    pub fn start() -> io::Result<Self> {
        let pid = std::process::id();
        let stop = watch::create(pid, "immersive-stop")?;
        let child = Command::new(std::env::current_exe()?)
            .arg("--immersive-shell")
            .arg(pid.to_string())
            .spawn()?;
        Ok(Self { stop, child })
    }
}

impl Drop for Services {
    fn drop(&mut self) {
        unsafe {
            let _ = SetEvent(*self.stop);
            WaitForSingleObject(HANDLE(self.child.as_raw_handle()), 2000);
        }
    }
}

const BUILDER: GUID = GUID::from_u128(0xc71c41f1_ddad_42dc_a8fc_f5bfc61df957);
const IMMERSIVE: GUID = GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
const SHELL_HOOKS: GUID = GUID::from_u128(0x4624bd39_5fc3_44a8_a809_163a836e9031);

#[interface("1c56b3e4-e6ea-4ced-8a74-73b72c6bd435")]
unsafe trait IImmersiveShellBuilder: IUnknown {
    fn controller(&self, result: *mut *mut c_void) -> HRESULT;
}

#[repr(C)]
struct ControllerVtable {
    base: IUnknown_Vtbl,
    start: unsafe extern "system" fn(*mut c_void) -> HRESULT,
}

#[interface("914d9b3a-5e53-4e14-bbba-46062acb35a4")]
unsafe trait IImmersiveShellHookService: IUnknown {
    fn unused_register(&self) -> HRESULT;
    fn unused_unregister(&self) -> HRESULT;
    fn post(&self, w: WPARAM, l: LPARAM) -> HRESULT;
}

fn connect() -> Result<IUnknown> {
    // The builder hands out an owned controller, not the published
    // IServiceProvider. Only the first method after IUnknown is needed.
    unsafe {
        let builder: IImmersiveShellBuilder =
            CoCreateInstance(&BUILDER, None, CLSCTX_INPROC_SERVER)?;
        let mut ptr = std::ptr::null_mut();
        builder.controller(&mut ptr).ok()?;
        if ptr.is_null() {
            return Err(E_POINTER.into());
        }
        let controller = IUnknown::from_raw(ptr);
        let methods = ptr.cast::<*const ControllerVtable>().read_unaligned();
        ((*methods).start)(ptr).ok()?;
        Ok(controller)
    }
}

fn hooks() -> Result<IImmersiveShellHookService> {
    unsafe {
        let shell: IServiceProvider = CoCreateInstance(&IMMERSIVE, None, CLSCTX_LOCAL_SERVER)?;
        shell.QueryService(&SHELL_HOOKS)
    }
}

pub fn serve(pid: u32) -> io::Result<()> {
    let parent = watch::parent(pid)?;
    let stop = watch::open(pid, "immersive-stop")?;
    let window = unsafe { GetShellWindow() };
    if process_of(window) != pid || !super::running() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let _apartment = crate::system::clipboard::drag::Apartment::enter()?;
    let controller = connect();
    // Diagnostics on our own Progman. 1 means Start succeeded. Failure
    // HRESULTs are opaque 32-bit values, not pointers.
    let status = controller
        .as_ref()
        .err()
        .map_or(1, |error| error.code().0 as u32);
    unsafe {
        let _ = SetPropW(
            window,
            w!("Tsuta.Win.Immersive"),
            Some(HANDLE(status as usize as _)),
        );
    }
    let _controller = controller?;
    unsafe {
        let relay = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )?;
        let registered = RegisterShellHookWindow(relay).as_bool();
        let message = RegisterWindowMessageW(w!("SHELLHOOK"));
        let sink = registered.then(|| hooks().ok()).flatten();
        let mut msg = MSG::default();
        'serve: while MsgWaitForMultipleObjectsEx(
            Some(&[parent.0, *stop]),
            INFINITE,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        ) == WAIT_EVENT(WAIT_OBJECT_0.0 + 2)
        {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'serve;
                }
                if msg.hwnd == relay && message != 0 && msg.message == message {
                    if let Some(sink) = &sink
                        && matches!(
                            msg.wParam.0 as u32 & !HSHELL_HIGHBIT,
                            HSHELL_WINDOWCREATED
                                | HSHELL_WINDOWDESTROYED
                                | HSHELL_WINDOWACTIVATED
                                | HSHELL_REDRAW
                                | HSHELL_WINDOWREPLACED
                                | HSHELL_WINDOWREPLACING
                                | HSHELL_MONITORCHANGED
                        )
                    {
                        let _ = sink.post(msg.wParam, msg.lParam);
                    }
                } else {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        if registered {
            let _ = DeregisterShellHookWindow(relay);
        }
        let _ = DestroyWindow(relay);
        let _ = RemovePropW(window, w!("Tsuta.Win.Immersive"));
    }
    Ok(())
}
