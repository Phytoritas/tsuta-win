//! The bar at the bottom while a folder is chosen for another program.

use super::*;
use crate::canvas::Keep;
use std::path::Path;
use trellis_words::words;

const NAME: Style = Style::new(14.5, Weight::Bold);

impl App {
    /// The bar at the bottom with the folder that is chosen, and the buttons that end the window.
    pub(super) fn paint_choice(&mut self, canvas: &mut Canvas, area: Rect) {
        let theme = self.theme;
        let line = Rect::new(area.x + 1.0, area.y, area.w - 2.0, 1.0);
        canvas.fill(line, theme.rim.fade(if theme.dark { 0.3 } else { 0.8 }));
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

    /// How the folder is called in the lists, and a drive by its name.
    pub(super) fn folder_name(&self, folder: &Path) -> String {
        match folder.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => self.label(folder, true),
        }
    }
}
