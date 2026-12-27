//! Which program a window belongs to.

use crate::text::{taken, wide};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, FILETIME, HANDLE, HWND, STILL_ACTIVE,
};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId};
use windows::core::PWSTR;

/// Windows with the same key belong together.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Program {
    pub key: String,
    pub path: Option<PathBuf>,
    /// The name Windows groups by, when the program or its package has one.
    pub app_id: Option<String>,
}

impl Program {
    pub(super) fn tool(&self) -> Option<tsuta_takeover::Tool> {
        let file = self.path.as_ref()?.file_name()?;
        if !file.eq_ignore_ascii_case("tsuta-tools.exe") {
            return None;
        }
        tsuta_takeover::Tool::from_app_id(self.app_id.as_deref()?)
    }

    pub fn new(path: Option<PathBuf>, app_id: Option<String>) -> Program {
        let place = |path: &PathBuf| path.to_string_lossy().to_lowercase();
        let key = app_id
            .clone()
            .or_else(|| path.as_ref().map(place))
            .unwrap_or_default();
        Program { key, path, app_id }
    }

    /// Reads it from the window and its process, without asking the program.
    pub fn of(window: HWND) -> Program {
        let process = process_of(window);
        let open = Process::open(process);
        let path = open.as_ref().and_then(Process::path);
        let app_id = own_app_id(window).or_else(|| open.as_ref().and_then(Process::app_id));
        let mut program = Program::new(path, app_id);
        if program.key.is_empty() {
            program.key = format!("process {process}");
        }
        program
    }

    /// The file name without its ending, which is good enough until Windows is asked for a better one.
    pub fn short_name(&self) -> String {
        let stem = |path: &PathBuf| {
            path.file_stem()
                .map(|name| name.to_string_lossy().into_owned())
        };
        self.path
            .as_ref()
            .and_then(stem)
            .or_else(|| self.app_id.clone())
            .unwrap_or_default()
    }
}

pub(crate) fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

fn own_app_id(window: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(window).ok()?;
        let value = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        taken(PropVariantToStringAlloc(&value).ok()?).filter(|id| !id.is_empty())
    }
}

/// Whether a window is the Start menu or the search of Windows itself.
pub fn is_start(window: HWND) -> bool {
    let mut class = [0u16; 32];
    let length = unsafe { GetClassNameW(window, &mut class) } as usize;
    if String::from_utf16_lossy(&class[..length]) != "Windows.UI.Core.CoreWindow" {
        return false;
    }
    let path = Process::open(process_of(window)).and_then(|process| process.path());
    path.as_deref()
        .and_then(Path::file_name)
        .is_some_and(|name| {
            ["SearchHost.exe", "StartMenuExperienceHost.exe"]
                .iter()
                .any(|start| name.eq_ignore_ascii_case(start))
        })
}

/// A process that is only looked at.
pub(crate) struct Process(pub HANDLE);

impl Process {
    pub fn open(id: u32) -> Option<Process> {
        if id == 0 {
            return None;
        }
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) }
            .ok()
            .map(Process)
    }

    pub fn path(&self) -> Option<PathBuf> {
        let mut letters = vec![0u16; 1_024];
        let mut length = letters.len() as u32;
        let place = PWSTR(letters.as_mut_ptr());
        unsafe { QueryFullProcessImageNameW(self.0, PROCESS_NAME_WIN32, place, &mut length) }
            .ok()?;
        Some(String::from_utf16_lossy(&letters[..length as usize]).into())
    }

    pub(crate) fn app_id(&self) -> Option<String> {
        let mut letters = [0u16; 256];
        let mut length = letters.len() as u32;
        let place = Some(PWSTR(letters.as_mut_ptr()));
        let known = unsafe { GetApplicationUserModelId(self.0, &mut length, place) };
        (known == ERROR_SUCCESS).then(|| crate::text::until_end(&letters))
    }

    /// Together with the number this names a process for good, because Windows uses numbers again.
    /// None after its end, although it can still be opened while another program holds on to it.
    pub fn started(&self) -> Option<u64> {
        let mut code = 0;
        unsafe { GetExitCodeProcess(self.0, &mut code) }.ok()?;
        if code != STILL_ACTIVE.0 as u32 {
            return None;
        }
        self.times().map(|(started, _, _)| started)
    }

    pub(crate) fn times(&self) -> Option<(u64, u64, u64)> {
        let mut times = [FILETIME::default(); 4];
        let [made, ended, kernel, user] = &mut times;
        unsafe { GetProcessTimes(self.0, made, ended, kernel, user) }.ok()?;
        let [started, ended, kernel, user] =
            times.map(|t| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime));
        Some((started, ended, kernel + user))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Programs without a name of their own are known to Windows by their path, where the usual folders are
/// written as numbers.
pub(crate) fn implicit_app_id(path: &Path) -> String {
    use windows::Win32::UI::Shell::*;
    let folders = [
        FOLDERID_ProgramFilesX64,
        FOLDERID_ProgramFilesX86,
        FOLDERID_System,
        FOLDERID_Windows,
    ];
    for folder in folders {
        let known = unsafe { SHGetKnownFolderPath(&folder, KF_FLAG_DEFAULT, None) };
        let Some(base) = known.ok().and_then(taken) else {
            continue;
        };
        let whole = path.to_string_lossy();
        // The disk and the registry write the same folder with different capitals.
        if let Some((start, rest)) = whole.split_at_checked(base.len())
            && start.eq_ignore_ascii_case(&base)
            && rest.starts_with('\\')
        {
            return format!("{{{folder:?}}}{rest}");
        }
    }
    path.display().to_string()
}

/// The path without the marks that only some functions of Windows understand.
pub(crate) fn wide_path(path: &Path) -> Vec<u16> {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => wide(format!(r"\\{rest}")),
        None => wide(text.strip_prefix(r"\\?\").unwrap_or(&text)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_grouped_by_name_before_path() {
        let path = PathBuf::from(r"C:\Tools\Editor.exe");
        assert_eq!(
            Program::new(Some(path.clone()), None).key,
            r"c:\tools\editor.exe"
        );
        assert_eq!(
            Program::new(Some(path.clone()), Some("Tools.Editor".into())).key,
            "Tools.Editor"
        );
        assert_eq!(Program::new(Some(path), None).short_name(), "Editor");
    }

    #[test]
    fn this_process_is_known() {
        let own = Process::open(std::process::id()).unwrap();
        assert_eq!(own.path().unwrap(), std::env::current_exe().unwrap());
        assert!(own.app_id().is_none());
        assert!(own.started().unwrap() > 0);
        assert!(Process::open(0).is_none());
    }

    #[test]
    fn a_process_that_ended_does_not_count_while_somebody_holds_on_to_it() {
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "exit"])
            .spawn()
            .unwrap();
        child.wait().unwrap();
        assert_eq!(Process::open(child.id()).unwrap().started(), None);
    }

    #[test]
    fn usual_folders_are_written_as_numbers() {
        let id = implicit_app_id(Path::new(r"C:\Windows\System32\notepad.exe"));
        assert_eq!(id, r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\notepad.exe");
        assert_eq!(implicit_app_id(Path::new(r"D:\a\b.exe")), r"D:\a\b.exe");
    }

    #[test]
    fn long_path_marks_are_taken_off() {
        let read = |path: &str| crate::text::until_end(&wide_path(Path::new(path)));
        assert_eq!(read(r"\\?\C:\a"), r"C:\a");
        assert_eq!(read(r"\\?\UNC\server\share"), r"\\server\share");
        assert_eq!(read(r"C:\a"), r"C:\a");
    }
}
