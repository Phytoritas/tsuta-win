//! Windows supplies these locations and user IDs. Neither comes from the command line or environment.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, SW_HIDE, SW_SHOWNORMAL};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR, w};

pub(crate) fn windows() -> io::Result<PathBuf> {
    let mut path = [0; 260];
    let length = unsafe { GetWindowsDirectoryW(Some(&mut path)) } as usize;
    if length == 0 || length >= path.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(OsString::from_wide(&path[..length]).into())
}

pub(crate) fn folder(id: &GUID) -> io::Result<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let text = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(text.into())
    }
}

pub(crate) fn components() -> io::Result<PathBuf> {
    Ok(folder(&FOLDERID_ProgramFiles)?.join(r"Tsuta Win\Components"))
}

pub(crate) fn user() -> io::Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut info = [0u64; 16];
        let mut size = 0;
        let read = GetTokenInformation(token, TokenUser, Some(info.as_mut_ptr().cast()), size_of_val(&info) as u32, &mut size);
        let _ = CloseHandle(token);
        read?;
        sid_text((*info.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

fn sid_text(sid: PSID) -> io::Result<String> {
    unsafe {
        let mut letters = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut letters)?;
        let text = letters.to_string();
        LocalFree(Some(HLOCAL(letters.0.cast())));
        text.map_err(io::Error::other)
    }
}

/// An administrator may type their own credentials at a standard user's UAC prompt.
pub(crate) fn interactive_user() -> io::Result<String> {
    fn property(kind: WTS_INFO_CLASS) -> io::Result<String> {
        unsafe {
            let mut value = PWSTR::null();
            let mut size = 0;
            WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, kind, &mut value, &mut size)?;
            let text = value.to_string();
            WTSFreeMemory(value.0.cast());
            text.map_err(io::Error::other)
        }
    }
    let account = format!("{}\\{}", property(WTSDomainName)?, property(WTSUserName)?);
    let mut buffer = [0u64; 16];
    let mut bytes = size_of_val(&buffer) as u32;
    let mut domain = [0u16; 256];
    let mut length = domain.len() as u32;
    let mut kind = SID_NAME_USE::default();
    let sid = PSID(buffer.as_mut_ptr().cast());
    unsafe {
        LookupAccountNameW(
            None,
            &HSTRING::from(account),
            Some(sid),
            &mut bytes,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut length,
            &mut kind,
        )?;
    }
    sid_text(sid)
}

/// Only the installer is waited on. The caller deciding whether to fall back needs to distinguish Cancel.
pub(crate) fn open(file: &OsStr, args: &OsStr, folder: Option<&Path>, admin: bool, wait: bool) -> io::Result<()> {
    // A replacement started by a keyboard hook has no foreground parent
    // window. Pass the current user gesture to that one tool, never to
    // arbitrary shell targets, background installers or other processes.
    let interactive_tool = !wait && Path::new(file).file_name().is_some_and(|n| n.eq_ignore_ascii_case("tsuta-tools.exe"));
    let (file, args, folder) = (HSTRING::from(file), HSTRING::from(args), folder.map(HSTRING::from));
    let mut call = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | if wait || interactive_tool { SEE_MASK_NOCLOSEPROCESS } else { 0 },
        lpVerb: if admin { w!("runas") } else { PCWSTR::null() },
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        lpDirectory: folder.as_ref().map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
        nShow: if wait { SW_HIDE.0 } else { SW_SHOWNORMAL.0 },
        ..Default::default()
    };
    unsafe {
        // Some callers are already in a different COM apartment.
        let entered = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let started = ShellExecuteExW(&mut call);
        if interactive_tool && !call.hProcess.is_invalid() {
            let pid = GetProcessId(call.hProcess);
            if started.is_ok() && pid != 0 {
                let _ = AllowSetForegroundWindow(pid);
            }
            let _ = CloseHandle(call.hProcess);
        }
        if entered {
            CoUninitialize();
        }
        started?;
        if wait {
            if call.hProcess.is_invalid() {
                return Err(io::Error::other("Windows did not start the installer"));
            }
            let mut code = 1;
            let ended = WaitForSingleObject(call.hProcess, INFINITE);
            let status = GetExitCodeProcess(call.hProcess, &mut code);
            let _ = CloseHandle(call.hProcess);
            status?;
            if ended != WAIT_OBJECT_0 || code != 0 {
                return Err(io::Error::other(format!("Component setup stopped ({code})")));
            }
        }
    }
    Ok(())
}
