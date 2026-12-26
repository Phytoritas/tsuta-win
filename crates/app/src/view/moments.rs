//! The rename preview and the program holding a file.
use super::*;
use crate::canvas::Align;
use crate::names::Button as Name;
use trellis_files::api::{FileTime, Thumbnail, ThumbnailKey};
use tsuta_ui::outline::Corner;

const LABEL: Style = Style::new(16.0, Weight::Bold);
const ROW: f32 = 36.0;

impl App {
    pub(super) fn moment(&mut self, canvas: &mut Canvas, width: f32, height: f32) -> Rect {
        let area = Rect::new(0.0, 0.0, self.width, self.height).centered(width.min(self.width - 36.0), height);
        let frost = canvas.frost(area);
        self.paint_card(canvas, frost, area, 16.0, 34.0);
        area.inset(19.0, 17.0)
    }

    pub(super) fn paint_names(&mut self, canvas: &mut Canvas) {
        let Some(mut names) = self.batch.take() else {
            return;
        };
        let theme = self.theme;
        let all = Rect::new(0.0, 0.0, self.width, self.height);
        self.react(all, Target::Names(Name::Cancel));
        canvas.fill(all, Color::rgb(0x04110B).alpha(if theme.dark { 0.36 } else { 0.18 }));
        names.rows = (((self.height - 200.0) / ROW).floor() as usize).clamp(1, 10).min(names.len());
        names.scroll(0);
        let inner = self.moment(canvas, 574.0, 166.0 + names.rows as f32 * ROW);
        self.react(inner.inset(-19.0, -17.0), Target::Blank);
        let mut x = inner.x;
        for (label, button, active) in
            [(words().new_name, Name::Number, !names.replace), (words().replace_part, Name::Replace, names.replace)]
        {
            let width = canvas.width(label, SMALL_BOLD) + 24.0;
            let area = Rect::new(x, inner.y, width, 28.0);
            self.react(area, Target::Names(button));
            if active || self.hot(area) {
                canvas.round(area, 8.0, if active { theme.open } else { theme.hover });
            }
            canvas.text(label, area, SMALL_BOLD.aligned(Align::Center), if active { theme.accent } else { theme.ink_soft });
            self.hint(area, "Ctrl+R");
            x += width + 4.0;
        }
        let keep = words().keep_extension;
        let width = canvas.width(keep, SMALL) + 26.0;
        let area = Rect::new(inner.right() - width, inner.y, width, 28.0);
        self.react(area, Target::Names(Name::Keep));
        self.hint(area, "Ctrl+E");
        let square = Rect::new(area.x, area.y + 6.0, 16.0, 16.0);
        if names.keep {
            canvas.round(square, 4.0, theme.accent);
            canvas.icon(Icon::Check, square, 1.9, theme.on_accent());
        } else {
            canvas.outline(square, 4.0, 1.0, theme.ink_soft);
        }
        canvas.text(keep, Rect::new(area.x + 23.0, area.y, area.w - 20.0, area.h), SMALL, theme.ink);
        let bar = Rect::new(inner.x, inner.y + 37.0, inner.w, 40.0);
        let apply = (words().change_many)(names.changed as u64);
        let colors = if names.valid() { (theme.accent, theme.on_accent()) } else { (theme.hover, theme.ink_faint) };
        let button = self.paint_button(canvas, bar, &apply, colors, Target::Names(Name::Apply));
        let count = if names.replace { 2 } else { 1 };
        let width = (button.x - bar.x) / count as f32 - 9.0;
        for index in 0..count {
            let area = Rect::new(bar.x + index as f32 * (width + 9.0), bar.y, width, bar.h);
            let active = names.second == (index == 1);
            canvas.round(area, 8.0, theme.popup);
            canvas.outline(area, 8.0, if active { 1.5 } else { 1.0 }, if active { theme.accent } else { theme.popup_edge });
            let text = area.inset(11.0, 0.0);
            let hint = if !names.replace {
                words().number_example
            } else if index == 0 {
                words().find_part
            } else {
                words().put_part
            };
            if active {
                if self.editing.as_ref().is_some_and(|e| e.field.text().is_empty()) {
                    canvas.text(hint, text, BODY, theme.ink_faint);
                }
                self.paint_field(canvas, text, BODY_BOLD, theme.ink);
            } else {
                let value = names.other.text();
                if value.is_empty() {
                    canvas.text(hint, text, BODY, theme.ink_faint);
                } else {
                    canvas.text(value, text, BODY_BOLD, theme.ink);
                }
                self.react(area, Target::Names(Name::Other));
            }
        }
        for (row, item) in names.plan.iter().skip(names.first).take(names.rows).enumerate() {
            let y = bar.bottom() + 12.0 + row as f32 * ROW;
            // The names on the left sit a little closer together, so the
            // band opens into the new name without crossing its neighbours.
            let visible = names.rows.min(names.plan.len());
            let shift = ((visible as f32 - 1.0) * 0.5 - row as f32) * 4.0;
            let left = Rect::new(inner.x, y + 1.5 + shift, inner.w * 0.38, 27.0);
            let x = left.right() + 58.0;
            let right = Rect::new(x, y, inner.right() - x, 30.0);
            let issue = item.problem.is_some();
            let back = if issue {
                theme.danger.alpha(0.16)
            } else if item.changed() {
                theme.open
            } else {
                theme.hover
            };
            let corner = |x, y, radius| Corner { at: Point { x, y }, radius };
            if let Some(band) = canvas.shape_of(&[
                corner(left.x, left.y, 7.0),
                corner(left.right(), left.y, 26.0),
                corner(right.x, right.y, 26.0),
                corner(right.right(), right.y, 7.0),
                corner(right.right(), right.bottom(), 7.0),
                corner(right.x, right.bottom(), 26.0),
                corner(left.right(), left.bottom(), 26.0),
                corner(left.x, left.bottom(), 7.0),
            ]) {
                canvas.fill_shape(&band, back);
            }
            let icon = Rect::new(left.x + 4.0, left.y + 2.5, 22.0, 22.0);
            let parent = item.path.parent();
            let entry = self
                .pane()
                .column()
                .filter(|column| Some(column.path.as_path()) == parent)
                .and_then(|column| column.entry(column.row_named(item.path.file_name()?)?))
                .cloned();
            if let Some(entry) = entry {
                self.paint_file_icon(canvas, &entry, &item.path, icon);
            } else {
                canvas.icon(Icon::Page, icon, 1.4, theme.ink_soft);
            }
            let name = item.path.file_name().unwrap_or_default().to_string_lossy();
            canvas.text(&name, Rect::new(left.x + 32.0, left.y, left.w - 36.0, left.h), self.body(), theme.ink_soft);
            let new = item.name.to_string_lossy();
            canvas.text(&new, right.inset(11.0, 0.0), BODY_BOLD, if issue { theme.danger } else { theme.ink });
            self.hint(left, &name);
            self.hint(right, &new);
            self.speak(left, format!("{name} → {new}"), crate::aloud::Role::Text, false);
        }
        let foot = Rect::new(inner.x, inner.bottom() - 23.0, inner.w, 24.0);
        let info = names.message();
        let color = if names.problem.is_some() || names.unavailable { theme.danger } else { theme.ink_soft };
        let pages = if names.len() > names.rows {
            format!("{}–{} / {}", names.first + 1, names.first + names.rows, names.len())
        } else {
            String::new()
        };
        let label = if pages.is_empty() { String::from("Esc") } else { format!("{pages}    Esc") };
        let w = canvas.width(&label, SMALL) + 5.0;
        let cancel = Rect::new(foot.right() - w, foot.y, w, foot.h);
        canvas.text(&label, cancel, SMALL, theme.ink_soft);
        self.react(cancel, Target::Names(Name::Cancel));
        canvas.text(&info, Rect { w: foot.w - w - 10.0, ..foot }, SMALL, color);
        self.speak(foot, info, crate::aloud::Role::Text, false);
        self.batch = Some(names);
    }

    pub(super) fn paint_held(&mut self, canvas: &mut Canvas) {
        let Some(Dialog::Held(h)) = self.dialogs.front() else {
            return;
        };
        let holder = h.holder();
        let title = (words().held_by)(&holder.name);
        let path = h.retry.paths.first().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy().into_owned();
        let note = h.note();
        let program = holder.program.clone();
        let trash = matches!(
            h.retry.request,
            trellis_actions::api::Request::Recycle { .. } | trellis_actions::api::Request::DeleteForever { .. }
        );
        let labels = h.labels();
        let enabled: Vec<_> = (0..labels.len()).map(|i| h.enabled(i)).collect();
        let theme = self.theme;
        let width = labels.iter().map(|s| (canvas.width(s, SMALL_BOLD) + 34.0).max(84.0) + 8.0).sum::<f32>()
            + if trash { 20.0 } else { 0.0 };
        let area = self.moment(canvas, (width + 34.0).clamp(410.0, 590.0), 188.0);
        let icon = Rect::new(area.x, area.y + 1.0, 38.0, 38.0);
        let key = program.map(|path| ThumbnailKey {
            path,
            modified: FileTime(0),
            size: 0,
            edge: (icon.w * canvas.scale()).round() as u32,
        });
        let picture = key.and_then(|key| match self.thumbnails.get_mut(&key) {
            Some((Thumbnail::Icon(picture) | Thumbnail::Picture(picture), used)) => {
                *used = self.frame;
                Some(picture.clone())
            }
            None => {
                self.wanted.push(key);
                None
            }
            _ => None,
        });
        if let Some(picture) = picture {
            canvas.picture(&picture, icon, 0.0, 1.0);
        } else {
            canvas.icon(Icon::App, icon.inset(2.0, 2.0), 1.6, theme.accent);
        }
        let heading = Rect::new(icon.right() + 12.0, icon.y, area.w - 52.0, 38.0);
        canvas.text(&title, heading, LABEL, theme.ink);
        self.hint(heading, &title);
        let file = Rect::new(area.x, area.y + 49.0, area.w, 23.0);
        canvas.text(&path, file, BODY_BOLD, theme.ink);
        self.hint(file, &path);
        let text = Rect::new(area.x, area.y + 73.0, area.w, 29.0);
        canvas.text(note, text, self.body(), theme.ink_soft);
        self.speak(heading, format!("{title}. {path}. {note}"), crate::aloud::Role::Text, false);
        let mut x = area.x;
        let mut left = area.w;
        for (i, name) in labels.iter().enumerate() {
            let others = labels[i + 1..].iter().map(|s| (canvas.width(s, SMALL_BOLD) + 26.0).max(68.0) + 8.0).sum::<f32>();
            let extra = if i == 1 && trash { 20.0 } else { 0.0 };
            let w = (canvas.width(name, SMALL_BOLD) + 34.0 + extra).max(84.0).min(left - others).max(50.0);
            let button = Rect::new(x, area.bottom() - 36.0, w, 36.0);
            let active = i == self.dialog_button;
            let primary = i == 0 && enabled[i];
            canvas.round(button, 10.0, if primary { theme.accent } else { theme.hover });
            if active && !primary {
                canvas.outline(button, 10.0, 1.5, theme.accent);
            }
            if self.hot(button) && enabled[i] {
                canvas.round(button, 10.0, theme.hover);
            }
            let ink = if !enabled[i] {
                theme.ink_faint
            } else if primary {
                theme.on_accent()
            } else {
                theme.ink
            };
            if extra > 0.0 {
                canvas.icon(Icon::Trash, Rect::new(button.x + 10.0, button.y + 10.0, 16.0, 16.0), 1.6, ink);
            }
            let label = Rect { x: button.x + extra, w: button.w - extra, ..button };
            canvas.text(name, label.inset(6.0, 0.0), SMALL_BOLD.aligned(Align::Center), ink);
            if enabled[i] {
                self.react(button, Target::Dialog(i));
            }
            self.hint(button, name);
            x += w + 8.0;
            left -= w + 8.0;
        }
    }
}
