use crate::windows::{Process, process_of};
use crate::workspace::link::Identity;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// This runs on the window tracker. Only the class matters there.
pub(crate) fn cabinet(window: HWND) -> bool {
    let mut name = [0u16; 32];
    (unsafe { GetClassNameW(window, &mut name) } == 13)
        && name[..13]
            .iter()
            .copied()
            .eq("CabinetWClass".encode_utf16())
}

fn session(id: u32) -> Option<u32> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(id, &mut session) }.ok()?;
    Some(session)
}

pub(crate) fn explorer() -> Option<PathBuf> {
    let mut directory = [0u16; 260];
    let length = unsafe { GetSystemWindowsDirectoryW(Some(&mut directory)) } as usize;
    if length == 0 || length >= directory.len() {
        return None;
    }
    let directory = String::from_utf16(&directory[..length]).ok()?;
    Some(Path::new(&directory).join("explorer.exe"))
}

/// Several programs can have a Shell_TrayWnd. Only Explorer's owns the work area.
pub(crate) fn taskbars(class: PCWSTR) -> impl Iterator<Item = HWND> {
    let path = explorer();
    let next = move |after| {
        unsafe { FindWindowExW(None, after, class, None) }
            .ok()
            .filter(|window| !window.is_invalid())
    };
    std::iter::successors(next(None), move |&window| next(Some(window))).filter(move |&window| {
        let id = process_of(window);
        id != std::process::id()
            && path.as_ref().is_some_and(|path| {
                Process::open(id)
                    .and_then(|p| p.path())
                    .is_some_and(|file| file.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
            })
    })
}

pub(crate) fn taskbar() -> Option<HWND> {
    taskbars(w!("Shell_TrayWnd")).next()
}

fn top(window: HWND) -> bool {
    cabinet(window)
        && unsafe { GetAncestor(window, GA_ROOT) == window && GetWindow(window, GW_OWNER).is_err() }
}

/// A folder can belong to another Explorer than the taskbar. Never keep the process open.
#[derive(Clone, Copy)]
pub(super) struct Owner {
    id: u32,
    born: u64,
}

impl Owner {
    pub fn of(window: HWND) -> Option<Self> {
        if !top(window) {
            return None;
        }
        let id = process_of(window);
        let process = Process::open(id)?;
        if !process
            .path()?
            .as_os_str()
            .eq_ignore_ascii_case(explorer()?.as_os_str())
            || session(id)? != session(std::process::id())?
        {
            return None;
        }
        let user = Identity::own().ok()?.user;
        if user.is_empty() || Identity::of(process.0).ok()?.user != user {
            return None;
        }
        Some(Self {
            id,
            born: process.started()?,
        })
    }

    pub fn still_owns(&self, window: HWND) -> bool {
        top(window)
            && process_of(window) == self.id
            && Process::open(self.id).and_then(|p| p.started()) == Some(self.born)
    }
}
