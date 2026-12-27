//! The sign-in desktop. A normal bar, including --replace-bar, never enters here.
mod browser;
mod icons;
mod immersive;
mod keys;
mod monitor;
mod virtual_keys;
mod watch;
pub(crate) use browser::current;
pub(crate) use keys::open as open_tool;
pub use keys::open_settings;
pub use watch::watch;

use crate::explorer::{explorer, taskbar};
use crate::windows::{Process, process_of};
use crate::workspace::link::Identity;
use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Owned, PCWSTR, w};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static ENDING: AtomicBool = AtomicBool::new(false);

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

/// Hosted diagnostics use only handles and status codes, never titles or typed text.
pub(crate) fn trace(name: PCWSTR, value: u32) {
    static PROBE: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("TSUTA_SHELL_PROBE").is_some());
    if active() && *PROBE {
        immersive::report(name, value);
    }
}

#[doc(hidden)]
pub fn switch_probe(
    session: u32,
    origin: Option<crate::WindowId>,
    choice: Option<crate::WindowId>,
) {
    trace(w!("Tsuta.Win.AltSession"), session);
    trace(
        w!("Tsuta.Win.AltOrigin"),
        origin.map_or(0, |id| id.0 as u32),
    );
    trace(
        w!("Tsuta.Win.AltChoice"),
        choice.map_or(0, |id| id.0 as u32),
    );
}

/// Either the bar or Progman can receive WM_ENDSESSION first.
pub fn session_ends() {
    if active() {
        ENDING.store(true, Ordering::Release);
    }
}
pub fn shift() -> bool {
    unsafe { GetAsyncKeyState(VK_SHIFT.0.into()) < 0 }
}
pub fn unclaimed() -> bool {
    unsafe { GetShellWindow() }.is_invalid() && taskbar().is_none()
}

/// Only the process that registered this desktop may replace an existing bar.
pub fn running() -> bool {
    let shell = unsafe { GetShellWindow() };
    !shell.is_invalid() && unsafe { GetPropW(shell, w!("Tsuta.Win.Shell")) }.0 as usize == 1
}

pub fn explorer_owns_desktop() -> bool {
    let shell = unsafe { GetShellWindow() };
    !shell.is_invalid() && taskbar().is_some_and(|bar| process_of(bar) == process_of(shell))
}

fn wait_for(ready: impl Fn() -> bool) -> io::Result<()> {
    let until = Instant::now() + Duration::from_secs(12);
    while !ready() {
        if Instant::now() >= until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

fn give_room() -> io::Result<()> {
    let shell = unsafe { GetShellWindow() };
    if shell.is_invalid() && taskbar().is_none() {
        return Ok(());
    }
    let Some(bar) = taskbar() else {
        return Err(io::ErrorKind::AlreadyExists.into());
    };
    let pid = process_of(bar);
    let own = Identity::own()?;
    let process = Process(unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )?
    });
    if own.user.is_empty()
        || Identity::of(process.0)?.user != own.user
        || (!shell.is_invalid() && pid != process_of(shell))
        || taskbar() != Some(bar)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Explorer's Exit Explorer command. Do not kill a process or close a separate folder server.
    unsafe {
        PostMessageW(Some(bar), WM_USER + 436, WPARAM(0), LPARAM(0))?;
    }
    wait_for(|| unsafe { GetShellWindow().is_invalid() } && taskbar().is_none())
}

pub fn restore() -> io::Result<()> {
    if ENDING.load(Ordering::Acquire)
        || unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
        || explorer_owns_desktop()
    {
        return Ok(());
    }
    if !unsafe { GetShellWindow() }.is_invalid() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let path = explorer().ok_or(io::ErrorKind::NotFound)?;
    Command::new(path).spawn()?;
    wait_for(explorer_owns_desktop)
}

pub fn start_bar() -> io::Result<()> {
    let child = Command::new(std::env::current_exe()?).spawn()?;
    wait_for(|| {
        crate::windows::top_windows().into_iter().any(|window| {
            process_of(window) == child.id() && unsafe { IsWindowVisible(window).as_bool() }
        })
    })
}

pub struct Session {
    desktop: Option<thread::JoinHandle<()>>,
    services: Option<crate::pump::Pump<immersive::Services>>,
    ready: Vec<Owned<HANDLE>>,
    stop: Arc<OwnedHandle>,
    guard: watch::Guard,
}

// The bar normally stops the desktop. If the view itself exits or unwinds,
// wake the bar so the watcher can start a fresh shell, not just a fresh view.
struct Wake {
    stop: Arc<OwnedHandle>,
    quit: OwnedHandle,
}

impl Drop for Wake {
    fn drop(&mut self) {
        unsafe {
            if WaitForSingleObject(HANDLE(self.stop.as_raw_handle()), 0) != WAIT_OBJECT_0 {
                let _ = SetEvent(HANDLE(self.quit.as_raw_handle()));
            }
        }
    }
}

impl Session {
    pub fn start(home: &Path, previous: Option<u32>, quit: BorrowedHandle<'_>) -> io::Result<Self> {
        let guard = watch::Guard::arm(previous).inspect_err(|_| {
            if previous.is_none() {
                let _ = restore();
            }
        })?;
        // The desktop thread can outlive us briefly if a shell extension
        // stalls. Its wait handle must remain valid in that case.
        let stop = Arc::new(unsafe {
            OwnedHandle::from_raw_handle(CreateEventW(None, true, false, None)?.0)
        });
        let mut session = Self {
            desktop: None,
            services: None,
            ready: Vec::new(),
            stop,
            guard,
        };
        give_room()?;
        ACTIVE.store(true, Ordering::Release);
        let (send, receive) = mpsc::sync_channel(1);
        let home = home.to_owned();
        let wake = Wake {
            stop: session.stop.clone(),
            quit: quit.try_clone_to_owned()?,
        };
        session.desktop = Some(
            thread::Builder::new()
                .name("desktop".into())
                .spawn(move || match monitor::Desktop::open(&home) {
                    Ok(mut surface) => {
                        if send.send(Ok(())).is_ok() {
                            surface.run(HANDLE(wake.stop.as_raw_handle()));
                        }
                    }
                    Err(error) => {
                        let _ = send.send(Err(io::Error::from(error)));
                    }
                })?,
        );
        receive
            .recv_timeout(Duration::from_secs(15))
            .map_err(|_| io::ErrorKind::TimedOut)??;
        Ok(session)
    }

    pub fn ready(&mut self, sign_in: bool) -> io::Result<()> {
        wait_for(|| {
            unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }
                .is_ok_and(|window| process_of(window) == std::process::id())
        })?;
        self.services = immersive::Services::start().ok();
        for name in [w!("Local\\ShellReadyEvent"), w!("Local\\ShellStartupEvent")] {
            if let Ok(handle) = unsafe {
                OpenEventW(EVENT_MODIFY_STATE, false, name)
                    .or_else(|_| CreateEventW(None, true, false, name))
            } {
                let event = unsafe { Owned::new(handle) };
                let _ = unsafe { SetEvent(*event) };
                self.ready.push(event);
            }
        }
        if sign_in {
            crate::system::autorun::start();
        }
        Ok(())
    }

    pub fn leave(mut self) -> io::Result<()> {
        if ENDING.load(Ordering::Acquire) {
            self.guard.finish();
            return Ok(());
        }
        if !running() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.guard.returning();
        self.stop();
        restore()?;
        self.guard.finish();
        Ok(())
    }

    fn stop(&mut self) {
        self.services.take();
        if let Some(desktop) = self.desktop.take() {
            let _ = unsafe { SetEvent(HANDLE(self.stop.as_raw_handle())) };
            // A third-party shell extension can stop responding inside the
            // view. The watcher must still get a chance to recover on exit.
            if unsafe { WaitForSingleObject(HANDLE(desktop.as_raw_handle()), 5000) }
                == WAIT_OBJECT_0
            {
                let _ = desktop.join();
            }
        }
        ACTIVE.store(false, Ordering::Release);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}
