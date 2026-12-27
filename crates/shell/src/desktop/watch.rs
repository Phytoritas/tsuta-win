//! Arm the watchdog before asking the old desktop to leave. An exit code alone
//! cannot distinguish a sign-out from Task Manager ending a shell process.
use super::probe::{self, note};
use crate::windows::{Process, process_of};
use std::io;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Owned};

pub(super) type Event = Owned<HANDLE>;

fn named(pid: u32, suffix: &str) -> HSTRING {
    HSTRING::from(format!(r"Local\Tsuta-Win-Shell-{pid}-{suffix}"))
}

pub(super) fn create(pid: u32, suffix: &str) -> io::Result<Event> {
    unsafe {
        let event = Owned::new(CreateEventW(None, true, false, &named(pid, suffix))?);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Ok(event)
    }
}

pub(super) fn open(pid: u32, suffix: &str) -> io::Result<Event> {
    unsafe {
        Ok(Owned::new(OpenEventW(
            EVENT_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE,
            false,
            &named(pid, suffix),
        )?))
    }
}

pub(super) struct Guard {
    clean: Event,
    leaving: Event,
}

impl Guard {
    pub fn arm(previous: Option<u32>) -> io::Result<Self> {
        if let Some(pid) = previous {
            return Ok(Self {
                clean: open(pid, "clean")?,
                leaving: open(pid, "leaving")?,
            });
        }
        let pid = std::process::id();
        let ready = create(pid, "ready")?;
        let clean = create(pid, "clean")?;
        let leaving = create(pid, "leaving")?;
        let mut watcher = Command::new(std::env::current_exe()?)
            .arg("--watch-shell")
            .arg(pid.to_string())
            .spawn()?;
        // The child already owns a handle to us by the time we receive this.
        if unsafe { WaitForSingleObject(*ready, 10_000) } != WAIT_OBJECT_0 {
            let _ = unsafe { SetEvent(*clean) };
            let _ = watcher.try_wait();
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Self { clean, leaving })
    }

    pub fn finish(&self) {
        let _ = unsafe { SetEvent(*self.clean) };
    }

    pub fn returning(&self) {
        let _ = unsafe { SetEvent(*self.leaving) };
    }
}

fn fallback(first: &mut Option<Instant>, now: Instant) -> bool {
    first
        .replace(now)
        .is_some_and(|then| now.duration_since(then) <= Duration::from_secs(60))
}

pub(super) fn parent(pid: u32) -> io::Result<Process> {
    use crate::workspace::link::Identity;
    let parent = Process(unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )?
    });
    let myself = std::env::current_exe()?;
    let user = Identity::own()?.user;
    if user.is_empty()
        || Identity::of(parent.0)?.user != user
        || parent
            .path()
            .as_ref()
            .is_none_or(|path| !path.as_os_str().eq_ignore_ascii_case(myself.as_os_str()))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(parent)
}

pub fn watch(pid: u32, home: &Path) -> io::Result<()> {
    probe::start();
    note(format_args!("watching {pid}"));
    let myself = std::env::current_exe()?;
    let parent = parent(pid)?;
    let started = parent.started();
    let clean = open(pid, "clean")?;
    let leaving = open(pid, "leaving")?;
    let ready = open(pid, "ready")?;
    unsafe {
        SetEvent(*ready)?;
        if WaitForSingleObject(parent.0, INFINITE) != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0;
        if GetExitCodeProcess(parent.0, &mut code).is_ok() {
            note(format_args!("shell {pid} exited 0x{code:08X}"));
        }
    }
    if let Some(started) = started {
        crate::file_window::recover(pid, started);
    }
    let mut first = None;
    let mut stopped = pid;
    loop {
        // The desktop never hides an Explorer taskbar, so its watcher
        // is also responsible for returning the borrowed snap setting.
        crate::snap::recover(home, None);
        if unsafe {
            WaitForSingleObject(*clean, 0) == WAIT_OBJECT_0
                || GetSystemMetrics(SM_SHUTTINGDOWN) != 0
        } {
            return Ok(());
        }
        // A dead process can signal before its final window is unregistered.
        // Never confuse that HWND with a replacement desktop. If Windows or
        // the user has already started a different shell, leave it alone.
        let since_exit = Instant::now();
        loop {
            let shell = unsafe { GetShellWindow() };
            if shell.is_invalid() {
                break;
            }
            let owner = process_of(shell);
            if owner != 0 && owner != stopped {
                note(format_args!("desktop already owned by {owner}"));
                return Ok(());
            }
            if since_exit.elapsed() >= Duration::from_secs(1) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // If a stalled extension or taskbar delayed a requested exit, try
        // Explorer now that all windows of the old process are gone.
        let returning = unsafe { WaitForSingleObject(*leaving, 0) == WAIT_OBJECT_0 };
        if returning || fallback(&mut first, Instant::now()) {
            note(format_args!("restoring Explorer, requested={returning}"));
            if super::restore().is_ok() {
                return Ok(());
            }
            // Never leave a blank desktop when Explorer itself failed to
            // initialise. Keep the user on a basic shell until another exit.
            if !unsafe { GetShellWindow() }.is_invalid() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            note("Explorer incomplete, attempting a basic desktop");
            unsafe { ResetEvent(*leaving)? };
        }
        let Ok(mut child) = Command::new(&myself)
            .arg("--shell-recover")
            .arg(pid.to_string())
            .spawn()
        else {
            return super::restore();
        };
        stopped = child.id();
        note(format_args!("started recovered shell {stopped}"));
        let status = child.wait()?;
        note(format_args!("recovered shell exited {:?}", status.code()));
        if status.code() == Some(3) && first.is_some() {
            return super::restore();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_two_consecutive_failures_in_a_minute_give_back_explorer() {
        let now = Instant::now();
        let mut previous = None;
        assert!(!fallback(&mut previous, now));
        assert!(!fallback(&mut previous, now + Duration::from_secs(61)));
        assert!(fallback(&mut previous, now + Duration::from_secs(121)));
    }
}
