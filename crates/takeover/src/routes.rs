//! Launches from our own UI only. An unrelated executable with the same leaf name is never a substitute.

use super::windows::{folder, open, windows};
use super::{Part, Tool, machine};
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{ERROR_CANCELLED, HLOCAL, LocalFree};
use windows::Win32::UI::Shell::{
    ASSOCF_NONE, ASSOCSTR_APPID, AssocQueryStringW, CommandLineToArgvW, FOLDERID_LocalAppData, FOLDERID_ProgramFiles,
    FOLDERID_ProgramFilesX86,
};
use windows::core::{HSTRING, PWSTR};

impl Tool {
    /// The target of a command without arguments, before checking the user's switches.
    pub fn for_program(program: &OsStr) -> Option<Self> {
        identify(program, &[])
    }

    fn program(self) -> io::Result<PathBuf> {
        let system = windows()?.join("System32");
        Ok(match self {
            Self::Notepad => system.join("notepad.exe"),
            Self::Registry => windows()?.join("regedit.exe"),
            Self::Tasks => system.join("taskmgr.exe"),
            Self::Calculator => system.join("calc.exe"),
            Self::Events => system.join("eventvwr.msc"),
            Self::Devices => system.join("devmgmt.msc"),
            Self::Disks => system.join("diskmgmt.msc"),
            Self::Player => player()?,
        })
    }
}

fn player() -> io::Result<PathBuf> {
    for id in [FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86] {
        let file = folder(&id)?.join(r"Windows Media Player\wmplayer.exe");
        if file.is_file() {
            return Ok(file);
        }
    }
    Ok("mswindowsmusic:".into())
}

fn system_file(path: &Path, name: &str) -> bool {
    let Some(parent) = path.parent().filter(|value| !value.as_os_str().is_empty()) else { return true };
    let is = |known: &Path| parent.as_os_str().eq_ignore_ascii_case(known.as_os_str());
    if let Ok(root) = windows()
        && (is(&root) || ["System32", "SysWOW64", "Sysnative"].iter().any(|dir| is(&root.join(dir))))
    {
        return true;
    }
    if name == "wmplayer" {
        return [FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86]
            .iter()
            .any(|id| folder(id).is_ok_and(|path| is(&path.join("Windows Media Player"))));
    }
    name == "notepad" && folder(&FOLDERID_LocalAppData).is_ok_and(|path| is(&path.join(r"Microsoft\WindowsApps")))
}

fn identify(program: &OsStr, args: &[OsString]) -> Option<Tool> {
    let path = Path::new(program);
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let tool = match name {
        "microsoft.windowsnotepad_8wekyb3d8bbwe!app" => Tool::Notepad,
        "microsoft.windowscalculator_8wekyb3d8bbwe!app" => Tool::Calculator,
        "microsoft.zunemusic_8wekyb3d8bbwe!microsoft.zunemusic" => Tool::Player,
        "notepad" => Tool::Notepad,
        "regedit" => Tool::Registry,
        "taskmgr" => Tool::Tasks,
        "calc" => Tool::Calculator,
        "eventvwr" | "eventvwr.msc" => Tool::Events,
        "devmgmt.msc" => Tool::Devices,
        "diskmgmt.msc" => Tool::Disks,
        "wmplayer" => Tool::Player,
        "mmc" => {
            let file = args.iter().map(Path::new).find(|p| p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("msc")))?;
            if !system_file(file, "") {
                return None;
            }
            match file.file_name()?.to_str()?.to_ascii_lowercase().as_str() {
                "eventvwr.msc" => Tool::Events,
                "devmgmt.msc" => Tool::Devices,
                "diskmgmt.msc" => Tool::Disks,
                _ => return None,
            }
        }
        _ => return None,
    };
    let app = name.contains('!') && path.parent().is_some_and(|p| p.as_os_str().eq_ignore_ascii_case("shell:AppsFolder"));
    (app || system_file(path, name)).then_some(tool)
}

/// Quote according to CommandLineToArgvW, including trailing backslashes and empty arguments.
fn parameters(args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> io::Result<OsString> {
    let mut line = Vec::new();
    for arg in args {
        if !line.is_empty() {
            line.push(32);
        }
        line.push(34);
        let mut slashes = 0;
        for c in arg.as_ref().encode_wide() {
            match c {
                0 => return Err(io::ErrorKind::InvalidInput.into()),
                92 => slashes += 1,
                _ => {
                    line.extend(std::iter::repeat_n(92, if c == 34 { slashes * 2 + 1 } else { slashes }));
                    line.push(c);
                    slashes = 0;
                }
            }
        }
        line.extend(std::iter::repeat_n(92, slashes * 2));
        line.push(34);
    }
    Ok(OsString::from_wide(&line))
}

fn arguments(line: &str) -> io::Result<Vec<OsString>> {
    if line.is_empty() {
        return Ok(Vec::new());
    }
    let mut count = 0;
    unsafe {
        let parts = CommandLineToArgvW(&HSTRING::from(format!("tool {line}")), &mut count);
        if parts.is_null() {
            return Err(io::Error::last_os_error());
        }
        let args =
            std::slice::from_raw_parts(parts, count as usize).iter().skip(1).map(|s| OsString::from_wide(s.as_wide())).collect();
        LocalFree(Some(HLOCAL(parts.cast())));
        Ok(args)
    }
}

fn replacement(tool: Tool) -> Option<PathBuf> {
    let trusted = machine::installed().ok()??;
    if trusted.state.needs_repair() || !trusted.state.enabled(Part::Tool(tool)) {
        return None;
    }
    let path = trusted.folder.join("tsuta-tools.exe");
    path.is_file().then_some(path)
}

/// A shortcut must stay with Windows unless its replacement can be started.
pub fn tool_enabled(tool: Tool) -> bool {
    replacement(tool).is_some()
}

fn settings_target<'a>(program: &'a OsStr, args: &[OsString], elevated: bool) -> Option<&'a str> {
    if elevated || !args.is_empty() {
        return None;
    }
    super::settings::page(program.to_str()?)
}

/// The app ID Windows would activate for files with this extension.
fn associated_app(extension: &OsStr) -> Option<String> {
    let mut name = OsString::from(".");
    name.push(extension);
    let mut buffer = [0u16; 512];
    let mut size = buffer.len() as u32;
    let result = unsafe {
        AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_APPID, &HSTRING::from(name), None, Some(PWSTR(buffer.as_mut_ptr())), &mut size)
    };
    let end = buffer.iter().position(|&ch| ch == 0)?;
    (result.0 == 0).then(|| String::from_utf16_lossy(&buffer[..end]))
}

/// The Store Media Player cannot start without Explorer. Windows waits 45 seconds before it gives up.
fn for_store_player(path: &Path, app: impl FnOnce(&OsStr) -> Option<String>) -> bool {
    path.is_absolute()
        && path.extension().and_then(app).is_some_and(|id| {
            id.contains('!') && identify(OsStr::new(&format!(r"shell:AppsFolder\{id}")), &[]) == Some(Tool::Player)
        })
        && path.is_file()
}

fn open_media(path: &Path, directory: Option<&Path>) -> io::Result<bool> {
    if super::settings::desktop().is_none() || !for_store_player(path, associated_app) {
        return Ok(false);
    }
    let Some(player) = replacement(Tool::Player) else { return Ok(false) };
    let params = parameters([OsStr::new(Tool::Player.name()), path.as_os_str()])?;
    open(player.as_os_str(), &params, directory, false, false).map(|()| true)
}

fn launch(program: &OsStr, args: &[OsString], directory: Option<&Path>, elevated: bool) -> io::Result<bool> {
    if let Some(uri) = settings_target(program, args, elevated) {
        return super::settings::ask(uri);
    }
    let Some(tool) = identify(program, args) else {
        return if args.is_empty() && !elevated { open_media(Path::new(program), directory) } else { Ok(false) };
    };
    let Some(path) = replacement(tool) else { return Ok(false) };
    let prefix = [OsStr::new("--instead"), OsStr::new(tool.name()), program];
    let params = parameters(prefix.into_iter().chain(args.iter().map(OsString::as_os_str)))?;
    match open(path.as_os_str(), &params, directory, elevated, false) {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == Some(ERROR_CANCELLED.0 as i32) => Err(e),
        Err(_) => Ok(false),
    }
}

/// true means Tsuta has already opened it. false leaves the normal launch entirely to the caller.
pub fn redirect(program: &OsStr, args: &[OsString]) -> io::Result<bool> {
    launch(program, args, None, false)
}

pub fn redirect_command(program: &OsStr, line: &str, directory: Option<&Path>, elevated: bool) -> io::Result<bool> {
    launch(program, &arguments(line)?, directory, elevated)
}

/// Open Windows directly, including its registered Store app. No process-wide redirects need undoing.
pub fn original(tool: Tool, args: &[OsString]) -> io::Result<()> {
    open(tool.program()?.as_os_str(), &parameters(args)?, None, false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_shortcuts_preserve_admin_and_arguments() {
        let page = OsStr::new("ms-settings:appsfeatures");
        assert_eq!(settings_target(page, &[], false), page.to_str());
        assert_eq!(settings_target(page, &[OsString::from("extra")], false), None);
        assert_eq!(settings_target(page, &[], true), None);
    }

    #[test]
    fn only_known_commands_and_windows_snap_ins() {
        let identify = |what: &str, line: &str| identify(OsStr::new(what), &arguments(line).unwrap());
        assert_eq!(identify("Taskmgr.EXE", "/7"), Some(Tool::Tasks));
        assert_eq!(identify("shell:AppsFolder\\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App", ""), Some(Tool::Notepad));
        assert_eq!(identify("mmc", "/a \"eventvwr.msc\" /32"), Some(Tool::Events));
        assert_eq!(identify("mmc", "services.msc eventvwr.msc"), None);
        assert_eq!(identify("mmc", r"D:\backup\devmgmt.msc"), None);
        assert_eq!(identify(r"D:\tools\notepad.exe", ""), None);
        assert_eq!(identify("edit.txt", ""), None);
    }

    #[test]
    fn only_files_of_the_store_player_are_media() {
        let folder = std::env::temp_dir().join(format!("tsuta-media-{}", std::process::id()));
        let inside = folder.join("folder.wav");
        std::fs::create_dir_all(&inside).unwrap();
        let song = folder.join("겨울 온실.wav");
        std::fs::write(&song, b"RIFF").unwrap();
        let store = |_: &OsStr| Some("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic".to_owned());
        let found = [
            for_store_player(&song, store),
            for_store_player(&song, |_| None),
            for_store_player(&song, |_| Some("Microsoft.Windows.Photos_8wekyb3d8bbwe!App".into())),
            for_store_player(&song, |_| Some("wmplayer".into())),
            for_store_player(&inside, store),
            for_store_player(&folder.join("missing.wav"), store),
            for_store_player(Path::new("song.wav"), store),
        ];
        std::fs::remove_file(&song).unwrap();
        std::fs::remove_dir(&inside).unwrap();
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(found, [true, false, false, false, false, false, false]);
    }

    #[test]
    fn unicode_arguments_round_trip() {
        let args = ["", "겨울 온실", "D:\\two words\\", "a\\\"b", "/s", "a\tb.reg"].map(OsString::from);
        let line = parameters(&args).unwrap();
        assert_eq!(arguments(line.to_str().unwrap()).unwrap(), args);
    }
}
