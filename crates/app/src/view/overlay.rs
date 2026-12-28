//! Menus, settings and questions above the rest of the window.

use super::*;
use crate::canvas::{Align, Frost, Keep};
use crate::format;
use crate::settings::{Beginning, Group, Look};
use crate::tags::COLORS;
use trellis_actions::api::{Conflict, Doomed, Side};
use trellis_files::api::FileTime;
use trellis_words::words;
use tsuta_ui::emblems::Emblem;

const TITLE: Style = Style::new(16.0, Weight::Bold);
const TEXT: Style = Style::new(13.5, Weight::Medium);

impl App {
    /// The ground of everything that floats.
    pub(super) fn paint_card(&mut self, canvas: &mut Canvas, frost: Option<Frost>, area: Rect, radius: f32, spread: f32) {
        let theme = self.theme;
        canvas.shadow(area, radius, spread, theme.shadow.alpha(if theme.dark { 0.6 } else { 0.3 }));
        match frost {
            Some(frost) => {
                canvas.frosted(&frost, area, radius);
                canvas.round(area, radius, theme.card);
                canvas.outline(area.inset(1.0, 1.0), radius - 1.0, 1.0, theme.rim.fade(if theme.dark { 0.12 } else { 0.8 }));
            }
            None => canvas.round(area, radius, theme.popup),
        }
        canvas.outline(area, radius, 1.0, theme.popup_edge);
        self.react(area, Target::Blank);
    }

    pub(super) fn paint_menu(&mut self, canvas: &mut Canvas) {
        const ROW: f32 = 31.0;
        const LINE: f32 = 9.0;
        const PAD: f32 = 6.0;
        let theme = self.theme;
        let Some(menu) = &self.menu else { return };
        let (at, lead, opened) = (menu.at, menu.lead, menu.opened);
        let entries = menu.entries.clone();
        let keys = SMALL.aligned(Align::Right);
        let dot = |entry: &MenuEntry| if entry.dot.is_some() { 18.0 } else { 0.0 };
        let widths = entries.iter().map(|entry| dot(entry) + canvas.width(&entry.text, TEXT) + canvas.width(entry.keys, keys));
        let palette = entries.first().is_some_and(|e| matches!(e.command, Command::Colour(_)));
        let widest = (widths.fold(0.0, f32::max) + 42.0 + 14.0 + 34.0).max(210.0);
        let column_height = |rows: &[MenuEntry]| {
            let lines = rows.iter().skip(1).filter(|e| e.line_before).count() as f32;
            rows.len() as f32 * ROW + lines * LINE + PAD * 2.0
        };
        // Keep the last commands in reach even in the smallest window.
        let mut count = entries.len().max(1);
        while count > 1 && entries.chunks(count).any(|rows| column_height(rows) > self.height - 12.0) {
            count = count.div_ceil(2);
        }
        let columns = entries.len().div_ceil(count).max(1) as f32;
        let width = if palette { 324.0 } else { (columns * widest).min(self.width - 12.0) };
        let height = if palette { 192.0 } else { entries.chunks(count).map(column_height).fold(0.0, f32::max) };
        let mut area = Rect::new(at.x, at.y, width, height);
        if area.right() > self.width - 6.0 {
            area.x = (at.x - width).max(6.0);
        }
        if area.bottom() > self.height - 6.0 {
            area.y = (at.y - height).max((self.height - height - 6.0).min(at.y)).max(6.0);
        }
        let arrival = self.arrival(opened);
        let all = Rect::new(0.0, 0.0, self.width, self.height);
        self.react(all, Target::Dismiss);
        let frost = canvas.frost(area);
        canvas.faded(all, arrival, |canvas| {
            self.paint_card(canvas, frost, area, 11.0, 22.0);
            if palette {
                self.paint_colours(canvas, area, &entries, lead);
                return;
            }
            let mut y = area.y + PAD;
            for (index, entry) in entries.iter().enumerate() {
                let x = area.x + (index / count) as f32 * width / columns;
                if index % count == 0 {
                    y = area.y + PAD;
                    if index != 0 {
                        canvas.fill(Rect::new(x, y + PAD, 1.0, height - 4.0 * PAD), theme.line);
                    }
                } else if entry.line_before {
                    canvas.fill(Rect::new(x + 12.0, y + LINE / 2.0, width / columns - 24.0, 1.0), theme.line);
                    y += LINE;
                }
                let row = Rect::new(x + PAD, y, width / columns - PAD * 2.0, ROW);
                self.react(row, if entry.enabled { Target::Menu(index) } else { Target::Blank });
                if entry.enabled && lead == Some(index) {
                    canvas.round(row, 7.0, theme.accent_soft);
                }
                let strength = if entry.enabled { 1.0 } else { 0.4 };
                let sign = Rect::new(row.x + 9.0, row.center().y - 8.5, 17.0, 17.0);
                if entry.checked {
                    canvas.icon(Icon::Check, sign, 1.7, theme.accent);
                } else if let Some(icon) = entry.icon.filter(|_| entry.dot.is_none()) {
                    canvas.icon(icon, sign, 1.4, theme.ink_soft.fade(strength));
                }
                let text = Rect::new(row.x + 36.0, row.y, row.w - 48.0, row.h);
                if let Some(shade) = entry.dot {
                    canvas.circle(Point { x: text.x + 5.0, y: row.center().y }, 5.5, shade);
                }
                let name = Rect { x: text.x + dot(entry), w: text.w - dot(entry), ..text };
                let name = Rect { w: name.w - canvas.width(entry.keys, keys), ..name };
                canvas.text(&entry.text, name, TEXT.keeping(Keep::Ends), theme.ink.fade(strength));
                canvas.text(entry.keys, text, keys, theme.ink_faint.fade(strength));
                if entry.command == Command::FolderColour {
                    canvas.icon(
                        Icon::Right,
                        Rect::new(row.right() - 24.0, row.center().y - 7.0, 14.0, 14.0),
                        1.5,
                        theme.ink_soft,
                    );
                }
                y += ROW;
            }
        });
    }

    fn paint_colours(&mut self, canvas: &mut Canvas, area: Rect, entries: &[MenuEntry], lead: Option<usize>) {
        let theme = self.theme;
        let sheet = area.inset(6.0, 6.0);
        for (i, entry) in entries.iter().enumerate() {
            let Command::Colour(tone) = entry.command else {
                continue;
            };
            let cell = if tone.is_some() {
                Rect::new(sheet.x + (i % 4) as f32 * 78.0, sheet.y + (i / 4) as f32 * 70.0, 78.0, 70.0)
            } else {
                canvas.fill(Rect::new(sheet.x + 6.0, sheet.y + 144.0, sheet.w - 12.0, 1.0), theme.line);
                Rect::new(sheet.x, sheet.y + 149.0, sheet.w, 31.0)
            };
            self.react(cell, Target::Menu(i));
            if lead == Some(i) {
                canvas.round(cell, 7.0, theme.accent_soft);
            }
            if let Some(tone) = tone {
                canvas.emblem(Emblem::Folder(tone), cell.centered(40.0, 40.0).moved(0.0, -10.0), 1.0);
                canvas.text(&entry.text, Rect::new(cell.x, cell.y + 43.0, cell.w, 21.0), SMALL.aligned(Align::Center), theme.ink);
            } else {
                canvas.icon(Icon::Undo, Rect::new(cell.x + 9.0, cell.y + 7.0, 17.0, 17.0), 1.5, theme.ink_soft);
                canvas.text(&entry.text, Rect::new(cell.x + 36.0, cell.y, cell.w - 48.0, cell.h), TEXT, theme.ink);
            }
        }
    }

    /// A tag gets its name and its colour.
    pub(super) fn paint_tag_card(&mut self, canvas: &mut Canvas) {
        const WIDTH: f32 = 262.0;
        const HEIGHT: f32 = 98.0;
        const STEP: f32 = 24.0;
        let Some(Editing { purpose: Purpose::Tag { id, color, at, .. }, field, .. }) = &self.editing else {
            return;
        };
        let (is_new, color, at, empty) = (id.is_none(), *color, *at, field.text().is_empty());
        let theme = self.theme;
        let mut area = Rect::new(at.x.min(self.width - WIDTH - 8.0).max(8.0), at.y, WIDTH, HEIGHT);
        if area.bottom() > self.height - 8.0 {
            area.y = (at.y - HEIGHT).max(8.0);
        }
        self.react(Rect::new(0.0, 0.0, self.width, self.height), Target::Dismiss);
        let frost = canvas.frost(area);
        self.paint_card(canvas, frost, area, 13.0, 24.0);
        let inner = area.inset(14.0, 14.0);
        let frame = Rect { h: 33.0, ..inner };
        canvas.round(frame, 8.0, theme.popup);
        canvas.outline(frame, 8.0, 1.5, theme.accent.alpha(0.75));
        let text = frame.inset(10.0, 0.0);
        if empty {
            canvas.text(words().tag_name, text, BODY, theme.ink_faint);
        }
        self.paint_field(canvas, text, BODY, theme.ink);

        let row = Rect::new(inner.x, inner.bottom() - 27.0, inner.w, 27.0);
        for (index, shade) in COLORS.into_iter().enumerate() {
            let place = Rect::new(row.x + STEP * index as f32, row.y, STEP, row.h);
            self.react(place, Target::TagColor(index));
            let ring = place.centered(19.0, 19.0);
            if index == color {
                canvas.outline(ring, ring.w / 2.0, 1.8, shade);
            }
            canvas.circle(place.center(), if index == color || self.hot(place) { 6.8 } else { 6.0 }, shade);
        }
        let name = if is_new { words().create } else { words().save };
        let width = canvas.width(name, SMALL_BOLD) + 24.0;
        let button = Rect::new(row.right() - width, row.y, width, row.h);
        self.react(button, Target::TagDone);
        canvas.round(button, row.h / 2.0, if self.hot(button) { theme.accent_soft.fade(1.7) } else { theme.accent_soft });
        canvas.text(name, button, SMALL_BOLD.aligned(Align::Center), theme.accent);
    }

    pub(super) fn paint_settings(&mut self, canvas: &mut Canvas) {
        let Some(opened) = self.settings_open else {
            return;
        };
        let column = 292.0f32.min((self.width - 94.0) / 2.0);
        let theme = self.theme;
        let height = 362.0;
        let area = Rect::new(12.0, self.height - 50.0 - height, column * 2.0 + 36.0 + 34.0, height);
        let area = Rect { y: area.y.max(8.0), ..area };
        let all = Rect::new(0.0, 0.0, self.width, self.height);
        let arrival = self.arrival(opened);
        self.react(all, Target::Dismiss);
        // The gear stays usable, so it closes the panel again.
        self.react(Rect::new(12.0, self.height - 40.0, 32.0, 32.0), Target::Command(Command::Settings));
        let frost = canvas.frost(area);
        canvas.faded(all, arrival, |canvas| {
            self.paint_card(canvas, frost, area, 14.0, 26.0);
            let inner = area.inset(18.0, 14.0);
            let left = Rect { w: column, ..inner };
            let right = Rect { x: inner.right() - column, ..left };
            canvas.fill(Rect::new(area.center().x - 0.5, inner.y + 4.0, 1.0, inner.h - 8.0), theme.line);

            canvas.text(words().appearance, Rect { h: 26.0, ..left }, TITLE, theme.ink);
            let row = |column: Rect, y: f32| Rect::new(column.x, y, column.w, 32.0);
            let mut y = inner.y + 36.0;
            let looks = [(words().system, Look::System), (words().light, Look::Light), (words().dark, Look::Dark)];
            let chosen = self.settings.look;
            let looks: Vec<_> = looks.iter().map(|(name, look)| (*name, Target::Look(*look), *look == chosen)).collect();
            self.paint_choices(canvas, row(left, y), words().theme, &looks);
            y += 41.0;
            let compact = self.settings.compact;
            let rows = [(words().normal, Target::Compact(false), !compact), (words().compact, Target::Compact(true), compact)];
            self.paint_choices(canvas, row(left, y), words().spacing, &rows);
            y += 41.0;
            let groups = [(words().none, Group::None), (words().extension, Group::Extension), (words().date, Group::Modified)];
            let chosen = self.settings.group;
            let groups: Vec<_> = groups.iter().map(|(name, group)| (*name, Target::Group(*group), *group == chosen)).collect();
            self.paint_choices(canvas, row(left, y), words().group_by, &groups);
            y += 43.0;
            self.paint_glass_slider(canvas, row(left, y));
            y += 43.0;
            let preview = self.settings.preview;
            self.paint_switch(canvas, row(left, y), words().preview, preview, Command::PreviewPanel);
            y += 31.0;
            let details = self.settings.details;
            self.paint_switch(canvas, row(left, y), words().date_size, details, Command::Details);
            y += 31.0;
            let hidden = self.settings.show_hidden;
            self.paint_switch(canvas, row(left, y), words().hidden, hidden, Command::ShowHidden);

            canvas.text(words().startup, Rect { h: 26.0, ..right }, TITLE, theme.ink);
            let mut y = inner.y + 36.0;
            let first = self.settings.beginning == Beginning::First;
            let choices = [
                (words().first_favorite, Target::Beginning(Beginning::First), first),
                (words().last_tabs, Target::Beginning(Beginning::Last), !first),
            ];
            self.paint_choices(canvas, row(right, y), words().start_at, &choices);
            y += 39.0;
            self.paint_switch(canvas, row(right, y), words().hide_tray, self.settings.tray, Command::Tray);
            y += 30.0;
            self.paint_switch(canvas, row(right, y), words().hotkey, self.settings.hotkey, Command::Hotkey);
            y += 30.0;
            let starts = self.starts_with_windows;
            self.paint_switch(canvas, row(right, y), words().start_windows, starts, Command::StartWithWindows);

            y += 30.0;
            self.paint_switch(canvas, row(right, y), words().open_folders, self.open_folders, Command::OpenFolders);
            y += 30.0;
            self.paint_switch(canvas, row(right, y), words().win_e, self.win_e, Command::WinE);
            for (index, line) in words().in_explorer.into_iter().enumerate() {
                let area = Rect::new(right.x, y + 33.0 + index as f32 * 16.0, column, 16.0);
                canvas.text(line, area, SMALL, theme.ink_soft);
            }

            let selected = self.settings.language;
            let mut choices = vec![("Windows", Target::Language(None), selected.is_none())];
            for &lang in trellis_words::Language::ALL {
                choices.push((lang.display_name(), Target::Language(Some(lang)), selected == Some(lang)));
            }
            self.paint_choices(canvas, row(left, inner.bottom() - 32.0), words().language, &choices);
            self.paint_switch(
                canvas,
                row(right, y + 70.0),
                words().external_tabs,
                self.settings.external_tabs,
                Command::ExternalTabs,
            );

            let foot = Rect::new(right.x, inner.bottom() - 30.0, right.w, 30.0);
            let version = concat!("Tsuta Trellis ", env!("CARGO_PKG_VERSION"));
            canvas.text(version, foot, SMALL, theme.ink_faint);
            let link =
                Rect::new(foot.x + canvas.width(version, SMALL) + 8.0, foot.y, canvas.width("GitHub", SMALL) + 10.0, foot.h);
            self.react(link, Target::GitHub);
            let color = if self.hot(link) { theme.accent } else { theme.ink_soft };
            canvas.text("GitHub", link, SMALL.aligned(Align::Center), color);
            let width = canvas.width(words().quit, SMALL_BOLD) + 26.0;
            let button = Rect { x: foot.right() - width, w: width, ..foot };
            self.react(button, Target::Command(Command::Quit));
            canvas.round(button, 9.0, if self.hot(button) { theme.press } else { theme.hover });
            canvas.text(words().quit, button, SMALL_BOLD.aligned(Align::Center), theme.ink);
            self.hint(button, words().quit_hint);
        });
    }

    fn paint_choices(&mut self, canvas: &mut Canvas, area: Rect, label: &str, choices: &[(&str, Target, bool)]) {
        let theme = self.theme;
        canvas.text(label, Rect { w: 70.0, ..area }, TEXT, theme.ink_soft);
        let track = Rect::new(area.x + 76.0, area.y, area.w - 76.0, area.h);
        canvas.round(track, 9.0, theme.hover);
        let width = track.w / choices.len() as f32;
        for (index, (name, target, chosen)) in choices.iter().enumerate() {
            let part = Rect::new(track.x + width * index as f32, track.y, width, track.h).inset(2.5, 2.5);
            self.react(part, *target);
            if *chosen {
                canvas.round(part, 7.0, if theme.dark { theme.accent_soft.fade(1.6) } else { Color::rgb(0xFFFFFF) });
                canvas.outline(part, 7.0, 1.0, theme.popup_edge);
            } else if self.hot(part) {
                canvas.round(part, 7.0, theme.hover);
            }
            let style = if *chosen { SMALL_BOLD } else { SMALL };
            canvas.text(name, part, style.aligned(Align::Center), if *chosen { theme.accent } else { theme.ink_soft });
        }
    }

    fn paint_glass_slider(&mut self, canvas: &mut Canvas, area: Rect) {
        let theme = self.theme;
        canvas.text(words().glass, Rect { w: 70.0, ..area }, TEXT, theme.ink_soft);
        let track = Rect::new(area.x + 76.0, area.y, area.w - 76.0, area.h);
        self.react(track, Target::Glass);
        let line = Rect::new(track.x + 10.0, track.center().y - 7.0, track.w - 20.0, 4.0);
        let glass = self.settings.glass;
        canvas.round(line, 2.0, theme.press);
        canvas.round(Rect { w: line.w * glass, ..line }, 2.0, theme.accent);
        let knob = Point { x: line.x + line.w * glass, y: line.center().y };
        canvas.circle(knob, 8.0, theme.accent);
        canvas.circle(knob, 5.5, if theme.dark { Color::rgb(0x10292F) } else { Color::rgb(0xFFFFFF) });
        let legend = Rect::new(line.x - 4.0, line.bottom() + 4.0, line.w + 8.0, 16.0);
        let style = Style::new(11.0, Weight::Medium);
        canvas.text(words().clear, legend, style, theme.ink_faint);
        canvas.text(words().opaque, legend, style.aligned(Align::Right), theme.ink_faint);
    }

    fn paint_switch(&mut self, canvas: &mut Canvas, area: Rect, label: &str, on: bool, command: Command) {
        let theme = self.theme;
        self.react(area, Target::Command(command));
        if self.spoken.is_some() && !self.covered {
            self.speak(area, label.into(), crate::aloud::Role::Switch(on), false);
        }
        canvas.text(label, Rect { w: area.w - 46.0, ..area }, TEXT, theme.ink);
        let track = Rect::new(area.right() - 38.0, area.center().y - 10.5, 38.0, 21.0);
        canvas.round(track, 10.5, if on { theme.accent } else { theme.off });
        let x = if on { track.right() - 10.5 } else { track.x + 10.5 };
        let knob = if on && theme.dark { Color::rgb(0x10292F) } else { Color::rgb(0xFFFFFF) };
        canvas.circle(Point { x, y: track.center().y }, 7.5, knob);
    }

    pub(super) fn paint_dialog(&mut self, canvas: &mut Canvas) {
        let Some(dialog) = self.dialogs.front() else {
            return;
        };
        let theme = self.theme;
        let all = Rect::new(0.0, 0.0, self.width, self.height);
        canvas.fill(all, Color::rgb(0x04110B).alpha(if theme.dark { 0.45 } else { 0.22 }));
        // Only the window itself can still be moved, resized and closed.
        let of_window = |target: &Target| matches!(target, Target::Title | Target::Minimize | Target::Maximize | Target::Close);
        let window: Vec<_> = self.areas.iter().filter(|(_, target)| of_window(target)).copied().collect();
        self.areas.push((all, Target::Blank));
        self.areas.extend(window);
        match dialog {
            Dialog::Delete { items, no_bin } => {
                let mut text = if *no_bin { words().permanent_only } else { words().bypass_bin }.to_owned();
                let name = |item: &Doomed| item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let title = match items.as_slice() {
                    [only] => (words().delete_one)(&name(only)),
                    several => (words().delete_many)(several.len() as u64),
                };
                if items.len() > 1 {
                    let names: Vec<_> = items.iter().take(3).map(name).collect();
                    text += &format!("\n\n{}", names.join(", "));
                    let more = items.len() - names.len();
                    if more > 0 {
                        text += &(words().and_more)(&format::count(more as u64));
                    }
                }
                let folder = items.first().and_then(|item| item.path.parent());
                text += &match folder.filter(|folder| items.iter().all(|item| item.path.parent() == Some(folder))) {
                    Some(folder) => (words().in_folder)(&folder.to_string_lossy()),
                    None => words().mixed_folders.to_owned(),
                };
                self.paint_question(canvas, &title, &text, &[(words().delete_forever, true), (words().cancel, false)]);
            }
            Dialog::Held(_) => self.paint_held(canvas),
            Dialog::Failures(failures) => {
                let lines: Vec<String> = failures
                    .iter()
                    .take(8)
                    .map(|failure| {
                        format!(
                            "{}\n{}",
                            failure.path.file_name().unwrap_or(failure.path.as_os_str()).to_string_lossy(),
                            failure.message
                        )
                    })
                    .collect();
                let more = failures.len().saturating_sub(8);
                let mut text = lines.join("\n\n");
                if more > 0 {
                    text.push_str(&(words().more_failures)(more));
                }
                self.paint_question(canvas, words().failures, &text, &[(words().close, false)]);
            }
            Dialog::Leave => {
                let text = words().wait_note;
                let buttons = [(words().close_when_done, false), (words().stop_work, true), (words().cancel, false)];
                self.paint_question(canvas, words().unfinished, text, &buttons);
            }
            Dialog::Conflict { conflict, for_all, .. } => {
                let (conflict, for_all) = (conflict.clone(), *for_all);
                self.paint_conflict(canvas, &conflict, for_all);
            }
        }
    }

    fn paint_question(&mut self, canvas: &mut Canvas, title: &str, text: &str, buttons: &[(&str, bool)]) {
        let theme = self.theme;
        let width = 440.0f32.min(self.width - 40.0);
        let inner_width = width - 48.0;
        let title_height = canvas.paragraph_height(title, inner_width, TITLE);
        let text_height = canvas.paragraph_height(text, inner_width, TEXT).min(self.height - 220.0);
        let height = 24.0 + title_height + 8.0 + text_height + 22.0 + 36.0 + 20.0;
        let area = Rect::new(0.0, 0.0, self.width, self.height).centered(width, height);
        let frost = canvas.frost(area);
        self.paint_card(canvas, frost, area, 16.0, 34.0);
        let inner = Rect::new(area.x + 24.0, area.y + 24.0, inner_width, height);
        canvas.paragraph(title, inner, TITLE, theme.ink);
        let place = Rect::new(inner.x, inner.y + title_height + 8.0, inner.w, text_height);
        canvas.clipped(place.inset(-2.0, 0.0), |canvas| canvas.paragraph(text, place, TEXT, theme.ink_soft));
        self.paint_buttons(canvas, Rect::new(inner.x, area.bottom() - 56.0, inner.w, 36.0), buttons, 0);
    }

    /// Buttons from the right, the first of the list on the very right.
    fn paint_buttons(&mut self, canvas: &mut Canvas, area: Rect, buttons: &[(&str, bool)], first: usize) {
        let theme = self.theme;
        let mut row = area;
        for (index, (name, danger)) in buttons.iter().enumerate() {
            let index = index + first;
            let color = if *danger { theme.danger } else { theme.accent };
            let colors = match index == self.dialog_button {
                true => (color, theme.on_accent()),
                false => (theme.hover, if *danger { theme.danger } else { theme.ink }),
            };
            let button = self.paint_button(canvas, row, name, colors, Target::Dialog(index));
            row.w = button.x - 8.0 - row.x;
        }
    }

    /// A button with words at the right end of the area, given the colours of its ground and its letters.
    pub(super) fn paint_button(
        &mut self,
        canvas: &mut Canvas,
        area: Rect,
        name: &str,
        (back, ink): (Color, Color),
        target: Target,
    ) -> Rect {
        let width = (canvas.width(name, SMALL_BOLD) + 34.0).max(84.0);
        let button = Rect::new(area.right() - width, area.y, width, area.h);
        self.react(button, target);
        canvas.round(button, 10.0, back);
        if self.hot(button) && target != Target::Blank {
            canvas.round(button, 10.0, self.theme.hover);
        }
        canvas.text(name, button, SMALL_BOLD.aligned(Align::Center), ink);
        button
    }

    fn paint_conflict(&mut self, canvas: &mut Canvas, conflict: &Conflict, for_all: bool) {
        let theme = self.theme;
        let width = 540.0f32.min(self.width - 40.0);
        let area = Rect::new(0.0, 0.0, self.width, self.height).centered(width, 304.0);
        let frost = canvas.frost(area);
        self.paint_card(canvas, frost, area, 16.0, 34.0);
        let inner = area.inset(24.0, 22.0);
        let folders = conflict.source.folder && conflict.target.folder;
        let name = conflict.target.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        canvas.text(words().conflict, Rect { h: 24.0, ..inner }, TITLE, theme.ink);
        let place = Rect::new(inner.x, inner.y + 27.0, inner.w, 22.0);
        canvas.text(&name, place, TEXT.keeping(Keep::Ends), theme.ink_soft);

        let half = (inner.w - 12.0) / 2.0;
        let newer = conflict.source.modified > conflict.target.modified;
        let cards = [(words().incoming, &conflict.source, newer), (words().existing, &conflict.target, !newer)];
        for (index, (label, side, newest)) in cards.into_iter().enumerate() {
            let card = Rect::new(inner.x + (half + 12.0) * index as f32, inner.y + 60.0, half, 82.0);
            canvas.round(card, 10.0, theme.hover);
            let text = card.inset(14.0, 10.0);
            canvas.text(label, Rect { h: 20.0, ..text }, SMALL, theme.ink_faint);
            canvas.text(
                &describe(side),
                Rect::new(text.x, text.y + 20.0, text.w, 21.0),
                Style::new(13.5, Weight::Bold),
                theme.ink,
            );
            let differs = conflict.source.modified != conflict.target.modified;
            let time = format::file_time(FileTime(side.modified));
            let time = if newest && differs { (words().newer)(&time) } else { time };
            canvas.text(&time, Rect::new(text.x, text.y + 41.0, text.w, 21.0), SMALL, theme.ink_soft);
        }
        let note = match (folders, conflict.recoverable) {
            (true, _) => words().merge_note,
            (false, true) => words().replace_note,
            (false, false) => words().no_bin_note,
        };
        let (new, old) = (&conflict.source, &conflict.target);
        let alike = !folders && new.size == old.size && new.modified == old.modified;
        let note = if alike { (words().same_time)(note) } else { note.to_owned() };
        let line = Rect::new(inner.x, inner.y + 150.0, inner.w, 22.0);
        if canvas.width(&note, SMALL) > line.w {
            canvas.paragraph(&note, Rect { y: line.y - 6.0, h: 34.0, ..line }, SMALL, theme.ink_faint);
        } else {
            canvas.text(&note, line, SMALL, theme.ink_faint);
        }

        let check = Rect::new(inner.x, inner.y + 178.0, 230.0, 26.0);
        self.react(check, Target::ForAll);
        let square = Rect::new(check.x, check.center().y - 9.0, 18.0, 18.0);
        canvas.round(square, 5.0, if for_all { theme.accent } else { theme.hover });
        canvas.outline(square, 5.0, 1.2, if for_all { theme.accent } else { theme.ink_faint });
        if for_all {
            canvas.icon(Icon::Check, square.inset(1.5, 1.5), 2.0, theme.on_accent());
        }
        canvas.text(words().apply_all, Rect::new(check.x + 27.0, check.y, 200.0, check.h), TEXT, theme.ink);

        let row = Rect::new(inner.x, area.bottom() - 56.0, inner.w, 36.0);
        let replace = if folders { words().merge } else { words().replace };
        self.paint_buttons(
            canvas,
            row,
            &[
                (replace, !folders && !conflict.recoverable),
                (words().keep_both, false),
                (words().skip, false),
                (words().cancel_all, false),
            ],
            0,
        );
    }
}

fn describe(side: &Side) -> String {
    if side.folder { words().folder.to_owned() } else { format::size(side.size) }
}
