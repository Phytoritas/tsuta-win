//! Only the interactive user writes HKCU. Advertising a file handler does not set a default.

use super::machine::Installed;
use super::registry::{Edit, Value, load, save};
use super::{Part, Tool};
use std::io;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

const WINLOGON: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon";
const SHELL: &str = "Shell";
const TEXT: &[&str] = &[".txt", ".log", ".md", ".ini", ".cfg", ".json", ".xml", ".csv"];
const MEDIA: &[&str] = &[".mp3", ".flac", ".m4a", ".wav", ".wma", ".mp4", ".m4v", ".wmv", ".avi", ".mkv", ".mov", ".webm"];

type Values = Vec<(String, String, Value)>;

pub(crate) fn changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

pub(crate) fn inspect(machine: Option<&Installed>) -> io::Result<(bool, bool)> {
    let entries: Vec<Edit> = load(HKEY_CURRENT_USER)?;
    let shell = match entries.iter().find(|entry| entry.path == WINLOGON && entry.name == SHELL) {
        Some(edit) => edit.applied(HKEY_CURRENT_USER),
        None => Ok(false),
    }?;
    let expected = registrations(machine);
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

fn handlers(values: &mut Values, installed: &Installed, tool: Tool, name: &str, extensions: &[&str]) {
    if !installed.state.enabled(Part::Tool(tool)) {
        return;
    }
    let prog = format!("Tsuta.Win.{}", tool.name());
    let capabilities = format!(r"Software\Tsuta Win\{}\Capabilities", tool.name());
    let classes = format!(r"Software\Classes\{prog}");
    let file = installed.folder.join("tsuta-tools.exe");
    let command = format!(r#""{}" {} "%1""#, file.display(), tool.name());
    values.push((classes.clone(), "".into(), Value::text(name)));
    values.push((format!(r"{classes}\shell\open\command"), "".into(), Value::text(&command)));
    values.push((capabilities.clone(), "ApplicationName".into(), Value::text(name)));
    values.push((capabilities.clone(), "ApplicationDescription".into(), Value::text(name)));
    for ext in extensions {
        values.push((format!(r"{capabilities}\FileAssociations"), (*ext).into(), Value::text(&prog)));
        values.push((format!(r"Software\Classes\{ext}\OpenWithProgids"), prog.clone(), Value::empty()));
    }
    values.push((r"Software\RegisteredApplications".into(), name.to_owned(), Value::text(&capabilities)));
}

fn registrations(machine: Option<&Installed>) -> Values {
    let mut values = Values::new();
    if let Some(installed) = machine {
        handlers(&mut values, installed, Tool::Notepad, "Tsuta Notepad", TEXT);
        handlers(&mut values, installed, Tool::Player, "Tsuta Player", MEDIA);
        handlers(&mut values, installed, Tool::Registry, "Tsuta Registry Editor", &[".reg"]);
    }
    values
}

pub(crate) fn update(shell: Option<bool>, machine: Option<&Installed>, refresh_handlers: bool) -> io::Result<()> {
    let root = HKEY_CURRENT_USER;
    let mut entries: Vec<Edit> = load(root)?;
    let mut wanted = Values::new();
    if shell == Some(true) {
        let exe = std::env::current_exe()?;
        let value = format!(r#""{}" --shell"#, exe.display());
        wanted.push((WINLOGON.into(), SHELL.into(), Value::text(&value)));
    }
    if refresh_handlers {
        wanted.extend(registrations(machine));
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
