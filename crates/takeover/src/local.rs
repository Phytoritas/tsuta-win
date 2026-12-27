//! Only the interactive user writes HKCU. Advertising a file handler does not set a default.

use super::machine::Installed;
use super::registry::{Edit, Value, load, read, save};
use super::settings::{NOTEPAD_EXTENSIONS, NOTEPAD_NAME};
use super::{Operation, Part, Tool};
use std::io;
use std::path::{Path, PathBuf};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

const WINLOGON: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const SHELL: &str = "Shell";
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{5B0C2C52-3F0B-4B0E-9C5E-7D3A6E1F42B8}_is1";
const REGISTERED: &str = r"Software\RegisteredApplications";
const TEXT: &[&str] = &[".txt", ".md", ".markdown", ".log", ".ini", ".cfg", ".json", ".xml", ".csv"];
const MEDIA: &[&str] = &[".mp3", ".flac", ".m4a", ".wav", ".wma", ".mp4", ".m4v", ".wmv", ".avi", ".mkv", ".mov", ".webm"];

type Values = Vec<(String, String, Value)>;

pub(crate) fn changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

struct Setup {
    folder: PathBuf,
    current: bool,
}

impl Setup {
    fn at(folder: PathBuf, exe: &Path) -> Option<Self> {
        if !folder.is_absolute() {
            return None;
        }
        let current = folder.join("tsuta-win.exe").as_os_str().eq_ignore_ascii_case(exe.as_os_str());
        Some(Self { folder, current })
    }

    fn read() -> io::Result<Option<Self>> {
        let Some(folder) = read(HKEY_CURRENT_USER, UNINSTALL, "InstallLocation")?.and_then(|v| v.as_text()) else {
            return Ok(None);
        };
        Ok(Self::at(folder.into(), &std::env::current_exe()?))
    }

    fn keep(&self, operation: Operation, registered: bool) -> bool {
        // A portable copy shares the journal. It must neither advertise its own files nor withdraw Setup's handler.
        if self.current { operation != Operation::Forget } else { registered }
    }
}

pub(super) fn current_setup() -> bool {
    Setup::read().is_ok_and(|setup| setup.is_some_and(|s| s.current))
}

fn bundled(machine: Option<&Installed>, entries: &[Edit], operation: Operation) -> io::Result<Option<PathBuf>> {
    // Repairing a protected handler must not depend on a second copy of the tools.
    if machine.is_some_and(|m| m.state.enabled(Part::Tool(Tool::Notepad))) {
        return Ok(None);
    }
    let Some(setup) = Setup::read()? else { return Ok(None) };
    let registered = entries.iter().any(|e| e.path == REGISTERED && e.name == NOTEPAD_NAME);
    if !setup.keep(operation, registered) {
        return Ok(None);
    }
    if !setup.folder.join("tsuta-tools.exe").is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "Tsuta Tools is missing from the installation"));
    }
    Ok(Some(setup.folder))
}

pub(crate) fn inspect(machine: Option<&Installed>) -> io::Result<(bool, bool)> {
    let entries: Vec<Edit> = load(HKEY_CURRENT_USER)?;
    let shell = match entries.iter().find(|entry| entry.path == WINLOGON && entry.name == SHELL) {
        Some(edit) => edit.applied(HKEY_CURRENT_USER),
        None => Ok(false),
    }?;
    let expected = registrations(machine, bundled(machine, &entries, Operation::Apply)?.as_deref());
    if entries.iter().filter(|e| e.path != WINLOGON).count() != expected.len() {
        return Ok((shell, true));
    }
    for (path, name, value) in expected {
        if !entries.iter().any(|e| e.path == path && e.name == name && e.after == value)
            || super::registry::read(HKEY_CURRENT_USER, &path, &name)? != Some(value)
        {
            return Ok((shell, true));
        }
    }
    Ok((shell, false))
}

fn handlers(values: &mut Values, folder: &Path, tool: Tool, name: &str, extensions: &[&str]) {
    let prog = format!("Tsuta.Win.{}", tool.name());
    let capabilities = format!(r"Software\Tsuta Win\{}\Capabilities", tool.name());
    let classes = format!(r"Software\Classes\{prog}");
    let file = folder.join("tsuta-tools.exe");
    let command = format!(r#""{}" {} "%1""#, file.display(), tool.name());
    let icon = format!(r#""{}",-{}"#, file.display(), tool.icon_id());
    values.push((classes.clone(), "".into(), Value::text(name)));
    values.push((format!(r"{classes}\DefaultIcon"), "".into(), Value::text(&icon)));
    values.push((format!(r"{classes}\Application"), "ApplicationName".into(), Value::text(name)));
    values.push((format!(r"{classes}\Application"), "ApplicationIcon".into(), Value::text(&icon)));
    values.push((format!(r"{classes}\shell\open\command"), "".into(), Value::text(&command)));
    if tool == Tool::Notepad {
        values.push((format!(r"{classes}\shell\open"), "MultiSelectModel".into(), Value::text("Document")));
    }
    values.push((capabilities.clone(), "ApplicationName".into(), Value::text(name)));
    values.push((capabilities.clone(), "ApplicationIcon".into(), Value::text(&icon)));
    values.push((capabilities.clone(), "ApplicationDescription".into(), Value::text(name)));
    for ext in extensions {
        values.push((format!(r"{capabilities}\FileAssociations"), (*ext).into(), Value::text(&prog)));
        values.push((format!(r"Software\Classes\{ext}\OpenWithProgids"), prog.clone(), Value::empty()));
    }
    values.push((REGISTERED.into(), name.to_owned(), Value::text(&capabilities)));
}

fn registrations(machine: Option<&Installed>, bundled: Option<&Path>) -> Values {
    let mut values = Values::new();
    let protected = |tool| machine.filter(|m| m.state.enabled(Part::Tool(tool))).map(|m| m.folder.as_path());
    // Keep one ProgID across upgrades and switches so Windows keeps the user's file choices.
    if let Some(folder) = protected(Tool::Notepad) {
        handlers(&mut values, folder, Tool::Notepad, NOTEPAD_NAME, TEXT);
    } else if let Some(folder) = bundled {
        handlers(&mut values, folder, Tool::Notepad, NOTEPAD_NAME, &NOTEPAD_EXTENSIONS);
    }
    if let Some(folder) = protected(Tool::Player) {
        handlers(&mut values, folder, Tool::Player, "Tsuta Player", MEDIA);
    }
    if let Some(folder) = protected(Tool::Registry) {
        handlers(&mut values, folder, Tool::Registry, "Tsuta Registry Editor", &[".reg"]);
    }
    values
}

pub(super) fn update(shell: Option<bool>, machine: Option<&Installed>, operation: Operation) -> io::Result<()> {
    let root = HKEY_CURRENT_USER;
    let mut entries: Vec<Edit> = load(root)?;
    let mut wanted = Values::new();
    if shell == Some(true) {
        let exe = std::env::current_exe()?;
        let value = format!(r#""{}" --shell"#, exe.display());
        wanted.push((WINLOGON.into(), SHELL.into(), Value::text(&value)));
    }
    let refresh_handlers = shell.is_none();
    if refresh_handlers {
        wanted.extend(registrations(machine, bundled(machine, &entries, operation)?.as_deref()));
    }

    let mut keep = Vec::new();
    let mut removed = false;
    for edit in entries.iter().rev() {
        let applies = if edit.path == WINLOGON { shell.is_some() } else { refresh_handlers };
        if !applies || wanted.iter().any(|(path, name, value)| edit.path == *path && edit.name == *name && edit.after == *value) {
            keep.push(edit.clone());
        } else {
            edit.restore(root)?;
            removed = true;
        }
    }
    keep.reverse();
    let mut pending = vec![];
    for (path, name, value) in wanted {
        if let Some(old) = keep.iter().find(|e| e.path == path && e.name == name) {
            if !old.applied(root)? {
                pending.push(old.clone());
            }
        } else {
            let edit = Edit::prepare(root, &path, &name, value)?;
            pending.push(edit.clone());
            keep.push(edit);
        }
    }
    if removed || !pending.is_empty() {
        entries = keep;
        save(root, (!entries.is_empty()).then_some(&entries))?;
        for edit in pending {
            edit.apply(root)?;
        }
        if refresh_handlers {
            changed();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_matching_installation_adds_and_withdraws_its_handler() {
        let exe = Path::new(r"C:\설치 경로\Tsuta Win\tsuta-win.exe");
        for folder in [r"C:\설치 경로\Tsuta Win", r"c:\설치 경로\Tsuta Win\"] {
            let setup = Setup::at(folder.into(), exe).unwrap();
            assert!(setup.current);
            assert!(setup.keep(Operation::Refresh, false));
            assert!(setup.keep(Operation::Apply, true));
            assert!(!setup.keep(Operation::Forget, true));
        }
        let other = Setup::at(r"C:\설치 경로\Tsuta Win 2".into(), exe).unwrap();
        assert!(!other.current);
        assert!(!other.keep(Operation::Refresh, false));
        assert!(other.keep(Operation::Forget, true));
        assert!(Setup::at(r"Tsuta Win".into(), exe).is_none());
    }

    #[test]
    fn setup_offers_four_types_and_protected_notepad_takes_precedence() {
        let setup = Path::new(r"C:\로컬 앱\Tsuta Win");
        let plain = registrations(None, Some(setup));
        assert!(registrations(None, None).is_empty());
        let command = r"Software\Classes\Tsuta.Win.notepad\shell\open\command";
        let expected = r#""C:\로컬 앱\Tsuta Win\tsuta-tools.exe" notepad "%1""#;
        assert!(plain.contains(&(command.into(), String::new(), Value::text(expected))));
        let associations = r"Software\Tsuta Win\notepad\Capabilities\FileAssociations";
        assert_eq!(plain.iter().filter(|(key, _, _)| key == associations).count(), 4);
        assert_eq!(plain.iter().filter(|(key, _, _)| key.ends_with(r"\OpenWithProgids")).count(), 4);
        for ext in NOTEPAD_EXTENSIONS {
            assert!(plain.contains(&(associations.into(), ext.into(), Value::text("Tsuta.Win.notepad"))));
        }
        assert!(plain.iter().all(|(path, _, _)| !path.contains("UserChoice")
            && (!path.starts_with(r"Software\Classes\.") || path.ends_with(r"\OpenWithProgids"))));
        let mut machine = Installed { state: Default::default(), folder: r"C:\Program Files\Tsuta Win\Components".into() };
        machine.state.set(Part::Tool(Tool::Notepad), true);
        assert!(bundled(Some(&machine), &[], Operation::Refresh).unwrap().is_none());
        let protected = registrations(Some(&machine), Some(setup));
        assert_eq!(protected, registrations(Some(&machine), None));
        assert_eq!(protected.iter().filter(|(key, _, _)| key == associations).count(), TEXT.len());
        machine.state.set(Part::Tool(Tool::Notepad), false);
        assert_eq!(registrations(Some(&machine), Some(setup)), plain);
    }

    #[test]
    fn file_handlers_advertise_only_enabled_tools_without_selecting_a_default() {
        let mut installed = Installed { state: Default::default(), folder: r"C:\Program Files\츠타 도구".into() };
        assert!(registrations(Some(&installed), None).is_empty());
        installed.state.set(Part::Tool(Tool::Notepad), true);
        let values = registrations(Some(&installed), None);
        let has = |path: &str, name: &str, value: Value| values.contains(&(path.to_owned(), name.to_owned(), value));
        let prog = "Tsuta.Win.notepad";
        for ext in crate::settings::NOTEPAD_EXTENSIONS {
            assert!(has(r"Software\Tsuta Win\notepad\Capabilities\FileAssociations", ext, Value::text(prog)));
            assert!(has(&format!(r"Software\Classes\{ext}\OpenWithProgids"), prog, Value::empty()));
        }
        assert!(has(
            r"Software\RegisteredApplications",
            "Tsuta Notepad",
            Value::text(r"Software\Tsuta Win\notepad\Capabilities")
        ));
        assert!(has(
            r"Software\Classes\Tsuta.Win.notepad\shell\open\command",
            "",
            Value::text(r#""C:\Program Files\츠타 도구\tsuta-tools.exe" notepad "%1""#)
        ));
        assert!(has(
            r"Software\Classes\Tsuta.Win.notepad\DefaultIcon",
            "",
            Value::text(r#""C:\Program Files\츠타 도구\tsuta-tools.exe",-101"#)
        ));
        assert!(values.iter().all(|(path, _, _)| !path.contains("UserChoice")
            && (!path.starts_with(r"Software\Classes\.") || path.ends_with(r"\OpenWithProgids"))));
    }
}
