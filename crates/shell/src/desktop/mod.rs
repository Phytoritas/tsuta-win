//! The sign-in desktop. A normal bar, including --replace-bar, never enters here.
mod browser;
mod changes;
mod defaults;
mod drag;
mod icons;
mod keys;
mod minimized;
mod monitor;
mod opening;
mod pins;
mod probe;
mod trail;
mod visibility;
mod wallpaper;
mod watch;
pub(crate) use browser::current;
pub(crate) use defaults::Watch as DefaultBrowser;
pub use defaults::whale_defaults;
pub(crate) use icons::explorer_view;
pub use keys::on_settings;
pub(crate) use keys::{offer_settings, open as open_tool};
pub(crate) use opening::tray_opened;
use opening::{Opening, root_opened};
pub use wallpaper::set_scene;
pub use watch::watch;

use crate::explorer::{explorer, taskbar};
use crate::windows::{Process, process_of};
use crate::workspace::link::Identity;
pub(crate) use probe::note;
use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Owned, PCWSTR, w};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static ENDING: AtomicBool = AtomicBool::new(false);

pub fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub fn wallpaper_changed() {
    notify(wallpaper::CHANGED);
}

pub(crate) fn work_changed() {
    notify(monitor::WORK_CHANGED);
}

fn notify(message: u32) {
    if active() && running() {
        unsafe {
            let _ = PostMessageW(Some(GetShellWindow()), message, WPARAM(0), LPARAM(0));
        }
    }
}

/// Hosted diagnostics use only handles and status codes, never titles or typed text.
pub(crate) fn trace(name: PCWSTR, value: u32) {
    static PROBE: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("TSUTA_SHELL_PROBE").is_some());
    if active() && *PROBE {
        let desktop = unsafe { GetShellWindow() };
        if !desktop.is_invalid() && process_of(desktop) == std::process::id() {
            let _ = unsafe { SetPropW(desktop, name, Some(HANDLE(value as usize as _))) };
        }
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

/// The first visible bar is separate from shell ownership and tray readiness.
#[doc(hidden)]
pub fn bar_painted() {
    trace(w!("Tsuta.Win.BarPainted"), 1);
    note("bar painted");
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

// Explorer publishes its taskbar before the XAML controls have finished
// starting. An immediate exit during that work can tear down Taskbar.View
// mid-initialization. Only sample a newly launched Explorer, never a normal
// sign-in or an established desktop. Keep the old desktop usable throughout.
fn settle_new_explorer(process: &Process) {
    let Some((started, _, mut cpu)) = process.times() else {
        return;
    };
    let now = unsafe { GetSystemTimeAsFileTime() };
    let now = u64::from(now.dwHighDateTime) << 32 | u64::from(now.dwLowDateTime);
    if now.saturating_sub(started) >= 10 * 10_000_000 {
        return;
    }
    let begin = Instant::now();
    let mut quiet = begin;
    while begin.elapsed() < Duration::from_secs(3) && quiet.elapsed() < Duration::from_millis(400) {
        if unsafe { WaitForSingleObject(process.0, 100) } != WAIT_TIMEOUT {
            return;
        }
        let Some((_, _, used)) = process.times() else {
            return;
        };
        if used != cpu {
            cpu = used;
            quiet = Instant::now();
        }
    }
    note(format_args!(
        "Explorer startup settled after {:?}",
        begin.elapsed()
    ));
}

fn give_room(partial: bool) -> io::Result<()> {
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
    if !partial {
        settle_new_explorer(&process);
    }
    // Recheck both HWNDs and their owners after any startup wait.
    let current = unsafe { GetShellWindow() };
    if own.user.is_empty()
        || Identity::of(process.0)?.user != own.user
        || (!current.is_invalid() && pid != process_of(current))
        || pid != process_of(bar)
        || taskbar() != Some(bar)
        || (partial && !current.is_invalid())
        || unsafe { WaitForSingleObject(process.0, 0) } != WAIT_TIMEOUT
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
    Ok(())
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
    // Windows can already be restarting Explorer after the old shell
    // exits. A second invocation then opens an unwanted folder window.
    let grace = Instant::now();
    while unclaimed() && grace.elapsed() < Duration::from_millis(400) {
        thread::sleep(Duration::from_millis(25));
    }
    if ENDING.load(Ordering::Acquire) || unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 } {
        return Ok(());
    }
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

pub fn start_bar() -> io::Result<std::process::Child> {
    let child = Command::new(std::env::current_exe()?).spawn()?;
    wait_for(|| {
        crate::windows::top_windows().into_iter().any(|window| {
            process_of(window) == child.id() && unsafe { IsWindowVisible(window).as_bool() }
        })
    })?;
    Ok(child)
}

pub struct Session {
    desktop: Option<thread::JoinHandle<()>>,
    pins: Option<thread::JoinHandle<()>>,
    opening: Option<Arc<Opening>>,
    ready: Vec<OwnedHandle>,
    stop: Arc<OwnedHandle>,
    guard: watch::Guard,
}

// The bar normally stops the desktop. If the view itself exits or unwinds,
// wake the bar so the watcher can start a fresh shell, not just a fresh view.
struct Wake {
    stop: Arc<OwnedHandle>,
    quit: OwnedHandle,
    opening: std::sync::Weak<Opening>,
}

impl Drop for Wake {
    fn drop(&mut self) {
        unsafe {
            if WaitForSingleObject(HANDLE(self.stop.as_raw_handle()), 0) != WAIT_OBJECT_0 {
                note("desktop window loop ended unexpectedly");
                if let Some(opening) = self.opening.upgrade() {
                    opening.interrupted();
                }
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
            pins: None,
            opening: None,
            ready: Vec::new(),
            stop,
            guard,
        };
        if previous.is_none() && explorer_owns_desktop() {
            icons::Layout::take_over(home);
        }
        give_room(false)?;
        ACTIVE.store(true, Ordering::Release);
        let opening = Opening::begin()?;
        let home = home.to_owned();
        let wake = Wake {
            stop: session.stop.clone(),
            quit: quit.try_clone_to_owned()?,
            opening: Arc::downgrade(&opening),
        };
        session.desktop = Some(
            thread::Builder::new()
                .name("desktop".into())
                .spawn(move || match monitor::Desktop::open(&home) {
                    Ok(mut surface) => {
                        note("desktop ready");
                        if let Some(opening) = wake.opening.upgrade() {
                            opening.desktop(Ok(()));
                            drop(opening);
                            surface.run(HANDLE(wake.stop.as_raw_handle()));
                        }
                    }
                    Err(error) => {
                        if let Some(opening) = wake.opening.upgrade() {
                            opening.desktop(Err(io::Error::from(error)));
                        }
                    }
                })?,
        );
        // The bar may rely on GetShellWindow, but not on icon enumeration.
        opening.wait_for_root()?;
        session.opening = Some(opening);
        session.pins = pins::start(session.stop.clone()).ok();
        Ok(session)
    }

    pub fn ready(&mut self, sign_in: bool) -> io::Result<()> {
        self.ready_while(sign_in, opening::wait).map(|_| ())
    }

    /// Keep servicing the bar while DefView and the tray finish. A quit before
    /// both are ready must not run the user's sign-in programs.
    pub fn ready_while(
        &mut self,
        sign_in: bool,
        turn: impl FnMut(Instant, BorrowedHandle<'_>) -> io::Result<bool>,
    ) -> io::Result<bool> {
        let Some(opening) = &self.opening else {
            return Ok(true);
        };
        let Some(events) = opening.finish(move || Self::announce(sign_in), turn)? else {
            return Ok(false);
        };
        self.ready = events;
        self.opening = None;
        Ok(true)
    }

    fn announce(sign_in: bool) -> io::Result<Vec<OwnedHandle>> {
        let own = |window| process_of(window) == std::process::id();
        if ENDING.load(Ordering::Acquire)
            || !own(unsafe { GetShellWindow() })
            || !unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.is_ok_and(own)
        {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut events = Vec::with_capacity(2);
        work_changed();
        for name in [w!("Local\\ShellReadyEvent"), w!("Local\\ShellStartupEvent")] {
            if let Ok(handle) = unsafe {
                OpenEventW(EVENT_MODIFY_STATE, false, name)
                    .or_else(|_| CreateEventW(None, true, false, name))
            } {
                let event = unsafe { OwnedHandle::from_raw_handle(handle.0) };
                let _ = unsafe { SetEvent(handle) };
                events.push(event);
            }
        }
        trace(w!("Tsuta.Win.Ready"), 1);
        note("shell ready");
        if sign_in {
            crate::system::autorun::start();
        }
        Ok(events)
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
        let _ = unsafe { SetEvent(HANDLE(self.stop.as_raw_handle())) };
        if let Some(desktop) = self.desktop.take() {
            // A third-party shell extension can stop responding inside the
            // view. The watcher must still get a chance to recover on exit.
            if unsafe { WaitForSingleObject(HANDLE(desktop.as_raw_handle()), 5000) }
                == WAIT_OBJECT_0
            {
                let _ = desktop.join();
            }
        }
        if let Some(pins) = self.pins.take()
            && unsafe { WaitForSingleObject(HANDLE(pins.as_raw_handle()), 2000) } == WAIT_OBJECT_0
        {
            let _ = pins.join();
        }
        ACTIVE.store(false, Ordering::Release);
        set_scene(None);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}
