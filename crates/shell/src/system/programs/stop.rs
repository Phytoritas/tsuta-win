use super::Id;
use crate::windows::{Process, process_of, top_windows};
use windows::Win32::Foundation::{LPARAM, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, PostMessageW, WM_CLOSE};

fn reserved(pid: u32, name: &str) -> bool {
    pid <= 4
        || pid == std::process::id()
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "system"
                | "registry"
                | "secure system"
                | "memory compression"
                | "csrss.exe"
                | "wininit.exe"
                | "winlogon.exe"
                | "logonui.exe"
                | "userinit.exe"
                | "smss.exe"
                | "lsass.exe"
                | "lsaiso.exe"
                | "services.exe"
                | "dwm.exe"
                | "fontdrvhost.exe"
                | "svchost.exe"
                | "sihost.exe"
                | "taskhostw.exe"
                | "explorer.exe"
                | "ctfmon.exe"
                | "textinputhost.exe"
                | "conhost.exe"
                | "shellhost.exe"
                | "searchhost.exe"
                | "runtimebroker.exe"
                | "applicationframehost.exe"
                | "shellexperiencehost.exe"
                | "startmenuexperiencehost.exe"
                | "sgrmbroker.exe"
                | "securityhealthservice.exe"
                | "win32k.sys"
                | "tsuta-win.exe"
        )
}

fn session(pid: u32) -> Option<u32> {
    let mut number = 0;
    unsafe { ProcessIdToSessionId(pid, &mut number) }.ok()?;
    (number != 0).then_some(number)
}

pub(super) fn protected(pid: u32, process: &Process, name: &str) -> bool {
    let mut critical = true.into();
    let ours = session(std::process::id());
    reserved(pid, name)
        || ours.is_none()
        || session(pid) != ours
        || unsafe { IsProcessCritical(process.0, &mut critical) }.is_err()
        || critical.as_bool()
}

fn checked(id: Id, force: bool) -> Option<Process> {
    if id.started == 0 || id.pid <= 4 {
        return None;
    }
    let mut access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    if force {
        access |= PROCESS_TERMINATE;
    }
    let process = Process(unsafe { OpenProcess(access, false, id.pid) }.ok()?);
    let path = process.path()?;
    let name = path.file_name()?.to_str()?;
    let (started, _, _) = process.times()?;
    // GetProcessTimes leaves the exit time undefined while the process lives.
    (started == id.started
        && !protected(id.pid, &process, name)
        && unsafe { WaitForSingleObject(process.0, 0) } == WAIT_TIMEOUT)
        .then_some(process)
}

/// Reopen and check the entire selection before acting. Keep the handles until
/// even the last window has been asked, so a PID cannot be reused in the meantime.
pub fn close(ids: &[Id], force: bool) -> bool {
    if ids.is_empty() {
        return false;
    }
    let Some(processes) = ids
        .iter()
        .map(|&id| checked(id, force))
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    if force {
        let mut success = true;
        for process in processes {
            success &= unsafe { TerminateProcess(process.0, 1) }.is_ok();
        }
        success
    } else {
        let mut asked = false;
        let mut success = true;
        for window in top_windows() {
            if unsafe { IsWindowVisible(window) }.as_bool()
                && ids.iter().any(|id| id.pid == process_of(window))
            {
                asked = true;
                success &=
                    unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok();
            }
        }
        asked && success
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keep_the_desktop_and_this_session_alive() {
        for name in [
            "System",
            "csrss.exe",
            "WINLOGON.EXE",
            "explorer.exe",
            "Dwm.exe",
            "lsass.exe",
            "smss.exe",
            "services.exe",
            "svchost.exe",
            "TextInputHost.exe",
            "ApplicationFrameHost.exe",
            "Tsuta-Win.exe",
        ] {
            assert!(reserved(510, name));
        }
        assert!(reserved(std::process::id(), "any.exe"));
        assert!(reserved(4, "other.exe"));
        assert!(!reserved(std::process::id() + 1, "editor.exe"));
    }
}
