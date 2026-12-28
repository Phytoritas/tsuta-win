//! Only an explicit choice asks the caller's native dialog to finish. Returning
//! to that dialog or losing the caller leaves it alone.

use super::{Choosing, Question};
use crate::app::{App, Chosen, Purpose, Request};
use crate::commands::invalid_name;
use crate::engine::Engine;
use crate::settings::Settings;
use crate::text_field::TextField;
use std::ffi::OsString;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Instant;
use trellis_words::Language;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Files,
    Save,
    Folder,
}

#[derive(Debug, PartialEq)]
pub struct BrowserRequest {
    pub(crate) owner: isize,
    mode: Mode,
    start: Option<PathBuf>,
    name: String,
    app: Option<AppDialog>,
}

/// Only a native application can supply a display label. Never parse filter text as a path
/// or derive the extension from a list of patterns. The application still owns the format.
#[derive(Debug, PartialEq)]
pub(crate) struct AppDialog {
    pub file_type: Option<String>,
    suffix: Option<String>,
}

impl BrowserRequest {
    /// This entry point must not fall through to the usual window on malformed input.
    pub fn parse(mut args: impl Iterator<Item = OsString>) -> Option<Self> {
        // Older hosts used a non-final "Continue" action. Do not mix protocols.
        let mode = match args.next()?.to_str()? {
            "open-confirm" => Mode::Files,
            "save-confirm" => Mode::Save,
            "folder-confirm" => Mode::Folder,
            _ => return None,
        };
        let (mut owner, mut start, mut name) = (None, None, None);
        let mut app = false;
        let mut file_type = None;
        while let Some(key) = args.next() {
            let value = args.next()?;
            match key.to_str()? {
                "--owner" if owner.is_none() => owner = Some(value.to_str()?.parse::<isize>().ok()?),
                "--context" if !app && value == "app" => app = true,
                "--file-type" if file_type.is_none() => {
                    let label = value.to_str()?.trim();
                    if label.is_empty() || label.chars().any(char::is_control) {
                        return None;
                    }
                    file_type = Some(label.to_owned());
                }
                "--start" if start.is_none() && Path::new(&value).is_absolute() => start = Some(PathBuf::from(value)),
                "--name" if name.is_none() => {
                    // A suggestion is not a path or a command. Leave the field open
                    // for a replacement if it could not be saved as supplied.
                    name = Some(value.into_string().ok().filter(|name| valid_name(name)).unwrap_or_default());
                }
                _ => return None,
            }
        }
        if !app && file_type.is_some() {
            return None;
        }
        let name = name.unwrap_or_default();
        let app = app.then(|| {
            let suffix = if mode == Mode::Save {
                Path::new(&name).extension().and_then(|ext| ext.to_str()).map(|ext| format!(".{ext}"))
            } else {
                None
            };
            AppDialog { file_type, suffix }
        });
        Some(Self { owner: owner.filter(|handle| *handle != 0)?, mode, start, name, app })
    }
}

pub(crate) struct Browser {
    pub mode: Mode,
    name: String,
    app: Option<AppDialog>,
    decision: Option<BrowserReply>,
}

#[derive(Debug, PartialEq)]
pub enum BrowserReply {
    Open(Vec<PathBuf>),
    Save(PathBuf),
    Folder(PathBuf),
    Cancel,
}

/// Serialize before touching the pipe. The parent discards even a complete
/// looking reply if writing or flushing failed.
pub fn reply(answer: windows::core::Result<Option<BrowserReply>>, mut pipe: impl Write) -> u8 {
    #[derive(serde::Serialize)]
    struct Packet<'a> {
        action: &'static str,
        paths: &'a [PathBuf],
    }
    let packet = match &answer {
        Ok(None) => return 1,
        Ok(Some(BrowserReply::Cancel)) => Packet { action: "cancel", paths: &[] },
        Ok(Some(BrowserReply::Open(paths))) if !paths.is_empty() => Packet { action: "open", paths },
        Ok(Some(BrowserReply::Save(path))) => Packet { action: "save", paths: std::slice::from_ref(path) },
        Ok(Some(BrowserReply::Folder(path))) => Packet { action: "folder", paths: std::slice::from_ref(path) },
        _ => return 2,
    };
    if !packet.paths.iter().all(|path| path.is_absolute()) || !fits(packet.paths) {
        return 2;
    }
    let Ok(bytes) = serde_json::to_vec(&packet) else { return 2 };
    if pipe.write_all(&bytes).and_then(|()| pipe.flush()).is_ok() { 0 } else { 2 }
}

/// A suggested name is a single component. Reject names Windows would silently
/// shorten or interpret as a device rather than change the user's text.
pub(crate) fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || invalid_name(name)
        || name.chars().any(char::is_control)
        || name.encode_utf16().count() > 255
    {
        return false;
    }
    let base = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    !matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !base
            .strip_prefix("LPT")
            .or_else(|| base.strip_prefix("COM"))
            .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

fn siblings(items: Vec<Chosen>) -> Option<Vec<PathBuf>> {
    let parent = items.first()?.path.parent()?;
    if !parent.is_absolute()
        || items.iter().any(|item| item.folder || item.path.parent() != Some(parent) || item.path.to_str().is_none())
    {
        return None;
    }
    Some(items.into_iter().map(|item| item.path).collect())
}

/// Match the original edit box, including quotes and spaces for multiple paths.
fn fits(paths: &[PathBuf]) -> bool {
    let separators = if paths.len() > 1 { paths.len() * 3 - 1 } else { 0 };
    paths.iter().map(|path| path.as_os_str().encode_wide().count()).sum::<usize>() + separators < 32_767
}

impl Choosing {
    pub(crate) fn cancel(&mut self) {
        self.answer = None;
        self.wanted = None;
        if let Some(browser) = &mut self.browser {
            browser.decision = None;
        }
    }

    pub(crate) fn browser_reply(self) -> Option<BrowserReply> {
        let browser = self.browser?;
        if browser.decision.is_some() {
            return browser.decision;
        }
        let folder = self.answer.filter(|path| path.is_absolute() && path.to_str().is_some())?;
        match browser.mode {
            Mode::Save if valid_name(&browser.name) => Some(BrowserReply::Save(folder.join(browser.name))),
            Mode::Folder => Some(BrowserReply::Folder(folder)),
            _ => None,
        }
    }
}

impl App {
    pub(crate) fn for_browser(engine: Engine, settings: Settings, request: BrowserRequest, now: Instant) -> Self {
        let BrowserRequest { mode, start, name, app, .. } = request;
        let korean = settings.language.unwrap_or_else(Language::windows) == Language::Korean;
        let title = match (mode, korean) {
            (Mode::Files, true) if app.is_some() => "파일 열기",
            (Mode::Files, false) if app.is_some() => "Open file",
            (Mode::Save, true) if app.is_some() => "다른 이름으로 저장",
            (Mode::Save, false) if app.is_some() => "Save as",
            (Mode::Files, true) => "업로드할 파일 선택",
            (Mode::Files, false) => "Choose files to upload",
            (Mode::Folder, true) => "폴더 선택",
            (Mode::Folder, false) => "Choose a folder",
            (Mode::Save, true) => "다운로드 위치 선택",
            (Mode::Save, false) => "Save download as",
        };
        let button = match (mode, korean) {
            (Mode::Files, true) => "열기",
            (Mode::Files, false) => "Open",
            (Mode::Save, true) => "저장",
            (Mode::Save, false) => "Save",
            (Mode::Folder, true) => "폴더 선택",
            (Mode::Folder, false) => "Select folder",
        };
        let question = Question { start, title: Some(title.into()), button: Some(button.into()), ..Question::default() };
        let browser = Browser { mode, name, app, decision: None };
        let mut app = Self::picker(engine, settings, question, Some(browser), now);
        if mode == Mode::Save {
            app.edit_save_name();
        }
        app
    }

    pub(crate) fn browser_mode(&self) -> Option<Mode> {
        Some(self.choosing.as_ref()?.browser.as_ref()?.mode)
    }

    pub(crate) fn app_dialog(&self) -> Option<&AppDialog> {
        self.choosing.as_ref()?.browser.as_ref()?.app.as_ref()
    }

    /// Discard any pending directory read before returning an explicit decision
    /// or handing control back to Windows without an action.
    pub(crate) fn leave_browser(&mut self, decision: Option<BrowserReply>) {
        if let Some(choice) = &mut self.choosing
            && let Some(browser) = &mut choice.browser
        {
            choice.wanted = None;
            choice.answer = None;
            browser.decision = decision;
            self.requests.push(Request::Close);
        }
    }

    pub(crate) fn folders_only(&self) -> bool {
        self.choosing.is_some() && self.browser_mode() != Some(Mode::Files)
    }

    pub(crate) fn save_name(&self) -> &str {
        if let Some(editing) = self.editing.as_ref().filter(|editing| editing.purpose == Purpose::SaveName) {
            return editing.field.text();
        }
        self.choosing.as_ref().and_then(|choice| choice.browser.as_ref()).map_or("", |browser| browser.name.as_str())
    }

    pub(crate) fn edit_save_name(&mut self) {
        if self.browser_mode() == Some(Mode::Save) {
            let mut field = TextField::new(self.save_name());
            if let Some(stem) = Path::new(field.text()).file_stem() {
                field.select(0..stem.len());
            }
            self.edit(Purpose::SaveName, field);
        }
    }

    /// A normal edit selects the stem. Restore the suggested suffix on a whole-field
    /// replacement as well, but never replace an explicitly typed extension.
    pub(crate) fn missing_suffix(&self) -> Option<&str> {
        let suffix = self.app_dialog()?.suffix.as_deref()?;
        let name = self.save_name();
        (valid_name(name) && !name.eq_ignore_ascii_case(suffix) && Path::new(name).extension().is_none()).then_some(suffix)
    }

    pub(crate) fn valid_save_name(&self) -> bool {
        let name = self.save_name();
        if self.app_dialog().and_then(|app| app.suffix.as_deref()).is_some_and(|suffix| name.eq_ignore_ascii_case(suffix)) {
            return false;
        }
        match self.missing_suffix() {
            Some(suffix) => valid_name(&format!("{name}{suffix}")),
            None => valid_name(name),
        }
    }

    pub(crate) fn keep_save_name(&mut self, mut name: String) {
        if let Some(suffix) = self.missing_suffix() {
            name.push_str(suffix);
        }
        if let Some(browser) = self.choosing.as_mut().and_then(|choice| choice.browser.as_mut()) {
            browser.name = name;
        }
    }

    /// Directories navigate, including a result from the search field. Files never launch.
    pub(crate) fn pick_files(&mut self) {
        let Some(context) = self.context() else { return };
        if context.one_folder() {
            self.go_to_path(&context.items[0].path);
            return;
        }
        if context.items.is_empty() || context.items.iter().any(|item| item.folder) {
            let message = match Language::current() {
                Language::Korean if self.app_dialog().is_some() => "폴더를 제외하고 열 파일만 선택하세요.",
                Language::English if self.app_dialog().is_some() => "Select files to open, without folders.",
                Language::Korean => "폴더를 제외하고 업로드할 파일만 선택하세요.",
                Language::English => "Select files for upload, without folders.",
            };
            self.say(message, None, true);
            return;
        }
        if let Some(paths) = siblings(context.items) {
            if !fits(&paths) {
                let message = match Language::current() {
                    Language::Korean => "경로가 너무 깁니다. 파일을 더 적게 선택하세요.",
                    Language::English => "The paths are too long. Choose fewer files.",
                };
                self.say(message, None, true);
                return;
            }
            self.leave_browser(Some(BrowserReply::Open(paths)));
        } else {
            let message = match Language::current() {
                Language::Korean => "같은 폴더에 있는 파일만 선택하세요.",
                Language::English => "Choose files from one folder.",
            };
            self.say(message, None, true);
        }
    }
}
