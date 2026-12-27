//! A process separate from the UI owns the temporary mode. Closing the pipe, losing the UI,
//! or failing to confirm in time all take the same restoration path.

use super::display::Change;
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PeekNamedPipe};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::*;
use windows::core::{Owned, PWSTR, w};

const FLAG: &str = "--display-preview";
const LIMIT_MS: u64 = 15_000;
const MAX_REQUEST: usize = 2048;
const KEEP: u8 = b'K';
const REVERT: u8 = b'R';

fn ticks() -> u64 {
    unsafe { GetTickCount64() }
}

#[derive(Debug)]
pub struct Preview {
    child: Child,
    deadline: u64,
}

impl Preview {
    pub(super) fn start(change: Change) -> io::Result<Self> {
        let bytes = serde_json::to_vec(&change)?;
        if bytes.len() > MAX_REQUEST {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut child = Command::new(std::env::current_exe()?)
            .arg(FLAG)
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        input.write_all(&(bytes.len() as u16).to_le_bytes())?;
        input.write_all(&bytes)?;
        let deadline = u64::from_le_bytes(reply(&mut child)?);
        if !(1..=LIMIT_MS).contains(&deadline.saturating_sub(ticks())) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Self { child, deadline })
    }

    pub fn remaining(&self) -> Duration {
        Duration::from_millis(self.deadline.saturating_sub(ticks()))
    }

    /// Keep this mode for the session only. Windows retains the user's saved defaults.
    pub fn keep(self) -> io::Result<()> {
        if self.remaining().is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.finish(KEEP)
    }

    pub fn revert(self) -> io::Result<()> {
        self.finish(REVERT)
    }

    fn finish(mut self, answer: u8) -> io::Result<()> {
        let sent = self.child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?.write_all(&[answer]);
        // A timed-out guard can already have closed stdin and acknowledged restoration.
        if answer == KEEP {
            sent?;
        }
        if reply::<1>(&mut self.child)? != [answer] {
            return Err(io::Error::other("Display preview was not confirmed"));
        }
        Ok(())
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        // EOF cancels immediately, without blocking the UI or killing the guard.
        self.child.stdin.take();
    }
}

fn reply<const N: usize>(child: &mut Child) -> io::Result<[u8; N]> {
    let output = child.stdout.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
    let end = ticks() + 8_000;
    loop {
        let mut available = 0;
        unsafe { PeekNamedPipe(HANDLE(output.as_raw_handle()), None, 0, None, Some(&mut available), None) }?;
        if available as usize >= N {
            let mut bytes = [0; N];
            output.read_exact(&mut bytes)?;
            return Ok(bytes);
        }
        if ticks() >= end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn parent() -> Option<u32> {
    let processes = unsafe { Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?) };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    unsafe { Process32FirstW(*processes, &mut entry) }.ok()?;
    while entry.th32ProcessID != std::process::id() {
        unsafe { Process32NextW(*processes, &mut entry) }.ok()?;
    }
    Some(entry.th32ParentProcessID)
}

fn image(process: HANDLE) -> Option<Vec<u16>> {
    let mut path = vec![0u16; 32768];
    let mut length = path.len() as u32;
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length) }.ok()?;
    path.truncate(length as usize);
    Some(path)
}

fn trusted_parent() -> Option<()> {
    let pid = parent()?;
    let process = unsafe { Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?) };
    if image(*process)? != image(unsafe { GetCurrentProcess() })? {
        return None;
    }
    // Both inherited pipes must have been opened by that same running instance.
    for handle in [io::stdin().as_raw_handle(), io::stdout().as_raw_handle()] {
        let mut owner = 0;
        unsafe { GetNamedPipeServerProcessId(HANDLE(handle), &mut owner) }
            .or_else(|_| unsafe { GetNamedPipeClientProcessId(HANDLE(handle), &mut owner) })
            .ok()?;
        if owner != pid {
            return None;
        }
    }
    Some(())
}

fn request(mut input: impl Read) -> io::Result<Change> {
    let mut size = [0; 2];
    input.read_exact(&mut size)?;
    let length = u16::from_le_bytes(size) as usize;
    if !(1..=MAX_REQUEST).contains(&length) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut payload = vec![0; length];
    input.read_exact(&mut payload)?;
    Ok(serde_json::from_slice(&payload)?)
}

fn send(message: &[u8]) -> io::Result<()> {
    let mut output = io::stdout().lock();
    output.write_all(message)?;
    output.flush()
}

fn confirmed(rx: &mpsc::Receiver<u8>, deadline: u64) -> bool {
    let left = Duration::from_millis(deadline.saturating_sub(ticks()));
    !left.is_zero() && rx.recv_timeout(left) == Ok(KEEP) && ticks() < deadline
}

fn watch() -> io::Result<()> {
    let change = request(io::stdin().lock())?;
    let exclusive = unsafe { Owned::new(CreateMutexW(None, false, w!(r"Local\Tsuta.Win.DisplayPreview"))?) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().spawn(move || {
        let mut answer = [0];
        if io::stdin().read_exact(&mut answer).is_ok() {
            let _ = tx.send(answer[0]);
        }
    })?;
    let kept = change.preview(|| {
        let deadline = ticks() + LIMIT_MS;
        send(&deadline.to_le_bytes()).is_ok() && confirmed(&rx, deadline)
    })?;
    drop(exclusive);
    send(&[if kept { KEEP } else { REVERT }])
}

/// Handle the private worker before any shell startup. Malformed requests never launch another shell.
pub fn serve_preview() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|arg| arg != FLAG) {
        return args.any(|arg| arg == FLAG);
    }
    if args.next().is_none() && trusted_parent().is_some() {
        let _ = watch();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untrusted_or_truncated_requests_stop_before_device_access() {
        assert!(request(&[0u8; 2][..]).is_err());
        assert!(request(&[255u8; 2][..]).is_err());
        assert!(request(&[4, 0, b'{', b'}'][..]).is_err());
        assert!(request(&[2, 0, b'{', b'}'][..]).is_err());
    }

    #[test]
    fn only_a_timely_keep_counts() {
        let (tx, rx) = mpsc::channel();
        tx.send(REVERT).unwrap();
        assert!(!confirmed(&rx, ticks() + LIMIT_MS));
        tx.send(KEEP).unwrap();
        assert!(confirmed(&rx, ticks() + LIMIT_MS));
        tx.send(KEEP).unwrap();
        assert!(!confirmed(&rx, ticks()));
        let (tx, rx) = mpsc::channel();
        drop(tx);
        assert!(!confirmed(&rx, ticks() + LIMIT_MS));
    }

    #[test]
    fn the_same_executable_must_own_both_pipes() {
        const PROBE: &str = "TSUTA_TEST_DISPLAY_PIPES";
        if let Ok(expected) = std::env::var(PROBE) {
            assert_eq!(trusted_parent().is_some(), expected == "yes");
            send(b"checked pipe ownership").unwrap();
            return;
        }
        // Exercise only the pipe handshake with the test harness, never the shell or a real display.
        for valid in [true, false] {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "pc::preview::tests::the_same_executable_must_own_both_pipes"])
                .env(PROBE, if valid { "yes" } else { "no" })
                .creation_flags(CREATE_NO_WINDOW.0)
                .stdin(if valid { Stdio::piped() } else { Stdio::null() })
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let _input = child.stdin.take();
            let result = child.wait_with_output().unwrap();
            assert!(result.status.success() && String::from_utf8_lossy(&result.stdout).contains("checked pipe ownership"));
        }
    }
}
