//! A repeated shortcut reuses its own tool on this desktop. Serialize only
//! the gap between looking for a frame and publishing its first picture.
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use tsuta_takeover::Tool;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::IsUserAnAdmin;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Owned, PWSTR, w};

pub(super) const REOPEN: u32 = WM_APP + 155;
const MARK: windows::core::PCWSTR = w!("Tsuta.Win.Tool");

fn interactive(info: &STARTUPINFOW) -> bool {
    !info.dwFlags.contains(STARTF_USESHOWWINDOW)
        || matches!(
            SHOW_WINDOW_CMD(info.wShowWindow.into()),
            SW_SHOWNORMAL | SW_SHOWMAXIMIZED | SW_SHOW | SW_SHOWDEFAULT | SW_RESTORE
        )
}

fn reusable(tool: Tool, args: &[OsString]) -> bool {
    // Never consume documents, exports, /m, or a particular device or log.
    tool == Tool::Tasks || (args.is_empty() && matches!(tool, Tool::Registry | Tool::Events | Tool::Devices | Tool::Disks))
}

pub(crate) fn image_path(process: HANDLE) -> Result<PathBuf, String> {
    let mut text = vec![0u16; 32768];
    let mut length = text.len() as u32;
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(text.as_mut_ptr()), &mut length) }
        .map_err(|e| e.to_string())?;
    Ok(OsString::from_wide(&text[..length as usize]).into())
}

fn forward(tag: usize, page: usize) -> bool {
    let Ok(own) = image_path(unsafe { GetCurrentProcess() }) else { return false };
    let mut after = None;
    unsafe {
        while let Ok(hwnd) = FindWindowExW(None, after, w!("TsutaTools"), None) {
            after = Some(hwnd);
            if GetPropW(hwnd, MARK).0 as usize != tag || !IsWindowVisible(hwnd).as_bool() {
                continue;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { continue };
            let process = Owned::new(handle);
            if !image_path(*process).is_ok_and(|path| path.as_os_str().eq_ignore_ascii_case(own.as_os_str())) {
                continue;
            }
            // The shell may have passed permission to this short-lived process.
            // Pass it on only to the verified peer. No focus loop or topmost flag.
            let _ = AllowSetForegroundWindow(pid);
            if PostMessageW(Some(hwnd), REOPEN, WPARAM(page), LPARAM(0)).is_ok() {
                return true;
            }
        }
    }
    false
}

struct Gate(Owned<HANDLE>);

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = unsafe { ReleaseMutex(*self.0) };
    }
}

pub(super) struct Launch {
    activate: bool,
    tag: Option<usize>,
    _gate: Option<Gate>,
}

impl Launch {
    pub fn begin(tool: Tool, args: &[OsString]) -> Option<Self> {
        let mut info = STARTUPINFOW::default();
        unsafe { GetStartupInfoW(&mut info) };
        let activate = interactive(&info);
        if !activate || !reusable(tool, args) {
            return Some(Self { activate, tag: None, _gate: None });
        }
        // Administrative and normal windows must not substitute for each other.
        let tag = usize::from(tool.icon_id()) * 2 + usize::from(unsafe { IsUserAnAdmin() }.as_bool());
        let name = HSTRING::from(format!(r"Local\Tsuta.Win.Tool.Start.{tag}"));
        let gate = if let Ok(handle) = unsafe { CreateMutexW(None, false, &name) } {
            let mutex = unsafe { Owned::new(handle) };
            match unsafe { WaitForSingleObject(*mutex, 4000) } {
                WAIT_OBJECT_0 | WAIT_ABANDONED => Some(Gate(mutex)),
                // The original launch is still preparing its first frame.
                // Do not multiply the load by starting another copy.
                WAIT_TIMEOUT => return None,
                _ => None,
            }
        } else {
            None
        };
        let page = if tool == Tool::Tasks { crate::tasks::page_request(args) } else { 0 };
        (!forward(tag, page)).then_some(Self { activate, tag: Some(tag), _gate: gate })
    }

    pub fn shown(self, hwnd: HWND) {
        unsafe {
            if let Some(tag) = self.tag {
                let _ = SetPropW(hwnd, MARK, Some(HANDLE(tag as _)));
            }
            if self.activate && IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
}

pub(super) fn restore(hwnd: HWND) {
    unsafe {
        if GetPropW(hwnd, MARK).is_invalid() || !IsWindowVisible(hwnd).as_bool() {
            return;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let popup = GetLastActivePopup(hwnd);
        let front = if IsWindowVisible(popup).as_bool() { popup } else { hwnd };
        let _ = SetForegroundWindow(front);
    }
}

pub(super) fn forget(hwnd: HWND) {
    let _ = unsafe { RemovePropW(hwnd, MARK) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_and_background_launches_do_not_request_focus() {
        assert!(interactive(&STARTUPINFOW::default()));
        for show in [SW_HIDE, SW_SHOWNOACTIVATE, SW_SHOWMINIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNA] {
            assert!(!interactive(&STARTUPINFOW {
                dwFlags: STARTF_USESHOWWINDOW,
                wShowWindow: show.0 as u16,
                ..Default::default()
            }));
        }
    }

    #[test]
    fn explicit_invocations_are_not_lost_to_an_existing_window() {
        assert!(reusable(Tool::Tasks, &["/7".into(), "/startup".into()]));
        assert!(reusable(Tool::Devices, &[]));
        for tool in [Tool::Notepad, Tool::Player, Tool::Calculator] {
            assert!(!reusable(tool, &[]));
        }
        for (tool, arg) in
            [(Tool::Registry, "/m"), (Tool::Registry, "/s"), (Tool::Events, "/l:events.evtx"), (Tool::Devices, "/deviceid:one")]
        {
            assert!(!reusable(tool, &[arg.into()]));
        }
    }
}
