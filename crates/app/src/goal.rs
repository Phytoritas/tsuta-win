//! Where a path leads. A server may take long to answer, so all of this runs on the threads of questions.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface, Result};

#[derive(Debug)]
pub enum Goal {
    Nothing,
    Folder(PathBuf),
    /// Shown in its folder.
    File,
    /// A shortcut to anything but a folder. Windows opens it.
    Program,
}

/// The answer for a path that was typed, opened or handed over.
#[derive(Debug)]
pub struct LookedUp {
    pub path: PathBuf,
    pub goal: Goal,
    /// The pane it was asked for, and what the count of visits was there. None when the path gets a tab of its
    /// own.
    pub visit: Option<(usize, u64)>,
}

pub fn of_path(path: &Path) -> Goal {
    match std::fs::metadata(path) {
        Ok(found) if found.is_dir() => Goal::Folder(path.to_owned()),
        Ok(_) => Goal::File,
        Err(_) => Goal::Nothing,
    }
}

pub fn of_shortcut(link: &Path) -> Goal {
    shortcut_target(link).filter(|target| target.is_dir()).map_or(Goal::Program, Goal::Folder)
}

pub(crate) fn shortcut_target(link: &Path) -> Option<PathBuf> {
    let target = unsafe {
        let entered = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let target = target_of(link);
        if entered {
            CoUninitialize();
        }
        target
    };
    target.ok().filter(|target| target.is_absolute())
}

/// Empty when the target is no place on a drive.
unsafe fn target_of(link: &Path) -> Result<PathBuf> {
    let mut target = vec![0; 32768];
    unsafe {
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        shortcut.cast::<IPersistFile>()?.Load(&HSTRING::from(link), STGM_READ)?;
        shortcut.GetPath(&mut target, std::ptr::null_mut(), 0)?;
    }
    let length = target.iter().position(|letter| *letter == 0).unwrap_or(target.len());
    Ok(OsString::from_wide(&target[..length]).into())
}
