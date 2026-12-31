//! The line below the lists. It tells what is chosen, what is running and what just happened.

use super::*;
use crate::canvas::Align;
use crate::format;
use trellis_actions::api::{ActionKind, ActionState, ActionStatus};
use trellis_words::words;

impl App {
    pub(super) fn paint_status(&mut self, canvas: &mut Canvas, area: Rect) {
        let jobs: Vec<(ActionStatus, f32)> = self.shown_jobs().take(3).map(|job| (job.status.clone(), job.part())).collect();
        for (index, (status, part)) in jobs.iter().enumerate() {
            self.paint_job(canvas, Rect::new(area.x, area.y + STATUS * index as f32, area.w, STATUS), status, *part);
        }
        let theme = self.theme;
        let line = Rect::new(area.x + 14.0, area.bottom() - STATUS, area.w - 28.0, STATUS - 4.0);
        if let Some(notice) = self.notice.clone() {
            let color = if notice.bad { theme.danger } else { theme.ink };
            let reserve = notice.action.map_or(0.0, |(name, _)| canvas.width(name, SMALL_BOLD) + 26.0);
            let full = canvas.width(&notice.text, SMALL);
            let width = full.min(line.w - reserve);
            if width < full {
                self.hint(line, &notice.text);
            }
            canvas.text(&notice.text, Rect { w: width + 1.0, ..line }, SMALL, color);
            if let Some((name, command)) = notice.action {
                let button = Rect::new(line.x + width + 8.0, line.center().y - 13.0, canvas.width(name, SMALL_BOLD) + 18.0, 26.0);
                self.react(button, Target::Command(command));
                canvas.round(button, 13.0, if self.hot(button) { theme.accent_soft.fade(1.7) } else { theme.accent_soft });
                canvas.text(name, button, SMALL_BOLD.aligned(Align::Center), theme.accent);
            }
            return;
        }
        if !jobs.is_empty() {
            return;
        }
        let mut text = line;
        let folder = self.found().map(|find| find.root.as_path()).or_else(|| self.pane().folder());
        if let Some(drive) = folder.and_then(|folder| self.drive_of(folder)).filter(|drive| drive.ready && drive.capacity > 0) {
            let free = (words().free)(&format::size(drive.free));
            let used = 1.0 - drive.free as f32 / drive.capacity as f32;
            let width = canvas.width(&free, SMALL);
            if line.w > 420.0 {
                canvas.text(&free, line, SMALL.aligned(Align::Right), theme.ink_faint);
                let bar = Rect::new(line.right() - width - 62.0, line.center().y - 2.0, 52.0, 4.0);
                text.w = bar.x - line.x - 12.0;
                canvas.round(bar, 2.0, theme.line);
                let color = if used > 0.92 { theme.danger } else { theme.accent.alpha(0.6) };
                canvas.round(Rect { w: (bar.w * used).max(4.0), ..bar }, 2.0, color);
            }
        }
        let status = self.status_text();
        if canvas.text(&status, text, SMALL, theme.ink_soft) {
            self.hint(text, &status);
        }
    }

    pub fn status_text(&self) -> String {
        if let Some(looking) = self.looking.as_ref().filter(|looking| self.now >= looking.since + QUIET)
            && looking.visit.is_none_or(|(pane, visit)| visit == self.visits[pane])
        {
            return (words().opening)(&looking.path.to_string_lossy());
        }
        if let Some(find) = self.found() {
            if find.text.trim().is_empty() && find.tag.is_none() {
                let start = self.label(&find.root, false);
                return match find.inside {
                    true => (words().enter_content)(&start),
                    false => (words().enter_name)(&start),
                };
            }
            let state = if find.complete && find.due.is_none() { "" } else { words().searching };
            let chosen = find.selection.chosen.len();
            let found = format::count(find.found.len() as u64);
            return match chosen {
                0 => (words().found)(&found, state),
                _ => (words().found_selected)(&found, &format::count(chosen as u64), state),
            };
        }
        let pane = self.pane();
        if pane.computer.is_some() {
            return (words().items_status)(self.drives.len() as u64, "", "");
        }
        let Some(last) = pane.columns.last() else {
            return String::new();
        };
        // A folder that was just opened is described by its content.
        let focus =
            pane.column().filter(|_| pane.focus + 1 == pane.columns.len() || pane.columns[pane.focus].selection.chosen.len() > 1);
        let shown = focus.unwrap_or(last);
        let Some(listing) = &shown.listing else {
            return String::new();
        };
        let count = listing.entries.len() as u64;
        let chosen = shown.selection.chosen.len();
        let more = if listing.complete { "" } else { words().loading };
        if chosen == 0 {
            let size = if listing.bytes > 0 { format!(" · {}", format::size(listing.bytes)) } else { String::new() };
            return (words().items_status)(count, &size, more);
        }
        let bytes = if chosen == listing.entries.len() && shown.selection.chosen.last().is_some_and(|&row| row < chosen) {
            listing.bytes
        } else {
            shown.chosen().filter(|entry| !entry.folder).map(|entry| entry.size).fold(0, u64::saturating_add)
        };
        let size = if bytes > 0 { format!(" · {}", format::size(bytes)) } else { String::new() };
        (words().items_selected)(count, &format::count(chosen as u64), &size, more)
    }

    /// Progress of one action, with the line filled by what is really done.
    fn paint_job(&mut self, canvas: &mut Canvas, area: Rect, status: &ActionStatus, part: f32) {
        let theme = self.theme;
        let line = Rect::new(area.x + 8.0, area.y + 1.0, area.w - 18.0, 3.0);
        canvas.round(line, 1.5, theme.accent.alpha(0.2));
        canvas.round(Rect { w: line.w * part, ..line }, 1.5, theme.accent);

        let y = area.y + 5.0;
        let text = Rect::new(area.x + 14.0, y, area.w - 100.0, area.h - 9.0);
        let deed = match status.kind {
            ActionKind::Copy => words().copying,
            ActionKind::Move => words().moving,
            ActionKind::Attributes => words().changing_attributes,
            ActionKind::Recycle => words().recycling,
            ActionKind::DeleteForever => words().deleting,
            ActionKind::Undo => words().undoing,
            ActionKind::Rename => words().renaming,
            ActionKind::NewFolder => words().creating,
        };
        let counted = |label: &str| match status.items_total {
            0 | 1 => label.to_owned(),
            all => (words().progress)(label, &format::count(status.items_done), &format::count(all)),
        };
        let state = match &status.state {
            ActionState::Preparing => words().preparing.to_owned(),
            ActionState::Paused => counted(words().paused),
            ActionState::Asking(_) => words().asking.to_owned(),
            _ => counted(deed),
        };
        let mut x = text.x;
        let mut write = |canvas: &mut Canvas, words: &str, style: Style, color: Color| {
            let width = canvas.width(words, style);
            if x + width <= text.right() {
                canvas.text(words, Rect::new(x, text.y, width + 2.0, text.h), style, color);
            }
            x += width + 22.0;
        };
        write(canvas, &state, Style::new(13.0, Weight::Bold), theme.ink);
        if status.bytes_total > 0 {
            write(canvas, &format::size_of(status.bytes_done, status.bytes_total), SMALL, theme.ink_soft);
        }
        if status.state == ActionState::Running {
            if status.bytes_per_second > 0 {
                write(canvas, &format!("{}/s", format::size(status.bytes_per_second)), SMALL, theme.ink_soft);
            }
            if let Some(time) = status.remaining {
                write(canvas, &format::remaining(time), SMALL, theme.ink_soft);
            }
        }
        if let Some(name) = status.current.as_ref().and_then(|path| path.file_name()) {
            write(canvas, &name.to_string_lossy(), SMALL, theme.ink_faint);
        }
        let paused = status.state == ActionState::Paused;
        let button = Rect::new(area.right() - 78.0, y, 32.0, area.h - 9.0);
        let (icon, hint) = if paused { (Icon::Play, words().resume) } else { (Icon::Pause, words().pause) };
        self.icon_button(canvas, button, icon, 18.0, theme.ink, Target::Pause(status.id), hint);
        self.icon_button(canvas, button.moved(34.0, 0.0), Icon::Close, 18.0, theme.ink, Target::Cancel(status.id), words().stop);
    }
}
