//! The columns with their files, and the branch that joins the open folders.

mod tiles;

use super::*;
use crate::canvas::{Align, Keep};
use crate::format::{self, Kind};
use crate::lines::Line;
use crate::model::{COLUMN_GAP, Column, same_path};
use crate::tags::Tag;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use trellis_actions::api::ActionState;
use trellis_files::api::{Entry, Place, Section, SectionKind, Thumbnail, ThumbnailKey};
use trellis_words::words;
use tsuta_ui::emblems::{Badge, Emblem};

const BRANCH: f32 = 5.5;
const FOLDER_ICON: f32 = 21.0;
const PAGE_ICON: f32 = 23.0;
const ICON_BOX: f32 = 28.0;
const DATE: f32 = 124.0;
const SIZE: f32 = 74.0;
/// What date and size need beside a name.
const DETAILS: f32 = DATE + SIZE + 36.0;
/// The narrowest and the widest column when all of them share the pane.
const SHARE: (f32, f32) = (160.0, 250.0);
/// What the last column gets at least. Its files are what the way through the folders leads to.
const LAST: f32 = 268.0;
/// So many columns fit into a pane before they become narrower.
const COLUMNS: usize = 4;
/// What the dot of a tag needs beside a name, and how many are shown when there is room.
const DOT: f32 = 11.0;
const DOTS: usize = 3;
/// The choice between names and contents above the results.
const SWITCH: f32 = 40.0;
/// The words around a hit below the name of the file.
const WORDS: f32 = 21.0;

/// How a row looks.
#[derive(Clone, Copy, Default)]
struct RowLook {
    chosen: bool,
    open: bool,
    dim: bool,
    details: bool,
    /// Names stand beside small pictures.
    pictures: bool,
    /// Nothing below shines through the sign.
    solid: bool,
}

impl RowLook {
    fn name_start(&self) -> f32 {
        name_start(self.pictures)
    }
}

/// Signs are smaller than the pictures of photos and films, so names can come closer to them.
fn name_start(pictures: bool) -> f32 {
    if pictures { 43.0 } else { 38.0 }
}

impl App {
    pub(super) fn paint_panes(&mut self, canvas: &mut Canvas, frame: &Frame) {
        let split = self.tab().split;
        let visible = if split { 2 } else { 1 };
        for (pane, &area) in frame.panes.iter().take(visible).enumerate() {
            if self.find.as_ref().is_some_and(|find| find.pane == pane) {
                self.paint_found(canvas, area);
            } else if self.tab().panes[pane].computer.is_some() {
                self.paint_computer(canvas, pane, area);
            } else if self.settings.tiles {
                self.paint_grid(canvas, pane, area);
            } else {
                self.paint_pane(canvas, pane, area);
            }
            if self.tab().active == pane {
                self.paint_band(canvas, area);
            }
        }
    }

    /// The rectangle that chooses what it touches.
    fn paint_band(&mut self, canvas: &mut Canvas, area: Rect) {
        // What was scrolled past would make it endlessly long.
        let Some(band) = self.band_area().map(|band| band.overlap(area.inset(-20.0, -20.0))) else {
            return;
        };
        let (accent, light) = (self.theme.accent, self.theme.rim);
        canvas.clipped(area, |canvas| {
            canvas.round(band, 4.0, accent.alpha(0.13));
            canvas.outline(band.inset(1.0, 1.0), 3.0, 1.0, light.fade(0.5));
            canvas.outline(band, 4.0, 1.0, accent.alpha(0.6));
        });
    }

    fn paint_pane(&mut self, canvas: &mut Canvas, pane: usize, area: Rect) {
        let row_height = self.row_height();
        let area = Rect::new(area.x + 4.0, area.y + 2.0, area.w - 8.0, area.h - 4.0);
        self.arrange_columns(canvas, pane, area);
        let shown = &mut self.tabs[self.tab].panes[pane];
        let most = f64::from((shown.content_width() - area.w).max(0.0));
        let count = shown.columns.len();
        let scroll = shown.scroll.at;
        let mut x = area.x - scroll as f32;
        let mut places = Vec::with_capacity(count);
        let mut moving = shown.scroll.at != shown.scroll.to;
        for column in &mut shown.columns {
            let place = canvas.snapped(Rect::new(x, area.y, column.width.at as f32, area.h));
            column.layout(place, false, row_height);
            column.bring_sought(row_height);
            let most = column.max_scroll(row_height);
            if column.listing.is_some() {
                column.scroll.to = column.scroll.to.clamp(0.0, most);
                column.scroll.at = column.scroll.at.min(most);
            }
            moving |= column.scroll.at != column.scroll.to || column.width.at != column.width.to;
            places.push(place);
            x += column.width.at as f32 + COLUMN_GAP;
        }
        // What starts to glide in this picture needs a next one.
        self.moving |= moving;
        self.react(area, Target::PaneSpace(pane));
        let split = self.tab().split;
        let (left, right) = (scroll as f32, (most - scroll) as f32);
        canvas.soft_sides(area.inset(-4.0, 0.0), left, right, |canvas| {
            for column in 0..count {
                if places[column].right() + COLUMN_GAP < area.x || places[column].x > area.right() {
                    continue;
                }
                self.paint_column(canvas, pane, column, places[column], area);
                let next = places.get(column + 1);
                let branch = next.and_then(|next| self.paint_branch(canvas, pane, column, places[column], *next));
                self.paint_column_edge(canvas, pane, column, places[column], area, split, branch);
            }
        });
    }

    /// Gives every column the width its names need, as far as the pane has room. What a column gets
    /// depends on itself and on how many there are, so nothing on the left moves while the keyboard
    /// walks through folders. The last column takes what is left if its names need it.
    fn arrange_columns(&mut self, canvas: &mut Canvas, pane: usize, area: Rect) {
        let details = if self.settings.details { DETAILS } else { 0.0 };
        let fit = self.fit.take_if(|(fit, _)| *fit == pane).map(|(_, column)| column);
        let dots = |column: &Column| {
            let measured = column.listing.as_ref().is_none_or(|listing| column.measured == Some(listing.revision));
            let most = if measured { 0 } else { self.most_tags_in(&column.path).min(DOTS) };
            if most > 0 { DOT * most as f32 + 3.0 } else { 0.0 }
        };
        let dots: Vec<f32> = self.tabs[self.tab].panes[pane].columns.iter().map(dots).collect();
        let shown = &mut self.tabs[self.tab].panes[pane];
        for (index, column) in shown.columns.iter_mut().enumerate() {
            if let Some(listing) = column.listing.as_ref().filter(|listing| column.measured != Some(listing.revision)) {
                column.measured = Some(listing.revision);
                let has_picture = |entry: &Entry| !entry.folder && Kind::of(&entry.name).has_thumbnail();
                column.pictures = !column.only_folders && listing.entries.iter().any(has_picture);
                let names = listing.entries.iter().take(3_000).map(|entry| entry.name.to_string_lossy());
                let mut measure = canvas.rough_widths(BODY_BOLD);
                let longest = names.map(|name| measure(&name)).fold(0.0, f32::max);
                column.content = (longest + name_start(column.pictures) + 34.0 + dots[index]).ceil();
            }
            if fit == Some(index) {
                column.fixed = Some(column.content.clamp(120.0, 700.0));
            }
        }
        let Some((last, before)) = shown.columns.split_last_mut() else {
            return;
        };
        let gaps = |columns: usize| COLUMN_GAP * (columns - 1) as f32;
        let count = before.len() + 1;
        let shared = count.max(COLUMNS);
        let share = ((area.w - gaps(shared)) / shared as f32).clamp(SHARE.0, SHARE.1).floor();
        let least = LAST.min(area.w * 0.6).max(share).floor();
        let mut room = area.w - gaps(count);

        let fixed: f32 = before.iter().filter_map(|column| column.fixed).sum();
        let wishes = before.iter().filter(|column| column.fixed.is_none()).map(|column| column.content.max(share)).collect();
        let most = level(wishes, room - least - fixed).clamp(share, 320.0).floor();
        for column in before {
            let width = column.fixed.unwrap_or(column.content.clamp(share, most));
            column.width.to = width.into();
            room -= width;
        }
        // Where the pane has to scroll, the last column is as wide for every folder. The others would move with each
        // step of the keyboard otherwise.
        let wish = if room < least { least } else { (last.content + details).clamp(share, room.min(760.0)) };
        last.width.to = last.fixed.unwrap_or(wish).into();

        // Glides are for changes the user made, not for the first picture or another window size.
        let resized = shown.area.w != area.w;
        shown.area = area;
        for column in &mut shown.columns {
            if resized || column.width.at == 0.0 {
                column.width.at = column.width.to;
            }
        }
        let most = f64::from((shown.content_width() - area.w).max(0.0));
        shown.scroll.to = if shown.at_end { most } else { shown.scroll.to.min(most) };
        if resized {
            shown.scroll.at = shown.scroll.to;
        }
    }

    /// Joins the open folder of one column with the open folder in the next. Returns the part of
    /// the height between the columns it needs.
    fn paint_branch(&self, canvas: &mut Canvas, pane: usize, column: usize, from: Rect, to: Rect) -> Option<(f32, f32)> {
        let row_height = f64::from(self.row_height());
        let shown = &self.tab().panes[pane];
        let end = |index: usize, place: Rect| {
            let column = &shown.columns[index];
            column.open_row?;
            let y = place.y + ((column.mark.at + 0.5) * row_height - column.scroll.at) as f32;
            // Not clamp, which fails in a window too low for a single row.
            let within = y.max(place.y + BRANCH).min(place.bottom() - BRANCH);
            Some((within, (place.y..=place.bottom()).contains(&y)))
        };
        let ((start, start_seen), (stop, stop_seen)) = (end(column, from)?, end(column + 1, to)?);
        let color = if start_seen && stop_seen { self.theme.open } else { self.theme.open.fade(0.55) };
        canvas.branch(Point { x: from.right(), y: start }, Point { x: to.x, y: stop }, BRANCH, color);
        Some((start.min(stop) - BRANCH / 2.0, start.max(stop) + BRANCH / 2.0))
    }

    fn paint_column_edge(
        &mut self,
        canvas: &mut Canvas,
        pane: usize,
        column: usize,
        place: Rect,
        clip: Rect,
        split: bool,
        branch: Option<(f32, f32)>,
    ) {
        let edge = Rect::new(place.right() + COLUMN_GAP / 2.0 - 4.0, place.y, 8.0, place.h);
        let target = Target::ColumnEdge { pane, column };
        self.react(edge.overlap(clip), target);
        let line = Rect::new(edge.center().x - 0.5, edge.y + 2.0, 1.0, edge.h - 6.0);
        if self.press.is_some_and(|press| press.target == target) || self.hot(edge) {
            canvas.round(Rect { x: line.x - 0.5, w: 2.0, ..line }, 1.0, self.theme.accent.alpha(0.45));
        } else if split {
            let (from, to) = branch.unwrap_or((line.bottom(), line.bottom()));
            canvas.fill(Rect { h: from - line.y, ..line }, self.theme.line);
            canvas.fill(Rect { y: to, h: line.bottom() - to, ..line }, self.theme.line);
        }
    }

    fn paint_column(&mut self, canvas: &mut Canvas, pane: usize, index: usize, place: Rect, clip: Rect) {
        let theme = self.theme;
        let row_height = self.row_height();
        let seen = Rect { w: place.w + 2.0, ..place }.overlap(clip);
        self.react(seen, Target::Space { pane, column: index });
        let is_drop = self.drop.as_ref().is_some_and(|drop| drop.target == Target::Space { pane, column: index });
        if is_drop {
            canvas.round(place.inset(0.0, 1.0), 10.0, theme.accent_soft.fade(0.6));
            canvas.outline(place.inset(0.0, 1.0), 10.0, 1.5, theme.accent);
        }
        let column = &self.tabs[self.tab].panes[pane].columns[index];
        let Some(listing) = column.listing.clone() else {
            let (asked, failure) = (column.asked, column.failure.clone());
            let linux = trellis_files::is_wsl(&column.path);
            match failure {
                Some(_) if linux => self.paint_failure(canvas, pane, index, place, words().wsl_failed),
                None if linux => {
                    let message = (words().opening)("WSL");
                    self.spinner(canvas, Point { x: place.center().x, y: place.y + 46.0 }, 10.0, asked);
                    let area = Rect::new(place.x, place.y + 63.0, place.w, 24.0);
                    canvas.text(&message, area, SMALL.aligned(Align::Center), theme.ink_soft);
                    self.speak(area, message, crate::aloud::Role::Text, false);
                }
                Some(failure) => self.paint_failure(canvas, pane, index, place, failure.reason.message()),
                None => self.spinner(canvas, Point { x: place.center().x, y: place.y + 46.0 }, 10.0, asked),
            }
            return;
        };
        let scroll = column.scroll.at;
        let count = listing.entries.len();
        if count == 0 {
            let text = if listing.complete { words().empty_folder } else { "" };
            canvas.text(text, Rect::new(place.x, place.y + 30.0, place.w, 24.0), SMALL.aligned(Align::Center), theme.ink_faint);
            return;
        }
        if column.tiles.is_some() {
            self.paint_tiles(canvas, pane, index, place, &listing);
            return;
        }
        let first = (scroll / f64::from(row_height)).floor().max(0.0) as usize;
        let lines = &column.lines;
        let count = lines.count();
        let last = (((scroll + f64::from(place.h)) / f64::from(row_height)).ceil() as usize).min(count);
        let shown: Vec<Line> = (first..last).filter_map(|line| lines.at(line)).collect();
        // Files are there to look at where a folder is chosen.
        let idle: Vec<bool> = shown.iter().map(|line| matches!(line, Line::Row(row) if !lines.can_choose(*row))).collect();
        let top_of = |line: f64| place.y + (line * f64::from(row_height) - scroll) as f32;
        // The heading of a group stays in sight while its files pass below it.
        let staying = lines.group_at(first).map(|(section, end)| (section, place.y.min(top_of(end as f64) - row_height)));
        let folds: Vec<bool> = listing.sections.iter().map(|section| column.folded.contains(&section.kind)).collect();
        let active = self.tab().active == pane;
        let focused = active && self.tab().panes[pane].focus == index;
        let selection = &column.selection;
        let open_row = column.open_row;
        let only_open =
            selection.chosen.len() == 1 && open_row.is_some_and(|row| selection.chosen.contains(&row)) && !self.is_pulling();
        let is_chosen = |line: &Line| matches!(line, Line::Row(row) if !only_open && selection.chosen.contains(row));
        let chosen: Vec<bool> = shown.iter().map(is_chosen).collect();
        let lead = selection.lead.filter(|_| focused && self.editing.is_none());
        let mark = column.mark.at;
        let pictures = column.pictures;
        let folder = column.path.clone();
        let has_open = open_row.is_some();
        let is_last = index + 1 == self.tab().panes[pane].columns.len();
        let details = self.settings.details && is_last && place.w >= SHARE.0 + DETAILS;

        if has_open {
            // Slimmer than chosen files, like the branch it belongs to.
            let pill = canvas.snapped(Rect::new(place.x, top_of(mark) + 3.5, place.w, row_height - 7.0));
            canvas.round(pill, 8.0, theme.open);
            if only_open && focused {
                canvas.outline(pill, 8.0, 1.5, theme.accent.alpha(0.42));
            }
        }
        let (moving, arriving) = self.files_on_the_way(&folder);
        let covered = staying.map_or(0.0, |(_, top)| (top + row_height - place.y).max(0.0));
        let below = Rect::new(place.x - 1.0, place.y + covered, place.w + 2.0, place.h - covered);
        canvas.clipped(below, |canvas| {
            // Chosen rows that touch become one block.
            let mut line = 0;
            while line < chosen.len() {
                let start = line;
                while line < chosen.len() && chosen[line] {
                    line += 1;
                }
                if line > start {
                    let height = (line - start) as f32 * row_height - 3.0;
                    let block = Rect::new(place.x, top_of((first + start) as f64) + 1.5, place.w, height);
                    canvas.round(canvas.snapped(block), 8.0, if active { theme.chosen } else { theme.resting });
                }
                line += 1;
            }
            for (step, line) in shown.iter().enumerate() {
                let area = canvas.snapped(Rect::new(place.x, top_of((first + step) as f64), place.w, row_height));
                let row = match *line {
                    Line::Row(row) => row,
                    Line::Heading(section) if staying.is_some_and(|(stays, _)| stays == section) => continue,
                    Line::Heading(section) => {
                        let seen = area.overlap(clip);
                        self.paint_heading(
                            canvas,
                            (pane, index, section),
                            area,
                            seen,
                            &listing.sections[section],
                            folds[section],
                        );
                        continue;
                    }
                };
                let entry = &listing.entries[row];
                let target = Target::Row { pane, column: index, row };
                let seen = area.overlap(clip).overlap(below);
                if !idle[step] {
                    self.react(seen, target);
                    if self.spoken.is_some() && !seen.is_empty() && !self.covered {
                        self.speak(seen, entry.name.to_string_lossy().into_owned(), crate::aloud::Role::Item, lead == Some(row));
                    }
                }
                let look = RowLook {
                    chosen: chosen[step],
                    open: open_row == Some(row),
                    dim: entry.hidden
                        || idle[step]
                        || moving && self.cut.contains(&folder.join(&entry.name))
                        || arriving.as_deref() == Some(&*entry.name),
                    details,
                    pictures,
                    solid: false,
                };
                if self.drop.as_ref().is_some_and(|drop| drop.target == target) {
                    canvas.round(area.inset(0.0, 2.0), 8.0, theme.accent_soft);
                    canvas.outline(area.inset(0.0, 2.0), 8.0, 1.5, theme.accent);
                } else if !look.chosen && !look.open && !idle[step] && self.hot(seen) {
                    canvas.round(area.inset(0.0, 2.0), 8.0, if self.pressed(seen) { theme.press } else { theme.hover });
                }
                if lead == Some(row) && !look.chosen && !look.open {
                    canvas.outline(area.inset(0.0, 2.0), 8.0, 1.5, theme.accent.alpha(0.4));
                }
                self.paint_row(canvas, area, &folder, entry, look, false);
            }
        });
        if let Some((section, top)) = staying {
            let area = canvas.snapped(Rect::new(place.x, top, place.w, row_height));
            let seen = area.overlap(clip).overlap(place);
            canvas.clipped(place, |canvas| {
                self.paint_heading(canvas, (pane, index, section), area, seen, &listing.sections[section], folds[section]);
            });
        }
        let (content, target) = (count as f64 * f64::from(row_height), Target::ColumnThumb { pane, column: index });
        self.paint_thumb(canvas, place, seen, scroll, content, theme.ink, target);
    }

    /// The name of a group of files, how many there are and how large they are together. A click folds it.
    fn paint_heading(
        &mut self,
        canvas: &mut Canvas,
        (pane, column, section): (usize, usize, usize),
        area: Rect,
        seen: Rect,
        about: &Section,
        folded: bool,
    ) {
        const LABEL: Style = Style::new(12.0, Weight::Bold);
        let theme = self.theme;
        self.react(seen, Target::Heading { pane, column, section });
        let choose = Rect::new(area.right() - 74.0, area.y + 4.0, 68.0, area.h - 8.0);
        let chooses = Target::ChooseGroup { pane, column, section };
        let hot = self.hot(seen) || self.hot(choose);
        if hot {
            self.react(choose.overlap(seen), chooses);
            canvas.round(area.inset(0.0, 2.0), 8.0, if self.pressed(seen) { theme.press } else { theme.hover });
        }
        let middle = area.center().y;
        let sign = Rect::new(area.x + 9.0, middle - 7.0, 14.0, 14.0);
        canvas.icon(if folded { Icon::Right } else { Icon::Down }, sign, 1.8, if hot { theme.ink } else { theme.ink_soft });

        let mut x = area.x + 31.0;
        match &about.kind {
            SectionKind::Extension(extension) if !extension.is_empty() => {
                let (_, light, dark) = Kind::of(OsStr::new(&format!("x.{extension}"))).symbol();
                let color = if theme.dark { dark } else { light };
                let name = extension.to_uppercase();
                let width = canvas.width(&name, LABEL).min((area.w - 110.0).max(40.0));
                let pill = Rect::new(x, middle - 10.0, width + 16.0, 20.0);
                canvas.round(pill, 6.0, color.alpha(if theme.dark { 0.17 } else { 0.13 }));
                canvas.text(&name, Rect { x: pill.x + 8.0, w: width + 1.0, ..pill }, LABEL, color);
                x = pill.right() + 8.0;
            }
            kind => {
                let name = format::section(kind);
                let width = canvas.width(&name, SMALL_BOLD).min((area.w - 90.0).max(40.0)) + 1.0;
                canvas.text(&name, Rect::new(x, area.y, width, area.h), SMALL_BOLD, theme.ink);
                x += width + 8.0;
            }
        }
        let count = format::count(about.count as u64);
        let width = canvas.width(&count, SMALL) + 1.0;
        canvas.text(&count, Rect::new(x, area.y, width, area.h), SMALL, theme.ink_soft);
        x += width + 10.0;
        let right = area.right() - 10.0;
        if hot {
            let color = if self.hot(choose) { theme.accent } else { theme.ink_soft };
            canvas.text(words().select_all, Rect { w: right - choose.x, ..choose }, SMALL_BOLD.aligned(Align::Right), color);
            return;
        }
        let size = format::size(about.bytes);
        let width = canvas.width(&size, SMALL) + 1.0;
        if right - width > x {
            canvas.text(&size, Rect::new(right - width, area.y, width, area.h), SMALL.aligned(Align::Right), theme.ink_faint);
        }
        let line = Rect::new(x, canvas.snap(middle), right - width - 10.0 - x, 1.0 / canvas.scale().max(1.0));
        canvas.fill(line, theme.ink.alpha(if theme.dark { 0.12 } else { 0.14 }));
    }

    /// Whether cut files may be in this folder, and the name that is being written right now.
    fn files_on_the_way(&self, folder: &Path) -> (bool, Option<std::ffi::OsString>) {
        let running = self.jobs.iter().filter(|job| job.status.state == ActionState::Running);
        let arriving = running
            .filter(|job| job.status.into.as_deref().is_some_and(|into| same_path(into, folder)))
            .find_map(|job| Some(job.status.current.as_ref()?.file_name()?.to_owned()));
        (!self.cut.is_empty(), arriving)
    }

    /// One file or folder. Search results also tell their folder.
    fn paint_row(&mut self, canvas: &mut Canvas, area: Rect, folder: &Path, entry: &Entry, look: RowLook, found: bool) {
        let theme = self.theme;
        let strength = if look.dim { 0.5 } else { 1.0 };
        let ink = if look.chosen { theme.chosen_ink } else { theme.ink }.fade(strength);
        let soft = if look.chosen { theme.chosen_ink.fade(0.8) } else { theme.ink_soft }.fade(strength);
        let icon_box = Rect::new(area.x + 7.0, area.center().y - ICON_BOX / 2.0, ICON_BOX, ICON_BOX);
        let path = folder.join(&entry.name);
        self.paint_file_icon_looking(canvas, entry, &path, icon_box, look, strength);

        let mut right = area.right() - if entry.folder { 28.0 } else { 10.0 };
        if look.details {
            right = area.right() - 28.0;
            let date = Rect::new(right - DATE, area.y, DATE, area.h);
            canvas.text(&format::short_time(entry.modified), date, SMALL.aligned(Align::Right), soft);
            let size = Rect::new(date.x - SIZE - 8.0, area.y, SIZE, area.h);
            if !entry.folder {
                canvas.text(&format::size(entry.size), size, SMALL.aligned(Align::Right), soft);
            }
            right = size.x - 10.0;
        }
        if found {
            let width = (area.w * 0.42).min(420.0);
            let place = Rect::new(right - width, area.y, width, area.h);
            self.paint_way(canvas, folder, place, soft);
            right = place.x - 12.0;
        }
        let start = area.x + look.name_start();
        let name = entry.name.to_string_lossy();
        let style = if look.open { BODY_BOLD } else { self.body() };
        let tags = self.tags_of(&path);
        if !tags.is_empty() {
            right = right.min(area.right() - 28.0);
            // A whole name says more than the number of dots.
            let room = right - 3.0 - start - canvas.rough_width(&name, style);
            let dots = ((room / DOT) as usize).clamp(1, DOTS);
            for shade in tags.iter().take(dots).rev().map(Tag::shade) {
                let center = Point { x: right - 4.0, y: area.center().y };
                if look.chosen {
                    canvas.circle(center, 5.2, ink);
                }
                canvas.circle(center, 4.0, shade.fade(strength));
                right -= DOT;
            }
            right -= 3.0;
        }
        let mut name_area = Rect::new(start, area.y, right - start, area.h);
        if self.renaming(folder, entry) {
            let frame = Rect::new(name_area.x - 7.0, area.y + 3.0, area.right() - name_area.x + 3.0, area.h - 6.0);
            canvas.round(frame, 7.0, theme.popup);
            canvas.outline(frame, 7.0, 1.5, theme.accent);
            self.paint_field(canvas, frame.inset(7.0, 0.0), BODY, theme.ink);
            return;
        }
        if entry.online_only || entry.link {
            name_area.w -= 18.0;
            let width = canvas.width(&name, style).min(name_area.w);
            let mark = Rect::new(name_area.x + width + 4.0, area.center().y - 6.5, 13.0, 13.0);
            canvas.icon(if entry.online_only { Icon::CloudOnly } else { Icon::Link }, mark, 1.2, soft);
        }
        let end = name_area.x + canvas.rough_width(&name, style).min(name_area.w) + 8.0;
        self.names.push(Rect { w: end - area.x, ..area });
        if canvas.text(&name, name_area, style.keeping(Keep::Ends), ink) {
            self.hint(if found { Rect { w: name_area.right() - area.x, ..area } } else { area }, &name);
        }
        if entry.folder {
            let place = Rect::new(area.right() - 22.0, area.center().y - 7.0, 14.0, 14.0);
            canvas.icon(Icon::Right, place, 1.7, if look.open { ink } else { soft });
        }
    }

    fn renaming(&self, folder: &Path, entry: &Entry) -> bool {
        self.properties.is_none()
            && matches!(&self.editing, Some(Editing { purpose: Purpose::Rename { folder: at, name, .. }, .. })
            if *name == entry.name && at == folder)
    }

    /// The folders on the way to a found file. When there is no room for all of them, the nearest ones.
    fn paint_way(&mut self, canvas: &mut Canvas, folder: &Path, place: Rect, color: Color) {
        let names = self.way_to(folder);
        let all = names.join(" › ");
        let (mut shown, mut first) = (all.clone(), 0);
        while first + 1 < names.len() && canvas.rough_width(&shown, SMALL) > place.w {
            first += 1;
            shown = format!("… › {}", names[first..].join(" › "));
        }
        let cut = canvas.text(&shown, place, SMALL.aligned(Align::Right), color);
        if cut || first > 0 {
            self.hint(place, &all);
        }
    }

    /// Starts at the folder that was searched. Tagged files can lie anywhere, their way starts like the
    /// path at the top would.
    fn way_to(&self, folder: &Path) -> Vec<String> {
        let Some(find) = &self.find else {
            return Vec::new();
        };
        let root = if find.tag.is_some() { self.root_for(folder, find.pane) } else { find.root.clone() };
        let start = find.tag.map(|_| self.label(&root, false));
        let below = folder.strip_prefix(&root).unwrap_or(folder).iter().map(|name| name.to_string_lossy().into_owned());
        start.into_iter().chain(below).collect()
    }

    /// The large sign of a file, for the preview.
    pub(super) fn paint_file_icon(&mut self, canvas: &mut Canvas, entry: &Entry, path: &Path, area: Rect) {
        self.paint_file_icon_looking(canvas, entry, path, area, RowLook { solid: true, ..RowLook::default() }, 1.0);
    }

    /// A folder, a small picture of the content, or a page with the sign of its kind.
    fn paint_file_icon_looking(
        &mut self,
        canvas: &mut Canvas,
        entry: &Entry,
        path: &Path,
        area: Rect,
        look: RowLook,
        strength: f32,
    ) {
        let theme = self.theme;
        if entry.folder {
            let side = area.w * FOLDER_ICON / ICON_BOX;
            self.paint_folder(canvas, path, Some(entry), area.centered(side, side), strength);
            return;
        }
        let kind = Kind::of(&entry.name);
        if matches!(kind, Kind::Text | Kind::Archive | Kind::Other) {
            let ext = path.extension().and_then(OsStr::to_str).unwrap_or("").to_ascii_lowercase();
            let badge = Badge::document(&ext);
            if kind == Kind::Other || badge != Badge::File {
                let side = area.w * 0.88;
                let place = area.centered(side, side);
                if let Some(icon) = self.foreign_icon(&ext) {
                    canvas.picture(&icon, canvas.snapped(place), 0., strength);
                } else {
                    canvas.emblem(Emblem::Badge(badge, badge.tone()), place, strength);
                }
                return;
            }
        }
        let pictures = self.choosing.is_none() || !self.folders_only() && kind == Kind::Picture;
        if kind.has_thumbnail() && !entry.online_only && pictures && !trellis_files::is_wsl(path) {
            let edge = (area.w * canvas.scale()).round() as u32;
            let key = ThumbnailKey { path: path.to_owned(), modified: entry.modified, size: entry.size, edge };
            let frame = self.frame;
            let ready = self.thumbnails.get_mut(&key).map(|(thumbnail, used)| {
                *used = frame;
                thumbnail.clone()
            });
            match ready {
                Some(Thumbnail::Picture(picture)) => {
                    let place = canvas.snapped(area);
                    let radius = (area.w * 0.22).min(10.0);
                    canvas.picture(&picture, place, radius, strength);
                    let edge = if look.chosen { theme.chosen_ink.alpha(0.55) } else { theme.ink.alpha(0.12) };
                    canvas.outline(place, radius, 1.0 / canvas.scale().max(1.0), edge);
                    return;
                }
                Some(Thumbnail::Icon(picture)) => {
                    let side = area.w * 0.86;
                    canvas.picture(&picture, canvas.snapped(area.centered(side, side)), 0.0, strength);
                    if kind == Kind::Shortcut {
                        self.paint_mark(canvas, area, Badge::Shortcut, strength);
                    }
                    return;
                }
                Some(Thumbnail::None) => {}
                None => self.wanted.push(key),
            }
        }
        let side = area.w * PAGE_ICON / ICON_BOX;
        self.paint_page(canvas, area.centered(side, side), kind, look, strength);
        if kind == Kind::Shortcut {
            self.paint_mark(canvas, area, Badge::Shortcut, strength);
        }
    }

    pub(super) fn paint_mark(&self, canvas: &mut Canvas, area: Rect, badge: Badge, strength: f32) {
        let side = (area.w * 0.44).clamp(9., 28.);
        if let Some(mark) = self.badge(badge) {
            canvas.emblem(mark, Rect::new(area.x, area.bottom() - side, side, side), strength);
        }
    }

    pub(super) fn paint_folder(&mut self, canvas: &mut Canvas, path: &Path, entry: Option<&Entry>, area: Rect, strength: f32) {
        let icon = self.folder_tone(path, entry).map(Emblem::Folder).or_else(|| self.place_icon(path));
        canvas.emblem(icon.unwrap_or_else(|| Emblem::Folder(self.usual_tone())), area, strength);
        if entry.is_some_and(|e| e.link) {
            self.paint_mark(canvas, area, Badge::Shortcut, strength);
        }
    }

    fn paint_page(&mut self, canvas: &mut Canvas, area: Rect, kind: Kind, look: RowLook, strength: f32) {
        let theme = self.theme;
        let (sign, light, dark) = kind.symbol();
        let on_white = look.chosen || !theme.dark;
        let color = if on_white { light } else { dark }.fade(strength);
        let unit = area.w / 24.0;
        let page = Rect::new(area.x + 4.4 * unit, area.y + 2.9 * unit, 15.2 * unit, 18.2 * unit);
        let back = match (look, theme.dark) {
            (RowLook { chosen: true, .. }, _) => Color::rgb(0xFFFFFF).alpha(0.94),
            (RowLook { solid: true, .. }, _) => theme.popup,
            (_, true) => Color::rgb(0xFFFFFF).alpha(0.07),
            (_, false) => Color::rgb(0xFFFFFF).alpha(0.72),
        };
        canvas.round(page, 3.2 * unit, back.fade(strength));
        canvas.outline(page, 3.2 * unit, 1.35 * unit, color.fade(0.85));
        if sign != Icon::Page {
            canvas.icon(sign, area, 1.5 * unit, color);
        }
    }

    fn paint_failure(&mut self, canvas: &mut Canvas, pane: usize, column: usize, place: Rect, message: &str) {
        let theme = self.theme;
        let inner = Rect::new(place.x + 10.0, place.y + 26.0, place.w - 20.0, place.h);
        canvas.icon(Icon::Warning, Rect::new(inner.center().x - 13.0, inner.y, 26.0, 26.0), 1.6, theme.danger);
        let style = SMALL.aligned(Align::Center);
        let height = canvas.paragraph(message, Rect { y: inner.y + 34.0, ..inner }, style, theme.ink_soft);
        let button = Rect::new(inner.center().x - 44.0, inner.y + 44.0 + height, 88.0, 28.0);
        self.react(button, Target::Retry { pane, column });
        canvas.round(button, 14.0, if self.hot(button) { theme.accent_soft.fade(1.7) } else { theme.accent_soft });
        canvas.text(words().retry, button, SMALL_BOLD.aligned(Align::Center), theme.accent);
    }

    /// Slim handle at the right edge while the mouse is over the list.
    pub(super) fn paint_thumb(
        &mut self,
        canvas: &mut Canvas,
        place: Rect,
        seen: Rect,
        scroll: f64,
        content: f64,
        color: Color,
        target: Target,
    ) {
        if content <= f64::from(place.h) + 1.0 {
            return;
        }
        let held = self.press.is_some_and(|press| press.target == target);
        let near = self.mouse.is_some_and(|mouse| seen.contains(mouse)) && !self.covered;
        let height = (f64::from(place.h) / content * f64::from(place.h)).max(28.0) as f32;
        let part = scroll / (content - f64::from(place.h));
        let track = Rect::new(place.right() - 9.0, place.y, 10.0, place.h);
        let thumb = Rect::new(track.x, place.y + (f64::from(place.h - height) * part) as f32, track.w, height);
        if near || held {
            self.react(thumb.overlap(seen), target);
            let wide = held || self.hot(thumb);
            let width = if wide { 6.0 } else { 3.5 };
            let color = color.alpha(if wide { 0.42 } else { 0.24 });
            canvas.round(Rect::new(thumb.right() - width - 2.0, thumb.y + 2.0, width, thumb.h - 4.0), width / 2.0, color);
        }
    }

    fn paint_found(&mut self, canvas: &mut Canvas, area: Rect) {
        let theme = self.theme;
        let mut area = Rect::new(area.x + 4.0, area.y + 2.0, area.w - 12.0, area.h - 4.0);
        if self.choosing.is_none() && self.find.as_ref().is_some_and(|find| find.tag.is_none()) {
            self.paint_find_switch(canvas, Rect { h: SWITCH, ..area });
            area = Rect::new(area.x, area.y + SWITCH, area.w, area.h - SWITCH);
        }
        self.react(area, Target::FoundSpace);
        let chosen_color = if self.found().is_some() { theme.chosen } else { theme.resting };
        let start = self.find.as_ref().filter(|_| self.folders_only()).map(|find| self.label(&find.root, false));
        let line = self.row_height();
        let Some(find) = &mut self.find else { return };
        find.area = area;
        find.row = if find.inside { line + WORDS } else { line };
        let row_height = find.row;
        let count = find.found.len();
        let most = (count as f64 * f64::from(row_height) - f64::from(area.h)).max(0.0);
        find.scroll.to = find.scroll.to.clamp(0.0, most);
        find.scroll.at = find.scroll.at.min(most);
        let scroll = find.scroll.at;
        if count == 0 {
            let text = match (&start, find.tag, find.text.trim().is_empty(), find.complete && find.due.is_none()) {
                (Some(start), _, true, _) => &(words().find_folders)(start),
                (None, None, true, _) if find.inside => words().find_content,
                (None, None, true, _) => words().find_names,
                (_, _, _, false) => "",
                (Some(_), _, _, true) => words().no_folders,
                (None, None, _, true) if find.inside => words().no_content,
                (None, None, _, true) => words().no_names,
                (None, Some(_), _, true) => words().no_tags,
            };
            let since = find.asked;
            if !find.complete {
                self.spinner(canvas, Point { x: area.center().x, y: area.y + 52.0 }, 11.0, since);
            }
            let place = Rect::new(area.x + 12.0, area.y + 36.0, area.w - 24.0, 26.0);
            let style = BODY.aligned(Align::Center);
            if canvas.width(text, style) <= place.w {
                canvas.text(text, place, style, theme.ink_faint);
            } else {
                canvas.paragraph(text, Rect { h: area.h - 36.0, ..place }, style, theme.ink_faint);
            }
            return;
        }
        let first = (scroll / f64::from(row_height)) as usize;
        let last = (((scroll + f64::from(area.h)) / f64::from(row_height)).ceil() as usize).min(count);
        let rows: Vec<(usize, PathBuf, Entry, Option<Place>, bool)> = (first..last)
            .map(|row| {
                let found = &find.found[row];
                let place = found.place.clone().filter(|_| find.inside);
                (row, found.folder.clone(), found.entry.clone(), place, find.selection.chosen.contains(&row))
            })
            .collect();
        canvas.clipped(area, |canvas| {
            for (row, folder, entry, words, chosen) in rows {
                let top = area.y + (row as f64 * f64::from(row_height) - scroll) as f32;
                let place = canvas.snapped(Rect::new(area.x, top, area.w, row_height));
                let seen = place.overlap(area);
                self.react(seen, Target::Found(row));
                if chosen {
                    canvas.round(place.inset(0.0, 1.5), 8.0, chosen_color);
                } else if self.hot(seen) {
                    canvas.round(place.inset(0.0, 2.0), 8.0, theme.hover);
                }
                let look = RowLook { chosen, pictures: true, ..RowLook::default() };
                self.paint_row(canvas, Rect { h: line, ..place }, &folder, &entry, look, true);
                if let Some(words) = words {
                    let start = place.x + look.name_start();
                    let below = Rect::new(start, place.y + line - 5.0, place.right() - 10.0 - start, 20.0);
                    self.paint_words(canvas, below, &words, &entry, chosen);
                }
            }
        });
        self.paint_thumb(canvas, area, area, scroll, count as f64 * f64::from(row_height), theme.ink, Target::FoundThumb);
    }

    /// Whether names or the contents of files are looked through, and where.
    fn paint_find_switch(&mut self, canvas: &mut Canvas, area: Rect) {
        let theme = self.theme;
        let Some((inside, root)) = self.find.as_ref().map(|find| (find.inside, find.root.clone())) else {
            return;
        };
        let track = Rect::new(area.x + 4.0, area.y + 3.0, 152.0, 30.0);
        self.capsule(canvas, track);
        for (index, name) in [words().name, words().content].into_iter().enumerate() {
            let half = track.w / 2.0;
            let part = Rect::new(track.x + half * index as f32, track.y, half, track.h).inset(3.0, 3.0);
            let chosen = inside == (index == 1);
            self.react(part, Target::FindIn(index == 1));
            if chosen {
                canvas.round(part, part.h / 2.0, theme.accent_soft);
            } else if self.hot(part) {
                canvas.round(part, part.h / 2.0, theme.hover);
            }
            let style = if chosen { SMALL_BOLD } else { SMALL };
            canvas.text(name, part, style.aligned(Align::Center), if chosen { theme.accent } else { theme.ink_soft });
            self.hint(part, [words().names_hint, words().content_hint][index]);
        }
        let place = Rect::new(track.right() + 14.0, track.y, area.right() - track.right() - 24.0, track.h);
        canvas.text(&(words().scope)(&self.label(&root, false)), place, SMALL, theme.ink_faint);
    }

    /// The words around a hit with the hit marked, and where in the file it is.
    fn paint_words(&mut self, canvas: &mut Canvas, area: Rect, place: &Place, entry: &Entry, chosen: bool) {
        let theme = self.theme;
        let (ink, faint, mark) = match chosen {
            true => (theme.chosen_ink.fade(0.9), theme.chosen_ink.fade(0.75), theme.chosen_ink.alpha(0.26)),
            false => (theme.ink_soft, theme.ink_faint, theme.accent.alpha(if theme.dark { 0.3 } else { 0.22 })),
        };
        let mut room = area.w;
        let note = format::place(&entry.name, place.page, place.line);
        if !note.is_empty() {
            canvas.text(&note, area, SMALL.aligned(Align::Right), faint);
            room -= canvas.width(&note, SMALL) + 16.0;
        }
        let words = place.words.replace(['\t', '\r', '\n', '\x0c'], " ");
        let (from, to) = place.mark;
        let (Some(before), Some(hit), Some(after)) = (words.get(..from), words.get(from..to), words.get(to..)) else {
            return;
        };
        // The hit stays in sight, however much stands before it.
        let most = ((room - canvas.rough_width(hit, SMALL)) * 0.42).max(0.0);
        let mut wide = 0.0;
        let letters = before.char_indices().rev().take_while(|(_, letter)| {
            wide += canvas.advance(*letter, SMALL);
            wide <= most
        });
        let begin = letters.last().map_or(before.len(), |(at, _)| at);
        let start = if begin > 0 { format!("…{}", before[begin..].trim_start()) } else { before.to_owned() };
        let line = format!("{start}{hit}{after}");
        let stops = canvas.stops_of(&line[..start.len() + hit.len()], SMALL);
        let left = stops.iter().find(|(at, _)| *at == start.len()).map_or(0.0, |(_, x)| *x);
        let right = stops.last().map_or(left, |(_, x)| *x).min(room);
        if right > left {
            canvas.round(Rect::new(area.x + left - 1.5, area.y + 1.0, right - left + 3.0, area.h - 2.0), 4.0, mark);
        }
        canvas.text(&line, Rect { w: room, ..area }, SMALL, ink);
    }
}

/// Where wishes have to be cut so that all of them together fit into the room.
fn level(mut wishes: Vec<f32>, mut room: f32) -> f32 {
    wishes.sort_by(f32::total_cmp);
    for (index, wish) in wishes.iter().enumerate() {
        let left = (wishes.len() - index) as f32;
        if wish * left > room {
            return room / left;
        }
        room -= wish;
    }
    f32::INFINITY
}

#[cfg(test)]
mod tests {
    use super::level;

    #[test]
    fn only_the_longest_wishes_are_cut() {
        assert_eq!(level(vec![100.0, 300.0, 200.0], 1000.0), f32::INFINITY);
        assert_eq!(level(vec![100.0, 300.0, 200.0], 500.0), 200.0);
        assert_eq!(level(vec![100.0, 300.0, 200.0], 210.0), 70.0);
    }
}
