//! Starts programs and opens files.

use super::Program;
use super::program::wide_path;
use crate::text::wide;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::ERROR_NO_ASSOCIATION;
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, Result, w};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    /// A program by the name Windows has for it, also from the Store.
    App(String),
    /// A program, a file or a folder.
    File(PathBuf),
}

impl Target {
    /// The Start menu index keeps the full parsing name. Activation takes just the ID.
    pub fn app(id: &str) -> Target {
        Target::App(
            id.strip_prefix(r"shell:AppsFolder\")
                .unwrap_or(id)
                .to_owned(),
        )
    }

    /// The key of the windows this program will have.
    pub fn key(&self) -> String {
        match self {
            Target::App(id) => id.clone(),
            Target::File(path) => path.to_string_lossy().to_lowercase(),
        }
    }

    pub fn of(program: &Program) -> Option<Target> {
        // Other programs than those of the Store can only be started by their name when they are in the start
        // menu, so the file is the better choice.
        let packaged = program
            .app_id
            .as_ref()
            .filter(|id| id.contains('!'))
            .cloned()
            .map(Target::App);
        let file = program.path.clone().map(Target::File);
        packaged
            .or(file)
            .or_else(|| program.app_id.clone().map(Target::App))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub target: Target,
    pub arguments: String,
    pub folder: Option<PathBuf>,
}

impl Start {
    pub fn of(program: &Program) -> Option<Self> {
        let mut start = Self::from(Target::of(program)?);
        if let Some(tool) = program.tool() {
            start.arguments = tool.name().into();
        }
        Some(start)
    }
}

impl From<Target> for Start {
    fn from(target: Target) -> Start {
        Start {
            target,
            arguments: String::new(),
            folder: None,
        }
    }
}

/// Waits until Windows has handed the start on, so it belongs on a worker.
pub(crate) fn start_now(start: &Start) -> Result<()> {
    execute(start, false)
}

pub(super) fn elevated(start: &Start) -> Result<()> {
    if !matches!(&start.target, Target::File(path) if path.is_absolute() && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
    {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    execute(start, true)
}

fn manager() -> Result<IApplicationActivationManager> {
    unsafe { CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER) }
}

fn activate(manager: &IApplicationActivationManager, id: &str, arguments: &str) -> Result<()> {
    let (id, arguments) = (wide(id), wide(arguments));
    unsafe { manager.ActivateApplication(PCWSTR(id.as_ptr()), PCWSTR(arguments.as_ptr()), AO_NONE) }
        .map(drop)
}

/// Like start_now, but a refusal by Windows is the answer. ShellExecute would
/// wait for the same app again or call a mere handoff a success.
pub(super) fn start_store_app(start: &Start) -> Result<()> {
    if let Target::App(id) = &start.target
        && id.contains('!')
        && let Ok(manager) = manager()
    {
        let program = std::ffi::OsStr::new(id);
        if tsuta_takeover::redirect_command(
            program,
            &start.arguments,
            start.folder.as_deref(),
            false,
        )? {
            return Ok(());
        }
        return activate(&manager, id, &start.arguments);
    }
    start_now(start)
}

pub(crate) fn execute(start: &Start, admin: bool) -> Result<()> {
    let program = match &start.target {
        Target::App(id) => std::ffi::OsStr::new(id),
        Target::File(path) => path.as_os_str(),
    };
    if tsuta_takeover::redirect_command(program, &start.arguments, start.folder.as_deref(), admin)?
    {
        return Ok(());
    }
    let arguments = wide(&start.arguments);
    let file = match &start.target {
        Target::App(id) if id.contains('!') => {
            match manager().and_then(|manager| activate(&manager, id, &start.arguments)) {
                Ok(_) => return Ok(()),
                // Some shells provide the AppsFolder activation verb before
                // the out-of-process activation manager becomes available.
                Err(_) if crate::desktop::active() => wide(format!("shell:AppsFolder\\{id}")),
                Err(error) => return Err(error),
            }
        }
        Target::App(id) => wide(format!("shell:AppsFolder\\{id}")),
        Target::File(path) => wide_path(path),
    };
    let folder = start.folder.as_ref().map(wide);
    let text = |letters: &Vec<u16>| PCWSTR(letters.as_ptr());
    let mut about = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: if admin { w!("runas") } else { PCWSTR::null() },
        lpFile: text(&file),
        lpParameters: if start.arguments.is_empty() {
            PCWSTR::null()
        } else {
            text(&arguments)
        },
        lpDirectory: folder.as_ref().map_or(PCWSTR::null(), text),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if matches!(&start.target, Target::App(_))
        || matches!(&start.target, Target::File(path) if path.to_str().and_then(|s| s.get(..6)).is_some_and(|prefix| prefix.eq_ignore_ascii_case("shell:")))
    {
        // A shell: URL can be handed off successfully even if no such app exists.
        // Resolve it here so that a missing Start menu entry reports an error.
        unsafe {
            let mut item = std::ptr::null_mut();
            SHParseDisplayName(about.lpFile, None, &mut item, 0, None)?;
            about.lpFile = PCWSTR::null();
            about.lpIDList = item.cast();
            about.fMask |= SEE_MASK_IDLIST;
            let result = ShellExecuteExW(&mut about);
            CoTaskMemFree(Some(item.cast()));
            return result;
        }
    }
    let result = unsafe { ShellExecuteExW(&mut about) };
    if result.is_err() && about.hInstApp.0 as usize == SE_ERR_NOASSOC as usize {
        return Err(ERROR_NO_ASSOCIATION.into());
    }
    result
}

/// Open files with their registered program. Folders and unassociated files
/// belong in the file browser. Both the directory check and opening can block.
pub(super) fn open_file(
    path: PathBuf,
    open: impl FnOnce(&Start) -> Result<()>,
) -> Result<Option<PathBuf>> {
    if path.is_dir() {
        return Ok(Some(path));
    }
    match open(&Start::from(Target::File(path.clone()))) {
        Err(error) if error.code() == ERROR_NO_ASSOCIATION.to_hresult() => Ok(Some(path)),
        other => other.map(|()| None),
    }
}

/// On a COM worker. With no child array, Explorer selects the single
/// fully qualified item in its parent folder, even for a shortcut.
pub fn select_file(path: &Path) -> Result<()> {
    select(path, |item| unsafe {
        if let Some(folder) = path.parent() {
            super::leave_in_explorer(folder);
        }
        SHOpenFolderAndSelectItems(item, None, 0)
    })
}

fn select(path: &Path, show: impl FnOnce(*const Common::ITEMIDLIST) -> Result<()>) -> Result<()> {
    let mut item = std::ptr::null_mut();
    unsafe { SHParseDisplayName(PCWSTR(wide_path(path).as_ptr()), None, &mut item, 0, None)? };
    let result = show(item);
    unsafe { CoTaskMemFree(Some(item.cast())) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_gets_the_file_itself_and_can_refuse_to_show_it() {
        use windows::Win32::Foundation::E_ABORT;
        let _apartment = crate::pump::Apartment::many();
        let folder = crate::store::TestFolder::new("select");
        let file = folder.0.join("하루, two.txt");
        std::fs::write(&file, []).unwrap();
        let mut path = [0; 260];
        let result = select(&file, |item| {
            unsafe { SHGetPathFromIDListW(item, &mut path) }.ok()?;
            Err(E_ABORT.into())
        });
        assert_eq!(result.unwrap_err().code(), E_ABORT);
        // The folder for temporary files can have a short name, which the shell spells out.
        let shown = PathBuf::from(crate::text::until_end(&path));
        assert_eq!(shown.canonicalize().unwrap(), file.canonicalize().unwrap());
    }

    #[test]
    fn programs_are_started_the_way_they_can_be() {
        let path = PathBuf::from(r"C:\Tools\a.exe");
        let of = |id: Option<&str>, path: Option<&PathBuf>| {
            Target::of(&Program::new(path.cloned(), id.map(str::to_owned)))
        };
        assert_eq!(
            of(Some("Maker.App_1!App"), Some(&path)),
            Some(Target::App("Maker.App_1!App".into()))
        );
        assert_eq!(
            of(Some("Tools.A"), Some(&path)),
            Some(Target::File(path.clone()))
        );
        assert_eq!(
            of(Some("Tools.A"), None),
            Some(Target::App("Tools.A".into()))
        );
        assert_eq!(of(None, None), None);
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let missing = Target::File(std::env::temp_dir().join("tsuta-shell-no-such-program.exe"));
        assert!(start_now(&missing.into()).is_err());
    }

    #[test]
    fn indexed_programs_are_resolved_beforehand_and_use_just_one_namespace() {
        for id in ["Microsoft.Windows.Notepad", "Maker.App_1!App"] {
            let app = Target::App(id.into());
            assert_eq!(Target::app(id), app);
            assert_eq!(Target::app(&format!(r"shell:AppsFolder\{id}")), app);
        }
        let _apartment = crate::pump::Apartment::single();
        let missing =
            Target::app(r"shell:AppsFolder\Tsuta.Missing.a775824f-69a1-4652-8f13-e880fb1259bd");
        assert!(start_now(&missing.into()).is_err());
    }

    #[test]
    fn files_use_their_association_and_only_unassociated_files_and_folders_are_revealed() {
        let folder = std::env::temp_dir();
        let path = folder.join("tsuta-example.txt");
        assert_eq!(
            open_file(folder.clone(), |_| panic!("launched a folder")).unwrap(),
            Some(folder)
        );
        let opened = open_file(path.clone(), |start| {
            assert_eq!(start.target, Target::File(path.clone()));
            Ok(())
        });
        assert_eq!(opened.unwrap(), None);
        assert_eq!(
            open_file(path.clone(), |_| Err(ERROR_NO_ASSOCIATION.into())).unwrap(),
            Some(path.clone())
        );
        assert!(
            open_file(path, |_| Err(
                windows::Win32::Foundation::ERROR_ACCESS_DENIED.into()
            ))
            .is_err()
        );
    }
}
