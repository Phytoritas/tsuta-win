//! What buttons, keys and menus do.

use crate::app::*;
use crate::canvas::composed;
use crate::engine::Event;
use crate::format;
use crate::goal::{self, Goal, LookedUp};
use crate::icons::Icon;
use crate::integrations::Reply;
use crate::model::{Column, Pane, Reveal, Selection, Spot, Tab, same_path};
use crate::settings::{Beginning, Group, Order, RECYCLE_BIN, Settings};
use crate::system;
use crate::text_field::TextField;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use trellis_actions::api as actions;
use trellis_files::api::Entry;
use trellis_words::words;
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::core::HSTRING;

const HISTORY: usize = 100;
/// Opening more files than this at once is more likely a slip than a wish.
const OPEN_AT_ONCE: usize = 20;

pub(crate) fn invalid_name(text: &str) -> bool {
    text.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
}

/// Moving between folders.
impl App {
    /// Call before other folders come into sight. A new name that was being typed is kept. Everything else
    /// that belonged to the old view ends.
    pub fn leave_view(&mut self) {
        self.close_properties();
        self.visits = self.visits.map(|visits| visits + 1);
        self.follow_due = None;
        self.menu = None;
        self.large = None;
        self.fresh = false;
        if self.band.take().is_some() {
            self.grab(Grab::Done);
        }
        self.end_editing();
    }

    pub fn go_to(&mut self, pane: usize, root: &Path, folder: &Path, from_drive: bool) {
        self.leave_view();
        self.show_in(pane, root, folder, from_drive);
        self.tab_mut().active = pane;
        self.choice_changed(false);
    }

    /// Shows a folder in a pane. The keyboard stays where it is.
    fn show_in(&mut self, pane: usize, root: &Path, folder: &Path, from_drive: bool) {
        self.visits[pane] += 1;
        self.fresh = false;
        self.follow_due.take_if(|(_, shown, _)| *shown == pane);
        // The rows under a pressed mouse button are other files now.
        self.press.take_if(|press| matches!(press.target, Target::Row { pane: shown, .. } if shown == pane));
        self.close_find_in(pane);
        let view = self.settings.view();
        let shown = &mut self.tabs[self.tab].panes[pane];
        keep_way_back(shown, folder);
        shown.from_drive = from_drive;
        shown.show(&self.engine.files, view, root, folder, self.now);
        self.tabs_changed();
        self.show_end(pane);
    }

    /// Goes to a folder that was asked for by its path.
    pub fn go_to_path(&mut self, folder: &Path) {
        let pane = self.tab().active;
        let (root, from_drive) = self.start_for(folder, pane);
        self.go_to(pane, &root, folder, from_drive);
    }

    pub fn go_to_computer(&mut self, pane: usize) {
        self.leave_view();
        self.close_find_in(pane);
        self.press = None;
        self.first_click = None;
        let letter = self.tab().panes[pane].folder().and_then(|path| self.drive_of(path)).map(|drive| drive.letter);
        let shown = &mut self.tabs[self.tab].panes[pane];
        if shown.computer.is_none() {
            remember(shown);
            shown.show_computer(&self.engine.files, letter);
            self.tabs_changed();
        }
        self.tab_mut().active = pane;
        self.engine.files.refresh_drives();
        self.choice_changed(false);
    }

    pub(crate) fn open_volume(&mut self, pane: usize, letter: char) {
        if let Some(root) = self.drives.iter().find(|drive| drive.letter == letter).map(|drive| drive.root.clone()) {
            if let Some(computer) = &mut self.tab_mut().panes[pane].computer {
                computer.letter = Some(letter);
            }
            self.go_to(pane, &root, &root, true);
        }
    }

    /// The first column for a folder that was asked for by its path, and whether it stands for a drive.
    fn start_for(&self, folder: &Path, pane: usize) -> (PathBuf, bool) {
        let root = self.root_for(folder, pane);
        let shown = &self.tab().panes[pane];
        let from_drive = shown.from_drive && shown.root().is_some_and(|shown| same_path(shown, &root));
        (root, from_drive)
    }

    /// Opens the folder of a row in the next column.
    pub fn open_row(&mut self, pane: usize, column: usize, row: usize) {
        let view = self.settings.view();
        let shown = &mut self.tabs[self.tab].panes[pane];
        let Some(from) = shown.columns.get(column) else {
            return;
        };
        let Some(name) = from.entry(row).filter(|entry| entry.folder).map(|entry| entry.name.clone()) else {
            return;
        };
        let folder = from.path.join(&name);
        let changed = shown.folder() != Some(&folder);
        if changed {
            self.visits[pane] += 1;
        }
        keep_way_back(shown, &folder);
        shown.open_in_next(&self.engine.files, view, column, &name, self.now);
        if self.settings.tiles {
            shown.focus = column + 1;
            self.choice_changed(false);
        }
        if changed {
            self.tabs_changed();
        }
        self.show_end(pane);
        self.dirty = true;
    }

    /// Shows what is chosen in a column, a folder in the next column and a file in the preview.
    pub fn follow_choice(&mut self, pane: usize, column: usize) {
        let shown = &mut self.tabs[self.tab].panes[pane];
        let Some(from) = shown.columns.get(column) else {
            return;
        };
        let chosen = &from.selection.chosen;
        let only = chosen.first().copied().filter(|_| chosen.len() == 1);
        // Selecting a placeholder must not open it. Enter still navigates explicitly.
        let folder =
            only.filter(|row| !self.settings.tiles && from.entry(*row).is_some_and(|entry| entry.folder && !entry.online_only));
        match folder {
            Some(row) => self.open_row(pane, column, row),
            None => {
                let changed = column + 1 < shown.columns.len();
                shown.close_behind(&self.engine.files, column);
                if changed {
                    self.visits[pane] += 1;
                    self.tabs_changed();
                }
            }
        }
        self.tabs[self.tab].panes[pane].work_in(column);
        self.show_end(pane);
        self.choice_changed(false);
    }

    /// Keeps the last column in sight.
    pub fn show_end(&mut self, pane: usize) {
        self.tabs[self.tab].panes[pane].at_end = true;
        self.dirty = true;
    }

    /// Glides until a column is in sight.
    pub fn show_column(&mut self, pane: usize, column: usize) {
        let shown = &mut self.tabs[self.tab].panes[pane];
        let gap = f64::from(crate::model::COLUMN_GAP);
        let before: f64 = shown.columns.iter().take(column).map(|column| column.width.to + gap).sum();
        let width = shown.columns.get(column).map_or(0.0, |column| column.width.to);
        let most = f64::from((shown.content_width() - shown.area.w).max(0.0));
        let last_start = before + width - f64::from(shown.area.w);
        shown.scroll.to = shown.scroll.to.max(last_start).min(before).clamp(0.0, most);
        shown.at_end = false;
        self.dirty = true;
    }

    pub fn travel(&mut self, pane: usize, forward: bool) {
        self.leave_view();
        // The way back from search results is the folder they were found in.
        let was_found = self.find.as_ref().is_some_and(|find| find.pane == pane);
        self.close_find_in(pane);
        if was_found && !forward {
            self.tab_mut().active = pane;
            return;
        }
        let view = self.settings.view();
        let shown = &mut self.tabs[self.tab].panes[pane];
        let next = if forward { shown.forward.pop() } else { shown.back.pop() };
        let (Some(spot), Some(here)) = (next, shown.spot()) else {
            return;
        };
        if forward {
            shown.back.push(here)
        } else {
            shown.forward.push(here)
        }
        match spot {
            Spot::Computer(letter) => shown.show_computer(&self.engine.files, letter),
            Spot::Folder { from_drive, root, folder, chosen } => {
                shown.from_drive = from_drive;
                shown.show(&self.engine.files, view, &root, &folder, self.now);
                if let Some(name) = chosen {
                    return_to(shown, name);
                }
            }
        }
        self.tabs[self.tab].active = pane;
        self.tabs_changed();
        self.show_end(pane);
        self.choice_changed(false);
    }

    /// Go up from the displayed path, including when the keyboard is still on a folder to its left.
    pub fn go_up(&mut self) {
        let pane = self.tab().active;
        if self.found().is_some() {
            self.leave_view();
            self.close_find();
            return;
        }
        let Some(folder) = self.pane().folder().map(Path::to_owned) else {
            return;
        };
        let at_drive = self.drives.iter().any(|drive| same_path(&drive.root, &folder));
        let Some(parent) = folder.parent().filter(|path| path.is_absolute() && !at_drive) else {
            self.go_to_computer(pane);
            return;
        };
        let (root, from_drive) = if self.pane().columns.len() > 1 {
            (self.pane().root().unwrap_or(parent).to_owned(), self.pane().from_drive)
        } else {
            (parent.to_owned(), false)
        };
        self.go_to(pane, &root, parent, from_drive);
        if let Some(name) = folder.file_name().filter(|_| self.choosing.is_none()) {
            return_to(self.pane_mut(), name.to_owned());
        } else if let Some(column) = self.pane_mut().column_mut() {
            column.selection = Selection::default();
        }
        self.choice_changed(false);
    }

    /// Puts the keyboard on the folder whose content the next column shows.
    pub fn choose_open_folder(&mut self, pane: usize, column: usize) {
        let row_height = self.row_height();
        let shown = &mut self.tabs[self.tab].panes[pane];
        shown.focus = column.min(shown.columns.len().saturating_sub(1));
        let Some(from) = shown.columns.get_mut(column) else {
            return;
        };
        match (from.open_row, from.open.clone()) {
            (Some(row), _) => {
                from.selection.only(row);
                from.show_row(row, row_height);
            }
            (None, Some(name)) => {
                let since = shown.focus_now();
                shown.columns[column].reveal = Some(Reveal { names: vec![name], since, ..Reveal::default() });
            }
            (None, None) => {}
        }
        self.visits[pane] += 1;
        let changed = column + 2 < shown.columns.len();
        shown.close_behind(&self.engine.files, column + 1);
        if let Some(next) = shown.columns.get_mut(column + 1) {
            next.selection = Selection::default();
        }
        if changed {
            self.tabs_changed();
        }
        self.show_column(pane, column);
        self.choice_changed(false);
    }

    pub fn add_tab(&mut self, root: &Path, folder: &Path) {
        self.leave_view();
        self.close_find();
        self.tabs.insert(self.tab + 1, Tab::default());
        self.tab += 1;
        self.go_to(0, root, folder, false);
    }

    pub fn close_tab(&mut self, tab: usize) {
        if self.tabs.len() < 2 || tab >= self.tabs.len() {
            self.close();
            return;
        }
        let in_front = tab == self.tab;
        if in_front {
            self.leave_view();
            self.close_find();
        }
        for mut pane in self.tabs.remove(tab).panes {
            pane.close(&self.engine.files);
        }
        if self.tab > tab || self.tab >= self.tabs.len() {
            self.tab -= 1;
        }
        if in_front {
            self.choice_changed(false);
        }
        self.tabs_changed();
        self.dirty = true;
    }

    pub fn show_tab(&mut self, tab: usize) {
        if tab == self.tab || tab >= self.tabs.len() {
            return;
        }
        self.leave_view();
        self.close_find();
        self.tab = tab;
        self.tabs_changed();
        self.choice_changed(false);
        self.dirty = true;
    }

    /// The two extra buttons of a mouse.
    pub fn step(&mut self, forward: bool) {
        if self.dialogs.is_empty() {
            self.travel(self.tab().active, forward);
            self.dirty = true;
        }
    }

    fn set_split(&mut self, split: bool) {
        if self.tab().split == split {
            return;
        }
        self.leave_view();
        self.close_find();
        let tab = &mut self.tabs[self.tab];
        tab.split = split;
        if split && !tab.panes[1].is_open() {
            let from = tab.panes[0].from_drive;
            let (root, folder) = (tab.panes[0].root().map(Path::to_owned), tab.panes[0].folder().map(Path::to_owned));
            if let (Some(root), Some(folder)) = (root, folder) {
                self.go_to(1, &root, &folder, from);
            } else if tab.panes[0].computer.is_some() {
                self.go_to_computer(1);
            }
        } else if !split && tab.active == 1 {
            tab.panes.swap(0, 1);
            tab.active = 0;
        }
        self.tabs_changed();
        self.choice_changed(false);
        self.dirty = true;
    }

    /// One store writes preferences for the entire desktop. Never copy a sibling's session.
    pub(crate) fn accept_preferences(&mut self, changed: &App) {
        let old = &self.settings;
        let new = &changed.settings;
        let view = old.view() != new.view();
        let language = old.language != new.language;
        let preview = old.preview != new.preview || language;
        if self.resident && old.tray != new.tray {
            self.requests.push(Request::Tray);
        }
        if self.resident && old.hotkey != new.hotkey {
            self.requests.push(Request::Hotkey);
        }
        self.settings = Settings {
            window: old.window,
            tab: old.tab,
            resume_tabs: old.resume_tabs,
            tabs: std::mem::take(&mut self.settings.tabs),
            ..new.clone()
        };
        self.apply_look();
        if view {
            self.refresh_view();
        }
        if language {
            self.tip = None;
            self.engine.files.refresh_drives();
        }
        if preview && !self.hidden {
            self.subject.edge = 0;
            self.ask_preview();
        }
        self.settings_changed();
        self.preferences = changed.preferences;
    }

    fn refresh_view(&mut self) {
        let view = self.settings.view();
        for column in self.tabs.iter().flat_map(|tab| &tab.panes).flat_map(|pane| &pane.columns) {
            self.engine.files.change_view(column.id, view);
        }
    }

    /// Sorts or filters every open folder again.
    fn view_changed(&mut self) {
        self.refresh_view();
        self.settings_changed();
    }
}

fn keep_way_back(pane: &mut Pane, folder: &Path) {
    if !pane.folder().is_some_and(|here| same_path(here, folder)) {
        remember(pane);
    }
}

fn remember(pane: &mut Pane) {
    if let Some(spot) = pane.spot() {
        pane.back.push(spot);
        if pane.back.len() > HISTORY {
            pane.back.remove(0);
        }
        pane.forward.clear();
    }
}

fn return_to(pane: &mut Pane, name: OsString) {
    let since = pane.focus_now();
    let Some(column) = pane.column_mut() else { return };
    if let Some(row) = column.row_named(&name) {
        column.selection.only(row);
        column.seek(false);
    } else {
        column.reveal = Some(Reveal { names: vec![name], since, stay: true, ..Reveal::default() });
    }
}

/// The preview.
impl App {
    pub(crate) fn chosen_item(&self) -> Option<(PathBuf, Entry)> {
        let only = |selection: &Selection| selection.chosen.first().copied().filter(|_| selection.chosen.len() == 1);
        if let Some(find) = self.found() {
            let found = find.found.get(only(&find.selection)?)?;
            return Some((found.folder.join(&found.entry.name), found.entry.clone()));
        }
        let column = self.pane().column()?;
        let entry = column.entry(only(&column.selection)?)?;
        Some((column.path.join(&entry.name), entry.clone()))
    }

    /// Lets the preview follow the choice. While a key is held down it waits for a pause.
    pub fn choice_changed(&mut self, settle: bool) {
        self.dirty = true;
        let pane = self.pane_mut();
        if pane.given.as_ref().is_some_and(|given| !pane.is_at(given)) {
            pane.given = None;
        }
        let item = self.chosen_item().or_else(|| self.mapped());
        let line = self.line.take_if(|(asked, _)| item.as_ref().is_some_and(|(path, _)| same_path(path, asked)));
        // Programs count lines from 1.
        let line = line.map(|(_, line)| line.saturating_sub(1) as usize);
        let unchanged = match (&item, &self.subject.entry) {
            (Some((path, entry)), Some(shown)) => {
                let same = entry.modified == shown.modified && entry.size == shown.size;
                // The count of a folder stays, however often something changes in it.
                *path == self.subject.path && (same || entry.folder && shown.folder)
            }
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            if line.is_some() {
                self.subject.look_for((None, line));
            }
            self.subject.entry = item.map(|(_, entry)| entry);
            return;
        }
        self.engine.files.cancel_preview();
        self.engine.files.cancel_weigh();
        if let Some((path, entry)) = &item
            && *path == self.subject.path
            && !entry.folder
            && self.subject.is_read()
        {
            // The file was saved again. What is there stays until the new content came, at the same place.
            self.subject.entry = Some(entry.clone());
            self.subject.id = None;
            self.subject.edge = 0;
            self.subject.due = Some(self.now + Duration::from_millis(250));
            if let Some(paper) = &mut self.subject.paper {
                paper.recolour();
            }
            if line.is_some() {
                self.subject.look_for((None, line));
            }
            return;
        }
        let before = std::mem::take(&mut self.subject);
        if let Some((path, entry)) = item {
            // The large view of a folder is the map of what takes the room in it.
            if !entry.folder || self.large.is_some() {
                self.subject.due = Some(self.now + if settle { Duration::from_millis(90) } else { Duration::ZERO });
            }
            // A file that was saved while it was being read still opens at the place somebody asked for.
            let asked = (before.path == path && before.seek != (None, None)).then_some(before.seek);
            self.subject.path = path;
            self.subject.entry = Some(entry);
            self.subject.seek = match line {
                Some(line) => (None, Some(line)),
                None => asked.unwrap_or_else(|| self.found_place()),
            };
        } else {
            self.large = None;
        }
    }

    /// The page and the line of the chosen file where a search found its words.
    fn found_place(&self) -> (Option<usize>, Option<usize>) {
        let found = self.found().and_then(|find| find.found.get(*find.selection.chosen.first()?));
        let place = found.and_then(|found| found.place.as_ref());
        place.map_or((None, None), |place| (place.page.map(|page| page as usize), place.line.map(|line| line as usize)))
    }

    /// Longest side of the preview in physical pixels.
    fn preview_edge(&self) -> u32 {
        let side = if self.large.is_some() {
            self.width.max(self.height) * 0.86
        } else {
            self.settings.preview_width.max(self.height * 0.5)
        };
        (side * self.scale) as u32
    }

    pub fn ask_preview(&mut self) {
        if self.subject.entry.as_ref().is_some_and(|entry| entry.folder) {
            if self.large.is_some() && self.subject.weighing.is_none() {
                self.weigh();
            }
            return;
        }
        let wanted = self.shows_preview() || self.large.is_some();
        if self.subject.entry.is_some() && wanted {
            let edge = self.preview_edge();
            // Text and pages do not depend on the size of the window.
            if self.subject.edge < edge && (self.subject.edge == 0 || !self.subject.is_read()) {
                self.subject.edge = edge;
                self.subject.asked = Some(self.now);
                self.subject.id = Some(self.engine.files.preview(&self.subject.path, edge));
            }
        }
    }
}

/// Text being typed.
impl App {
    pub fn edit(&mut self, purpose: Purpose, field: TextField) {
        self.end_editing();
        self.menu = None;
        self.fields += 1;
        self.editing = Some(Editing { purpose, field, since: self.now, id: self.fields });
        self.dirty = true;
    }

    /// Drops what was typed.
    pub fn cancel_editing(&mut self) {
        self.batch = None;
        if self.editing.take().is_some() {
            self.requests.push(Request::EndComposition);
            self.dirty = true;
        }
    }

    /// Keeps a new name as if Enter had been pressed, and drops everything else that was typed.
    pub fn end_editing(&mut self) {
        let keeps = matches!(
            &self.editing,
            Some(Editing { purpose: Purpose::Rename { .. } | Purpose::Favorite(_) | Purpose::SaveName, .. })
        );
        if !keeps || !self.finish_editing() {
            self.cancel_editing();
        }
    }

    /// Opens the field for a new name. What was found by a search is renamed in its folder.
    pub fn begin_rename(&mut self, path: &Path) {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return;
        };
        if self.found().is_some() {
            self.go_to_path(folder);
            self.reveal_in(self.tab().active, &[path.to_owned()], true);
            return;
        }
        let row_height = self.row_height();
        let pane = self.pane_mut();
        let places = pane.columns.iter().enumerate().filter(|(_, column)| same_path(&column.path, folder));
        let Some((index, row)) = places.filter_map(|(index, column)| Some((index, column.row_named(name)?))).next() else {
            return;
        };
        pane.work_in(index);
        let column = &mut pane.columns[index];
        let entry = column.entries()[row].clone();
        column.selection.only(row);
        column.show_row(row, row_height);
        let folder = column.path.clone();
        let shown = composed(&entry.name.to_string_lossy()).into_owned();
        let mut field = TextField::new(&shown);
        field.select(0..if entry.folder { shown.len() } else { format::stem_length(&shown) });
        self.choice_changed(false);
        self.edit(Purpose::Rename { folder, name: entry.name, is_folder: entry.folder }, field);
    }

    /// Of several chosen files the one the keyboard is on.
    fn first_to_rename(&self, paths: &[PathBuf]) -> Option<PathBuf> {
        let lead = match self.found() {
            Some(find) => {
                find.selection.lead.and_then(|row| find.found.get(row)).map(|found| found.folder.join(&found.entry.name))
            }
            None => self.pane().column().and_then(|column| Some(column.path.join(&column.lead()?.name))),
        };
        lead.filter(|lead| paths.contains(lead)).or_else(|| paths.first().cloned())
    }

    /// Uses what was typed. Returns false when the text cannot be used and stays open.
    pub fn finish_editing(&mut self) -> bool {
        let Some(editing) = &mut self.editing else {
            return true;
        };
        editing.field.settle();
        let text = editing.field.text().trim().to_owned();
        match editing.purpose.clone() {
            Purpose::SaveName => {
                let name = editing.field.text().to_owned();
                self.keep_save_name(name);
            }
            Purpose::Names => {
                self.names_button(crate::names::Button::Apply);
                return self.batch.is_none();
            }
            Purpose::Rename { folder, name, is_folder } => {
                if !text.is_empty() && *text != *composed(&name.to_string_lossy()) {
                    if invalid_name(&text) {
                        if self.properties.is_none() {
                            self.say(words().invalid_chars, None, true);
                        }
                        return false;
                    }
                    let path = folder.join(name);
                    let renamed = is_folder.then(|| path.clone());
                    let request = actions::Request::Rename { path, name: text.into() };
                    self.ask(request, Asked { count: 1, renamed, ..Asked::default() });
                }
            }
            Purpose::Path => {
                if !text.is_empty() {
                    self.look_up(&text, false);
                }
            }
            Purpose::Favorite(index) => {
                if let Some(favorite) = self.settings.favorites.get_mut(index).filter(|_| !text.is_empty()) {
                    favorite.name = text;
                    self.settings_changed();
                }
            }
            Purpose::Tag { id, color, paths, .. } => {
                if !text.is_empty() {
                    if id.is_some() && self.tags.named(&text).is_some_and(|other| Some(other) != id) {
                        self.say(words().tag_exists, None, true);
                        return false;
                    }
                    self.tag_named(id, &text, color, &paths);
                }
            }
            Purpose::Find => {
                if let Some(find) = &mut self.find
                    && find.selection.lead.is_none()
                    && !find.found.is_empty()
                {
                    find.selection.only(0);
                    self.choice_changed(false);
                }
            }
        }
        self.cancel_editing();
        true
    }

    /// Goes to a path once it is known what it is.
    fn look_up(&mut self, text: &str, new_tab: bool) {
        let text = text.trim_matches('"');
        if text.starts_with("shell:") {
            match self.choosing {
                Some(_) => self.say(words().enter_path, None, true),
                None => self.engine.actions.open(Path::new(text)),
            }
            return;
        }
        let wide = HSTRING::from(text);
        let mut expanded = vec![0u16; 32_768];
        let length = unsafe { ExpandEnvironmentStringsW(&wide, Some(&mut expanded)) } as usize;
        let mut path = PathBuf::from(String::from_utf16_lossy(&expanded[..length.saturating_sub(1).min(expanded.len())]));
        if path.as_os_str().len() == 2 && text.ends_with(':') {
            path.push("\\");
        }
        if path.is_relative() {
            let Some(folder) = self.pane().folder() else {
                self.say(words().enter_path, None, true);
                return;
            };
            path = folder.join(path);
        }
        if !self.find_goal(path, new_tab, goal::of_path) {
            self.say(words().paths_busy, None, true);
        }
    }

    /// Asks on another thread. The answer counts unless the user goes elsewhere or asks for another path.
    fn find_goal(&mut self, path: PathBuf, new_tab: bool, goal_of: fn(&Path) -> Goal) -> bool {
        let pane = self.tab().active;
        let visit = (!new_tab).then_some((pane, self.visits[pane] + 1));
        let looking = Looking { path: path.clone(), visit, since: self.now };
        let asked = self.engine.ask(move |results| {
            let goal = goal_of(&path);
            results.push(Event::LookedUp(LookedUp { path, goal, visit }));
        });
        if asked {
            self.visits[pane] = visit.map_or(self.visits[pane], |(_, visit)| visit);
            self.looking = Some(looking);
        }
        asked
    }

    /// Opens a file with its program. A shortcut to a folder leads there.
    pub fn open_file(&mut self, path: &Path) {
        if self.choosing.is_some() {
            return;
        }
        let is_shortcut = path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("lnk"));
        if !is_shortcut || !self.find_goal(path.to_owned(), false, goal::of_shortcut) {
            self.engine.actions.open(path);
        }
    }

    /// Shows a folder or file another program asked for.
    pub fn open_outside(&mut self, text: &str) {
        // A path handed to us by the shell can contain literal pairs of percent signs.
        let path = Path::new(text);
        if !path.is_absolute() {
            self.look_up(text, true);
        } else if !self.find_goal(path.to_owned(), true, goal::of_path) {
            self.say(words().paths_busy, None, true);
        }
    }

    /// The same, with the line of a text the preview begins at.
    pub fn open_at(&mut self, text: &str, line: Option<u32>) {
        self.line = line.map(|line| (PathBuf::from(text), line));
        self.open_outside(text);
    }

    pub fn looked_up(&mut self, answer: LookedUp) {
        let is_program = matches!(answer.goal, Goal::Program);
        if !self.may_go() && !is_program {
            self.postponed.push(answer);
            return;
        }
        let LookedUp { path, goal, visit } = answer;
        self.looking.take_if(|looking| looking.path == path);
        // Whoever went elsewhere meanwhile stays there.
        if visit.is_some_and(|(pane, visit)| visit != self.visits[pane]) && !is_program {
            return;
        }
        let is_file = matches!(goal, Goal::File);
        let folder = match goal {
            Goal::Folder(folder) => folder,
            Goal::File => path.parent().unwrap_or(&path).to_owned(),
            Goal::Program if self.choosing.is_some() => return,
            Goal::Program => return self.engine.actions.open(&path),
            Goal::Nothing => {
                return self.say((words().path_missing)(&path.to_string_lossy()), None, true);
            }
        };
        let shows = |tab: &Tab| tab.pane().folder().is_some_and(|shown| same_path(shown, &folder));
        let beside = visit.map(|(pane, _)| pane).filter(|pane| *pane != self.tab().active);
        if let Some(pane) = beside {
            // The other pane is in use by now, so the keyboard stays there.
            let (root, from_drive) = self.start_for(&folder, pane);
            self.show_in(pane, &root, &folder, from_drive);
        } else if visit.is_some() || shows(self.tab()) {
            self.go_to_path(&folder);
        } else if let Some(tab) = self.tabs.iter().position(shows) {
            self.show_tab(tab);
        } else if self.fresh {
            // Nobody used the folder the start came with, so it makes room.
            self.go_to_path(&folder);
        } else {
            let root = self.root_for(&folder, self.tab().active);
            self.add_tab(&root, &folder);
        }
        if is_file && !self.folders_only() {
            self.reveal_in(beside.unwrap_or(self.tab().active), &[path], false);
        }
    }
}

/// Searching below the open folder.
impl App {
    fn begin_find(&mut self) {
        let pane = self.tab().active;
        // Whoever chooses a folder mostly looks for one beside the open one, so everything from the start of the
        // path on takes part.
        let root = if self.choosing.is_some() { self.pane().root() } else { self.pane().folder() };
        let Some(root) = root.map(Path::to_owned) else {
            return;
        };
        // Names are looked for in the open folder of this pane, wherever the files of a tag lie.
        if self.find.as_ref().is_some_and(|find| find.tag.is_some() || find.pane != pane) {
            self.close_find();
        }
        let text = self.find.as_ref().map(|find| find.text.clone()).unwrap_or_default();
        self.edit(Purpose::Find, TextField::new(&text));
        if self.find.is_none() {
            self.visits[pane] += 1;
            self.find = Some(Find::below(pane, root, self.now));
            self.choice_changed(false);
        }
    }

    /// Looks for words in the files, or for their names.
    pub fn find_in(&mut self, inside: bool) {
        if self.find.as_ref().is_none_or(|find| find.tag.is_some() || find.pane != self.tab().active) {
            self.begin_find();
        }
        if let Some(find) = self.find.as_mut().filter(|find| find.inside != inside) {
            find.inside = inside;
            self.start_find();
        }
    }

    /// Call whenever the text of the search field may have changed.
    pub fn find_typed(&mut self) {
        if self.batch.is_some() {
            self.check_names();
            return;
        }
        let Some(Editing { purpose: Purpose::Find, field, .. }) = &self.editing else {
            return;
        };
        let text = field.text().to_owned();
        if let Some(find) = &mut self.find
            && find.text != text
        {
            find.text = text;
            // Reading files takes more than reading names, so a word may be written to its end first.
            find.due = Some(self.now + Duration::from_millis(if find.inside { 340 } else { 140 }));
        }
    }

    pub fn start_find(&mut self) {
        let Some(find) = &mut self.find else { return };
        find.due = None;
        find.asked = self.now;
        find.found.clear();
        find.folders_read = 0;
        find.selection = Selection::default();
        find.scroll = Default::default();
        if find.text.trim().is_empty() {
            find.id = None;
            find.complete = true;
            self.engine.files.cancel_search();
        } else {
            find.complete = false;
            let (files, text, hidden) = (&self.engine.files, find.text.trim(), self.settings.show_hidden);
            find.id = Some(match find.inside {
                true => files.search_inside(&find.root, text, hidden),
                false => files.search(&find.root, text, hidden),
            });
        }
        self.choice_changed(false);
    }

    pub fn close_find(&mut self) {
        if self.find.take().is_some() {
            self.engine.files.cancel_search();
            if matches!(self.editing, Some(Editing { purpose: Purpose::Find, .. })) {
                self.cancel_editing();
            }
            self.choice_changed(false);
        }
    }

    /// A pane goes somewhere else. Results in the other one stay.
    pub fn close_find_in(&mut self, pane: usize) {
        if self.find.as_ref().is_some_and(|find| find.pane == pane) {
            self.close_find();
        }
    }
}

/// Commands.
impl App {
    pub fn ask(&mut self, request: actions::Request, mut asked: Asked) {
        let places = match &request {
            actions::Request::Copy { into, .. } => [Some(into), None],
            actions::Request::Move { sources, into } => [Some(into), sources.first()],
            actions::Request::Recycle { paths } => [paths.first(), None],
            actions::Request::DeleteForever { items } => [items.first().map(|item| &item.path), None],
            _ => [None, None],
        };
        asked.drives = places.into_iter().flatten().flat_map(|path| self.letters_of(path)).collect();
        if matches!(
            request,
            actions::Request::Move { .. }
                | actions::Request::Rename { .. }
                | actions::Request::RenameMany { .. }
                | actions::Request::Recycle { .. }
                | actions::Request::DeleteForever { .. }
        ) {
            asked.retry = Some(request.clone());
        }
        asked.since = self.focus_of_panes();
        let id = self.engine.actions.run(request);
        self.started(id, asked);
    }

    /// Into the recycle bin. Where there is none, the question about deleting for good is about the same files.
    pub fn recycle(&mut self, items: Vec<Chosen>) {
        let deleted: Vec<_> = outermost(items, |item| &item.path).into_iter().map(Chosen::doomed).collect();
        let paths = deleted.iter().map(|item| item.path.clone()).collect();
        self.ask(actions::Request::Recycle { paths }, Asked { count: deleted.len(), deleted, ..Asked::default() });
    }

    /// Whoever starts something new is not leaving any more, even when the last work ended just now.
    pub(crate) fn started(&mut self, id: actions::ActionId, asked: Asked) {
        self.leaving = Leaving::No;
        self.requests.retain(|request| *request != Request::Close);
        self.asked.insert(id, asked);
        self.dirty = true;
    }

    /// Means what was asked for last, also while that is still being done.
    fn take_back_last(&mut self) {
        let running = self.asked.iter().filter(|(_, asked)| asked.undoes.is_none());
        let newest = running.map(|(id, asked)| (*id, asked.unwanted)).max_by_key(|(id, _)| id.0);
        match (newest, self.undo) {
            (Some((id, unwanted)), done) if done.is_none_or(|(done, _)| done.0 < id.0) => {
                let job = self.jobs.iter().find(|job| job.status.id == id);
                let long = job.is_some_and(|job| self.now.duration_since(job.since) >= LATELY);
                let deletes = job.is_some_and(|job| job.status.kind == actions::ActionKind::DeleteForever);
                if long && !deletes && !unwanted {
                    self.say(words().in_progress, Some((words().stop_undo, Command::TakeBack(id))), false);
                } else if !unwanted {
                    self.take_back(id);
                }
            }
            (_, Some((id, _))) => {
                self.take_back(id);
            }
            _ => {}
        }
    }

    /// Work that is still being done stops first. Tells whether there was something to do.
    pub fn take_back(&mut self, id: actions::ActionId) -> bool {
        if let Some(asked) = self.asked.get_mut(&id) {
            asked.unwanted = true;
            self.engine.actions.cancel(id);
            return true;
        }
        let Some(back) = self.engine.actions.undo(id) else {
            return false;
        };
        let kind = self.undo.filter(|(last, _)| *last == id).map_or(actions::ActionKind::Undo, |(_, kind)| kind);
        let since = self.focus_of_panes();
        self.started(back, Asked { since, undoes: Some(kind), ..Asked::default() });
        self.drop_notice();
        true
    }

    pub fn context(&self) -> Option<Context> {
        let pane = self.tab().active;
        if self.detached.is_some() {
            let card = self.properties.as_ref()?;
            let folder = card.paths[0].parent().unwrap_or(&card.paths[0]).to_owned();
            return Some(Context { pane, parent: folder.clone(), folder, items: Vec::new() });
        }
        if let Some(find) = self.found() {
            return Some(found_context(find));
        }
        let shown = self.pane();
        let column = shown.column()?;
        Some(column_context(pane, shown, column))
    }

    pub(crate) fn read_associations(&mut self) {
        self.open_folders = system::active(system::Setting::Folders);
        self.win_e = system::active(system::Setting::WinE);
    }

    pub fn run(&mut self, command: Command) {
        if !self.allows(command) {
            return;
        }
        if command == Command::Quit && self.browser_mode().is_some() {
            self.leave_browser(Some(crate::choosing::browser::BrowserReply::Cancel));
            return;
        }
        if command == Command::Quit && self.siblings {
            self.requests.push(Request::QuitAll);
            return;
        }
        let pane = self.tab().active;
        if let Some(computer) = &self.pane().computer {
            // Do not synthesize a folder or selected files for the virtual page.
            match command {
                Command::Open | Command::GiveFolder => {
                    if let Some(letter) = computer.letter {
                        self.open_volume(pane, letter);
                    }
                }
                Command::Properties | Command::CopyPath => {
                    if let Some(drive) = self.drives.iter().find(|drive| Some(drive.letter) == computer.letter)
                        && let Some(context) = self.place_context(&drive.root)
                    {
                        self.run_on(command, context);
                    }
                }
                _ => self.window_command(command, pane),
            }
        } else if command == Command::GiveFolder && self.browser_mode().is_some() {
            // Do not clone a potentially large Ctrl+A selection before validating it.
            self.decide();
        } else if matches!(command, Command::Tiles | Command::Computer | Command::Parent | Command::NewWindow) {
            self.window_command(command, pane);
        } else if let Some(context) = self.context() {
            self.run_on(command, context);
        }
    }

    pub fn run_on(&mut self, command: Command, context: Context) {
        self.dirty = true;
        if !self.allows(command) {
            return;
        }
        let (paths, one_folder, count) = (context.paths(), context.one_folder(), context.items.len());
        let first = paths.first().cloned();
        // Where the menu is that this was chosen from.
        let at = self.menu.as_ref().map(|menu| menu.at).or(self.mouse).unwrap_or_default();
        if command == Command::Tags {
            if count > 0 {
                self.open_tag_menu(at, context);
            }
            return;
        }
        if command == Command::ViewMenu {
            self.open_view_menu(at, context);
            return;
        }
        if command == Command::FolderColour {
            self.colour_menu(at, context);
            return;
        }
        let Context { pane, folder, parent, items } = context;
        match command {
            Command::GiveFolder => self.decide(),
            Command::Open if self.browser_mode().is_some() && !one_folder => self.decide(),
            Command::Open => match first {
                Some(path) if one_folder => self.enter(pane, &path),
                Some(_) if count > OPEN_AT_ONCE => {
                    self.say((words().open_limit)(OPEN_AT_ONCE), None, true);
                }
                Some(path) if count == 1 => self.open_file(&path),
                _ => paths.iter().for_each(|path| self.engine.actions.open(path)),
            },
            Command::OpenBelow => {
                if let Some(path) = first.filter(|_| one_folder) {
                    self.set_split(true);
                    let other = 1 - pane;
                    let root = self.root_for(&path, other);
                    self.go_to(other, &root, &path, false);
                }
            }
            Command::OpenTab => {
                if let Some(path) = first.filter(|_| one_folder) {
                    let root = self.root_for(&path, pane);
                    self.add_tab(&root, &path);
                }
            }
            Command::OpenTerminal => open_terminal(first.filter(|_| one_folder).unwrap_or(folder)),
            Command::AdminTerminal => {
                let folder = first.filter(|_| one_folder).unwrap_or(folder);
                self.launch(Reply::LaunchFailed, move || system::launch::administrator(&folder));
            }
            Command::OpenCode => {
                if let Some(code) = self.integrations.places.as_ref().and_then(|p| p.code.clone()) {
                    let paths = if paths.is_empty() { vec![folder] } else { paths };
                    self.launch(Reply::LaunchFailed, move || system::launch::editor(code, paths));
                }
            }
            Command::Colour(tone) => self.change_colours(if paths.is_empty() { vec![folder] } else { paths }, tone),
            Command::SpaceMap => {
                self.tab_mut().active = pane;
                self.show_map(&first.filter(|_| one_folder).unwrap_or(folder));
            }
            Command::ShowInFolder => {
                if let Some(path) = first {
                    self.go_to_path(&parent);
                    self.reveal_in(self.tab().active, &[path], false);
                }
            }
            Command::Cut | Command::Copy if count > 0 => {
                let cut = command == Command::Cut;
                self.cut = if cut { paths.iter().cloned().collect() } else { Default::default() };
                self.copies += 1;
                let items = items.into_iter().map(Chosen::item).collect();
                self.requests.push(Request::CopyFiles { items, cut });
            }
            Command::Paste => self.requests.push(Request::PasteFiles { into: folder }),
            Command::CopyPath => {
                let shown = if paths.is_empty() { vec![folder] } else { paths };
                let lines: Vec<_> = shown.iter().map(|path| path.display().to_string()).collect();
                self.requests.push(Request::CopyText(lines.join("\r\n")));
                self.say(words().path_copied, None, false);
            }
            Command::Gather => self.gather(paths),
            Command::Rename if count > 1 && self.choosing.is_none() => self.begin_names(items),
            Command::Rename => {
                if let Some(path) = self.first_to_rename(&paths) {
                    self.begin_rename(&path);
                }
            }
            Command::Recycle if count > 0 => self.recycle(items),
            Command::DeleteForever if count > 0 => {
                self.ask_to_delete(outermost(items, |item| &item.path).into_iter().map(Chosen::doomed).collect(), false);
            }
            Command::NewFolder => {
                let folder = self.open_chosen().unwrap_or(folder);
                self.close_find_in(pane);
                let request = actions::Request::NewFolder { parent: folder, name: OsString::from(words().new_folder) };
                self.ask(request, Asked { count: 1, rename_after: true, ..Asked::default() });
            }
            Command::Properties => {
                self.show_properties(if paths.is_empty() { vec![folder] } else { paths });
            }
            Command::WindowsMenu => {
                let folder = if paths.is_empty() { folder } else { parent };
                self.requests.push(Request::WindowsMenu { folder, paths, at });
            }
            Command::AddFavorite => self.add_favorite(&first.filter(|_| one_folder).unwrap_or(folder)),
            Command::ChooseGroup(section) => {
                if let Some(column) = self.column_of(pane, &parent) {
                    self.choose_group(pane, column, section, false);
                }
            }
            Command::OnlyGroup(_) | Command::FoldGroups | Command::UnfoldGroups => {
                if let Some(column) = self.column_of(pane, &parent) {
                    self.fold(pane, column, |section, _| match command {
                        Command::OnlyGroup(open) => section != open,
                        _ => command == Command::FoldGroups,
                    });
                }
            }
            Command::Tag(id) => self.toggle_tag(id, &paths),
            Command::NewTag if count > 0 => self.name_tag(None, paths, at),
            _ => self.window_command(command, pane),
        }
    }

    /// Navigation and preferences work even where no folder is open.
    fn window_command(&mut self, command: Command, pane: usize) {
        self.dirty = true;
        match command {
            Command::Visit(item) => self.visit(item),
            Command::Computer => self.go_to_computer(pane),
            Command::Tiles => {
                self.end_editing();
                self.follow_due = None;
                self.first_click = None;
                self.settings.tiles = !self.settings.tiles;
                for shown in self.tabs.iter_mut().flat_map(|tab| &mut tab.panes) {
                    shown.focus = shown.columns.len().saturating_sub(1);
                    shown.at_end = true;
                }
                self.settings_changed();
                self.choice_changed(false);
            }
            Command::RemoveFavorite(index) if index < self.settings.favorites.len() => {
                self.settings.favorites.remove(index);
                self.settings_changed();
            }
            Command::RenameFavorite(index) => {
                if let Some(name) = self.settings.favorites.get(index).map(|favorite| favorite.name.clone()) {
                    self.edit(Purpose::Favorite(index), TextField::new(&name));
                }
            }
            Command::MoveFavorite(from, to) => self.move_favorite(from, to),
            Command::Sort(order) => {
                self.settings.order = order;
                self.settings.descending = matches!(order, Order::Modified | Order::Size);
                self.view_changed();
            }
            Command::Descending => {
                self.settings.descending = !self.settings.descending;
                self.view_changed();
            }
            Command::Group(group) => {
                self.settings.group = group;
                self.view_changed();
            }
            Command::ShowHidden => {
                self.settings.show_hidden = !self.settings.show_hidden;
                self.view_changed();
            }
            Command::Details => {
                self.settings.details = !self.settings.details;
                self.settings_changed();
            }
            Command::Refresh => {
                self.reset_colours();
                self.read_places();
                for column in &self.tab().panes[pane].columns {
                    self.engine.files.refresh_folder(column.id);
                }
                self.engine.files.refresh_drives();
                if self.subject.weighing.is_some() {
                    self.weigh();
                }
            }
            Command::ChooseAll => self.choose_all(),
            Command::Undo => self.take_back_last(),
            Command::TakeBack(id) => {
                self.drop_notice();
                self.take_back(id);
            }
            Command::Back => self.travel(pane, false),
            Command::Forward => self.travel(pane, true),
            Command::Parent => self.go_up(),
            Command::OneView => self.set_split(false),
            Command::SplitView => self.set_split(true),
            Command::Settings => {
                self.settings_open = if self.settings_open.is_some() { None } else { Some(self.now) };
                if self.settings_open.is_some() {
                    self.starts_with_windows = system::starts_with_windows();
                    self.read_associations();
                }
            }
            Command::Find => self.begin_find(),
            Command::FindInside => {
                let writes = matches!(&self.editing, Some(Editing { purpose: Purpose::Find, .. }));
                let inside = self.find.as_ref().is_some_and(|find| find.inside);
                self.begin_find();
                self.find_in(!(writes && inside));
            }
            Command::EditPath => {
                let folder = self.pane().folder().map(Path::to_string_lossy).unwrap_or_default();
                self.edit(Purpose::Path, TextField::new(&folder));
            }
            Command::NewWindow => self.requests.push(Request::NewWindow),
            Command::NewTab => {
                let shown = self.pane();
                if let (Some(root), Some(folder)) = (shown.root().map(Path::to_owned), shown.folder().map(Path::to_owned)) {
                    self.add_tab(&root, &folder);
                } else if shown.computer.is_some() {
                    self.leave_view();
                    self.close_find();
                    self.tabs.insert(self.tab + 1, Tab::default());
                    self.tab += 1;
                    self.go_to_computer(0);
                }
            }
            Command::CloseTab => self.close_tab(self.tab),
            Command::NextTab => self.show_tab((self.tab + 1) % self.tabs.len()),
            Command::OtherPane => {
                if self.tab().split {
                    self.tab_mut().active = 1 - pane;
                    self.choice_changed(false);
                }
            }
            Command::LargePreview => {
                let open = self.large.take().is_some();
                let nothing =
                    self.found().is_none() && self.pane().column().is_some_and(|shown| shown.selection.chosen.is_empty());
                if !open && self.subject.entry.is_some() {
                    self.large = Some(self.now);
                    self.ask_preview();
                } else if let Some(folder) = self.pane().folder().filter(|_| !open && nothing).map(Path::to_owned) {
                    // The open folder stands for itself.
                    self.show_map(&folder);
                }
            }
            Command::PreviewPanel => {
                self.settings.preview = !self.settings.preview;
                self.ask_preview();
                self.settings_changed();
            }
            Command::MeasureFolder => self.weigh(),
            Command::Failures => {
                if !self.failures.is_empty() {
                    let failures = std::mem::take(&mut self.failures);
                    self.ask_user(Dialog::Failures(failures));
                }
                self.drop_notice();
            }
            Command::ShowTag(id) => self.show_tag(id),
            Command::EditTag(id) => {
                let at = self.menu.as_ref().map(|menu| menu.at).or(self.mouse).unwrap_or_default();
                self.name_tag(Some(id), Vec::new(), at);
            }
            Command::RemoveTag(id) => self.remove_tag(id),
            Command::RestoreTag => self.restore_tag(),
            Command::Tray => {
                self.settings.tray = !self.settings.tray;
                self.requests.push(Request::Tray);
                self.settings_changed();
            }
            Command::Hotkey => {
                self.settings.hotkey = !self.settings.hotkey;
                self.requests.push(Request::Hotkey);
                self.settings_changed();
            }
            Command::ExternalTabs => {
                self.settings.external_tabs = !self.settings.external_tabs;
                self.settings_changed();
            }
            Command::OpenFolders | Command::WinE if !self.changing_associations => {
                let (setting, on) = match command {
                    Command::OpenFolders => (system::Setting::Folders, !self.open_folders),
                    _ => (system::Setting::WinE, !self.win_e),
                };
                self.changing_associations = self.engine.ask(move |results| {
                    results.push(Event::Associations(system::set(setting, on).is_ok()));
                });
                if !self.changing_associations {
                    self.say(words().association_failed, None, true);
                }
            }
            Command::StartWithWindows => {
                if system::start_with_windows(!self.starts_with_windows).is_err() {
                    self.say(words().startup_failed, None, true);
                }
                self.starts_with_windows = system::starts_with_windows();
            }
            Command::Quit => self.quit(),
            _ => {}
        }
    }

    /// Takes a favourite to another place. The folder on top is the one a start opens.
    pub fn move_favorite(&mut self, from: usize, to: usize) {
        let favorites = &mut self.settings.favorites;
        if from == to || from >= favorites.len() || to >= favorites.len() {
            return;
        }
        let first = |favorites: &[crate::settings::Favorite]| {
            favorites.iter().find(|favorite| Path::new(&favorite.path).is_absolute()).cloned()
        };
        let before = first(favorites);
        let moved = favorites.remove(from);
        favorites.insert(to, moved);
        let now = first(favorites);
        if let Some(now) = now.filter(|now| self.settings.beginning == Beginning::First && before.as_ref() != Some(now)) {
            self.say((words().new_start)(&now.name), None, false);
        }
        self.settings_changed();
    }

    fn column_of(&self, pane: usize, folder: &Path) -> Option<usize> {
        self.tab().panes[pane].columns.iter().position(|column| column.path == folder)
    }

    /// Folds groups of files in a column or opens them. The heading in sight at the top stays there.
    pub fn fold(&mut self, pane: usize, column: usize, folds: impl Fn(usize, bool) -> bool) {
        let row_height = f64::from(self.row_height());
        let Some(shown) = self.tab_mut().panes[pane].columns.get_mut(column) else {
            return;
        };
        let before = shown.selection.clone();
        let top = match &shown.tiles {
            Some(tiles) => tiles.section_at(shown.scroll.at),
            None => shown.lines.group_at((shown.scroll.at / row_height) as usize).map(|(section, _)| section),
        };
        shown.fold(folds);
        let position = |section| match &shown.tiles {
            Some(tiles) => tiles.section_top(section),
            None => shown.lines.of_section(section).map(|line| line as f64 * row_height),
        };
        if let Some(start) = top.and_then(position) {
            let most = shown.max_scroll(row_height as f32);
            let start = start.min(most);
            if shown.scroll.to.max(shown.scroll.at) > start {
                shown.scroll = crate::geometry::Glide::still(start);
            }
        }
        if shown.selection != before {
            self.follow_choice(pane, column);
        }
        self.dirty = true;
    }

    pub fn choose_group(&mut self, pane: usize, column: usize, section: usize, beside: bool) {
        let tab = self.tab_mut();
        let Some(shown) = tab.panes[pane].columns.get_mut(column) else {
            return;
        };
        shown.choose_section(section, beside);
        tab.active = pane;
        self.follow_choice(pane, column);
    }

    /// Goes into a folder, so the keyboard is in its column.
    fn enter(&mut self, pane: usize, folder: &Path) {
        if self.found().is_some() {
            self.go_to_path(folder);
            return;
        }
        let shown = &self.tab().panes[pane];
        match shown.columns.iter().position(|column| same_path(&column.path, folder)) {
            Some(column) => self.enter_column(pane, column),
            None => self.go_to_path(folder),
        }
    }

    pub fn enter_column(&mut self, pane: usize, column: usize) {
        let row_height = self.row_height();
        let shown = &mut self.tabs[self.tab].panes[pane];
        let Some(entered) = shown.columns.get_mut(column) else {
            return;
        };
        if entered.only_folders && entered.lines.rows() == 0 {
            return;
        }
        if entered.selection.chosen.is_empty() && !entered.entries().is_empty() {
            let row = entered.open_row.or(entered.selection.lead).or(entered.lines.row_at(0)).unwrap_or(0);
            entered.selection.only(row);
            entered.show_row(row, row_height);
        }
        shown.focus = column;
        self.show_column(pane, column);
        self.follow_choice(pane, column);
    }

    fn choose_all(&mut self) {
        let files_only = self.browser_mode().is_some();
        if let Some(find) = self.found_mut() {
            find.selection.all(find.found.len());
            if files_only {
                find.selection.chosen.retain(|row| !find.found[*row].entry.folder);
            }
            self.choice_changed(false);
            return;
        }
        let pane = self.tab().active;
        let shown = self.pane_mut();
        // After one click on a folder its content is what lies open.
        let entered =
            shown.column().is_some_and(|column| column.selection.chosen.len() == 1 && column.selection.lead == column.open_row);
        if entered && shown.focus + 1 < shown.columns.len() {
            shown.focus = shown.columns.len() - 1;
        }
        let focus = shown.focus;
        let Some(column) = shown.columns.get_mut(focus) else {
            return;
        };
        if column.lines.rows() > 0 {
            column.choose_all();
            if files_only && let Some(listing) = &column.listing {
                column.selection.chosen.retain(|row| !listing.entries[*row].folder);
            }
            self.follow_choice(pane, focus);
        }
    }

    /// Copies or moves files that were pasted or dropped.
    pub fn bring(&mut self, sources: Vec<PathBuf>, into: PathBuf, cut: bool) {
        let sources = if cut { outermost(sources, |path| path) } else { sources };
        let count = sources.len();
        if count == 0 {
            return;
        }
        let request = if cut { actions::Request::Move { sources, into } } else { actions::Request::Copy { sources, into } };
        self.ask(request, Asked { count, ..Asked::default() });
    }

    /// The files on the clipboard were read. When others were copied here meanwhile, it is not known which of
    /// them these are.
    pub fn pasted(&mut self, files: Result<Option<actions::ClipboardFiles>, actions::Failure>, into: PathBuf, copies: u64) {
        match files {
            _ if copies != self.copies => {
                self.say(words().clipboard_changed, None, true);
            }
            Ok(Some(files)) => {
                self.cut.clear();
                self.bring(files.paths, into, files.cut);
            }
            Ok(None) => self.say(words().no_files, None, false),
            Err(failure) => self.say(failure.message, None, true),
        }
    }

    /// Answers the dialog in front with one of its buttons.
    pub fn answer(&mut self, button: usize) {
        if matches!(self.dialogs.front(), Some(Dialog::Held(_))) {
            self.held_button(button);
            return;
        }
        let Some(dialog) = self.dialogs.pop_front() else {
            return;
        };
        self.next_dialog();
        match dialog {
            Dialog::Delete { items, .. } => {
                if button == 0 {
                    let asked = Asked { count: items.len(), deleted: items.clone(), ..Asked::default() };
                    self.ask(actions::Request::DeleteForever { items }, asked);
                }
            }
            Dialog::Conflict { id, for_all, .. } => {
                let choice = match button {
                    0 => actions::Choice::Replace,
                    1 => actions::Choice::KeepBoth,
                    2 => actions::Choice::Skip,
                    _ => {
                        self.engine.actions.cancel(id);
                        return;
                    }
                };
                self.engine.actions.answer(id, actions::Answer { choice, for_all });
            }
            Dialog::Failures(_) | Dialog::Held(_) => {}
            Dialog::Leave => match button {
                0 => {
                    self.leaving = Leaving::AfterWork;
                    // Another question about the files has to stay in sight.
                    if self.dialogs.is_empty() {
                        self.requests.push(Request::Minimize);
                    }
                }
                1 => {
                    self.leaving = Leaving::Now;
                    self.asked.keys().for_each(|id| self.engine.actions.cancel(*id));
                }
                _ => self.leaving = Leaving::No,
            },
        }
    }
}

/// Leaves out what lies in another one of the items. It goes along with that, and nothing would be left of it
/// when its own turn comes.
fn outermost<T>(items: Vec<T>, path: impl Fn(&T) -> &PathBuf) -> Vec<T> {
    let all: HashSet<PathBuf> = items.iter().map(|item| path(item).clone()).collect();
    let is_inside = |item: &T| path(item).ancestors().skip(1).any(|folder| all.contains(folder));
    items.into_iter().filter(|item| !is_inside(item)).collect()
}

pub fn column_context(pane: usize, shown: &Pane, column: &Column) -> Context {
    let folder = shown.folder().unwrap_or(&column.path).to_owned();
    let items = column.chosen().map(|entry| Chosen::listed(&column.path, entry)).collect();
    Context { pane, folder, parent: column.path.clone(), items }
}

pub fn found_context(find: &Find) -> Context {
    let chosen = find.selection.chosen.iter().filter_map(|row| find.found.get(*row));
    let items: Vec<_> = chosen.map(|found| Chosen::listed(&found.folder, &found.entry)).collect();
    let parent = items.first().and_then(|item| item.path.parent()).unwrap_or(&find.root).to_owned();
    Context { pane: find.pane, folder: find.root.clone(), parent, items }
}

fn open_terminal(folder: PathBuf) {
    let open = move || {
        let terminal = std::process::Command::new("wt.exe").arg("-d").arg(&folder).spawn();
        if terminal.is_err() {
            let _ = std::process::Command::new("powershell.exe").current_dir(&folder).spawn();
        }
    };
    let _ = std::thread::Builder::new().spawn(open);
}

/// Menus.
impl App {
    pub fn entry(&self, command: Command, text: &str, icon: Icon, keys: &'static str) -> MenuEntry {
        MenuEntry {
            command,
            text: text.to_owned(),
            icon: Some(icon),
            dot: None,
            keys,
            enabled: true,
            checked: false,
            line_before: false,
        }
    }

    /// Menu for the chosen files, or for the folder itself when nothing is chosen.
    pub fn open_menu(&mut self, at: crate::geometry::Point, context: Context) {
        use Command::*;
        if self.choosing.is_some() {
            let entries = self.choosing_menu(&context);
            self.show_menu(at, entries, Some(context));
            return;
        }
        let line = |entry: MenuEntry| MenuEntry { line_before: true, ..entry };
        let mut entries = Vec::new();
        if context.items.is_empty() {
            entries.push(self.entry(NewFolder, words().new_folder, Icon::Plus, "Ctrl+Shift+N"));
            entries.push(self.entry(Paste, words().paste, Icon::Paste, "Ctrl+V"));
            entries.push(line(self.entry(ViewMenu, words().view_menu, Icon::Group, "")));
            entries.push(self.entry(Refresh, words().refresh, Icon::Refresh, "F5"));
            entries.push(line(self.entry(SpaceMap, words().space_map, Icon::Map, "")));
            entries.push(self.entry(OpenTerminal, words().terminal, Icon::Terminal, ""));
            entries.push(self.entry(CopyPath, words().copy_path, Icon::Link, "Ctrl+Shift+C"));
            entries.push(self.entry(AddFavorite, words().add_favorite, Icon::Star, ""));
        } else {
            entries.push(self.entry(Open, words().open, Icon::FolderLine, "Enter"));
            if self.found().is_some() {
                entries.push(self.entry(ShowInFolder, words().show_in_folder, Icon::Columns, ""));
            }
            if context.one_folder() {
                entries.push(self.entry(OpenTab, words().open_tab, Icon::Tab, ""));
                entries.push(self.entry(OpenBelow, words().open_below, Icon::Split, ""));
                entries.push(self.entry(OpenTerminal, words().terminal, Icon::Terminal, ""));
                entries.push(self.entry(SpaceMap, words().space_map, Icon::Map, "Space"));
            }
            entries.push(line(self.entry(Cut, words().cut, Icon::Scissors, "Ctrl+X")));
            entries.push(self.entry(Copy, words().copy, Icon::Copy, "Ctrl+C"));
            entries.push(self.entry(Paste, words().paste, Icon::Paste, "Ctrl+V"));
            entries.push(self.entry(CopyPath, words().copy_path, Icon::Link, "Ctrl+Shift+C"));
            if self.win.connected() {
                entries.push(self.entry(Gather, words().to_drawer, Icon::Plus, "Ctrl+Shift+D"));
            }
            entries.push(line(self.entry(Rename, words().rename, Icon::Pencil, "F2")));
            entries.push(self.entry(Recycle, words().recycle, Icon::Trash, "Delete"));
            entries.push(self.entry(Tags, words().tags, Icon::Tag, ""));
            if context.one_folder() {
                entries.push(line(self.entry(AddFavorite, words().add_favorite, Icon::Star, "")));
            }
        }
        entries.push(line(self.entry(Properties, words().properties, Icon::Info, "Alt+Enter")));
        entries.push(self.entry(WindowsMenu, words().windows_menu, Icon::Windows, "Shift+F10"));
        self.add_programs(&mut entries, &context);
        self.show_menu(at, entries, Some(context));
    }

    /// How files are put together, sorted and shown, the same for all folders.
    fn open_view_menu(&mut self, at: crate::geometry::Point, context: Context) {
        use Command::{Descending, Details, ShowHidden, Sort, Tiles};
        let settings = &self.settings;
        let (group, order) = (settings.group, settings.order);
        let choices = [
            (Command::Group(Group::None), words().no_group, "", group == Group::None),
            (Command::Group(Group::Extension), words().group_extension, "Ctrl+G", group == Group::Extension),
            (Command::Group(Group::Modified), words().group_date, "", group == Group::Modified),
            (Sort(Order::Name), words().sort_name, "", order == Order::Name),
            (Sort(Order::Modified), words().sort_modified, "", order == Order::Modified),
            (Sort(Order::Size), words().sort_size, "", order == Order::Size),
            (Sort(Order::Kind), words().sort_kind, "", order == Order::Kind),
            (Descending, words().descending, "", settings.descending),
            (Tiles, words().tiles, "Ctrl+3", settings.tiles),
            (Details, words().show_details, "", settings.details),
            (ShowHidden, words().show_hidden, "Ctrl+H", settings.show_hidden),
        ];
        let entry = |(command, text, keys, checked)| MenuEntry {
            icon: None,
            checked,
            line_before: matches!(command, Sort(Order::Name) | Tiles),
            ..self.entry(command, text, Icon::Check, keys)
        };
        let entries = choices.into_iter().map(entry).collect();
        // The button at the top has its menu below it, wherever it was clicked.
        let button = self.areas.iter().find(|(_, target)| *target == Target::Command(Command::ViewMenu));
        let below =
            button.filter(|_| self.menu.is_none()).map(|(area, _)| crate::geometry::Point { x: area.x, y: area.bottom() + 6.0 });
        self.show_menu(below.unwrap_or(at), entries, Some(context));
    }

    pub fn open_group_menu(&mut self, at: crate::geometry::Point, (pane, column, section): (usize, usize, usize)) {
        let Some(shown) = self.tab().panes[pane].columns.get(column) else {
            return;
        };
        let folder = shown.path.clone();
        let entries = vec![
            self.entry(Command::ChooseGroup(section), words().select_group, Icon::Check, ""),
            MenuEntry { line_before: true, ..self.entry(Command::OnlyGroup(section), words().only_group, Icon::Down, "") },
            self.entry(Command::FoldGroups, words().fold_groups, Icon::Right, ""),
            self.entry(Command::UnfoldGroups, words().unfold_groups, Icon::Down, ""),
            MenuEntry { line_before: true, ..self.entry(Command::ViewMenu, words().view_menu, Icon::Group, "") },
        ];
        let context = Context { pane, folder: folder.clone(), parent: folder, items: Vec::new() };
        self.show_menu(at, entries, Some(context));
    }

    pub fn open_favorite_menu(&mut self, at: crate::geometry::Point, index: usize) {
        use Command::*;
        let mut entries = vec![self.entry(RenameFavorite(index), words().rename, Icon::Pencil, "")];
        let is_folder = self.settings.favorites.get(index).is_some_and(|favorite| Path::new(&favorite.path).is_absolute());
        let top = if is_folder && self.settings.beginning == Beginning::First { words().make_first } else { words().move_top };
        let above = index > 0;
        entries.push(MenuEntry { enabled: above, ..self.entry(MoveFavorite(index, 0), top, Icon::Star, "") });
        let up = self.entry(MoveFavorite(index, index.saturating_sub(1)), words().move_up, Icon::Up, "");
        entries.push(MenuEntry { enabled: above, ..up });
        let below = index + 1 < self.settings.favorites.len();
        entries
            .push(MenuEntry { enabled: below, ..self.entry(MoveFavorite(index, index + 1), words().move_down, Icon::Down, "") });
        entries
            .push(MenuEntry { line_before: true, ..self.entry(RemoveFavorite(index), words().remove_favorite, Icon::Close, "") });
        let context = self.settings.favorites.get(index).and_then(|favorite| self.place_context(Path::new(&favorite.path)));
        if let Some(context) = &context {
            entries.insert(0, self.entry(OpenTab, words().open_tab, Icon::Tab, ""));
            entries.insert(1, self.entry(OpenBelow, words().open_below, Icon::Split, ""));
            entries.insert(2, self.entry(OpenTerminal, words().terminal, Icon::Terminal, ""));
            entries.insert(3, self.entry(SpaceMap, words().space_map, Icon::Map, ""));
            entries[4].line_before = true;
            self.add_programs(&mut entries, context);
        }
        let context = context.or_else(|| {
            self.settings.favorites.get(index).map(|favorite| Context {
                pane: self.tab().active,
                parent: PathBuf::new(),
                folder: PathBuf::from(&favorite.path),
                items: Vec::new(),
            })
        });
        entries.push(MenuEntry { line_before: true, ..self.entry(Properties, words().properties, Icon::Info, "") });
        self.show_menu(at, entries, context);
    }

    pub fn open_place_menu(&mut self, at: crate::geometry::Point, folder: &Path) {
        use Command::*;
        let mut entries = vec![
            self.entry(OpenTab, words().open_tab, Icon::Tab, ""),
            self.entry(OpenBelow, words().open_below, Icon::Split, ""),
            self.entry(OpenTerminal, words().terminal, Icon::Terminal, ""),
            self.entry(SpaceMap, words().space_map, Icon::Map, ""),
            MenuEntry { line_before: true, ..self.entry(CopyPath, words().copy_path, Icon::Link, "") },
            self.entry(AddFavorite, words().add_favorite, Icon::Star, ""),
            MenuEntry { line_before: true, ..self.entry(Properties, words().properties, Icon::Info, "") },
        ];
        let context = self.place_context(folder);
        if let Some(context) = &context {
            self.add_programs(&mut entries, context);
        }
        self.show_menu(at, entries, context);
    }

    fn place_context(&self, folder: &Path) -> Option<Context> {
        if folder == Path::new(RECYCLE_BIN) {
            return None;
        }
        Some(Context {
            pane: self.tab().active,
            folder: folder.to_owned(),
            parent: folder.parent().unwrap_or(folder).to_owned(),
            items: vec![Chosen { path: folder.to_owned(), folder: true, created: None }],
        })
    }

    pub fn show_menu(&mut self, at: crate::geometry::Point, entries: Vec<MenuEntry>, context: Option<Context>) {
        self.settings_open = None;
        self.menu = Some(Menu { at, entries, lead: None, context, opened: self.now });
        self.dirty = true;
    }

    /// Runs an entry of the open menu on what the menu was opened for.
    pub fn use_menu(&mut self, index: usize) {
        let Some(menu) = &self.menu else { return };
        let Some(entry) = menu.entries.get(index).filter(|entry| entry.enabled) else {
            return;
        };
        let command = entry.command;
        match menu.context.clone() {
            Some(context) => self.run_on(command, context),
            None => self.run(command),
        }
        // These open another list in place of the menu.
        if !matches!(command, Command::Tags | Command::ViewMenu | Command::FolderColour) {
            self.menu = None;
        }
    }
}
