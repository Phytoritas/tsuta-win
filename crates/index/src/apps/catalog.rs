//! The shell and shortcuts are preferred launch surfaces. An App Paths alias,
//! another language or a desktop link can then add names to the same app.

use super::{
    App,
    discovery::{self, Entry, Origin},
    is_uninstaller, keys, link_target, nickname, property, shown_name,
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Storage::EnhancedStorage::{PKEY_Company, PKEY_FileDescription, PKEY_Software_ProductName},
        UI::Shell::{IShellItem2, SHCreateItemFromParsingName},
    },
    core::HSTRING,
};

/// Compare file names like Windows, but arguments exactly. An argument may
/// select a profile, document or task. It must never enter the saved index.
#[derive(Eq, Hash, PartialEq)]
enum Identity {
    Package(OsString, OsString),
    File(PathBuf, OsString),
}

fn folded(path: &OsStr) -> OsString {
    path.to_str()
        .map_or_else(|| path.to_ascii_lowercase(), |s| s.to_lowercase().into())
}

#[derive(Default)]
pub(super) struct Found {
    pub list: Vec<App>,
    known: HashMap<Identity, usize>,
}

impl Found {
    pub(super) fn add(
        &mut self,
        name: String,
        opens: OsString,
        target: Option<&Path>,
        arguments: OsString,
        app_id: Option<&OsStr>,
    ) -> Option<usize> {
        let name = name.trim();
        if !valid(name)
            || is_uninstaller(name)
            || target
                .and_then(Path::file_stem)
                .is_some_and(|file| is_uninstaller(&file.to_string_lossy()))
        {
            return None;
        }
        let package = app_id.filter(|id| id.to_string_lossy().contains('!'));
        let key = if let Some(id) = package {
            Identity::Package(folded(id), arguments)
        } else {
            Identity::File(
                PathBuf::from(folded(target.map_or(opens.as_os_str(), Path::as_os_str))),
                arguments,
            )
        };
        let index = *self.known.entry(key).or_insert_with(|| {
            self.list.push(App {
                names: vec![name.to_owned()],
                opens,
            });
            self.list.len() - 1
        });
        let app = &mut self.list[index];
        also(app, name);
        let program = target.and_then(Path::file_stem).map(OsStr::to_string_lossy);
        if let Some(program) = &program {
            also(app, program);
        }
        if let Some(other) = nickname(name, program.as_deref()) {
            also(app, other);
        }
        if let Some(file) = target.and_then(Path::file_name) {
            also(app, &file.to_string_lossy());
        }
        if let Some(id) = package {
            package_names(app, &id.to_string_lossy());
        } else if let Some(id) = app_id {
            // Keep the shell identity that the settings and file manager
            // routes recognize. Don't add a second native launcher.
            if id.eq_ignore_ascii_case("Microsoft.Windows.ControlPanel") {
                also(app, "control.exe");
                also(app, "제어판");
                also(app, "Control Panel");
            } else if id.eq_ignore_ascii_case("Microsoft.Windows.Explorer") {
                also(app, "explorer.exe");
                also(app, "파일 탐색기");
                also(app, "File Explorer");
            }
        }
        Some(index)
    }

    pub(super) fn include(&mut self, entry: Entry, korean: bool) {
        use Origin::*;
        let path = entry.path;
        match entry.source {
            Menu | Desktop => self.link(&path, entry.source == Menu),
            Tool(ko, en) => {
                let (name, extra) = if korean { (ko, en) } else { (en, ko) };
                if let Some(index) = self.direct(&path, name) {
                    let app = &mut self.list[index];
                    also(app, extra);
                    if path
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case("UserAccountControlSettings.exe"))
                    {
                        also(app, "UAC");
                        also(app, "관리자 승인 설정");
                    }
                }
            }
            Registered(alias) => self.executable(&path, Some(&alias)),
            Portable => self.executable(&path, None),
        }
    }

    fn direct(&mut self, path: &Path, name: &str) -> Option<usize> {
        self.add(
            name.into(),
            path.as_os_str().to_owned(),
            Some(path),
            OsString::new(),
            None,
        )
    }

    fn executable(&mut self, path: &Path, alias: Option<&str>) {
        if discovery::support_file(path) {
            return;
        }
        let Some(stem) = path.file_stem() else { return };
        let key = Identity::File(PathBuf::from(folded(path.as_os_str())), OsString::new());
        // Only a loose executable needs a GUI check. An explicit registration
        // can legitimately name an interactive terminal program.
        if alias.is_none() && (self.known.contains_key(&key) || !discovery::gui(path)) {
            return;
        }
        let item: Option<IShellItem2> =
            unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None) }.ok();
        let description = item
            .as_ref()
            .and_then(|item| property(item, &PKEY_FileDescription));
        let name = description.as_deref().unwrap_or(stem).to_string_lossy();
        let Some(index) = self.direct(path, &name) else {
            return;
        };
        let app = &mut self.list[index];
        if let Some(alias) = alias {
            also(app, alias);
            if let Some(stem) = Path::new(alias).file_stem() {
                also(app, &stem.to_string_lossy());
            }
        }
        if let Some(item) = item {
            metadata(app, &item);
        }
    }

    fn link(&mut self, link: &Path, menu: bool) {
        let Some(linked) = link_target(link) else {
            return;
        };
        let target = linked.path.as_deref();
        if !menu
            && !target.is_some_and(|path| {
                discovery::executable(path)
                    && discovery::local(path).is_some_and(|info| info.is_file())
            })
        {
            // A desktop link to a document, network share or folder is not an app.
            return;
        }
        if target.is_some_and(|path| {
            !discovery::executable(path)
                && !path
                    .extension()
                    .is_some_and(|end| end.eq_ignore_ascii_case("msc"))
        }) {
            return;
        }
        let Some(stem) = link.file_stem().map(OsStr::to_string_lossy) else {
            return;
        };
        let name = if menu { shown_name(link) } else { None }.unwrap_or_else(|| stem.to_string());
        if let Some(index) = self.add(
            name,
            link.as_os_str().to_owned(),
            target,
            linked.arguments,
            linked.app_id.as_deref(),
        ) {
            // A shortcut can have an English file name but a localized display name.
            also(&mut self.list[index], &stem);
        }
    }
}

pub(super) fn metadata(app: &mut App, item: &IShellItem2) {
    for key in [PKEY_Software_ProductName, PKEY_Company] {
        if let Some(value) = property(item, &key) {
            let text = value.to_string_lossy();
            if !text.starts_with("ms-resource:") && !text.starts_with("@{") {
                also(app, &text);
            }
        }
    }
}

fn valid(name: &str) -> bool {
    !name.is_empty() && name.len() <= 768 && !name.chars().any(char::is_control)
}

fn also(app: &mut App, other: &str) {
    let other = other.trim();
    // The on-disk label uses a u16 length. Bound both hostile version resources
    // and hundreds of registrations for the same binary.
    if !valid(other) || app.names.len() >= 24 || app.names[0] == other {
        return;
    }
    let keys = keys::keys_of(other);
    if !app.names.iter().any(|known| keys::keys_of(known) == keys) {
        app.names.push(other.to_owned());
    }
}

fn package_names(app: &mut App, id: &str) {
    // The family can be English even when the user sees a localized label.
    // The publisher hash and entry point aren't human-facing search words.
    let Some((family, _)) = id.split_once('!') else {
        return;
    };
    let Some((product, _)) = family.rsplit_once('_') else {
        return;
    };
    also(app, product);
    if let Some((_, name)) = product.split_once('.') {
        also(app, name);
    }
    // Common Windows launch aliases, not executable paths. Launch by AUMID.
    let shortcut = match product.to_ascii_lowercase().as_str() {
        "microsoft.windowscalculator" => "calc.exe",
        "microsoft.windowsnotepad" => "notepad.exe",
        "microsoft.windows.camera" | "microsoft.windowscamera" => "camera",
        "microsoft.paint" => "mspaint.exe",
        "microsoft.screensketch" => "SnippingTool.exe",
        "microsoft.windowsterminal" => "wt.exe",
        "microsoft.windows.photos" => "Photos.exe",
        _ => return,
    };
    also(app, shortcut);
}
