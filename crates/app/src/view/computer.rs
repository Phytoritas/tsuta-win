//! The same live drives as in Locations, with a capacity bar where the disk reports a size.

use super::*;
use crate::aloud::Role;
use crate::canvas::{Align, Keep};
use crate::format;
use crate::model::Computer;
use trellis_files::api::{Drive, DriveKind};
use tsuta_ui::emblems::{Badge, Emblem};

impl App {
    pub(super) fn paint_computer(&mut self, canvas: &mut Canvas, pane: usize, area: Rect) {
        let area = area.inset(6., 3.);
        let count = self.drives.len();
        let shown = &mut self.tabs[self.tab].panes[pane];
        shown.area = area;
        let Some(computer) = &mut shown.computer else { return };
        if area.is_empty() {
            return;
        }
        let across = Computer::across(area.w);
        let content = Computer::content(area.w, count);
        let limit = (content - f64::from(area.h)).max(0.);
        computer.scroll.at = computer.scroll.at.clamp(0., limit);
        computer.scroll.to = computer.scroll.to.clamp(0., limit);
        let (scroll, letter) = (computer.scroll.at, computer.letter);
        self.react(area, Target::PaneSpace(pane));
        if count == 0 {
            let text = Rect::new(area.x, area.y + 30., area.w, 24.);
            canvas.text(words().no_drives, text, SMALL.aligned(Align::Center), self.theme.ink_soft);
            return;
        }
        let drives = self.drives.clone();
        let width = area.w / across as f32;
        canvas.clipped(area, |canvas| {
            for (i, drive) in drives.iter().enumerate() {
                let x = area.x + (i % across) as f32 * width;
                let y = area.y + (i / across) as f32 * Computer::HEIGHT - scroll as f32;
                let cell = canvas.snapped(Rect::new(x, y, width, Computer::HEIGHT).inset(5., 5.));
                let seen = cell.overlap(area);
                if !seen.is_empty() {
                    self.paint_volume(canvas, pane, drive, cell, seen, letter == Some(drive.letter));
                }
            }
            self.paint_thumb(canvas, area, area, scroll, content, self.theme.ink, Target::VolumeThumb(pane));
        });
    }

    fn paint_volume(&mut self, canvas: &mut Canvas, pane: usize, drive: &Drive, cell: Rect, seen: Rect, chosen: bool) {
        let theme = self.theme;
        let focused = chosen && self.tab().active == pane;
        let target = Target::Volume { pane, letter: drive.letter };
        self.react(seen, target);
        let back = if self.pressed(seen) {
            theme.press
        } else if self.hot(seen) {
            theme.hover
        } else if chosen {
            theme.accent_soft
        } else {
            theme.capsule
        };
        canvas.round(cell, 12., back);
        canvas.outline(cell, 12., 1., if focused { theme.accent } else { theme.capsule_edge });
        let icon = Rect::new(cell.x + 12., cell.center().y - 21., 42., 42.);
        let badge = match drive.kind {
            DriveKind::System => Some(Badge::System),
            DriveKind::Fixed => Some(Badge::Fixed),
            DriveKind::Removable => Some(Badge::Usb),
            DriveKind::Optical => Some(Badge::Optical),
            DriveKind::Network => Some(Badge::Remote),
            DriveKind::Cloud | DriveKind::Linked => None,
        };
        if let Some(badge) = badge {
            canvas.emblem(Emblem::Badge(badge, self.usual_tone()), icon, if drive.ready { 1. } else { 0.5 });
        } else {
            let sign = if drive.kind == DriveKind::Cloud { Icon::CloudDrive } else { Icon::Link };
            canvas.icon(sign, icon.centered(34., 34.), 1.7, theme.accent);
        }
        let x = icon.right() + 12.;
        let width = cell.right() - x - 15.;
        let name = format!("{} ({}:)", drive.label, drive.letter);
        let ink = if drive.ready { theme.ink } else { theme.ink_faint };
        let details = if drive.ready && drive.capacity > 0 {
            let used = 1. - drive.free.min(drive.capacity) as f32 / drive.capacity as f32;
            let bar = Rect::new(x, cell.center().y - 2., width, 5.);
            canvas.round(bar, 2.5, theme.line);
            if used > 0. {
                let color = if used > 0.92 { theme.danger } else { theme.accent };
                canvas.round(Rect { w: (width * used).max(4.).min(width), ..bar }, 2.5, color);
            }
            (words().drive_free)(&format::size(drive.capacity), &format::size(drive.free))
        } else if !drive.ready {
            words().waiting.to_owned()
        } else {
            drive.root.display().to_string()
        };
        let title = Rect::new(x, cell.y + 10., width, 20.);
        let info = Rect::new(x, cell.bottom() - 29., width, 19.);
        let cut = canvas.text(&name, title, BODY_BOLD.keeping(Keep::Ends), ink);
        if canvas.text(&details, info, SMALL, theme.ink_soft) || cut {
            self.hint(seen, &format!("{name}\n{details}"));
        }
        if self.spoken.is_some() && !self.covered {
            self.speak(seen, format!("{name} · {details}"), Role::Button, focused);
        }
    }
}
