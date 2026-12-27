//! Name, path, view, search and window buttons. The path is drawn for the lower pane as well.

use super::*;
use crate::canvas::{Align, Keep};
use crate::model::Tab;
use crate::settings::Group;
use trellis_words::words;
use tsuta_ui::emblems::{Emblem, Tone};

const CAPSULE: f32 = 30.0;
const CRUMB: Style = Style::new(14.5, Weight::Medium);
const CRUMB_LAST: Style = Style::new(15.0, Weight::Bold);

impl App {
    pub(super) fn paint_header(&mut self, canvas: &mut Canvas, frame: &Frame) {
        let theme = self.theme;
        let middle = HEADER / 2.0;
        let side = frame.sidebar.right();
        // The whole name fits beside the sign, however narrow the sidebar is.
        let (left, width, start, size) = match side {
            188.0.. => (18.0, 24.0, 51.0, 18.0),
            160.0.. => (14.0, 24.0, 46.0, 17.0),
            _ => (12.0, 22.0, 41.0, 15.5),
        };
        let sign = Rect::new(left, middle - width / 2.0, width, width);
        canvas.emblem(Emblem::Folder(Tone::Jade), sign, 1.0);
        let choosing = self.choosing.is_some();
        let style = Style::new(size, Weight::Semibold);
        if !choosing {
            let name = Rect::new(start, 0.0, side - start - 7.0, HEADER);
            canvas.text("Tsuta Trellis", name, style, theme.ink);
        }

        let mut right = self.paint_window_buttons(canvas) - 8.0;
        // In a narrow window the field unfolds when it is used.
        let mut find_width: f32 = if self.width > 900.0 || self.find.is_some() { 196.0 } else { 40.0 };
        // The question may extend beyond the sidebar. Let paint_crumbs shorten the middle
        // of the path first. Keep the arrows and room for the current folder even during search.
        let mut path = side;
        if let Some(question) = &self.choosing {
            const PATH: f32 = 4.0 + 72.0 + 66.0;
            let room = right - 12.0 - PATH;
            let wanted = side.max(start + canvas.width(&question.title, style).ceil() + 8.0);
            // Without the fonts of Windows 11 the question is a little wider.
            find_width = find_width.min((room - wanted).max(88.0));
            path = wanted.min(room - find_width);
            let name = Rect::new(start, 0.0, path - start - 7.0, HEADER);
            if canvas.text(&question.title, name, style, theme.ink) && self.hot(name) {
                let title = question.title.clone();
                self.hint(name, &title);
            }
        }
        self.paint_find_box(canvas, Rect::new(right - find_width, middle - CAPSULE / 2.0, find_width, CAPSULE));
        right -= find_width + 12.0;
        // Leave room for the history buttons when search unfolds over the view controls.
        if !choosing && right - side >= 240.0 {
            self.paint_view_switch(canvas, Rect::new(right - 68.0, middle - CAPSULE / 2.0, 68.0, CAPSULE));
            right -= 68.0 + 10.0;
            self.paint_view_menu(canvas, Rect::new(right - 38.0, middle - CAPSULE / 2.0, 38.0, CAPSULE));
            right -= 38.0 + 14.0;
        }
        if right - path >= 100.0 {
            self.paint_path(canvas, 0, Rect::new(path + 4.0, 0.0, right - path - 4.0, HEADER));
        }
        if let Some(bar) = frame.lower_bar {
            let line = Rect::new(bar.x - 4.0, bar.y, bar.w, 1.0);
            canvas.fill(line, theme.rim.fade(if theme.dark { 0.5 } else { 0.8 }));
            self.paint_path(canvas, 1, Rect::new(bar.x + 4.0, bar.y + 1.0, bar.w - 20.0, bar.h - 1.0));
        }
    }

    /// Returns where the buttons begin.
    fn paint_window_buttons(&mut self, canvas: &mut Canvas) -> f32 {
        const WIDTH: f32 = 44.0;
        let theme = self.theme;
        let middle = if self.maximized { Icon::Restore } else { Icon::Maximize };
        let buttons = [(Icon::Minimize, Target::Minimize), (middle, Target::Maximize), (Icon::Close, Target::Close)];
        // A window that waits for an answer can only be closed.
        let buttons = if self.choosing.is_some() { &buttons[2..] } else { &buttons[..] };
        let start = self.width - WIDTH * buttons.len() as f32 - 6.0;
        for (index, (icon, target)) in buttons.iter().copied().enumerate() {
            let last = index + 1 == buttons.len();
            let area = Rect::new(start + WIDTH * index as f32, 0.0, WIDTH + if last { 6.0 } else { 0.0 }, HEADER - 8.0);
            self.react(area, target);
            let pill = Rect::new(area.x + 3.0, HEADER / 2.0 - 15.0, WIDTH - 6.0, 30.0);
            let hot = self.hot(area) || self.hover == Some(target) && !self.covered;
            if hot {
                let back = if last { Color::rgb(0xD9382E) } else { theme.hover };
                canvas.round(pill, 8.0, back);
            }
            let color = if hot && last { Color::rgb(0xFFFFFF) } else { theme.ink };
            canvas.icon(icon, pill.centered(18.0, 18.0), 1.3, color);
        }
        start
    }

    fn paint_view_switch(&mut self, canvas: &mut Canvas, area: Rect) {
        let theme = self.theme;
        self.capsule(canvas, area);
        let split = self.tab().split;
        let half = area.w / 2.0;
        let choices = [
            (Icon::Columns, Command::OneView, !split, words().one_view),
            (Icon::Split, Command::SplitView, split, words().split_view),
        ];
        for (index, (icon, command, chosen, hint)) in choices.into_iter().enumerate() {
            let part = Rect::new(area.x + half * index as f32, area.y, half, area.h);
            self.react(part, Target::Command(command));
            if chosen || self.hot(part) {
                let back = if chosen { theme.accent_soft } else { theme.hover };
                canvas.round(part.inset(3.0, 3.0), CAPSULE / 2.0 - 3.0, back);
            }
            let color = if chosen { theme.accent } else { theme.ink_soft };
            canvas.icon(icon, part.centered(19.0, 19.0), 1.5, color);
            self.hint(part, hint);
        }
    }

    /// How files are put together and sorted. The button shows whether they stand in groups.
    fn paint_view_menu(&mut self, canvas: &mut Canvas, area: Rect) {
        let theme = self.theme;
        self.capsule(canvas, area);
        self.react(area, Target::Command(Command::ViewMenu));
        let grouped = self.settings.group != Group::None;
        if grouped || self.hot(area) {
            let back = if grouped { theme.accent_soft } else { theme.hover };
            canvas.round(area.inset(3.0, 3.0), CAPSULE / 2.0 - 3.0, back);
        }
        let color = if grouped { theme.accent } else { theme.ink_soft };
        canvas.icon(Icon::Group, area.centered(19.0, 19.0), 1.5, color);
        let hint = match self.settings.group {
            Group::None => words().group_hint,
            Group::Extension => words().extension_hint,
            Group::Modified => words().date_hint,
        };
        self.hint(area, hint);
    }

    fn paint_find_box(&mut self, canvas: &mut Canvas, area: Rect) {
        let theme = self.theme;
        let editing = matches!(&self.editing, Some(Editing { purpose: Purpose::Find, .. }));
        self.capsule(canvas, area);
        self.react(area, Target::FindBox);
        if editing {
            canvas.outline(area, area.h / 2.0, 1.5, theme.accent.alpha(0.7));
        } else if self.hot(area) {
            canvas.round(area, area.h / 2.0, theme.hover);
        }
        let narrow = area.w < 60.0;
        let icon = if narrow { area.centered(17.0, 17.0) } else { Rect::new(area.x + 11.0, area.center().y - 8.5, 17.0, 17.0) };
        canvas.icon(Icon::Search, icon, 1.5, theme.ink_soft);
        let choosing = self.choosing.is_some();
        let hint = if choosing { words().folder_hint } else { words().search_hint };
        self.hint(area, hint);
        if narrow {
            return;
        }
        let text = Rect::new(area.x + 36.0, area.y, area.w - 36.0 - 30.0, area.h);
        let style = Style::new(13.5, Weight::Medium);
        let typed = self.find.as_ref().map(|find| find.text.clone()).filter(|text| !text.is_empty());
        let tag = self.find.as_ref().and_then(|find| self.tags.get(find.tag?)).cloned();
        if let Some(tag) = &tag {
            canvas.circle(Point { x: text.x + 5.0, y: area.center().y }, 5.0, tag.shade());
            canvas.text(&tag.name, Rect { x: text.x + 16.0, w: text.w - 16.0, ..text }, style, theme.ink);
        } else if typed.is_none() {
            let inside = self.find.as_ref().is_some_and(|find| find.inside);
            let name =
                if choosing { words().search_folders } else { [words().search, words().search_content][usize::from(inside)] };
            canvas.text(name, text, style, theme.ink_faint);
        }
        if editing {
            self.paint_field(canvas, text, style, theme.ink);
        } else if let Some(typed) = &typed {
            canvas.text(typed, text, style, theme.ink);
        }
        if self.find.is_some() {
            let clear = Rect::new(area.right() - 28.0, area.y + 3.0, 24.0, area.h - 6.0);
            self.icon_button(canvas, clear, Icon::Close, 14.0, theme.ink_soft, Target::ClearFind, words().close_search);
        }
    }

    /// Back, forward and the folders on the way.
    fn paint_path(&mut self, canvas: &mut Canvas, pane: usize, area: Rect) {
        let theme = self.theme;
        let middle = area.center().y;
        let capsule = Rect::new(area.x + 2.0, middle - CAPSULE / 2.0, 60.0, CAPSULE);
        self.capsule(canvas, capsule);
        let shown = &self.tab().panes[pane];
        let finds = self.find.as_ref().is_some_and(|find| find.pane == pane);
        let ways = [
            (Icon::Left, false, finds || !shown.back.is_empty(), words().back),
            (Icon::Right, true, !shown.forward.is_empty(), words().forward),
        ];
        for (index, (icon, forward, enabled, hint)) in ways.into_iter().enumerate() {
            let part = Rect::new(capsule.x + 30.0 * index as f32, capsule.y, 30.0, CAPSULE);
            self.react(part, if enabled { Target::History { pane, forward } } else { Target::Blank });
            if enabled && self.hot(part) {
                canvas.round(part.inset(3.0, 3.0), 12.0, theme.hover);
                self.hint(part, hint);
            }
            let color = if enabled { theme.ink } else { theme.ink_faint.fade(0.45) };
            canvas.icon(icon, part.centered(18.0, 18.0), 1.7, color);
        }

        let start = capsule.right() + 10.0;
        let room = Rect::new(start, area.y, area.right() - start, area.h);
        let is_active = self.tab().active == pane;
        if is_active && matches!(&self.editing, Some(Editing { purpose: Purpose::Path, .. })) {
            let frame = Rect::new(room.x, middle - 16.0, room.w, 32.0);
            canvas.round(frame, 9.0, theme.popup);
            canvas.outline(frame, 9.0, 1.5, theme.accent.alpha(0.75));
            self.paint_field(canvas, frame.inset(10.0, 0.0), BODY, theme.ink);
            return;
        }
        self.paint_crumbs(canvas, pane, room, is_active && self.tab().split);
    }

    fn paint_crumbs(&mut self, canvas: &mut Canvas, pane: usize, room: Rect, underline: bool) {
        const GAP: f32 = 16.0;
        const PAD: f32 = 6.0;
        let theme = self.theme;
        let shown = &self.tab().panes[pane];
        let from_drive = shown.from_drive;
        let count = shown.columns.len();
        let labels: Vec<String> = shown
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| match index {
                0 => self.label(&column.path, from_drive),
                _ => column.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            })
            .collect();
        let style = |index: usize| {
            if index + 1 == count { CRUMB_LAST } else { CRUMB }
        };
        const SIGN: f32 = 24.0;
        let icons: Vec<_> = shown.columns.iter().map(|column| self.place_icon(&column.path)).collect();
        let widths: Vec<f32> = labels
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let extra = if icons[index].is_some() { SIGN } else { 0.0 };
                canvas.width(label, style(index)) + PAD * 2.0 + 1.0 + extra
            })
            .collect();
        // Folders in the middle give way first, then the start, never the open folder.
        let mut left_out = 0..0;
        let total = |out: &std::ops::Range<usize>| {
            let shown: f32 =
                widths.iter().enumerate().filter(|(index, _)| !out.contains(index)).map(|(_, width)| width + GAP).sum();
            shown - GAP + if out.is_empty() { 0.0 } else { 20.0 + GAP }
        };
        while total(&left_out) > room.w && left_out.len() + 1 < count {
            left_out = if left_out.is_empty() {
                let first = usize::from(count > 2);
                first..first + 1
            } else if left_out.end + 1 < count {
                left_out.start..left_out.end + 1
            } else {
                0..left_out.end
            };
        }
        let mut x = room.x;
        for (index, label) in labels.iter().enumerate() {
            let last = index + 1 == count;
            if left_out.contains(&index) {
                // At minimum width the ellipsis itself can crowd out the folder name.
                if index == left_out.start && (total(&left_out) <= room.w || self.choosing.is_none() && room.w >= 100.0) {
                    let names = labels[left_out.clone()].join(" › ");
                    let dots = Rect::new(x, room.y, 20.0, room.h);
                    canvas.text("…", dots, CRUMB.aligned(Align::Center), theme.ink_soft);
                    self.hint(dots, &names);
                    x = dots.right();
                    canvas.icon(Icon::Right, Rect::new(x + 1.0, room.center().y - 7.0, 14.0, 14.0), 1.7, theme.ink_soft);
                    x += GAP;
                }
                continue;
            }
            let width = widths[index].min((room.right() - x).max(30.0));
            let area = Rect::new(x, room.center().y - 15.0, width, 30.0);
            let target = Target::Crumb { pane, column: index };
            self.react(area, target);
            if self.drop.as_ref().is_some_and(|drop| drop.target == target) {
                canvas.round(area, 8.0, theme.accent_soft);
                canvas.outline(area, 8.0, 1.5, theme.accent);
            } else if self.hot(area) {
                canvas.round(area, 8.0, if self.pressed(area) { theme.press } else { theme.hover });
            }
            let mut text = Rect::new(area.x + PAD, area.y, area.w - PAD * 2.0 + 1.0, area.h);
            if let Some(icon) = icons[index].filter(|_| text.w >= SIGN + 24.0) {
                canvas.emblem(icon, Rect::new(text.x, area.center().y - 10.0, 20.0, 20.0), 1.0);
                text.x += SIGN;
                text.w -= SIGN;
            }
            let color = if last { theme.ink } else { theme.ink_soft };
            let cut = canvas.text(label, text, style(index).keeping(Keep::Ends), color);
            if cut {
                self.hint(area, label);
            }
            if last && underline {
                canvas.round(Rect::new(text.x, area.bottom() - 2.0, text.w - 1.0, 2.0), 1.0, theme.accent);
            }
            x = area.right();
            if !last {
                canvas.icon(Icon::Right, Rect::new(x + 1.0, room.center().y - 7.0, 14.0, 14.0), 1.7, theme.ink_soft);
                x += GAP;
            }
        }
    }

    pub(super) fn paint_tabs(&mut self, canvas: &mut Canvas, area: Rect) {
        let theme = self.theme;
        let count = self.tabs.len();
        let width = ((area.w - 60.0) / count as f32).clamp(70.0, 190.0);
        let mut x = area.x + 6.0;
        let label = |app: &App, tab: &Tab| {
            let pane = tab.pane();
            let folder = pane.folder()?;
            Some(app.label(folder, pane.from_drive))
        };
        for index in 0..count {
            let place = Rect::new(x, area.y + 3.0, width - 4.0, 28.0);
            let chosen = index == self.tab;
            self.react(place, Target::Tab(index));
            let hot = self.hot(place);
            if chosen || hot {
                canvas.round(place, 8.0, if chosen { theme.capsule.mix(theme.accent_soft, 0.35) } else { theme.hover });
            }
            if chosen {
                canvas.outline(place, 8.0, 1.0, theme.capsule_edge);
            }
            let name = label(self, &self.tabs[index]).unwrap_or_default();
            let text = Rect::new(place.x + 12.0, place.y, place.w - 36.0, place.h);
            let color = if chosen { theme.ink } else { theme.ink_soft };
            let style = if chosen { SMALL_BOLD } else { SMALL };
            if canvas.text(&name, text, style.keeping(Keep::Ends), color) {
                self.hint(place, &name);
            }
            if chosen || hot {
                let close = Rect::new(place.right() - 24.0, place.y + 4.0, 20.0, 20.0);
                self.icon_button(canvas, close, Icon::Close, 12.0, theme.ink_soft, Target::CloseTab(index), words().close_tab);
            }
            x += width;
        }
        let add = Rect::new(x, area.y + 3.0, 28.0, 28.0);
        self.icon_button(canvas, add, Icon::Plus, 15.0, theme.ink_soft, Target::Command(Command::NewTab), words().new_tab);
    }
}
