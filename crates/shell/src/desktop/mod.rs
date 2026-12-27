//! The sign-in desktop. A normal bar, including --replace-bar, never enters here.
mod browser;
mod icons;
mod immersive;
mod keys;
mod monitor;
mod probe;
mod virtual_keys;
mod watch;
pub(crate) use browser::current;
pub(crate) use keys::open as open_tool;
pub use keys::open_settings;
pub use watch::watch;

use crate::explorer::{explorer, taskbar};
use crate::windows::{Process, process_of};
use crate::workspace::link::Identity;
use probe::note;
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

fn give_room(partial: bool) -> io::Result<bool> {
    let shell = unsafe { GetShellWindow() };
    if shell.is_invalid() && taskbar().is_none() {
        return Ok(true);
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
        || (partial && !unsafe { GetShellWindow() }.is_invalid())
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Explorer's Exit Explorer command. Do not kill a process or close a separate folder server.
    unsafe {
        PostMessageW(Some(bar), WM_USER + 436, WPARAM(0), LPARAM(0))?;
    }
    wait_for(unclaimed)?;
    // The windows can disappear before Explorer releases the old COM servers.
    // A lingering file server must not prevent the desktop itself from opening.
    let exited = unsafe { WaitForSingleObject(process.0, 5_000) } == WAIT_OBJECT_0;
    note(format_args!(
        "Explorer {pid} released windows, exited={exited}"
    ));
    Ok(exited)
}

/// The watcher and a concurrent --leave-shell must not both start Explorer.
struct Restoring(Owned<HANDLE>);

impl Drop for Restoring {
    fn drop(&mut self) {
        let _ = unsafe { ReleaseMutex(*self.0) };
    }
}

pub fn restore() -> io::Result<()> {
    let mutex = unsafe {
        Owned::new(CreateMutexW(
            None,
            false,
            w!("Local\\Tsuta-Win-RestoreDesktop"),
        )?)
    };
    if !matches!(
        unsafe { WaitForSingleObject(*mutex, 45_000) },
        WAIT_OBJECT_0 | WAIT_ABANDONED
    ) {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let _restoring = Restoring(mutex);
    if ENDING.load(Ordering::Acquire)
        || unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
        || explorer_owns_desktop()
    {
        return Ok(());
    }
    let path = explorer().ok_or(io::ErrorKind::NotFound)?;
    for retry in [false, true] {
        if unclaimed() {
            let child = Command::new(&path).spawn()?;
            note(format_args!("starting Explorer {}", child.id()));
        }
        if wait_for(explorer_owns_desktop).is_ok() {
            note("Explorer owns both desktop and tray");
            return Ok(());
        }
        // A tray without Progman cannot be repaired by launching a second
        // Explorer: that just opens a folder. Ask only this user's stranded
        // tray to leave. Never end another shell or a separate folder process.
        if !retry && unsafe { GetShellWindow() }.is_invalid() && taskbar().is_some() {
            note("restarting an incomplete Explorer tray");
            let _ = give_room(true);
        }
    }
    Err(io::ErrorKind::TimedOut.into())
}

/// The single-instance mutex can be released before user32 and COM are
/// finished with the old shell. Wait on the process as well.
pub fn return_to_explorer(stop: impl FnOnce() -> bool) -> io::Result<()> {
    if running() {
        let pid = process_of(unsafe { GetShellWindow() });
        let process = watch::parent(pid).ok();
        let stopped = stop();
        if let Some(process) = process
            && unsafe { WaitForSingleObject(process.0, 15_000) } != WAIT_OBJECT_0
        {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if !stopped && running() {
            return Err(io::ErrorKind::Interrupted.into());
        }
    }
    restore()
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
    start_services: bool,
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
                note("desktop window loop ended unexpectedly");
                let _ = SetEvent(HANDLE(self.quit.as_raw_handle()));
            }
        }
    }
}

impl Session {
    pub fn start(home: &Path, previous: Option<u32>, quit: BorrowedHandle<'_>) -> io::Result<Self> {
        probe::start();
        note(format_args!("starting desktop, recovery={previous:?}"));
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
            start_services: false,
            ready: Vec::new(),
            stop,
            guard,
        };
        let released = give_room(false)?;
        // A recovered desktop must not immediately load the component that
        // may have taken the first one down. No persistent setting is changed.
        session.start_services = previous.is_none()
            && released
            && std::env::var("TSUTA_SHELL_PROBE").as_deref() != Ok("basic");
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
        note("desktop ready");
        Ok(session)
    }

    pub fn ready(&mut self, sign_in: bool) -> io::Result<()> {
        wait_for(|| {
            unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }
                .is_ok_and(|window| process_of(window) == std::process::id())
        })?;
        note("tray ready");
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
        if self.start_services {
            note("starting immersive services");
            self.services = immersive::Services::start().ok();
        } else {
            note("desktop without immersive services");
            trace(w!("Tsuta.Win.Basic"), 1);
        }
        if sign_in {
            crate::system::autorun::start();
        }
        Ok(())
    }

    pub fn stop_services(&mut self) {
        note("bar loop ended");
        self.services.take();
    }

    pub fn leave(mut self) -> io::Result<()> {
        if ENDING.load(Ordering::Acquire) {
            note("session ending");
            self.guard.finish();
            return Ok(());
        }
        if !running() {
            note("lost desktop");
            return Err(io::ErrorKind::Interrupted.into());
        }
        // Explorer must not start while the outgoing process still owns
        // shell COM registrations. Its independent watcher waits for exit.
        note("return requested");
        self.guard.returning();
        self.stop();
        note("desktop stopped");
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
