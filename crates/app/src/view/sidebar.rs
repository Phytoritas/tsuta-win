//! Favourites and drives.

use super::*;
use crate::canvas::{Align, Keep};
use crate::format;
use crate::integrations::Place;
use crate::model::same_path;
use crate::settings::{Beginning, RECYCLE_BIN};
use std::path::Path;
use trellis_files::api::DriveKind;
use trellis_words::words;
use tsuta_ui::emblems::{Badge, Emblem, Location};

const FOOT: f32 = 46.0;
const ROW: f32 = 31.0;
const LABEL: Style = Style::new(12.0, Weight::Medium);

/// What stands before a name.
#[derive(Clone, Copy)]
enum Sign {
    Icon(Icon),
    Picture(Emblem),
    Dot(Color),
}

impl App {
    pub(super) fn paint_sidebar(&mut self, canvas: &mut Canvas, area: Rect) {
        let theme = self.theme;
        let choosing = self.choosing.is_some();
        let list = Rect { h: area.h - if choosing { 8.0 } else { FOOT }, ..area };
        self.sidebar_area = list;
        let recent = self.choosing.as_ref().map_or(0, |choosing| choosing.recent.len());
        let favorites = self.settings.favorites.len();
        let drives = self.drives.len();
        let (locations, linux) = self.extra_places();
        let tags = if choosing { 0 } else { self.tags.known.len() };
        let more = [recent, tags, linux.len()].into_iter().filter(|count| *count > 0).count() as f32;
        let rows = recent + favorites + 1 + drives + tags + locations.len() + linux.len();
        let content = 28.0 * 2.0 + rows as f32 * ROW + 14.0 + more * (14.0 + 28.0);
        self.sidebar_most = f64::from((content - list.h).max(0.0));
        self.sidebar_scroll.to = self.sidebar_scroll.to.clamp(0.0, self.sidebar_most);
        let chosen = self.chosen_place();
        canvas.clipped(list, |canvas| {
            let mut y = list.y - self.sidebar_scroll.at as f32;
            self.react(list, Target::FavoritesSpace);
            if recent > 0 {
                canvas.text(words().recent, Rect::new(18.0, y, list.w - 24.0, 28.0), LABEL, theme.ink_faint);
                y += 28.0;
            }
            for index in 0..recent {
                let area = Rect::new(8.0, y, list.w - 16.0, ROW - 1.0);
                self.paint_recent(canvas, area, list, index, chosen == Some(Target::Recent(index)));
                y += ROW;
            }
            if recent > 0 {
                y += 14.0;
            }
            canvas.text(words().favorites, Rect::new(18.0, y, list.w - 24.0, 28.0), LABEL, theme.ink_faint);
            y += 28.0;
            let rows = Rect::new(8.0, y, list.w - 16.0, ROW * favorites as f32);
            self.favorites_area = rows;
            for index in 0..favorites {
                self.paint_favorite(
                    canvas,
                    Rect::new(8.0, y, list.w - 16.0, ROW - 1.0),
                    list,
                    index,
                    chosen == Some(Target::Favorite(index)),
                );
                y += ROW;
            }
            if let Some((from, gap)) = self.carried {
                self.paint_gap(canvas, rows, from, gap);
            }
            y += 14.0;
            canvas.text(words().locations, Rect::new(18.0, y, list.w - 24.0, 28.0), LABEL, theme.ink_faint);
            y += 28.0;
            let target = Target::Command(Command::Computer);
            let sign = Sign::Picture(Emblem::Location(Location::Computer, self.usual_tone()));
            self.paint_place(
                canvas,
                Rect::new(8.0, y, list.w - 16.0, ROW - 1.0),
                list,
                sign,
                words().computer,
                target,
                chosen == Some(target),
                false,
            );
            y += ROW;
            for index in 0..drives {
                self.paint_drive(
                    canvas,
                    Rect::new(8.0, y, list.w - 16.0, ROW - 1.0),
                    list,
                    index,
                    chosen == Some(Target::Drive(index)),
                );
                y += ROW;
            }
            for item in locations.into_iter().chain(linux) {
                if item == Place::Linux(0) {
                    y += 14.0;
                    canvas.text("WSL", Rect::new(18.0, y, list.w - 24.0, 28.0), LABEL, theme.ink_faint);
                    y += 28.0;
                }
                let (area, target) = (Rect::new(8.0, y, list.w - 16.0, ROW - 1.0), Target::Place(item));
                if let Some(name) = self.integrations.name(item) {
                    let active = self
                        .integrations
                        .folder(item)
                        .is_some_and(|p| self.pane().root().is_some_and(|root| same_path(root, &p)));
                    let icon = match item {
                        Place::Linux(_) => self.location_icon(Location::Linux),
                        Place::Device(i) => {
                            self.badge(if self.integrations.devices[i].camera { Badge::Portable } else { Badge::Phone })
                        }
                        Place::Cloud(_) => None,
                    };
                    let sign = icon.map_or(Sign::Icon(item.sign()), Sign::Picture);
                    self.paint_place(canvas, area, list, sign, &name, target, active, false);
                    if let Some(folder) = self.integrations.folder(item) {
                        self.hint(area.overlap(list), &folder.display().to_string());
                    }
                }
                y += ROW;
            }
            if tags > 0 {
                y += 14.0;
                canvas.text(words().tags, Rect::new(18.0, y, list.w - 24.0, 28.0), LABEL, theme.ink_faint);
                y += 28.0;
            }
            for index in 0..tags {
                let (name, sign) = (self.tags.known[index].name.clone(), Sign::Dot(self.tags.known[index].shade()));
                let (area, target) = (Rect::new(8.0, y, list.w - 16.0, ROW - 1.0), Target::Tag(index));
                self.paint_place(canvas, area, list, sign, &name, target, chosen == Some(target), false);
                y += ROW;
            }
        });
        if !choosing {
            let gear = Rect::new(12.0, area.bottom() - FOOT + 6.0, 32.0, 32.0);
            let color = if self.settings_open.is_some() { theme.accent } else { theme.ink };
            self.icon_button(canvas, gear, Icon::Gear, 20.0, color, Target::Command(Command::Settings), words().settings);
        }

        let edge = Rect::new(area.right() - 3.0, area.y, 7.0, area.h);
        self.react(edge, Target::SidebarEdge);
        let held = self.press.is_some_and(|press| press.target == Target::SidebarEdge);
        if held || self.hot(edge) {
            canvas.round(Rect::new(area.right(), area.y + 8.0, 2.0, area.h - 24.0), 1.0, theme.accent.alpha(0.45));
        }
    }

    /// Where the carried favourite would go.
    fn paint_gap(&mut self, canvas: &mut Canvas, rows: Rect, from: usize, gap: usize) {
        if gap == from || gap == from + 1 {
            return;
        }
        let accent = self.theme.accent;
        let y = rows.y + ROW * gap as f32 - 0.5;
        canvas.outline(Rect::new(rows.x + 1.0, y - 3.5, 7.0, 7.0), 3.5, 2.0, accent);
        canvas.round(Rect::new(rows.x + 8.0, y - 1.0, rows.w - 10.0, 2.0), 1.0, accent);
    }

    /// The entry the open path starts from.
    fn chosen_place(&self) -> Option<Target> {
        if let Some(id) = self.find.as_ref().and_then(|find| find.tag) {
            return self.tags.known.iter().position(|tag| tag.id == id).map(Target::Tag);
        }
        if let (Some(choosing), Some(folder)) = (&self.choosing, self.chosen_folder())
            && let Some(index) = choosing.recent.iter().position(|recent| same_path(recent, &folder))
        {
            return Some(Target::Recent(index));
        }
        let pane = self.pane();
        if pane.computer.is_some() {
            return Some(Target::Command(Command::Computer));
        }
        let root = pane.root()?;
        let favorite = || {
            let known = self.settings.favorites.iter().position(|favorite| same_path(Path::new(&favorite.path), root));
            known.map(Target::Favorite)
        };
        let drive = || self.drives.iter().position(|drive| same_path(&drive.root, root)).map(Target::Drive);
        if pane.from_drive { drive().or_else(favorite) } else { favorite().or_else(drive) }
    }

    fn paint_place(
        &mut self,
        canvas: &mut Canvas,
        area: Rect,
        clip: Rect,
        sign: Sign,
        name: &str,
        target: Target,
        chosen: bool,
        dim: bool,
    ) {
        let theme = self.theme;
        let seen = area.overlap(clip);
        self.react(seen, target);
        if !self.covered && !seen.is_empty() && matches!(target, Target::Place(_) | Target::Command(Command::Computer)) {
            self.speak(seen, name.to_owned(), crate::aloud::Role::Button, false);
        }
        if self.drop.as_ref().is_some_and(|drop| drop.target == target) {
            canvas.round(area, 8.0, theme.accent_soft);
            canvas.outline(area, 8.0, 1.5, theme.accent);
        } else if chosen {
            canvas.round(area, 8.0, theme.side_chosen);
            canvas.outline(area, 8.0, 1.0, theme.side_edge);
        } else if self.hot(seen) {
            canvas.round(area, 8.0, if self.pressed(seen) { theme.press } else { theme.hover });
        }
        let color = if dim { theme.ink_faint } else { theme.ink };
        let place = Rect::new(area.x + 9.0, area.center().y - 9.5, 19.0, 19.0);
        match sign {
            Sign::Icon(icon) => {
                if let Target::Place(Place::Device(i)) = target
                    && let Some(picture) = self.integrations.devices.get(i).and_then(|device| device.icon.as_ref())
                {
                    canvas.picture(picture, canvas.snapped(place), 0.0, 1.0);
                } else {
                    canvas.icon(icon, place, 1.5, if chosen && !dim { theme.accent.mix(theme.ink, 0.35) } else { color });
                }
            }
            Sign::Picture(icon) => canvas.emblem(icon, place, 1.0),
            Sign::Dot(shade) => canvas.circle(place.center(), 5.5, shade),
        }
        let text = Rect::new(area.x + 37.0, area.y, area.w - 42.0, area.h);
        if matches!(&self.editing, Some(Editing { purpose: Purpose::Favorite(index), .. }) if Target::Favorite(*index) == target)
        {
            let frame = Rect::new(text.x - 6.0, area.y + 2.0, text.w + 6.0, area.h - 4.0);
            canvas.round(frame, 6.0, theme.popup);
            canvas.outline(frame, 6.0, 1.5, theme.accent.alpha(0.75));
            self.paint_field(canvas, frame.inset(6.0, 0.0), BODY, theme.ink);
            return;
        }
        if canvas.text(name, text, self.body().keeping(Keep::Ends), color) {
            self.hint(seen, name);
        }
    }

    fn paint_favorite(&mut self, canvas: &mut Canvas, area: Rect, clip: Rect, index: usize, chosen: bool) {
        let favorite = self.settings.favorites[index].clone();
        let icon = self
            .folder_tone(Path::new(&favorite.path), None)
            .map(Emblem::Folder)
            .or_else(|| self.place_icon(Path::new(&favorite.path)))
            .map(Sign::Picture)
            .unwrap_or_else(|| Sign::Icon(place_icon(&favorite.path)));
        let carried = self.carried.is_some_and(|(from, _)| from == index);
        self.paint_place(canvas, area, clip, icon, &favorite.name, Target::Favorite(index), chosen, carried);
        if self.tip.is_none() && favorite.path != RECYCLE_BIN {
            let mut favorites = self.settings.favorites.iter();
            let first = favorites.position(|favorite| Path::new(&favorite.path).is_absolute()) == Some(index);
            let opens = first && self.settings.beginning == Beginning::First && self.choosing.is_none();
            let more = if opens { words().first_hint } else { "" };
            self.hint(area.overlap(clip), &format!("{}{more}", favorite.path));
        }
    }

    fn paint_drive(&mut self, canvas: &mut Canvas, area: Rect, clip: Rect, index: usize, chosen: bool) {
        let drive = self.drives[index].clone();
        let icon = match drive.kind {
            DriveKind::System => Icon::Monitor,
            DriveKind::Fixed | DriveKind::Removable | DriveKind::Optical => Icon::Disk,
            DriveKind::Cloud => Icon::CloudDrive,
            DriveKind::Network => Icon::Share,
            DriveKind::Linked => Icon::Link,
        };
        let name = format!("{} {}:", drive.label, drive.letter);
        let sign = self.place_icon(&drive.root).map_or(Sign::Icon(icon), Sign::Picture);
        self.paint_place(canvas, area, clip, sign, &name, Target::Drive(index), chosen, !drive.ready);
        if matches!(drive.kind, DriveKind::Network | DriveKind::Linked) {
            let badge = if drive.kind == DriveKind::Linked { Badge::Shortcut } else { Badge::Shared };
            self.paint_mark(canvas, Rect::new(area.x + 9., area.center().y - 9.5, 19., 19.), badge, 1.);
        }
        let mut lines = Vec::new();
        if let Some(target) = &drive.target {
            lines.push(target.display().to_string());
        }
        if drive.ready && drive.capacity > 0 {
            lines.push((words().drive_free)(&format::size(drive.capacity), &format::size(drive.free)));
        } else if !drive.ready {
            lines.push(words().waiting.to_owned());
        }
        self.hint(area.overlap(clip), &lines.join("\n"));
    }

    /// A folder that was used lately. What it lies in stands behind its name, since many folders are called alike.
    fn paint_recent(&mut self, canvas: &mut Canvas, area: Rect, clip: Rect, index: usize, chosen: bool) {
        let Some(folder) = self.choosing.as_ref().and_then(|choosing| choosing.recent.get(index)).cloned() else {
            return;
        };
        let name = self.folder_name(&folder);
        let picture = self.folder_tone(&folder, None).map(Emblem::Folder).or_else(|| self.place_icon(&folder));
        let sign = picture.map_or(Sign::Icon(Icon::Clock), Sign::Picture);
        self.paint_place(canvas, area, clip, sign, &name, Target::Recent(index), chosen, false);
        let parent = folder.parent().map(|parent| self.folder_name(parent)).unwrap_or_default();
        let start = area.x + 37.0 + canvas.width(&name, self.body()) + 10.0;
        let room = Rect::new(start, area.y, area.right() - 9.0 - start, area.h);
        if room.w > 24.0 {
            canvas.text(&parent, room, LABEL.aligned(Align::Right), self.theme.ink_faint);
        }
        self.hint(area.overlap(clip), &folder.display().to_string());
    }
}

fn place_icon(path: &str) -> Icon {
    let lower = path.trim_end_matches('\\').to_lowercase();
    let last = lower.rsplit('\\').next().unwrap_or_default();
    match last {
        _ if path == RECYCLE_BIN => Icon::Trash,
        _ if lower.len() == 2 => Icon::Disk,
        "downloads" | "다운로드" => Icon::Download,
        "desktop" | "바탕 화면" => Icon::Desktop,
        "pictures" | "사진" | "그림" => Icon::Picture,
        "recent" => Icon::Clock,
        "videos" | "동영상" => Icon::Movie,
        "music" | "음악" => Icon::Music,
        _ if lower.rsplit_once('\\').is_some_and(|(parent, _)| parent.ends_with(":\\users")) => Icon::Home,
        _ => Icon::FolderLine,
    }
}
