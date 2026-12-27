//! A fixed heading and buttons leave the middle free to scroll at small heights.
use super::*;
use crate::aloud::Role;
use crate::canvas::{Align, Keep};
use crate::format;
use crate::properties::{Button as Key, Card, Tick};
use trellis_files::api::FileTime;

const TITLE: Style = Style::new(17.0, Weight::Bold);
const VALUE: Style = Style::new(13.5, Weight::Medium);

struct Row {
    label: &'static str,
    text: String,
    action: Option<(Key, &'static str)>,
}
impl Row {
    fn new(label: &'static str, text: impl Into<String>) -> Self {
        Self { label, text: text.into(), action: None }
    }
    fn with(mut self, key: Key, name: &'static str) -> Self {
        self.action = Some((key, name));
        self
    }
}

fn bytes(n: u64) -> String {
    if n < 1024 { format::size(n) } else { format!("{}   ({} B)", format::size(n), format::count(n)) }
}

impl App {
    fn property_rows(&self, card: &Card) -> Vec<Row> {
        let w = words();
        if let Some(volume) = &card.drive {
            return vec![
                Row::new(w.file_system, &volume.system),
                Row::new(w.capacity, bytes(volume.capacity)),
                Row::new(w.space_used, bytes(volume.capacity.saturating_sub(volume.free))),
                Row::new(w.space_free, bytes(volume.free)),
            ];
        }
        let Some(d) = card.details.as_ref() else { return vec![Row::new("", w.waiting)] };
        let single = card.paths.len() == 1;
        let mut rows = vec![Row::new(w.property_type, &d.kind)];
        if let Some(program) = &d.program {
            rows.push(Row::new(w.opens_with, program).with(Key::Program, w.default_apps));
        }
        if let Some(path) = &d.target {
            rows.push(Row::new(w.shortcut_target, path.display().to_string()).with(Key::Target, w.show_in_folder));
        }
        rows.push(match &d.location {
            Some(path) => Row::new(w.property_location, path.display().to_string()).with(Key::Copy, w.copy_path),
            None => Row::new(w.property_location, w.various_locations),
        });
        if d.mark.is_some() {
            let label = if card.confirm { w.unblock_confirm } else { w.internet_source };
            rows.push(Row::new(w.mark_security, label).with(Key::Unblock, w.unblock));
        }
        let totals = d.count.totals;
        let online_folder = single && d.entry.as_ref().is_some_and(|e| e.folder && e.online_only);
        if !single || d.entry.as_ref().is_some_and(|e| e.folder) {
            let note = if !totals.complete {
                w.counting
            } else if d.count.partial {
                w.partial_count
            } else {
                ""
            };
            if !online_folder {
                rows.push(Row::new(w.contents, format!("{}{note}", (w.folder_files)(totals.folders, totals.files))));
            }
        }
        if !online_folder {
            rows.push(Row::new(w.size, bytes(totals.bytes)));
        }
        if let Some(n) = d.disk {
            rows.push(Row::new(w.on_disk, bytes(n)));
        }
        if let Some(entry) = d.entry.as_ref().filter(|_| single) {
            if entry.online_only {
                rows.push(Row::new(w.storage, w.online_only));
            }
            if self.subject.path == card.paths[0] && self.subject.entry.as_ref() == Some(entry) {
                let facts = &self.subject.facts;
                if let Some((x, y)) = facts.pixels {
                    rows.push(Row::new(w.pixels, format!("{x} × {y}")));
                }
                if let Some(length) = facts.duration {
                    rows.push(Row::new(w.length, format::duration(length)));
                }
                let pages = match &self.subject.paper {
                    Some(paper) if !paper.has_ground() => None,
                    Some(paper) if paper.is_complete() => Some(paper.count() as u32),
                    _ => facts.pages,
                };
                if let Some(n) = pages {
                    rows.push(Row::new(w.pages, format::count(n.into())));
                }
            }
            for (label, date) in [(w.created, entry.created), (w.modified, entry.modified), (w.opened_date, d.accessed)] {
                let text = if date == FileTime(0) { "—".to_owned() } else { format::file_time(date) };
                rows.push(Row::new(label, text));
            }
        }
        rows
    }

    pub(super) fn paint_properties(&mut self, canvas: &mut Canvas) {
        let Some(mut card) = self.properties.take() else { return };
        let t = self.theme;
        let all = Rect::new(0.0, 0.0, self.width, self.height);
        if let Some(parts) = &mut self.spoken {
            parts.clear();
        }
        let detached = self.detached.is_some();
        if detached {
            self.react(Rect { h: 76.0, ..all }, Target::Title);
        } else {
            self.react(all, Target::Property(Key::Close));
            canvas.fill(all, Color::rgb(0x04110B).alpha(if t.dark { 0.36 } else { 0.18 }));
        }
        let rows = self.property_rows(&card);
        let naming = self.editing.is_some();
        let changing = card.dirty();
        let extra = if card.details.is_some() {
            46.0
        } else if card.drive.is_some() {
            30.0
        } else {
            0.0
        };
        let fixed = 34.0 + 64.0 + extra + 55.0;
        let margin = if !detached {
            28.0
        } else if self.notice.is_some() || self.is_busy() {
            STATUS
        } else {
            0.0
        };
        let room = (all.h - margin - fixed).max(26.0);
        let step = (room / rows.len() as f32).clamp(26.0, 32.0);
        card.rows = rows.len();
        card.visible = (((room + 0.01) / step).floor() as usize).clamp(1, card.rows);
        card.first = card.first.min(card.rows - card.visible);
        let inner = if detached {
            Rect { h: all.h - margin, ..all }.inset(19.0, 17.0)
        } else {
            self.moment(canvas, 514.0, fixed + step * card.visible as f32)
        };
        card.controls.clear();
        self.property_heading(canvas, &mut card, inner, naming, changing);
        let table = Rect::new(inner.x, inner.y + 64.0, inner.w, step * card.visible as f32);
        let rule = |y| canvas.fill(Rect::new(inner.x, y, inner.w, 1.0), t.line);
        rule(table.y - 5.0);
        let quiet = naming || changing;
        if !quiet {
            for (index, row) in rows.iter().enumerate() {
                if let Some((key, _)) = row.action {
                    card.controls.push(key);
                    if card.follow && card.focus == key {
                        card.first = card.first.min(index).max((index + 1).saturating_sub(card.visible));
                    }
                }
            }
        }
        card.follow = false;
        let scroll = card.visible < card.rows;
        let left = rows.iter().map(|r| canvas.width(r.label, SMALL)).fold(0.0, f32::max);
        let label = (left + 22.0).min(table.w * 0.38);
        for (i, row) in rows.iter().skip(card.first).take(card.visible).enumerate() {
            let area = Rect::new(table.x, table.y + i as f32 * step, table.w - if scroll { 10.0 } else { 0.0 }, step);
            self.property_row(canvas, &card, area, label, row, quiet);
        }
        if scroll {
            let unit = table.h / card.rows as f32;
            let thumb = Rect::new(table.right() - 3.0, table.y + card.first as f32 * unit, 3.0, unit * card.visible as f32);
            canvas.round(thumb, 1.5, t.ink_faint);
        }
        if let Some(volume) = &card.drive {
            let bar = Rect::new(table.x, table.bottom() + 10.0, table.w, 9.0);
            let used = volume.capacity.saturating_sub(volume.free) as f64 / volume.capacity.max(1) as f64;
            canvas.round(bar, 4.5, t.hover);
            if used > 0.0 {
                canvas.round(Rect { w: bar.w * used as f32, ..bar }, 4.5, t.accent);
            }
        } else if let Some(details) = &card.details {
            canvas.fill(Rect::new(table.x, table.bottom() + 5.0, table.w, 1.0), t.line);
            let mut x = table.x;
            let label = if details.count.totals.folders != 0 { words().files_read_only } else { words().property_read_only };
            for (key, tick, label) in
                [(Key::ReadOnly, card.read_only, label), (Key::Hidden, card.hidden, words().property_hidden)]
            {
                let Some(tick) = tick else { continue };
                let area = Rect::new(x, table.bottom() + 14.0, canvas.width(label, VALUE) + 38.0, 30.0);
                self.property_check(canvas, &card, area, key, tick, label, naming);
                if !naming {
                    card.controls.push(key);
                }
                x = area.right() + 12.0;
            }
        }
        let buttons = Rect::new(inner.x, inner.bottom() - 36.0, inner.w, 36.0);
        let done = if naming {
            words().rename
        } else if changing {
            words().property_apply
        } else {
            words().close
        };
        let second = if quiet { words().cancel } else { words().windows_properties };
        let other = if quiet { Key::Close } else { Key::Native };
        let primary = self.paint_button(canvas, buttons, done, (t.accent, t.on_accent()), Target::Property(Key::Done));
        let width = (canvas.width(second, SMALL_BOLD) + 34.0).max(84.0);
        let secondary =
            self.paint_button(canvas, Rect { w: width, ..buttons }, second, (t.hover, t.ink), Target::Property(other));
        for (area, key, label) in [(secondary, other, second), (primary, Key::Done, done)] {
            card.controls.push(key);
            self.property_focus(canvas, area, &card, key, label, Role::Button);
        }
        if !card.controls.contains(&card.focus) {
            card.focus = Key::Done;
        }
        self.properties = Some(card);
    }

    fn property_focus(&mut self, canvas: &Canvas, area: Rect, card: &Card, key: Key, label: &str, role: Role) {
        let active = card.focus == key;
        if active && key != Key::Done {
            canvas.outline(area, 8.0, 1.4, self.theme.accent);
        }
        self.speak(area, label.to_owned(), role, active);
    }

    fn property_heading(&mut self, canvas: &mut Canvas, card: &mut Card, inner: Rect, naming: bool, changing: bool) {
        let t = self.theme;
        let path = &card.paths[0];
        let icon = Rect::new(inner.x, inner.y, 48.0, 48.0);
        let single = card.paths.len() == 1;
        let entry = card.details.as_ref().and_then(|d| d.entry.as_ref()).filter(|_| single);
        let name = if let Some(volume) = &card.drive {
            if let Some(picture) = self.place_icon(path) {
                canvas.emblem(picture, icon, 1.);
            } else {
                canvas.icon(Icon::Disk, icon.inset(3.0, 3.0), 1.45, t.accent);
            }
            let label = if volume.name.is_empty() { words().local_disk } else { &volume.name };
            format!("{} ({})", label, path.display().to_string().trim_end_matches('\\'))
        } else if let Some(entry) = entry {
            self.paint_file_icon(canvas, entry, path, icon);
            entry.name.to_string_lossy().into_owned()
        } else if !single {
            canvas.icon(Icon::Copy, icon.inset(3.0, 3.0), 1.45, t.accent);
            (words().items)(card.paths.len() as u64)
        } else {
            self.spinner(canvas, icon.center(), 12.0, card.since);
            path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
        };
        let title = Rect::new(icon.right() + 12.0, icon.y, inner.w - 60.0, 20.0);
        let (heading, ink) = if self.editing.as_ref().is_some_and(|edit| crate::commands::invalid_name(edit.field.text())) {
            (words().invalid_chars, t.danger)
        } else {
            (words().properties, t.accent)
        };
        canvas.text(heading, title, SMALL_BOLD, ink);
        self.speak(title, heading.into(), Role::Text, false);
        let line = Rect::new(title.x - 6.0, title.bottom(), title.w + 6.0, 31.0);
        if naming {
            canvas.round(line, 7.0, t.popup);
            let text = self.editing.as_ref().unwrap().field.text().to_owned();
            self.paint_field(canvas, line.inset(7.0, 0.0), BODY_BOLD, t.ink);
            self.property_focus(canvas, line, card, Key::Name, words().name, Role::Field(text));
            card.controls.push(Key::Name);
        } else {
            let editable = entry.is_some() && !changing && path.to_str().is_some();
            if editable {
                self.react(line, Target::Property(Key::Name));
                if self.hot(line) {
                    canvas.round(line, 7.0, t.hover);
                }
                let pencil = Rect::new(line.right() - 24.0, line.y + 6.0, 18.0, 18.0);
                canvas.icon(Icon::Pencil, pencil, 1.65, t.ink_soft);
                card.controls.push(Key::Name);
                self.property_focus(canvas, line, card, Key::Name, &format!("{}  {name}", words().rename), Role::Button);
            } else {
                self.speak(line, name.clone(), Role::Text, false);
            }
            let body = Rect::new(title.x, line.y, title.w - if editable { 32.0 } else { 0.0 }, line.h);
            canvas.text(&name, body, TITLE.keeping(Keep::Ends), t.ink);
            self.hint(line, &name);
        }
    }

    fn property_row(&mut self, canvas: &mut Canvas, card: &Card, area: Rect, label: f32, row: &Row, quiet: bool) {
        let t = self.theme;
        let key = Rect { w: label - 10.0, ..area };
        if canvas.text(row.label, key, SMALL, t.ink_soft) {
            self.hint(key, row.label);
        }
        let mut end = area.right();
        if let Some((action, name)) = row.action.filter(|_| !quiet) {
            let copy = action == Key::Copy;
            let width = if copy { 32.0 } else { canvas.width(name, SMALL_BOLD) + 20.0 };
            let button = Rect::new(end - width, area.y + 1.5, width, area.h - 3.0);
            self.react(button, Target::Property(action));
            canvas.round(button, 7.0, if self.hot(button) { t.open } else { t.hover });
            if copy {
                let icon = if card.copied { Icon::Check } else { Icon::Copy };
                canvas.icon(icon, button.centered(17.0, 17.0), 1.7, t.accent);
                self.hint(button, name);
            } else {
                canvas.text(name, button, SMALL_BOLD.aligned(Align::Center), t.accent);
            }
            self.property_focus(canvas, button, card, action, name, Role::Button);
            end = button.x - 8.0;
        }
        let area = Rect::new(area.x + label, area.y, end - area.x - label, area.h);
        let style = if row.label == words().size { BODY_BOLD } else { VALUE };
        let color = if card.confirm && row.label == words().mark_security { t.danger } else { t.ink };
        if canvas.text(&row.text, area, style.keeping(Keep::Ends), color) {
            self.hint(area, &row.text);
        }
        self.speak(area, format!("{}  {}", row.label, row.text), Role::Text, false);
    }

    fn property_check(&mut self, canvas: &mut Canvas, card: &Card, area: Rect, key: Key, state: Tick, name: &str, quiet: bool) {
        let t = self.theme;
        if !quiet {
            self.react(area, Target::Property(key));
            if self.hot(area) {
                canvas.round(area, 7.0, t.hover);
            }
            self.property_focus(canvas, area, card, key, name, Role::Check(state));
        } else {
            self.speak(area, name.to_owned(), Role::Text, false);
        }
        let square = Rect::new(area.x + 5.0, area.y + 7.0, 16.0, 16.0);
        if state == Tick::Off {
            canvas.outline(square, 4.0, 1.4, t.ink_soft);
        } else {
            canvas.round(square, 4.0, t.accent);
            if state == Tick::On {
                canvas.icon(Icon::Check, square, 1.9, t.on_accent());
            } else {
                canvas.round(square.centered(9.0, 2.0), 1.0, t.on_accent());
            }
        }
        canvas.text(
            name,
            Rect::new(area.x + 29.0, area.y, area.w - 29.0, area.h),
            VALUE,
            if quiet { t.ink_faint } else { t.ink },
        );
    }
}
