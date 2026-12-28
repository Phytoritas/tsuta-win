//! The bar at the bottom while a folder is chosen for another program.

use super::*;
use crate::aloud::Role;
use crate::canvas::Keep;
use crate::choosing::browser::Mode;
use std::path::Path;
use trellis_words::{Language, words};

const NAME: Style = Style::new(14.5, Weight::Bold);

impl App {
    /// The bar at the bottom with the folder that is chosen, and the buttons that end the window.
    pub(super) fn paint_choice(&mut self, canvas: &mut Canvas, area: Rect) {
        let theme = self.theme;
        let line = Rect::new(area.x + 1.0, area.y, area.w - 2.0, 1.0);
        canvas.fill(line, theme.rim.fade(if theme.dark { 0.3 } else { 0.8 }));
        if let Some(mode) = self.browser_mode() {
            self.paint_browser_choice(canvas, area, mode);
            return;
        }
        let Some(folder) = self.chosen_folder() else {
            let row = Rect::new(area.x + 20.0, area.center().y - 18.0, area.w - 38.0, 36.0);
            self.paint_button(canvas, row, words().cancel, (theme.hover, theme.ink), Target::Command(Command::Quit));
            return;
        };
        let opens = self.can_open(&folder) != Some(false);

        let row = Rect::new(area.x + 20.0, area.center().y - 18.0, area.w - 38.0, 36.0);
        let (give, target) = match opens {
            true => ((theme.accent, theme.on_accent()), Target::Command(Command::GiveFolder)),
            false => ((theme.hover, theme.ink_faint), Target::Blank),
        };
        let quiet = (theme.hover, theme.ink);
        let mut buttons = row;
        let choose = self.choosing.as_ref().map_or_else(String::new, |choosing| choosing.button.clone());
        for (name, colors, target, hint) in [
            (choose.as_str(), give, target, "Enter"),
            (words().cancel, quiet, Target::Command(Command::Quit), "Esc"),
            (words().new_folder, quiet, Target::Command(Command::NewFolder), words().create_here),
        ] {
            let button = self.paint_button(canvas, buttons, name, colors, target);
            self.hint(button, hint);
            buttons.w = button.x - 8.0 - buttons.x;
        }

        self.paint_folder(canvas, &folder, None, Rect::new(row.x, row.y + 3.0, 30.0, 30.0), 1.0);
        let text = Rect::new(row.x + 42.0, row.y - 1.0, buttons.right() - row.x - 42.0 - 14.0, 20.0);
        canvas.text(&self.folder_name(&folder), text, NAME.keeping(Keep::Ends), theme.ink);
        let below = Rect { y: text.bottom() + 1.0, h: 18.0, ..text };
        if let Some(notice) = self.notice.clone() {
            let color = if notice.bad { theme.danger } else { theme.ink_soft };
            if canvas.text(&notice.text, below, SMALL, color) {
                self.hint(below, &notice.text);
            }
            return;
        }
        let path = folder.display().to_string();
        if canvas.text(&path, below, SMALL, theme.ink_soft) {
            self.hint(below, &path);
        }
    }

    fn paint_browser_choice(&mut self, canvas: &mut Canvas, area: Rect, mode: Mode) {
        let theme = self.theme;
        let ko = Language::current() == Language::Korean;
        let folder = self.chosen_folder();
        let valid = mode != Mode::Save || self.valid_save_name();
        let (caption, ready, opens) = match mode {
            Mode::Files => {
                let count = self.found().map_or_else(
                    || self.pane().column().map_or(0, |column| column.selection.chosen.len()),
                    |find| find.selection.chosen.len(),
                );
                if let Some((path, entry)) = self.chosen_item() {
                    (self.folder_name(&path), true, entry.folder)
                } else if count > 0 {
                    let label = if ko { format!("항목 {count}개 선택") } else { format!("{count} items selected") };
                    (label, true, false)
                } else {
                    let label = if ko {
                        "파일 선택  ·  Ctrl 또는 Shift로 여러 개 선택"
                    } else {
                        "Choose files  ·  Ctrl or Shift for multiple"
                    };
                    (label.into(), false, false)
                }
            }
            Mode::Folder | Mode::Save => {
                let ready = folder.as_ref().is_some_and(|folder| self.can_open(folder) != Some(false));
                let path = match &folder {
                    Some(path) if mode == Mode::Save && self.app_dialog().is_some() && valid => {
                        let name = format!("{}{}", self.save_name(), self.missing_suffix().unwrap_or_default());
                        path.join(name).display().to_string()
                    }
                    Some(path) => path.display().to_string(),
                    None => words().computer.to_owned(),
                };
                (path, ready && valid, false)
            }
        };
        let y = area.y + if mode == Mode::Save { 30.0 } else { 11.0 };
        let row = Rect::new(area.x + 20.0, y, area.w - 38.0, 36.0);
        let next = if opens { words().open.to_owned() } else { self.choosing.as_ref().unwrap().button.clone() };
        let back = match (self.app_dialog().is_some(), ko) {
            (true, true) => "원본 창",
            (true, false) => "Original dialog",
            (false, true) => "Windows로 전환",
            (false, false) => "Use Windows",
        };
        let (colors, action) = if ready {
            ((theme.accent, theme.on_accent()), Target::Command(Command::GiveFolder))
        } else {
            ((theme.hover, theme.ink_faint), Target::Blank)
        };
        let mut left = row;
        let quiet = (theme.hover, theme.ink);
        for (name, colors, target, hint) in [
            (next.as_str(), colors, action, "Enter"),
            (words().cancel, quiet, Target::Command(Command::Quit), "Esc"),
            (back, quiet, Target::UseWindows, "Alt+W"),
        ] {
            let button = self.paint_button(canvas, left, name, colors, target);
            self.hint(button, hint);
            if target != Target::Blank {
                self.speak(button, name.into(), Role::Button, false);
            }
            left.w = button.x - 8.0 - left.x;
        }
        left.w = (left.w - 10.0).max(0.0);
        let (label, style, ink) = if mode == Mode::Save {
            let name = if ko { "파일 이름" } else { "File name" };
            let width = canvas.width(name, SMALL_BOLD).ceil() + 12.0;
            canvas.text(name, Rect { w: width, ..left }, SMALL_BOLD, theme.ink);
            let field = Rect::new(left.x + width, left.y, (left.w - width).max(0.0), left.h);
            let editing = self.editing.as_ref().is_some_and(|editing| editing.purpose == Purpose::SaveName);
            let text = field.inset(10.0, 0.0);
            self.react(field, Target::SaveName);
            canvas.round(field, 10.0, theme.hover);
            if editing {
                canvas.outline(field, 10.0, 1.5, theme.accent);
                self.paint_field(canvas, text, BODY, theme.ink);
            } else {
                canvas.outline(field, 10.0, 1.0, theme.rim);
                canvas.text(self.save_name(), text, BODY.keeping(Keep::Ends), theme.ink);
                self.hint(field, "F2");
            }
            self.speak(field, name.into(), Role::Field(self.save_name().into()), editing);
            (Rect { y: area.y + 5.0, h: 21.0, ..row }, SMALL, theme.ink_soft)
        } else {
            (left, NAME, theme.ink)
        };
        if canvas.text(&caption, label, style.keeping(Keep::Ends), ink) {
            self.hint(label, &caption);
        }
        let below = Rect { y: row.bottom() + 3.0, h: 20.0, ..row };
        let (note, color) = if let Some(notice) = &self.notice {
            (notice.text.clone(), if notice.bad { theme.danger } else { theme.ink_soft })
        } else if !valid && (self.app_dialog().is_none() || !self.save_name().is_empty()) {
            let note = if ko { "유효한 파일 이름을 입력하세요." } else { "Enter a valid file name." };
            (note.to_owned(), theme.danger)
        } else {
            (self.picker_instruction(mode, ko, opens), theme.ink_soft)
        };
        if canvas.text(&note, below, SMALL.keeping(Keep::Ends), color) {
            self.hint(below, &note);
        }
        self.speak(below, note, Role::Text, false);
    }

    fn picker_instruction(&self, mode: Mode, ko: bool, opens: bool) -> String {
        if let Some(app) = self.app_dialog() {
            if mode != Mode::Folder
                && let Some(kind) = &app.file_type
            {
                return if ko {
                    format!("파일 형식  {kind}   ·   원본 창에서 변경 (Alt+W)")
                } else {
                    format!("File type  {kind}   ·   Change in original dialog (Alt+W)")
                };
            }
            return match (mode, ko) {
                (Mode::Folder, true) => "선택한 폴더를 앱에 전달합니다.",
                (Mode::Folder, false) => "The app will receive the selected folder.",
                (Mode::Files, true) if opens => "폴더를 열어 파일을 선택하세요.",
                (Mode::Files, false) if opens => "Open this folder to choose a file.",
                (Mode::Files, true) => "선택한 파일을 앱에서 엽니다.",
                (Mode::Files, false) => "Open the selected files in the app.",
                (Mode::Save, true) => "파일 형식은 원본 창에서 바꿀 수 있습니다 (Alt+W).",
                (Mode::Save, false) => "Change the file type in the original dialog (Alt+W).",
            }
            .to_owned();
        }
        match (mode, ko) {
            (Mode::Files, true) if opens => "폴더를 열어 업로드할 파일을 선택하세요.",
            (Mode::Files, false) if opens => "Open this folder to choose files to upload.",
            (Mode::Files, true) => "열기를 누르면 사이트에 파일이 바로 업로드될 수 있습니다.",
            (Mode::Files, false) => "The site may upload your files as soon as you choose Open.",
            (Mode::Save, true) => "같은 이름의 파일이 있으면 Windows에서 덮어쓸지 확인합니다.",
            (Mode::Save, false) => "Windows will ask before replacing an existing file.",
            (Mode::Folder, true) => "선택한 폴더를 브라우저에 전달합니다.",
            (Mode::Folder, false) => "The browser will receive the selected folder.",
        }
        .to_owned()
    }

    /// How the folder is called in the lists, and a drive by its name.
    pub(super) fn folder_name(&self, folder: &Path) -> String {
        match folder.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => self.label(folder, true),
        }
    }
}
