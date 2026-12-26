//! User requests carry the identity of the row that was on screen. Recheck
//! the creation time on the very handle used for the operation.
mod affinity;
use super::sample::filetime;
use crate::frame::tr;
pub(super) use affinity::Affinity;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use tsuta_shell::system::programs::{self, Id};
use windows::Win32::Foundation::{HANDLE, LUID, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Diagnostics::Debug::{MiniDumpNormal, MiniDumpWriteDump};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::*;
use windows::core::{Owned, PWSTR};

pub(super) enum Action {
    Close,
    End,
    Restart,
    Locate,
    Dump(PathBuf),
    Priority(PROCESS_CREATION_FLAGS),
    Efficiency(bool),
    Affinity(Affinity),
}

pub(super) fn unavailable() -> String {
    tr("프로세스가 끝났거나 보호되어 있어요.", "The process has ended or is protected.").into()
}

fn session(pid: u32) -> Option<u32> {
    let mut id = 0;
    unsafe { ProcessIdToSessionId(pid, &mut id) }.ok()?;
    (id != 0).then_some(id)
}

fn logon(process: HANDLE) -> Option<LUID> {
    let mut token = Owned::<HANDLE>::default();
    let mut stats = TOKEN_STATISTICS::default();
    let mut size = 0;
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut *token).ok()?;
        GetTokenInformation(*token, TokenStatistics, Some((&raw mut stats).cast()), size_of_val(&stats) as u32, &mut size)
            .ok()?;
    }
    Some(stats.AuthenticationId)
}

fn target(id: Id, access: PROCESS_ACCESS_RIGHTS) -> Result<Owned<HANDLE>, String> {
    if id.pid <= 4 || id.pid == std::process::id() || id.started == 0 {
        return Err(unavailable());
    }
    let rights = access | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    let process = unsafe { Owned::new(OpenProcess(rights, false, id.pid).map_err(|e| e.to_string())?) };
    let (mut started, mut ended, mut kernel, mut user) = Default::default();
    unsafe { GetProcessTimes(*process, &mut started, &mut ended, &mut kernel, &mut user) }.map_err(|e| e.to_string())?;
    let mut critical = true.into();
    let mut protection = PROCESS_PROTECTION_LEVEL_INFORMATION::default();
    let ours = session(std::process::id()).ok_or_else(unavailable)?;
    let login = logon(unsafe { GetCurrentProcess() }).ok_or_else(unavailable)?;
    if filetime(started) != id.started
        || unsafe { WaitForSingleObject(*process, 0) } != WAIT_TIMEOUT
        || session(id.pid) != Some(ours)
        || unsafe { IsProcessCritical(*process, &mut critical) }.is_err()
        || critical.as_bool()
        || logon(*process) != Some(login)
        || unsafe {
            GetProcessInformation(
                *process,
                ProcessProtectionLevelInfo,
                (&raw mut protection).cast(),
                size_of_val(&protection) as u32,
            )
        }
        .is_err()
        || protection.ProtectionLevel != PROTECTION_LEVEL_NONE
    {
        return Err(unavailable());
    }
    Ok(process)
}

fn path(process: HANDLE) -> Result<PathBuf, String> {
    let mut text = vec![0u16; 32768];
    let mut length = text.len() as u32;
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(text.as_mut_ptr()), &mut length) }
        .map_err(|e| e.to_string())?;
    Ok(OsString::from_wide(&text[..length as usize]).into())
}

fn policy(process: HANDLE) -> Result<PROCESS_POWER_THROTTLING_STATE, String> {
    let mut state = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ..Default::default() };
    unsafe { GetProcessInformation(process, ProcessPowerThrottling, (&raw mut state).cast(), size_of_val(&state) as u32) }
        .map_err(|e| e.to_string())?;
    Ok(state)
}

pub(super) fn efficient(id: Id) -> Result<bool, String> {
    let process = target(id, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let state = policy(*process)?;
    Ok(state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0)
}

pub(super) fn priority(id: Id) -> Result<u32, String> {
    let process = target(id, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let value = unsafe { GetPriorityClass(*process) };
    if value == 0 { Err(unavailable()) } else { Ok(value) }
}

fn set_efficiency(process: HANDLE, enabled: bool) -> Result<(), String> {
    // Keep timer-resolution policy and any priority explicitly chosen by the user.
    let mut state = policy(process)?;
    let speed = PROCESS_POWER_THROTTLING_EXECUTION_SPEED;
    state.ControlMask |= speed;
    if enabled {
        state.StateMask |= speed;
    } else {
        state.StateMask &= !speed;
    }
    unsafe { SetProcessInformation(process, ProcessPowerThrottling, (&raw const state).cast(), size_of_val(&state) as u32) }
        .map_err(|e| e.to_string())
}

fn dump(process: HANDLE, pid: u32, file: &Path) -> Result<(), String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_GENERIC_WRITE, FileDispositionInfo, SetFileInformationByHandle,
    };
    // A diagnostic stack dump only. Do not replace existing files.
    let out = std::fs::OpenOptions::new()
        .write(true)
        .access_mode(FILE_GENERIC_WRITE.0 | DELETE.0)
        .create_new(true)
        .share_mode(0)
        .open(file)
        .map_err(|e| e.to_string())?;
    let handle = HANDLE(out.as_raw_handle());
    let result = unsafe { MiniDumpWriteDump(process, pid, handle, MiniDumpNormal, None, None, None) };
    if let Err(error) = result {
        // Mark this handle for deletion, never reopen a path substituted after close.
        let discard = FILE_DISPOSITION_INFO { DeleteFile: 1 };
        let _ = unsafe {
            SetFileInformationByHandle(handle, FileDispositionInfo, (&raw const discard).cast(), size_of_val(&discard) as u32)
        };
        return Err(error.to_string());
    }
    Ok(())
}

pub(super) fn locate(path: &Path) -> Result<(), String> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().map_err(|e| e.to_string())?;
    let result = tsuta_shell::windows::select_file(path);
    unsafe { CoUninitialize() };
    result.map_err(|e| e.to_string())
}

pub(super) fn apply(id: Id, action: Action) -> Result<(), String> {
    let access = match action {
        Action::Dump(_) => PROCESS_QUERY_INFORMATION | PROCESS_VM_READ,
        Action::Priority(_) | Action::Efficiency(_) | Action::Affinity(_) => PROCESS_SET_INFORMATION | PROCESS_QUERY_INFORMATION,
        _ => PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let process = target(id, access)?;
    match action {
        Action::Close | Action::End => {
            if !programs::close(&[id], matches!(action, Action::End)) {
                return Err(tr(
                    "앱을 닫지 못했어요. 보호된 프로세스이거나 닫을 창이 없어요.",
                    "Could not close the app. It may be protected or have no window.",
                )
                .into());
            }
        }
        Action::Restart => {
            let file = path(*process)?;
            if !file.is_file() || !programs::close(&[id], true) {
                return Err(unavailable());
            }
            if unsafe { WaitForSingleObject(*process, 10000) } != WAIT_OBJECT_0 {
                return Err(tr("앱이 끝나지 않아 다시 열지 않았어요.", "The app did not exit. It was not relaunched.").into());
            }
            // Never replay another process's mutable command line.
            std::process::Command::new(file).spawn().map_err(|e| {
                format!("{} {e}", tr("앱이 끝났지만 다시 열지 못했어요.", "The app exited but could not be reopened."))
            })?;
        }
        Action::Locate => locate(&path(*process)?)?,
        Action::Dump(file) => dump(*process, id.pid, &file)?,
        Action::Priority(priority) => unsafe { SetPriorityClass(*process, priority) }.map_err(|e| e.to_string())?,
        Action::Efficiency(on) => set_efficiency(*process, on)?,
        Action::Affinity(cpus) => cpus.set(*process)?,
    }
    Ok(())
}
