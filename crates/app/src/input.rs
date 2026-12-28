//! Mouse, keyboard, input method and files dragged into the window.

use crate::app::*;
use crate::commands::{column_context, found_context};
use crate::format;
use crate::geometry::{Glide, Point, Rect};
use crate::model::{Computer, Pane, Selection, is_within, same_path};
use crate::settings::{Group, RECYCLE_BIN};
use crate::text_field::Step;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use trellis_actions::api as actions;
use trellis_files::api::DriveKind;
use trellis_words::words;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// A press becomes a drag after moving this far.
const DRAG_DISTANCE: f32 = 5.0;
/// How far pages can shrink and grow, in notches of the wheel.
const ZOOM: (f64, f64) = (-6.0, 10.0);
/// A wheel that stands still this long begins anew. Files do not follow each other faster either.
const REST: Duration = Duration::from_millis(120);
/// Among the files the wheel stands still this long before it reads the one in sight.
const LOOK: Duration = Duration::from_millis(350);
/// The wheel stays this long at the end of a text before it goes on to the next file.
const STAY: Duration = Duration::from_millis(700);

/// Mouse.
impl App {
    pub fn target_at(&self, point: Point) -> Option<Target> {
        self.areas.iter().rev().find(|(area, _)| area.contains(point)).map(|(_, target)| *target)
    }

    pub fn mouse_move(&mut self, point: Point, mods: Mods) {
        if self.mouse != Some(point) {
            self.mouse = Some(point);
            self.mouse_moved = self.now;
            self.dirty |= self.tip_visible;
        }
        let target = self.target_at(point);
        if target != self.hover {
            self.hover = target;
            self.no_tip = false;
            self.dirty = true;
            if let (Some(menu), Some(Target::Menu(index))) = (&mut self.menu, target) {
                menu.lead = Some(index);
            }
        }
        if let Some(press) = self.press {
            self.drag_to(press, point, mods);
        }
    }

    pub fn mouse_leave(&mut self) {
        self.mouse = None;
        self.hover = None;
        self.dirty = true;
    }

    pub fn mouse_down(&mut self, point: Point, button: Button, mods: Mods, clicks: u32) {
        // One folder is chosen at a time, so no key changes what a click means there.
        let mods = if self.folders_only() { Mods::default() } else { mods };
        self.reconsider();
        self.mouse_move(point, mods);
        self.end_band();
        self.typed = Typed::default();
        self.no_tip = true;
        self.dirty = true;
        let under = |areas: &[(Rect, Target)]| areas.iter().rposition(|(area, _)| area.contains(point));
        let mut place = under(&self.areas);
        if let Some(index) = place
            && self.areas[index].1 == Target::Dismiss
        {
            // A click beside a menu closes it and still reaches what lies below.
            let passes = self.large.is_none();
            self.menu = None;
            self.settings_open = None;
            self.large = None;
            if matches!(self.editing, Some(Editing { purpose: Purpose::Tag { .. }, .. })) {
                self.cancel_editing();
            }
            place = if passes { under(&self.areas[..index]) } else { None };
        }
        let Some(target) = place.map(|index| self.areas[index].1) else {
            return;
        };
        if matches!(target, Target::Dialog(_) | Target::ForAll) && !self.takes_answers() {
            return;
        }
        let clicks = if mods.ctrl || mods.shift { 1 } else { clicks };
        let first = self.first_click.replace(FirstClick { target, file: None }).filter(|_| clicks > 1);
        if let Target::Found(row) = target
            && self.browser_mode().is_some()
            && button == Button::Left
        {
            // Results may move between clicks. Confirm only the exact single
            // result the user pressed, not a different row or a whole group.
            let file = self.find.as_ref().and_then(|find| find.found.get(row)).map(|hit| hit.folder.join(&hit.entry.name));
            if let Some(first) = first.as_ref().filter(|first| first.target == target) {
                if clicks == 2 && file == first.file && self.chosen_item().is_some_and(|(path, _)| Some(path) == file) {
                    self.run(Command::Open);
                }
                return;
            }
            if !mods.ctrl && !mods.shift {
                self.first_click = Some(FirstClick { target, file });
            }
        }
        if let Some(first) = &first
            && matches!(first.target, Target::Row { .. })
        {
            if let Some(file) = first.file.as_ref().filter(|_| clicks == 2 && button == Button::Left) {
                if self.browser_mode().is_some() {
                    // A refresh between clicks must not submit a different file.
                    if first.target == target
                        && let Target::Row { row, .. } = target
                        && self.pane().column().is_some_and(|column| column.selection.chosen.contains(&row))
                        && self.chosen_item().is_some_and(|(path, _)| path == *file)
                    {
                        self.decide();
                    }
                } else {
                    self.open_file(file);
                }
            } else if clicks == 2
                && button == Button::Left
                && first.target == target
                && let Target::Row { pane, column, row } = target
                && self.tab().panes[pane]
                    .columns
                    .get(column)
                    .and_then(|c| c.entry(row))
                    .is_some_and(|e| e.folder && (e.online_only || self.settings.tiles))
            {
                self.open_row(pane, column, row);
            }
            self.first_click = Some(FirstClick { target: first.target, file: None });
            return;
        }
        let clicks = if first.is_some_and(|first| first.target == target) { clicks } else { 1 };
        self.press = Some(Press { target, at: point, button, grab: None, collapse: false });
        if target == Target::Field
            && let Some(card) = &mut self.properties
        {
            card.focus = crate::properties::Button::Name;
        }
        if target != Target::Field && self.properties.is_none() {
            self.leave_field(target);
        }
        match target {
            Target::Row { pane, column, row } => self.press_row(pane, column, row, button, mods),
            Target::Heading { pane, column, section } if button == Button::Left && (mods.ctrl || mods.shift) => {
                self.press = None;
                self.choose_group(pane, column, section, true);
            }
            Target::Found(row) => self.press_found(row, button, mods, clicks),
            Target::Space { pane, column } if button == Button::Left => self.press_space(pane, column, mods),
            Target::PaneSpace(pane) if button == Button::Left => {
                if let Some(computer) = &mut self.tab_mut().panes[pane].computer {
                    computer.letter = None;
                    self.tab_mut().active = pane;
                    self.choice_changed(false);
                    return;
                }
                let last = self.tab().panes[pane].columns.len().saturating_sub(1);
                self.press_space(pane, last, mods);
            }
            Target::FoundSpace if button == Button::Left => {
                let keep = mods.ctrl || mods.shift;
                self.work_in_found();
                self.begin_band(None, keep);
                if let Some(find) = self.find.as_mut().filter(|_| !keep) {
                    find.selection = Selection::default();
                }
                self.choice_changed(false);
            }
            Target::ColumnEdge { pane, column } if button == Button::Left => {
                if clicks == 2 {
                    self.fit = Some((pane, column));
                } else if let Some(pressed) = self.tab().panes[pane].columns.get(column) {
                    self.grab(Grab::Column { width: pressed.width.at as f32 });
                }
            }
            Target::ColumnThumb { pane, column } => {
                if let Some(pressed) = self.tab().panes[pane].columns.get(column) {
                    self.grab(Grab::Thumb { scroll: pressed.scroll.to });
                }
            }
            Target::VolumeThumb(pane) => {
                if let Some(computer) = &self.tab().panes[pane].computer {
                    self.grab(Grab::Thumb { scroll: computer.scroll.to });
                }
            }
            Target::FoundThumb => {
                if let Some(find) = &self.find {
                    self.grab(Grab::Thumb { scroll: find.scroll.to });
                }
            }
            Target::SidebarEdge => self.grab(Grab::Sidebar { width: self.settings.sidebar_width }),
            Target::PreviewEdge => self.grab(Grab::Preview { width: self.settings.preview_width }),
            Target::PreviewThumb => self.grab(Grab::Thumb { scroll: self.subject.scroll.to }),
            Target::PreviewSheet if button == Button::Left && self.large.is_some() => {
                let (aside, scroll) = (self.subject.aside.at, self.subject.scroll.at);
                self.grab(Grab::Pages { aside, scroll });
            }
            Target::Glass => {
                self.grab(Grab::Glass);
                self.drag_to(self.press.unwrap(), point, mods);
            }
            Target::Field => {
                self.grab(Grab::Text);
                let now = self.now;
                if let Some(editing) = &mut self.editing {
                    editing.since = now;
                    match clicks {
                        1 => editing.field.press(point.x, mods.shift),
                        2 => editing.field.select_word_at(point.x),
                        _ => editing.field.select_all(),
                    }
                    self.requests.push(Request::EndComposition);
                }
            }
            Target::FindBox => {
                self.work_in_found();
                self.run(Command::Find);
            }
            _ => {}
        }
    }

    pub fn mouse_up(&mut self, point: Point, button: Button) {
        let Some(press) = self.press.take() else {
            return;
        };
        self.dirty = true;
        if self.end_band() {
            return;
        }
        if press.grab == Some(Grab::Favorite) {
            if let Some((from, gap)) = self.carried.take() {
                self.move_favorite(from, if gap > from { gap - 1 } else { gap });
            }
            return;
        }
        if matches!(press.grab, Some(Grab::Sidebar { .. } | Grab::Preview { .. } | Grab::Glass)) {
            self.settings_changed();
            self.ask_preview();
        }
        if press.button != button || self.target_at(point) != Some(press.target) {
            return;
        }
        match (button, press.target) {
            (Button::Left, Target::Row { pane, column, row }) if press.collapse && press.grab == Some(Grab::Files) => {
                if let Some(pressed) = self.tab_mut().panes[pane].columns.get_mut(column) {
                    pressed.selection.only(row);
                    self.follow_choice(pane, column);
                }
            }
            (Button::Left, target) => self.click(target),
            (Button::Right, target) => self.right_click(target, point),
            (Button::Middle, Target::Tab(tab)) => self.close_tab(tab),
            (
                Button::Middle,
                Target::Favorite(_) | Target::Drive(_) | Target::Volume { .. } | Target::Place(_) | Target::Crumb { .. },
            ) if self.choosing.is_none() => {
                if let Some(folder) = self.folder_of(press.target) {
                    let root = self.root_for(&folder, self.tab().active);
                    self.add_tab(&root, &folder);
                }
            }
            _ => {}
        }
    }

    pub fn grab(&mut self, grab: Grab) {
        // Nothing is carried away from where a folder is chosen.
        let carries = matches!(grab, Grab::Files | Grab::Favorite) && self.choosing.is_some();
        if let Some(press) = self.press.as_mut().filter(|_| !carries) {
            press.grab = Some(grab);
        }
    }

    /// Clicking elsewhere keeps a new name and drops a half typed path.
    fn leave_field(&mut self, target: Target) {
        match self.editing.as_ref().map(|editing| &editing.purpose) {
            Some(Purpose::Rename { .. } | Purpose::Favorite(_) | Purpose::Path | Purpose::SaveName) => self.end_editing(),
            Some(Purpose::Find) if !matches!(target, Target::ClearFind | Target::FindIn(_)) => {
                self.cancel_editing();
                if self.find.as_ref().is_some_and(|find| find.text.trim().is_empty()) {
                    self.close_find();
                }
            }
            _ => {}
        }
    }

    /// Beside the names nothing is chosen, unless a key asks to keep what is.
    fn press_space(&mut self, pane: usize, column: usize, mods: Mods) {
        let keep = mods.ctrl || mods.shift;
        self.begin_band(Some((pane, column)), keep);
        let tab = self.tab_mut();
        tab.active = pane;
        let shown = &mut tab.panes[pane];
        let Some(pressed) = shown.columns.get_mut(column) else {
            return;
        };
        if keep {
            shown.work_in(column);
            self.choice_changed(false);
        } else {
            pressed.selection = Selection::default();
            self.follow_choice(pane, column);
        }
    }

    fn press_row(&mut self, pane: usize, column: usize, row: usize, button: Button, mods: Mods) {
        let shown = &mut self.tabs[self.tab].panes[pane];
        let Some(pressed) = shown.columns.get(column) else {
            return;
        };
        let Some(entry) = pressed.entry(row) else {
            return;
        };
        let is_folder = entry.folder;
        let path = pressed.path.join(&entry.name);
        let already = pressed.selection.chosen.contains(&row);
        let several = pressed.selection.chosen.len() > 1;
        if button == Button::Middle {
            if is_folder && self.choosing.is_none() {
                let root = self.root_for(&path, pane);
                self.add_tab(&root, &path);
            }
            return;
        }
        shown.work_in(column);
        self.tab_mut().active = pane;
        if button == Button::Left && !is_folder && !mods.ctrl && !mods.shift {
            self.first_click = Some(FirstClick { target: Target::Row { pane, column, row }, file: Some(path.clone()) });
        }
        let free = button == Button::Left && !already && !mods.shift && !self.pressed_name();
        if free {
            self.begin_band(Some((pane, column)), mods.ctrl);
        }
        if already && (button == Button::Right || several && !mods.ctrl && !mods.shift) {
            // All of them stay chosen, for the menu or for a drag.
            if let Some(press) = self.press.as_mut().filter(|_| button == Button::Left) {
                press.grab = Some(Grab::Files);
                press.collapse = true;
            }
            self.choice_changed(false);
            return;
        }
        let Some(pressed) = self.tab_mut().panes[pane].columns.get_mut(column) else {
            return;
        };
        match button {
            Button::Left if mods.shift => pressed.choose_to(row),
            Button::Left if mods.ctrl => pressed.selection.toggle(row),
            _ => pressed.selection.only(row),
        }
        if button == Button::Left && !free {
            self.grab(Grab::Files);
        }
        self.follow_choice(pane, column);
    }

    /// The keyboard goes to the pane with the search results.
    fn work_in_found(&mut self) {
        if let Some(pane) = self.find.as_ref().map(|find| find.pane) {
            self.tab_mut().active = pane;
        }
    }

    fn press_found(&mut self, row: usize, button: Button, mods: Mods, clicks: u32) {
        self.work_in_found();
        let Some(find) = self.find.as_ref().filter(|find| row < find.found.len()) else {
            return;
        };
        let already = find.selection.chosen.contains(&row);
        let free = button == Button::Left && !already && !mods.shift && !self.pressed_name();
        if free {
            self.begin_band(None, mods.ctrl);
        }
        let Some(find) = &mut self.find else { return };
        match button {
            Button::Left if clicks == 2 => {
                self.run(Command::Open);
                return;
            }
            Button::Left if mods.shift => find.selection.extend_to(row),
            Button::Left if mods.ctrl => find.selection.toggle(row),
            _ if already => {}
            _ => find.selection.only(row),
        }
        if button == Button::Left && !free {
            self.grab(Grab::Files);
        }
        self.choice_changed(false);
    }

    fn click(&mut self, target: Target) {
        match target {
            Target::SaveName => self.edit_save_name(),
            Target::UseWindows => self.leave_browser(None),
            Target::Property(button) => self.property_button(button),
            Target::Minimize => self.requests.push(Request::Minimize),
            Target::Maximize => self.requests.push(Request::ToggleMaximize),
            Target::Close if self.browser_mode().is_some() => self.run(Command::Quit),
            Target::Close => self.close(),
            Target::Command(command) => self.run(command),
            Target::History { pane, forward } => self.travel(pane, forward),
            Target::Parent(pane) => {
                self.tab_mut().active = pane;
                self.go_up();
            }
            Target::ComputerPath(pane) => {
                self.tab_mut().active = pane;
                self.run(Command::EditPath);
            }
            Target::Volume { pane, letter } => self.open_volume(pane, letter),
            Target::Crumb { pane, column } => {
                self.close_find_in(pane);
                let shown = &mut self.tab_mut().panes[pane];
                if column + 1 >= shown.columns.len() {
                    self.tab_mut().active = pane;
                    self.run(Command::EditPath);
                } else if let Some(folder) = shown.columns.get(column).map(|column| column.path.clone()) {
                    let root = shown.root().unwrap_or(&folder).to_owned();
                    let from_drive = shown.from_drive;
                    self.go_to(pane, &root, &folder, from_drive);
                    if let Some(last) = self.tab_mut().panes[pane].columns.last_mut() {
                        last.selection = Selection::default();
                    }
                    self.choice_changed(false);
                }
            }
            Target::ClearFind => self.close_find(),
            Target::FindIn(inside) => self.find_in(inside),
            Target::Tab(tab) => self.show_tab(tab),
            Target::CloseTab(tab) => self.close_tab(tab),
            Target::Recent(index) => {
                let recent = self.choosing.as_ref().and_then(|choosing| choosing.recent.get(index)).cloned();
                if let Some(folder) = recent {
                    self.go_to_path(&folder);
                }
            }
            Target::Place(place) => self.visit(place),
            Target::Favorite(_) | Target::Drive(_) => {
                let pane = self.tab().active;
                match self.folder_of(target) {
                    Some(folder) => self.go_to(pane, &folder, &folder, matches!(target, Target::Drive(_))),
                    None if self.choosing.is_none() => self.engine.actions.open(Path::new(RECYCLE_BIN)),
                    None => {}
                }
            }
            Target::Tag(index) => {
                if let Some(id) = self.tags.known.get(index).map(|tag| tag.id) {
                    self.show_tag(id);
                }
            }
            Target::TagColor(index) => {
                if let Some(Editing { purpose: Purpose::Tag { color, .. }, .. }) = &mut self.editing {
                    *color = index;
                }
            }
            Target::TagDone => {
                self.finish_editing();
            }
            Target::Retry { pane, column } => {
                let now = self.now;
                if let Some(failed) = self.tab_mut().panes[pane].columns.get_mut(column) {
                    failed.failure = None;
                    failed.asked = now;
                    let id = failed.id;
                    self.engine.files.refresh_folder(id);
                }
            }
            Target::PreviewPicture => self.run(Command::LargePreview),
            Target::PreviewSheet if self.large.is_none() => self.run(Command::LargePreview),
            Target::Part(index) => self.enter_part(index),
            Target::TableName(table) => self.subject.show_table(table),
            Target::Heading { pane, column, section } => {
                self.fold(pane, column, |index, folded| folded != (index == section));
            }
            Target::ChooseGroup { pane, column, section } => self.choose_group(pane, column, section, false),
            Target::Menu(index) => self.use_menu(index),
            Target::Names(button) => self.names_button(button),
            Target::Dialog(button) => self.answer(button),
            Target::ForAll => self.toggle_for_all(),
            Target::GitHub => {
                self.engine.actions.open(std::path::Path::new("https://github.com/Phytoritas/tsuta-win"));
            }
            Target::Language(language) => {
                self.settings.language = language;
                language.unwrap_or_else(trellis_words::Language::windows).select();
                self.tip = None;
                self.drop_notice();
                self.engine.files.refresh_drives();
                self.subject.edge = 0;
                self.ask_preview();
                self.settings_changed();
            }
            Target::Look(look) => {
                self.settings.look = look;
                self.apply_look();
                self.settings_changed();
            }
            Target::Compact(compact) => {
                self.settings.compact = compact;
                self.settings_changed();
            }
            Target::Beginning(beginning) => {
                self.settings.beginning = beginning;
                self.settings_changed();
            }
            Target::Group(group) => self.run(Command::Group(group)),
            Target::Pause(id) => {
                let paused = self.jobs.iter().any(|job| job.status.id == id && job.status.state == actions::ActionState::Paused);
                if paused { self.engine.actions.resume(id) } else { self.engine.actions.pause(id) }
            }
            Target::Cancel(id) => self.engine.actions.cancel(id),
            _ => {}
        }
    }

    fn right_click(&mut self, target: Target, point: Point) {
        let of_lists = matches!(target, Target::Row { .. } | Target::Space { .. } | Target::PaneSpace(_) | Target::Found(_));
        if self.choosing.is_some() && !of_lists {
            return;
        }
        match target {
            Target::Row { pane, column, .. } => {
                let shown = &self.tab().panes[pane];
                if let Some(pressed) = shown.columns.get(column) {
                    self.open_menu(point, column_context(pane, shown, pressed));
                }
            }
            Target::Heading { pane, column, section } | Target::ChooseGroup { pane, column, section } => {
                self.open_group_menu(point, (pane, column, section));
            }
            Target::Space { pane, column } | Target::Retry { pane, column } => {
                let folder = self.tab().panes[pane].columns.get(column).map(|column| column.path.clone());
                self.open_folder_menu(point, pane, folder);
            }
            Target::PaneSpace(pane) => {
                let folder = self.tab().panes[pane].folder().map(Path::to_owned);
                self.open_folder_menu(point, pane, folder);
            }
            Target::Found(_) => {
                if let Some(context) = self.find.as_ref().map(found_context) {
                    self.open_menu(point, context);
                }
            }
            Target::Favorite(index) => self.open_favorite_menu(point, index),
            Target::Tag(index) => {
                if let Some(id) = self.tags.known.get(index).map(|tag| tag.id) {
                    self.open_known_tag_menu(point, id);
                }
            }
            Target::Place(place @ crate::integrations::Place::Device(index)) => {
                if let Some(device) = self.integrations.devices.get(index) {
                    let path = PathBuf::from(&device.parsing);
                    let context = Context { pane: self.tab().active, parent: path.clone(), folder: path, items: Vec::new() };
                    let entries = vec![
                        self.entry(Command::Visit(place), words().open, place.sign(), ""),
                        self.entry(Command::Properties, words().properties, crate::icons::Icon::Info, ""),
                    ];
                    self.show_menu(point, entries, Some(context));
                }
            }
            Target::Drive(_) | Target::Volume { .. } | Target::Place(_) | Target::Crumb { .. } => {
                if let Some(folder) = self.folder_of(target) {
                    if let Target::Volume { pane, letter } = target {
                        self.tab_mut().active = pane;
                        if let Some(computer) = &mut self.pane_mut().computer {
                            computer.letter = Some(letter);
                        }
                        self.choice_changed(false);
                    }
                    self.open_place_menu(point, &folder);
                }
            }
            _ => {}
        }
    }

    fn open_folder_menu(&mut self, point: Point, pane: usize, folder: Option<PathBuf>) {
        if let Some(folder) = folder {
            self.tab_mut().active = pane;
            let context = Context { pane, folder: folder.clone(), parent: folder, items: Vec::new() };
            self.open_menu(point, context);
        }
    }

    fn folder_of(&self, target: Target) -> Option<PathBuf> {
        match target {
            Target::Favorite(index) => {
                let path = &self.settings.favorites.get(index)?.path;
                (path != RECYCLE_BIN).then(|| PathBuf::from(path))
            }
            Target::Drive(index) => Some(self.drives.get(index)?.root.clone()),
            Target::Volume { letter, .. } => {
                self.drives.iter().find(|drive| drive.letter == letter).map(|drive| drive.root.clone())
            }
            Target::Place(place) => self.integrations.folder(place),
            Target::Crumb { pane, column } => Some(self.tab().panes[pane].columns.get(column)?.path.clone()),
            _ => None,
        }
    }

    fn drag_to(&mut self, press: Press, point: Point, mods: Mods) {
        let (across, down) = (point.x - press.at.x, point.y - press.at.y);
        match press.grab {
            None if press.button == Button::Left && across.hypot(down) > DRAG_DISTANCE => {
                let Target::Favorite(from) = press.target else { return };
                if self.choosing.is_some() {
                    return;
                }
                self.grab(Grab::Favorite);
                self.carry_favorite(from, point);
            }
            Some(Grab::Favorite) => {
                if let Target::Favorite(from) = press.target {
                    self.carry_favorite(from, point);
                }
            }
            Some(Grab::Band) => self.stretch_band(point, across.hypot(down) > DRAG_DISTANCE),
            Some(Grab::Files) if self.choosing.is_none() && across.hypot(down) > DRAG_DISTANCE && !mods.shift => {
                let items = self.pressed_files(press.target);
                self.grab(Grab::Done);
                if !items.is_empty() {
                    self.requests.push(Request::Drag(items));
                }
            }
            Some(Grab::Column { width }) => {
                if let Target::ColumnEdge { pane, column } = press.target
                    && let Some(shown) = self.tab_mut().panes[pane].columns.get_mut(column)
                {
                    let width = (width + across).clamp(120.0, 900.0);
                    shown.fixed = Some(width);
                    shown.width = crate::geometry::Glide::still(width.into());
                }
            }
            Some(Grab::Sidebar { width }) => self.settings.sidebar_width = (width + across).clamp(140.0, 420.0),
            Some(Grab::Preview { width }) => {
                let most = (self.width * 0.6).max(220.0);
                self.settings.preview_width = (width - across).clamp(220.0, most.min(720.0));
            }
            Some(Grab::Thumb { scroll }) => {
                let row_height = self.row_height();
                let moved = |area: Rect, content: f64| scroll + f64::from(down) * content / f64::from(area.h.max(1.0));
                if press.target == Target::PreviewThumb {
                    let subject = &mut self.subject;
                    subject.read = None;
                    subject.scroll = Glide::still(moved(subject.area, subject.content).clamp(0.0, subject.limits.1));
                } else if let Target::VolumeThumb(pane) = press.target {
                    let area = self.tab().panes[pane].area;
                    let content = Computer::content(area.w, self.drives.len());
                    if let Some(computer) = &mut self.tab_mut().panes[pane].computer {
                        let most = (content - f64::from(area.h)).max(0.);
                        computer.scroll = Glide::still(moved(area, content).clamp(0., most));
                    }
                } else if let Target::ColumnThumb { pane, column } = press.target
                    && let Some(shown) = self.tab_mut().panes[pane].columns.get_mut(column)
                {
                    let to = moved(shown.area, shown.content_height(row_height)).clamp(0.0, shown.max_scroll(row_height));
                    shown.scroll = Glide::still(to);
                    shown.sought = None;
                } else if let Some(find) = &mut self.find {
                    let content = find.found.len() as f64 * f64::from(find.row);
                    let most = (content - f64::from(find.area.h)).max(0.0);
                    find.scroll = Glide::still(moved(find.area, content).clamp(0.0, most));
                }
            }
            Some(Grab::Pages { aside, scroll }) => {
                let subject = &mut self.subject;
                subject.aside = Glide::still((aside - f64::from(across)).clamp(0.0, subject.limits.0));
                subject.read = None;
                subject.scroll = Glide::still((scroll - f64::from(down)).clamp(0.0, subject.limits.1));
            }
            Some(Grab::Text) => {
                if let Some(editing) = &mut self.editing {
                    editing.field.press(point.x, true);
                }
            }
            Some(Grab::Glass) => {
                if let Some((track, _)) = self.areas.iter().rev().find(|(_, target)| *target == Target::Glass) {
                    let track = track.inset(10.0, 0.0);
                    self.settings.glass = ((point.x - track.x) / track.w.max(1.0)).clamp(0.0, 1.0);
                    self.apply_look();
                }
            }
            _ => return,
        }
        self.dirty = true;
    }

    /// What a drag takes along. That is what is chosen in the list the press was on.
    fn pressed_files(&self, target: Target) -> Vec<actions::Item> {
        let context = match target {
            Target::Row { pane, column, .. } => {
                let shown = &self.tab().panes[pane];
                shown.columns.get(column).map(|pressed| column_context(pane, shown, pressed))
            }
            Target::Found(_) => self.find.as_ref().map(found_context),
            _ => None,
        };
        context.into_iter().flat_map(|context| context.items).map(Chosen::item).collect()
    }

    /// Finds the gap between two favourites that is nearest to the mouse. Away from them the favourite goes back.
    fn carry_favorite(&mut self, from: usize, point: Point) {
        let (rows, count) = (self.favorites_area, self.settings.favorites.len());
        let height = rows.h / count.max(1) as f32;
        let near = rows.inset(-90.0, -height * 1.5).contains(point) && from < count;
        let gap = ((point.y - rows.y) / height.max(1.0)).round().clamp(0.0, count as f32) as usize;
        self.carried = near.then_some((from, gap));
    }

    /// Scrolls what lies under the mouse. Whole notches glide, a touchpad moves directly. The preview goes on to the
    /// next file where there is nothing left to scroll.
    pub fn wheel(&mut self, point: Point, across: f32, down: f32, mods: Mods) {
        let row_height = self.row_height();
        let (across, down) = if mods.shift { (across - down, 0.0) } else { (across, down) };
        let step = f64::from(-down * row_height * 3.0);
        let direct = down.abs() < 0.99;
        let shift = |scroll: &mut Glide, most: f64| {
            if down == 0.0 {
                return;
            }
            scroll.to = (scroll.to + step).clamp(0.0, most);
            if direct {
                scroll.at = scroll.to;
            }
        };
        self.dirty = true;
        self.no_tip = true;
        if self.menu.is_some() || !self.dialogs.is_empty() {
            return;
        }
        if let Some(card) = &mut self.properties {
            card.scroll((-down * 3.0).round() as isize);
            return;
        }
        if let Some(batch) = &mut self.batch {
            batch.scroll((-down * 3.0).round() as isize);
            return;
        }
        let target = self.target_at(point);
        let subject = &mut self.subject;
        if matches!(target, Some(Target::TableName(_))) {
            let by = f64::from(across * 90.0) + step;
            subject.names.to = (subject.names.to + by).clamp(0.0, subject.names_most);
            return;
        }
        if self.large.is_some() && mods.ctrl && subject.paper.is_some() {
            let area = subject.area;
            self.zoom(f64::from(down), Point { x: point.x - area.x, y: point.y - area.y });
            return;
        }
        let preview = self.large.is_some() || self.settings_open.is_none() && self.preview_area.contains(point);
        // Over the name of the file the wheel leaves the content alone.
        let reads = match self.large {
            Some(_) => target != Some(Target::Blank),
            None => matches!(target, Some(Target::PreviewSheet | Target::PreviewThumb)),
        };
        if preview && down != 0.0 && !mods.ctrl && self.go_on(down, reads) {
            return;
        }
        self.spin = Some(Spin { last: self.now, next: None, part: 0.0 });
        if preview {
            if !reads {
                return;
            }
            let subject = &mut self.subject;
            subject.aside.to = (subject.aside.to + f64::from(across * 90.0)).clamp(0.0, subject.limits.0);
            if down != 0.0 {
                subject.read = None;
            }
            let before = subject.scroll.to;
            shift(&mut subject.scroll, subject.limits.1);
            if subject.scroll.to != before {
                let ended = subject.scroll.to <= 0.0 || subject.scroll.to >= subject.limits.1;
                subject.ended = ended.then_some(self.now);
            }
            return;
        }
        if self.sidebar_area.contains(point) {
            shift(&mut self.sidebar_scroll, self.sidebar_most);
            return;
        }
        if let Some(find) = self.find.as_mut().filter(|find| find.area.contains(point)) {
            let most = (find.found.len() as f64 * f64::from(find.row) - f64::from(find.area.h)).max(0.0);
            shift(&mut find.scroll, most);
            return;
        }
        let split = self.tab().split;
        let drives = self.drives.len();
        let tiles = self.settings.tiles;
        for (index, pane) in self.tab_mut().panes.iter_mut().enumerate() {
            if index == 1 && !split || !pane.area.contains(point) {
                continue;
            }
            if let Some(computer) = &mut pane.computer {
                let content = Computer::content(pane.area.w, drives);
                shift(&mut computer.scroll, (content - f64::from(pane.area.h)).max(0.));
                continue;
            }
            if across != 0.0 && !tiles {
                let most = f64::from((pane.content_width() - pane.area.w).max(0.0));
                pane.scroll.to = (pane.scroll.to + f64::from(across * 90.0)).clamp(0.0, most);
                pane.at_end = pane.scroll.to >= most;
            }
            if let Some(column) = pane.columns.iter_mut().find(|column| column.area.contains(point)) {
                let most = column.max_scroll(row_height);
                shift(&mut column.scroll, most);
                column.sought = None;
            }
        }
    }

    /// Takes the wheel to the next files where nothing is left to read in its direction. Returns false while it reads.
    /// What a turn began with it goes on with. So a quick one stops at the end of a text, and one through the files is
    /// not held up by a text among them.
    fn go_on(&mut self, down: f32, reads: bool) -> bool {
        let (now, spin, subject) = (self.now, self.spin, &self.subject);
        let rested = |least| spin.is_none_or(|spin| now.duration_since(spin.last) >= least);
        let ended = match &subject.paper {
            _ if down > 0.0 => subject.scroll.to <= 0.0,
            // More pages are on their way.
            Some(paper) if !paper.is_complete() => false,
            _ => subject.scroll.to >= subject.limits.1,
        };
        let stayed = subject.ended.is_none_or(|since| now.duration_since(since) >= STAY);
        let done = !reads || ended && stayed;
        let busy = self.press.is_some() || self.editing.is_some() || self.settings_open.is_some();
        if busy || subject.entry.is_none() {
            return false;
        }
        let going = spin.filter(|_| !rested(LOOK)).and_then(|spin| Some((spin.next?, spin.part)));
        let begins = done && rested(REST);
        let Some((mut next, part)) = going.or(begins.then_some((now, 0.0))) else {
            return false;
        };
        let mut part = (part + down).clamp(-1.0, 1.0);
        // Fine wheels do not always count a whole notch.
        if part.abs() >= 0.75 && now >= next {
            self.move_lead(if part < 0.0 { 1 } else { -1 }, false, false);
            part -= part.signum();
            next = now + REST;
        }
        self.spin = Some(Spin { last: now, next: Some(next), part });
        true
    }
}

/// Keyboard.
impl App {
    /// Returns true when the key was used.
    pub fn key(&mut self, key: VIRTUAL_KEY, mods: Mods, repeat: bool) -> bool {
        if self.browser_mode().is_some() {
            if key == VK_ESCAPE || key == VK_F4 && mods.alt {
                self.run(Command::Quit);
                return true;
            }
            if key == VK_W && mods.alt && !mods.ctrl && !mods.shift {
                self.leave_browser(None);
                return true;
            }
            // A held Enter or an unfinished IME syllable is not a second,
            // deliberate confirmation after a navigation or text edit.
            if key == VK_RETURN
                && (repeat
                    || mods.alt
                    || mods.ctrl
                    || mods.shift
                    || !self.typed.composing.is_empty()
                    || self.editing.as_ref().is_some_and(|edit| edit.field.composing().is_some()))
            {
                return true;
            }
        }
        if self.is_pulling() {
            // Other keys wait until the mouse button goes up.
            if key == VK_ESCAPE {
                self.end_band();
                self.grab(Grab::Done);
            }
            return true;
        }
        if self.press.is_some_and(|press| press.grab == Some(Grab::Favorite)) {
            if key == VK_ESCAPE {
                self.carried = None;
                self.grab(Grab::Done);
                self.dirty = true;
            }
            return true;
        }
        self.reconsider();
        let used = if !self.dialogs.is_empty() {
            self.dialog_key(key, repeat)
        } else if self.properties.is_some() {
            self.property_key(key, mods, repeat)
        } else if self.batch.is_some() {
            self.names_key(key, mods, repeat)
        } else if self.menu.is_some() {
            self.menu_key(key)
        } else if self.editing.is_some() && self.field_key(key, mods) {
            true
        } else if key == VK_ESCAPE {
            self.escape()
        } else if self.large.is_some() && self.editing.is_none() && self.large_key(key, mods, repeat) {
            true
        } else {
            self.shortcut(key, mods, repeat) || self.editing.is_none() && self.list_key(key, mods, repeat)
        };
        self.dirty |= used;
        self.no_tip |= used;
        used
    }

    fn escape(&mut self) -> bool {
        if self.large.take().is_some() || self.settings_open.take().is_some() {
            return true;
        }
        if self.found().is_some() {
            self.close_find();
            return true;
        }
        if self.choosing.is_some() {
            self.quit();
        }
        self.typed = Typed::default();
        self.cut.clear();
        true
    }

    /// Reads on in the large view, or turns the page. Everything else works on the list as always.
    fn large_key(&mut self, key: VIRTUAL_KEY, mods: Mods, repeat: bool) -> bool {
        if mods.alt || mods.shift {
            return false;
        }
        let area = self.subject.area;
        let middle = Point { x: area.w / 2.0, y: area.h / 2.0 };
        let screen = f64::from(area.h) * 0.88;
        let reads = self.subject.is_read();
        if mods.ctrl {
            let by = match key {
                VK_OEM_PLUS | VK_ADD => 1.0,
                VK_OEM_MINUS | VK_SUBTRACT => -1.0,
                VK_0 | VK_NUMPAD0 => -self.subject.zoom.to,
                _ => return false,
            };
            if self.subject.paper.is_some() {
                self.zoom(by, middle);
            }
            return true;
        }
        let (here, last) = (self.subject.scroll.to, self.subject.limits.1);
        let scroll = match key {
            VK_LEFT | VK_RIGHT => {
                self.turn(key == VK_RIGHT, repeat);
                return true;
            }
            VK_BACK if self.subject.entry.as_ref().is_some_and(|entry| entry.folder) => {
                if let Some(parent) = self.subject.path.parent().map(Path::to_owned) {
                    self.show_map(&parent);
                }
                return true;
            }
            VK_PRIOR if reads => here - screen,
            VK_NEXT if reads => here + screen,
            VK_HOME if reads => 0.0,
            VK_END if reads => last,
            _ => return false,
        };
        self.subject.read = None;
        self.subject.scroll.to = scroll.clamp(0.0, last);
        true
    }

    /// The next page of a document, the next table of a workbook, or the next file.
    fn turn(&mut self, on: bool, repeat: bool) {
        let subject = &mut self.subject;
        if let Some(paper) = subject.paper.as_ref().filter(|paper| paper.has_ground() && paper.count() > 1) {
            let lay = paper.lay();
            let here = paper.page_at(subject.scroll.to + 2.0, lay);
            let begun = subject.scroll.to > paper.spot(here, lay).top + 2.0;
            let page = if on { here + 1 } else { here.saturating_sub(usize::from(!begun)) };
            subject.scroll.to = paper.spot(page.min(paper.count() - 1), lay).top.clamp(0.0, subject.limits.1);
        } else if subject.tables() > 1 {
            let table = if on { subject.table + 1 } else { subject.table.saturating_sub(1) };
            subject.show_table(table);
        } else {
            self.move_lead(if on { 1 } else { -1 }, false, repeat);
        }
    }

    /// Makes the pages larger or smaller around a place.
    fn zoom(&mut self, by: f64, around: Point) {
        let subject = &mut self.subject;
        subject.zoom.to = (subject.zoom.to + by).clamp(ZOOM.0, ZOOM.1);
        subject.hold = Some(around);
        self.dirty = true;
    }

    fn dialog_key(&mut self, key: VIRTUAL_KEY, repeat: bool) -> bool {
        let last = self.dialogs.front().map_or(0, Dialog::last_button);
        match key {
            // A key that is still held down was meant for something else.
            VK_RETURN | VK_ESCAPE | VK_SPACE if repeat || !self.takes_answers() => {}
            VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN | VK_TAB => loop {
                self.dialog_button = if matches!(key, VK_LEFT | VK_UP) {
                    self.dialog_button.checked_sub(1).unwrap_or(last)
                } else if self.dialog_button >= last {
                    0
                } else {
                    self.dialog_button + 1
                };
                if !matches!(self.dialogs.front(),Some(Dialog::Held(h)) if !h.enabled(self.dialog_button)) {
                    break;
                }
            },
            VK_RETURN => self.answer(self.dialog_button),
            VK_ESCAPE => self.answer(last),
            VK_SPACE if matches!(self.dialogs.front(), Some(Dialog::Held(_))) => self.answer(self.dialog_button),
            VK_SPACE => self.toggle_for_all(),
            _ => return false,
        }
        true
    }

    fn toggle_for_all(&mut self) {
        if let Some(Dialog::Conflict { for_all, .. }) = self.dialogs.front_mut() {
            *for_all = !*for_all;
        }
    }

    fn menu_key(&mut self, key: VIRTUAL_KEY) -> bool {
        let Some(menu) = &mut self.menu else {
            return false;
        };
        let count = menu.entries.len();
        let palette = menu.entries.first().is_some_and(|entry| matches!(entry.command, Command::Colour(_)));
        if palette && matches!(key, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN) {
            let current = menu.lead;
            menu.lead = Some(match (key, current) {
                (VK_LEFT | VK_UP, None) => count - 1,
                (_, None) => 0,
                (VK_LEFT, Some(i)) => (i + count - 1) % count,
                (VK_RIGHT, Some(i)) => (i + 1) % count,
                (VK_UP, Some(i)) => i.checked_sub(4).unwrap_or(count - 1),
                (_, Some(i)) if i == count - 1 => 0,
                (_, Some(i)) => (i + 4).min(count - 1),
            });
            return true;
        }
        let next = |from: usize, back: bool| {
            if back { (from + count - 1) % count } else { (from + 1) % count }
        };
        match key {
            VK_ESCAPE | VK_LEFT | VK_MENU => self.menu = None,
            VK_RIGHT if menu.lead.is_some_and(|i| menu.entries[i].command == Command::FolderColour) => {
                let index = menu.lead.unwrap();
                self.use_menu(index);
            }
            VK_RETURN | VK_SPACE => {
                if let Some(lead) = menu.lead {
                    self.use_menu(lead);
                }
            }
            VK_UP | VK_DOWN => {
                let back = key == VK_UP;
                let mut lead = menu.lead.map_or(if back { count - 1 } else { 0 }, |lead| next(lead, back));
                while !menu.entries[lead].enabled {
                    lead = next(lead, back);
                }
                menu.lead = Some(lead);
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn field_key(&mut self, key: VIRTUAL_KEY, mods: Mods) -> bool {
        let Some(editing) = &mut self.editing else {
            return false;
        };
        let step = if mods.ctrl { Step::Word } else { Step::Letter };
        let is_find = editing.purpose == Purpose::Find;
        let is_save = editing.purpose == Purpose::SaveName;
        let is_rename = matches!(editing.purpose, Purpose::Rename { .. });
        editing.since = self.now;
        let paste = Request::PasteText { field: editing.id };
        let field = &mut editing.field;
        match key {
            VK_LEFT if !mods.alt => field.move_back(step, mods.shift),
            VK_RIGHT if !mods.alt => field.move_on(step, mods.shift),
            VK_HOME => field.move_back(Step::Line, mods.shift),
            VK_END => field.move_on(Step::Line, mods.shift),
            VK_BACK => field.delete_back(step),
            VK_DELETE if mods.shift && !field.selection().is_empty() => {
                self.requests.push(Request::CopyText(field.selected().to_owned()));
                field.delete_on(step);
            }
            VK_DELETE => field.delete_on(step),
            VK_A if mods.ctrl => field.select_all(),
            VK_Z if mods.ctrl => field.undo(),
            VK_C | VK_X | VK_INSERT if mods.ctrl => {
                if !field.selection().is_empty() {
                    self.requests.push(Request::CopyText(field.selected().to_owned()));
                    if key == VK_X {
                        field.delete_on(step);
                    }
                }
            }
            VK_V if mods.ctrl => self.requests.push(paste),
            VK_INSERT if mods.shift => self.requests.push(paste),
            VK_RETURN if is_save => {
                self.finish_editing();
                self.run(Command::GiveFolder);
            }
            VK_TAB if is_save => self.end_editing(),
            VK_RETURN => {
                self.finish_editing();
            }
            VK_ESCAPE => {
                self.cancel_editing();
                if is_find {
                    self.close_find();
                }
            }
            VK_TAB if is_rename => {
                if self.finish_editing() {
                    self.move_lead(if mods.shift { -1 } else { 1 }, false, false);
                    self.run(Command::Rename);
                }
            }
            VK_DOWN | VK_TAB if is_find => {
                self.finish_editing();
            }
            VK_UP | VK_DOWN | VK_TAB | VK_PRIOR | VK_NEXT => {}
            _ => return false,
        }
        self.find_typed();
        true
    }

    fn shortcut(&mut self, key: VIRTUAL_KEY, mods: Mods, repeat: bool) -> bool {
        let command = match (key, mods.ctrl, mods.shift, mods.alt) {
            (VK_F6, false, false, false) => return self.places_menu(),
            (VK_F, true, false, false) | (VK_F3, false, false, false) => Command::Find,
            (VK_F, true, true, false) => Command::FindInside,
            (VK_L, true, false, false) | (VK_D, false, false, true) | (VK_F4, false, false, false) => Command::EditPath,
            (VK_T, true, false, false) => Command::NewTab,
            (VK_N, true, false, false) => Command::NewWindow,
            (VK_W, true, false, false) => Command::CloseTab,
            (VK_TAB, true, _, false) => Command::NextTab,
            (VK_LEFT, false, false, true) | (VK_BROWSER_BACK, ..) => Command::Back,
            (VK_RIGHT, false, false, true) | (VK_BROWSER_FORWARD, ..) => Command::Forward,
            (VK_UP, false, false, true) => Command::Parent,
            (VK_1, true, false, false) => Command::OneView,
            (VK_2, true, false, false) => Command::SplitView,
            (VK_3, true, false, false) => Command::Tiles,
            (VK_H, true, false, false) => Command::ShowHidden,
            (VK_G, true, false, false) => {
                Command::Group(if self.settings.group == Group::Extension { Group::None } else { Group::Extension })
            }
            (VK_P, true, false, false) => Command::PreviewPanel,
            (VK_OEM_COMMA, true, false, false) => Command::Settings,
            (VK_F5, false, ..) | (VK_R, true, false, false) => Command::Refresh,
            (VK_N, true, true, false) => Command::NewFolder,
            (VK_Q, true, false, false) => Command::Quit,
            _ => return false,
        };
        if !repeat || !matches!(command, Command::NewWindow | Command::NewTab) {
            self.run(command);
        }
        true
    }

    fn list_key(&mut self, key: VIRTUAL_KEY, mods: Mods, repeat: bool) -> bool {
        let command = match (key, mods.ctrl, mods.shift, mods.alt) {
            (VK_TAB | VK_F2, false, _, false) if self.browser_mode() == Some(crate::choosing::browser::Mode::Save) => {
                self.edit_save_name();
                return true;
            }
            (VK_RETURN, false, false, false) if self.choosing.is_some() => Command::GiveFolder,
            (VK_RETURN, false, false, false) => Command::Open,
            (VK_RETURN, false, false, true) => Command::Properties,
            (VK_F2, false, false, false) => Command::Rename,
            (VK_D, true, true, false) => Command::Gather,
            (VK_DELETE, false, false, false) | (VK_D, true, false, false) => Command::Recycle,
            (VK_DELETE, false, true, false) => Command::DeleteForever,
            (VK_X, true, false, false) => Command::Cut,
            (VK_C, true, false, false) | (VK_INSERT, true, false, false) => Command::Copy,
            (VK_V, true, false, false) | (VK_INSERT, false, true, false) => Command::Paste,
            (VK_C, true, true, false) => Command::CopyPath,
            (VK_A, true, false, false) => Command::ChooseAll,
            (VK_Z, true, false, false) => Command::Undo,
            (VK_F10, false, true, false) => Command::WindowsMenu,
            (VK_TAB, false, ..) => Command::OtherPane,
            _ => return self.move_key(key, mods, repeat),
        };
        if !repeat {
            self.run(command);
        }
        true
    }

    fn move_key(&mut self, key: VIRTUAL_KEY, mods: Mods, repeat: bool) -> bool {
        if mods.alt {
            return false;
        }
        if self.pane().computer.is_some() {
            return self.volume_key(key);
        }
        let searching = self.found().is_some();
        let (area, row, count) = match self.found() {
            Some(find) => (find.area, find.row, find.found.len()),
            None => {
                let (area, count) =
                    self.pane().column().map_or_else(Default::default, |column| (column.area, column.lines.rows()));
                (area, self.row_height(), count)
            }
        };
        let grid = self.pane().column().and_then(|column| column.tiles.as_ref()).filter(|_| !searching);
        let page = grid.map_or_else(
            || ((area.h / row) as isize - 1).max(1),
            |tiles| ((area.h / tiles.height) as isize - 1).max(1) * tiles.across as isize,
        );
        let all = count as isize;
        match key {
            VK_LEFT | VK_RIGHT if grid.is_some() => self.move_lead(if key == VK_LEFT { -1 } else { 1 }, mods.shift, repeat),
            VK_UP | VK_DOWN if grid.is_some() => {
                let down = key == VK_DOWN;
                let by = self.pane().column().and_then(|column| {
                    let lead = column.selection.lead?;
                    let next = grid?.vertical(lead, down).unwrap_or(lead);
                    Some(column.lines.place_of(next) as isize - column.lines.place_of(lead) as isize)
                });
                self.move_lead(by.unwrap_or(if down { 1 } else { -1 }), mods.shift, repeat);
            }
            VK_UP => self.move_lead(-1, mods.shift, repeat),
            VK_DOWN => self.move_lead(1, mods.shift, repeat),
            VK_PRIOR => self.move_lead(-page, mods.shift, repeat),
            VK_NEXT => self.move_lead(page, mods.shift, repeat),
            VK_HOME => self.move_lead(-all, mods.shift, repeat),
            VK_END => self.move_lead(all, mods.shift, repeat),
            VK_APPS => {
                if let Some(context) = self.context() {
                    let at = self.lead_place().unwrap_or(area);
                    self.open_menu(Point { x: at.x + 40.0, y: at.bottom() }, context);
                }
            }
            VK_RIGHT if !searching => {
                let pane = self.tab().active;
                let next = self.pane().focus + 1;
                if next < self.pane().columns.len() {
                    self.enter_column(pane, next);
                } else if let Some(column) = self.pane().column()
                    && column.selection.chosen.len() == 1
                    && let Some(&row) = column.selection.chosen.first()
                    && column.entry(row).is_some_and(|e| e.folder && e.online_only)
                {
                    self.open_row(pane, next - 1, row);
                }
            }
            VK_LEFT if !searching => {
                if self.pane().focus > 0 {
                    self.choose_open_folder(self.tab().active, self.pane().focus - 1);
                }
            }
            VK_BACK if searching => self.close_find(),
            VK_BACK => self.go_up(),
            _ => return false,
        }
        true
    }

    fn volume_key(&mut self, key: VIRTUAL_KEY) -> bool {
        let area = self.pane().area;
        let across = Computer::across(area.w);
        let count = self.drives.len();
        let Some(last) = count.checked_sub(1) else { return false };
        let letter = self.pane().computer.as_ref().and_then(|computer| computer.letter);
        let current = self.drives.iter().position(|drive| Some(drive.letter) == letter);
        let page = across * ((area.h / Computer::HEIGHT) as usize).max(1);
        let next = match key {
            VK_HOME => 0,
            VK_END => last,
            VK_LEFT => current.map_or(last, |i| i.saturating_sub(1)),
            VK_RIGHT => current.map_or(0, |i| (i + 1).min(last)),
            VK_UP => current.map_or(last, |i| if i < across { i } else { i - across }),
            VK_DOWN => current.map_or(0, |i| if i / across == last / across { i } else { (i + across).min(last) }),
            VK_PRIOR => current.map_or(0, |i| i.saturating_sub(page)),
            VK_NEXT => current.map_or(last, |i| (i + page).min(last)),
            VK_APPS if self.choosing.is_none() => {
                if let Some(index) = current {
                    let root = self.drives[index].root.clone();
                    let target = Target::Volume { pane: self.tab().active, letter: self.drives[index].letter };
                    let at = self.areas.iter().find(|(_, t)| *t == target).map_or(area.center(), |(area, _)| area.center());
                    self.open_place_menu(at, &root);
                }
                return true;
            }
            _ => return false,
        };
        let letter = self.drives[next].letter;
        if let Some(computer) = &mut self.pane_mut().computer {
            computer.letter = Some(letter);
            let top = (next / across) as f64 * f64::from(Computer::HEIGHT);
            computer.scroll.to = computer.scroll.to.min(top).max(top + f64::from(Computer::HEIGHT - area.h)).max(0.);
        }
        true
    }

    /// Where the row of the keyboard is on the screen.
    fn lead_place(&self) -> Option<Rect> {
        let (area, height, scroll, lead) = match self.found() {
            Some(find) => (find.area, find.row, find.scroll.at, find.selection.lead?),
            None => {
                let column = self.pane().column()?;
                if let Some(tiles) = &column.tiles {
                    return tiles.rect(column.selection.lead?, column.area, column.scroll.at);
                }
                (column.area, self.row_height(), column.scroll.at, column.lines.of_row(column.selection.lead?)?)
            }
        };
        let top = (lead as f64 * f64::from(height) - scroll) as f32;
        Some(Rect::new(area.x, area.y + top.clamp(0.0, (area.h - height).max(0.0)), area.w, height))
    }

    pub fn move_lead(&mut self, by: isize, extend: bool, repeat: bool) {
        let row_height = self.row_height();
        let extend = extend && !self.folders_only();
        let place = |lead: Option<usize>, count: usize| {
            let last = count as isize - 1;
            match lead {
                Some(lead) => (lead as isize + by).clamp(0, last) as usize,
                // A step enters the list from its other end, a jump goes where it leads.
                None if (by > 0) == (by.unsigned_abs() < count) => 0,
                None => last as usize,
            }
        };
        if let Some(find) = self.found_mut() {
            if !find.found.is_empty() {
                let row = place(find.selection.lead, find.found.len());
                if extend {
                    find.selection.extend_to(row)
                } else {
                    find.selection.only(row)
                }
                let top = row as f64 * f64::from(find.row);
                let lowest = top + f64::from(find.row - find.area.h);
                find.scroll.to = find.scroll.to.min(top).max(lowest).max(0.0);
                self.choice_changed(repeat);
            }
            return;
        }
        let pane = self.tab().active;
        let shown = self.pane_mut();
        let focus = shown.focus;
        let Some(column) = shown.columns.get_mut(focus) else {
            return;
        };
        if column.lines.rows() == 0 {
            return;
        }
        // With nothing chosen yet, the folder on the way is the place to start from.
        let lead = column.selection.lead.or(column.open_row).map(|row| column.lines.place_of(row));
        let Some(row) = column.lines.row_at(place(lead, column.lines.rows())) else {
            return;
        };
        if extend {
            column.choose_to(row)
        } else {
            column.selection.only(row)
        }
        column.show_row(row, row_height);
        self.follow_later(pane, focus, repeat);
    }

    /// On slow drives a held key only opens the folder it stops at.
    fn follow_later(&mut self, pane: usize, column: usize, repeat: bool) {
        let slow = self.tab().panes[pane]
            .columns
            .get(column)
            .and_then(|column| self.drive_of(&column.path))
            .is_none_or(|drive| !matches!(drive.kind, DriveKind::System | DriveKind::Fixed | DriveKind::Linked));
        if repeat && slow && !self.settings.tiles {
            self.follow_due = Some((self.now + Duration::from_millis(90), pane, column));
            self.choice_changed(true);
        } else {
            self.follow_due = None;
            self.follow_choice(pane, column);
        }
    }
}

/// Letters and the input method.
impl App {
    pub fn character(&mut self, letter: char) {
        if !self.accepts_property_text() {
            return;
        }
        if letter.is_control() || !self.dialogs.is_empty() || self.menu.is_some() {
            return;
        }
        self.dirty = true;
        if let Some(editing) = &mut self.editing {
            editing.since = self.now;
            editing.field.insert(&letter.to_string());
            self.find_typed();
            return;
        }
        let fresh = self.typed_word_ended();
        if letter == ' ' && fresh {
            self.run(Command::LargePreview);
            return;
        }
        self.typed.text.push(letter);
        self.jump(fresh);
    }

    /// The input method shows an unfinished syllable.
    pub fn compose(&mut self, text: &str) {
        if !self.accepts_property_text() {
            return;
        }
        self.dirty = true;
        if let Some(editing) = &mut self.editing {
            editing.since = self.now;
            editing.field.compose(text);
            self.find_typed();
            return;
        }
        let fresh = self.typed.composing.is_empty() && self.typed_word_ended();
        self.typed.composing = text.to_owned();
        if !text.is_empty() {
            self.jump(fresh);
        }
    }

    /// The input method finished a syllable.
    pub fn commit(&mut self, text: &str) {
        if !self.accepts_property_text() {
            return;
        }
        self.dirty = true;
        if let Some(editing) = &mut self.editing {
            editing.since = self.now;
            editing.field.commit(text);
            self.find_typed();
            return;
        }
        self.typed.composing.clear();
        self.typed.text.push_str(text);
        self.jump(false);
    }

    /// Where the input method should show its window.
    pub fn caret_place(&self) -> Option<Rect> {
        let field = &self.editing.as_ref()?.field;
        let x = field.area.x + field.caret_x() - field.scroll;
        Some(Rect::new(x, field.area.y, 1.0, field.area.h))
    }

    /// The text on the clipboard was read. It belongs to the field that asked for it.
    pub fn paste_text(&mut self, text: Result<Option<String>, actions::Failure>, field: u64) {
        match text {
            Ok(Some(text)) => {
                if let Some(editing) = self.editing.as_mut().filter(|editing| editing.id == field) {
                    editing.field.insert(&text);
                    self.find_typed();
                }
            }
            Ok(None) => {}
            Err(failure) => self.say(failure.message, None, true),
        }
        self.dirty = true;
    }

    /// Forgets the last word when the next letter starts a new one.
    fn typed_word_ended(&mut self) -> bool {
        let ended = self.typed.at.is_none_or(|at| self.now.duration_since(at) > WORD_TIME);
        if ended {
            self.typed = Typed::default();
        }
        ended
    }

    /// Goes to the next name that starts with the typed letters.
    fn jump(&mut self, fresh: bool) {
        self.typed.at = Some(self.now);
        if self.found().is_some() {
            return;
        }
        let word = format!("{}{}", self.typed.text, self.typed.composing);
        let wanted = format::keystrokes(&word);
        let letters = word.chars().count() + 1;
        let row_height = self.row_height();
        let pane = self.tab().active;
        let shown = self.pane_mut();
        let focus = shown.focus;
        let Some(column) = shown.columns.get_mut(focus) else {
            return;
        };
        let count = column.entries().len();
        let start = column.selection.lead.or(column.open_row).map_or(0, |lead| lead + usize::from(fresh));
        let rows = (0..count).map(|step| (start + step) % count);
        let mut rows = rows.filter(|row| !column.only_folders || column.lines.can_choose(*row));
        let found = rows.find(|row| {
            let name = column.entries()[*row].name.to_string_lossy();
            let head: String =
                if name.is_ascii() { name.chars().take(letters).collect() } else { name.chars().take(letters * 4).collect() };
            format::keystrokes(&head).starts_with(&wanted)
        });
        if let Some(row) = found {
            column.selection.only(row);
            column.show_row(row, row_height);
            self.follow_later(pane, focus, true);
        }
    }
}

/// Files held over the window.
impl App {
    pub fn drag_over(&mut self, point: Point, drag: &actions::Drag) -> actions::DropEffect {
        self.mouse = Some(point);
        self.dirty |= !self.files_above;
        self.files_above = true;
        let place = self.drop_place(point);
        let next = place.and_then(|(into, target)| {
            let effect = self.drop_effect(drag, into.as_deref());
            (effect != actions::DropEffect::None).then_some((into, target, effect))
        });
        let same = match (&self.drop, &next) {
            (Some(shown), Some((into, target, effect))) => {
                shown.into == *into && shown.target == *target && shown.effect == *effect
            }
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.dirty = true;
            self.drop = next.map(|(into, target, effect)| DropPlace { into, target, since: self.now, effect });
        }
        self.drop.as_ref().map_or(actions::DropEffect::None, |drop| drop.effect)
    }

    /// What would become of the files, for the label beside the mouse. The name takes the place of %1.
    pub fn drop_words(&self) -> Option<(&'static str, String)> {
        let drop = self.drop.as_ref()?;
        let Some(into) = &drop.into else {
            return Some((words().recycle, String::new()));
        };
        let words = if drop.effect == actions::DropEffect::Copy { words().copy_to } else { words().move_to };
        Some((words, self.label(into, false)))
    }

    pub fn drag_leave(&mut self) {
        self.dirty |= self.files_above || self.drop.is_some();
        self.files_above = false;
        self.drop = None;
    }

    /// Files were let go. They go where the frame was shown last.
    pub fn dropped(&mut self, point: Point, paths: Vec<PathBuf>, effect: actions::DropEffect) {
        self.dirty = true;
        self.files_above = false;
        let Some(place) = self.drop.take() else {
            return;
        };
        if self.drop_place(point).is_none_or(|(into, target)| into != place.into || target != place.target) {
            self.say(words().drop_changed, None, true);
            return;
        }
        match place.into {
            Some(into) => self.bring(paths, into, effect == actions::DropEffect::Move),
            None => {
                // Nothing is known about files from another program.
                let chosen = self.context().into_iter().flat_map(|context| context.items);
                let mut known: HashMap<_, _> = chosen.map(|item| (item.path.clone(), item)).collect();
                let item = |path| known.remove(&path).unwrap_or(Chosen { path, folder: false, created: None });
                let items = paths.into_iter().map(item).collect();
                self.recycle(items);
            }
        }
    }

    /// Lists scroll while files are held near their upper or lower edge.
    pub fn scroll_for_files(&mut self, seconds: f64) -> bool {
        const NEAR: f32 = 36.0;
        const SPEED: f64 = 640.0;
        let (true, Some(mouse)) = (self.files_above, self.mouse) else {
            return false;
        };
        let row_height = self.row_height();
        let shown = if self.tab().split { 2 } else { 1 };
        // Columns behind search results stay where they are.
        let covered = self.find.as_ref().map(|find| find.pane);
        let panes = self.tab_mut().panes.iter_mut().take(shown).enumerate().filter(|(pane, _)| Some(*pane) != covered);
        let columns = panes.flat_map(|(_, pane)| &mut pane.columns);
        for column in columns.filter(|column| column.area.contains(mouse)) {
            let (above, below) = (column.area.y + NEAR - mouse.y, mouse.y - column.area.bottom() + NEAR);
            let push = if below > 0.0 { below } else { -above.max(0.0) };
            let by = f64::from(push / NEAR) * SPEED * seconds;
            let to = (column.scroll.to + by).clamp(0.0, column.max_scroll(row_height));
            if to != column.scroll.to {
                column.scroll = crate::geometry::Glide::still(to);
                column.sought = None;
                return true;
            }
        }
        false
    }

    fn drop_place(&self, point: Point) -> Option<(Option<PathBuf>, Target)> {
        if self.browser_mode().is_some() {
            return None;
        }
        let target = self.target_at(point)?;
        let folder_at = |pane: &Pane, column: usize| pane.columns.get(column).map(|column| column.path.clone());
        match target {
            Target::Row { pane, column, row } => {
                let shown = self.tab().panes[pane].columns.get(column)?;
                match shown.entry(row).filter(|entry| entry.folder) {
                    Some(entry) => Some((Some(shown.path.join(&entry.name)), target)),
                    None => Some((Some(shown.path.clone()), Target::Space { pane, column })),
                }
            }
            Target::Space { pane, column }
            | Target::ColumnEdge { pane, column }
            | Target::ColumnThumb { pane, column }
            | Target::Heading { pane, column, .. }
            | Target::ChooseGroup { pane, column, .. } => {
                Some((folder_at(&self.tab().panes[pane], column), Target::Space { pane, column }))
                    .filter(|(into, _)| into.is_some())
            }
            Target::PaneSpace(pane) => {
                let shown = &self.tab().panes[pane];
                let column = shown.columns.len().checked_sub(1)?;
                Some((folder_at(shown, column), Target::Space { pane, column }))
            }
            Target::Favorite(index) => match self.folder_of(target) {
                Some(folder) => Some((Some(folder), target)),
                None => self.settings.favorites.get(index).map(|_| (None, target)),
            },
            Target::Drive(_) | Target::Place(_) | Target::Crumb { .. } => Some((Some(self.folder_of(target)?), target)),
            _ => None,
        }
    }

    /// Moves within a drive and copies between drives, like Windows. Ctrl copies, Shift moves.
    fn drop_effect(&self, drag: &actions::Drag, into: Option<&Path>) -> actions::DropEffect {
        use actions::DropEffect::*;
        let Some(first) = drag.paths.first() else {
            return None;
        };
        let Some(into) = into else {
            return if drag.can_move { Move } else { None };
        };
        if drag.paths.iter().any(|path| is_within(into, path)) {
            return None;
        }
        let copy = if drag.control { true } else { !drag.shift && self.volume(first) != self.volume(into) };
        let stays = drag.paths.iter().all(|path| path.parent().is_some_and(|parent| same_path(parent, into)));
        match copy {
            true if drag.can_copy => Copy,
            false if stays => None,
            _ if drag.can_move => Move,
            _ if drag.can_copy => Copy,
            _ => None,
        }
    }

    /// Start of the path up to the volume. A SUBST letter counts as the drive it points at.
    fn volume(&self, path: &Path) -> String {
        let real = self.drive_of(path).filter(|drive| drive.kind == DriveKind::Linked).and_then(|drive| drive.target.as_deref());
        let path = real.unwrap_or(path);
        path.components().next().map(|start| start.as_os_str().to_string_lossy().to_lowercase()).unwrap_or_default()
    }
}
