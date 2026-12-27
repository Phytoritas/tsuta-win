//! The final column fills the pane. Ancestors stay available to the path and to the column view.

use super::*;
use crate::aloud::Role;
use trellis_files::api::Listing;

impl App {
    pub(super) fn paint_grid(&mut self, canvas: &mut Canvas, pane: usize, area: Rect) {
        let row_height = self.row_height();
        let place = canvas.snapped(area.inset(6.0, 2.0));
        let shown = &mut self.tabs[self.tab].panes[pane];
        shown.area = place;
        let Some((last, ancestors)) = shown.columns.split_last_mut() else { return };
        let index = ancestors.len();
        for earlier in ancestors {
            earlier.area = Rect::default();
        }
        if place.is_empty() {
            return;
        }
        last.layout(place, true, row_height);
        last.bring_sought(row_height);
        let limit = last.max_scroll(row_height);
        last.scroll.at = last.scroll.at.clamp(0.0, limit);
        last.scroll.to = last.scroll.to.clamp(0.0, limit);
        self.moving |= last.scroll.at != last.scroll.to;
        canvas.clipped(place, |canvas| self.paint_column(canvas, pane, index, place, place));
    }

    pub(super) fn paint_tiles(&mut self, canvas: &mut Canvas, pane: usize, index: usize, area: Rect, listing: &Listing) {
        let theme = self.theme;
        let column = &self.tab().panes[pane].columns[index];
        let Some(tiles) = &column.tiles else { return };
        let active = self.tab().active == pane;
        let lead = column.selection.lead.filter(|_| active && self.editing.is_none());
        let scroll = column.scroll.at;
        let content = tiles.content;
        let visible = tiles.between(scroll, scroll + f64::from(area.h));
        let cells: Vec<_> = visible
            .map(|(line, x, y)| {
                let y = area.y + (y - scroll) as f32;
                let (cell, marked) = match line {
                    Line::Heading(section) => {
                        (Rect::new(area.x, y, area.w, tiles.heading), column.folded.contains(&listing.sections[section].kind))
                    }
                    Line::Row(row) => (
                        Rect::new(area.x + x, y, tiles.width, tiles.height).inset(3.0, 3.0),
                        column.selection.chosen.contains(&row),
                    ),
                };
                (line, canvas.snapped(cell), marked)
            })
            .collect();
        let folder = column.path.clone();
        let (moving, arriving) = self.files_on_the_way(&folder);
        for (line, cell, chosen) in cells {
            let seen = cell.overlap(area);
            if seen.is_empty() {
                continue;
            }
            let row = match line {
                Line::Heading(section) => {
                    self.paint_heading(canvas, (pane, index, section), cell, seen, &listing.sections[section], chosen);
                    continue;
                }
                Line::Row(row) => row,
            };
            let entry = &listing.entries[row];
            let target = Target::Row { pane, column: index, row };
            self.react(seen, target);
            self.names.push(seen);
            if self.spoken.is_some() && !self.covered {
                self.speak(seen, entry.name.to_string_lossy().into_owned(), Role::Item, lead == Some(row));
            }
            let over = self.drop.as_ref().is_some_and(|drop| drop.target == target);
            if chosen {
                canvas.round(cell, 11.0, if active { theme.chosen } else { theme.resting });
            } else if over || self.hot(seen) {
                canvas.round(
                    cell,
                    11.0,
                    if over {
                        theme.accent_soft
                    } else if self.pressed(seen) {
                        theme.press
                    } else {
                        theme.hover
                    },
                );
            }
            if over || lead == Some(row) && !chosen {
                canvas.outline(cell, 11.0, 1.5, theme.accent);
            }
            let path = folder.join(&entry.name);
            let dim = entry.hidden || moving && self.cut.contains(&path) || arriving.as_deref() == Some(&entry.name);
            let look = RowLook { chosen, dim, ..RowLook::default() };
            self.paint_tile(canvas, cell, seen, &path, entry, look);
        }
        self.paint_thumb(canvas, area, area, scroll, content, theme.ink, Target::ColumnThumb { pane, column: index });
    }

    fn paint_tile(&mut self, canvas: &mut Canvas, cell: Rect, seen: Rect, path: &Path, entry: &Entry, look: RowLook) {
        let theme = self.theme;
        let strength = if look.dim { 0.5 } else { 1.0 };
        let ink = if look.chosen { theme.chosen_ink } else { theme.ink }.fade(strength);
        let soft = if look.chosen { ink.fade(0.8) } else { theme.ink_soft.fade(strength) };
        let compact = self.settings.compact;
        let side = cell.w.min(if compact { 42.0 } else { 54.0 });
        let icon = Rect::new(cell.center().x - side / 2.0, cell.y + 3.0, side, side);
        self.paint_file_icon_looking(canvas, entry, path, icon, look, strength);
        if entry.online_only || entry.link && !entry.folder {
            let mark = Rect::new(cell.x + 6.0, cell.y + 6.0, 14.0, 14.0);
            canvas.icon(if entry.online_only { Icon::CloudOnly } else { Icon::Link }, mark, 1.3, soft);
        }
        for (index, tag) in self.tags_of(path).iter().take(DOTS).enumerate() {
            let center = Point { x: cell.right() - 10.0, y: cell.y + 11.0 + DOT * index as f32 };
            if look.chosen {
                canvas.circle(center, 5.0, ink);
            }
            canvas.circle(center, 4.0, tag.shade().fade(strength));
        }
        if path.parent().is_some_and(|folder| self.renaming(folder, entry)) {
            let frame = Rect::new(cell.x + 3.0, cell.bottom() - 32.0, cell.w - 6.0, 28.0);
            canvas.round(frame, 7.0, theme.popup);
            canvas.outline(frame, 7.0, 1.5, theme.accent);
            self.paint_field(canvas, frame.inset(6.0, 0.0), BODY, theme.ink);
            return;
        }
        let name = entry.name.to_string_lossy();
        let style = if compact { SMALL } else { self.body() }.aligned(Align::Center);
        let text = Rect::new(cell.x + 5.0, icon.bottom() + 1.0, cell.w - 10.0, style.line_height());
        let details = self.settings.details && !compact;
        let wrap = !compact
            && !details
            && canvas.width(&name, style) > text.w
            && canvas.paragraph_height(&name, text.w, style) <= 2.0 * text.h + 0.5;
        if wrap {
            canvas.paragraph(&name, text, style, ink);
        } else if canvas.text(&name, text, style.keeping(Keep::Ends), ink) {
            self.hint(seen, &name);
        }
        if details {
            let info = if entry.folder { format::short_time(entry.modified) } else { format::size(entry.size) };
            canvas.text(&info, text.moved(0.0, text.h), SMALL.aligned(Align::Center), soft);
        }
    }
}
