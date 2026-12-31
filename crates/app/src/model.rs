//! Columns, panes and tabs, without drawing or input.

use crate::geometry::{Glide, Rect};
use crate::lines::{Line, Lines, Tiles};
use std::collections::{BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use trellis_files::Files;
use trellis_files::api::{Entry, Failure, FolderId, FolderView, Listing, SectionKind};

pub const COLUMN_GAP: f32 = 16.0;

/// Rows chosen in a listing, by position.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub chosen: BTreeSet<usize>,
    /// Where the keyboard is.
    pub lead: Option<usize>,
    /// Where a range starts.
    pub anchor: Option<usize>,
}

impl Selection {
    pub fn only(&mut self, row: usize) {
        self.chosen = BTreeSet::from([row]);
        self.lead = Some(row);
        self.anchor = Some(row);
    }

    pub fn toggle(&mut self, row: usize) {
        if !self.chosen.remove(&row) {
            self.chosen.insert(row);
        }
        self.lead = Some(row);
        self.anchor = Some(row);
    }

    pub fn extend_to(&mut self, row: usize) {
        let anchor = self.anchor.or(self.lead).unwrap_or(row);
        self.chosen = (anchor.min(row)..=anchor.max(row)).collect();
        self.anchor = Some(anchor);
        self.lead = Some(row);
    }

    pub fn all(&mut self, count: usize) {
        self.chosen = (0..count).collect();
        self.anchor = Some(0);
        self.lead = self.lead.or(count.checked_sub(1));
    }

    /// Finds the same names in a new listing. The keyboard position stays where it was
    /// when its file is gone. A folder that takes the name of a file is something else.
    pub fn follow(&mut self, old: &[Entry], new: &[Entry]) {
        let known = |row: usize| old.get(row).map(identity);
        let (lead, anchor) = (self.lead.and_then(known), self.anchor.and_then(known));
        let last = new.len().checked_sub(1);
        let locate = |file| new.iter().rposition(|entry| identity(entry) == file);
        let place =
            |found: Option<usize>, before: Option<usize>| found.or_else(|| before.zip(last).map(|(row, last)| row.min(last)));
        // One file is the usual case. A scan needs neither a hash table nor a new set for an unchanged row.
        if self.chosen.len() == 1 && self.chosen.first().copied() == self.lead && self.lead == self.anchor {
            if let Some(file) = lead {
                let found = locate(file);
                if found != self.lead {
                    self.chosen.clear();
                    self.chosen.extend(found);
                    self.lead = place(found, self.lead);
                    self.anchor = self.lead;
                }
            }
            return;
        }
        let mut chosen: HashSet<_> = self.chosen.iter().filter_map(|row| known(*row)).collect();
        if chosen.is_empty() && lead.is_none() && anchor.is_none() {
            return;
        }
        self.lead = place(lead.and_then(locate), self.lead);
        self.anchor = place(anchor.and_then(locate), self.anchor);
        // A scan may encounter the same name twice. As for the keyboard position, keep the last one.
        let mut rows = Vec::with_capacity(chosen.len());
        for (row, entry) in new.iter().enumerate().rev() {
            if chosen.is_empty() {
                break;
            }
            if chosen.remove(&identity(entry)) {
                rows.push(row);
            }
        }
        rows.reverse();
        if !self.chosen.iter().copied().eq(rows.iter().copied()) {
            self.chosen = rows.into_iter().collect();
        }
    }

    /// This choice after every row between two heights, counted in lines, changed sides.
    pub fn changed_between(&self, from: f64, to: f64, lines: &Lines) -> Selection {
        let (first, last) = (from.min(to).floor().max(0.0), from.max(to).floor().min(lines.count() as f64 - 1.0));
        let rows = lines.rows_between(first as usize, last as usize).filter(|_| first <= last);
        self.changed_rows(rows, to < from)
    }

    pub fn changed_rows(&self, rows: impl Iterator<Item = usize>, backwards: bool) -> Selection {
        let mut next = Selection { chosen: self.chosen.clone(), ..Selection::default() };
        let mut ends = None;
        for row in rows {
            if !next.chosen.remove(&row) {
                next.chosen.insert(row);
            }
            ends = Some((ends.map_or(row, |(upper, _)| upper), row));
        }
        if let Some((upper, lower)) = ends {
            let (lead, anchor) = if backwards { (upper, lower) } else { (lower, upper) };
            (next.lead, next.anchor) = (Some(lead), Some(anchor));
        }
        next
    }
}

/// What a row stands for. The same name can turn from a file into a folder.
pub fn identity(entry: &Entry) -> (&OsStr, bool) {
    (&entry.name, entry.folder)
}

/// The column the keyboard was in, and what was chosen there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Focus {
    pub folder: PathBuf,
    pub chosen: Vec<OsString>,
}

/// Names to choose as soon as the listing contains them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reveal {
    /// Returning to the parent selects the old folder without entering it again.
    pub stay: bool,
    pub names: Vec<OsString>,
    /// Starts renaming right away, after creating a folder.
    pub rename: bool,
    /// What was there so far. The rest follows, unless the user chooses something else meanwhile.
    pub shown: Vec<OsString>,
    /// Where the user was then. Whoever went on to something else keeps that.
    pub since: Focus,
}

/// A row that still has to come into sight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sought {
    /// The folder that the next column shows, or else the row the keyboard is on.
    open: bool,
    /// None of its names were on screen before, so there is nothing to glide away from.
    fresh: bool,
    /// The state of the listing in which it was last looked for.
    revision: Option<u64>,
}

pub struct Column {
    pub path: PathBuf,
    pub id: FolderId,
    /// Only folders can be chosen here, and the files are there to look at.
    pub only_folders: bool,
    pub listing: Option<Arc<Listing>>,
    /// The groups of which only the heading is shown.
    pub folded: HashSet<SectionKind>,
    /// Where the rows and headings of the listing stand.
    pub lines: Lines,
    pub tiles: Option<Tiles>,
    /// Of the newest state so far, also when the folder could not be read after that.
    pub revision: u64,
    pub failure: Option<Failure>,
    pub asked: Instant,
    pub selection: Selection,
    /// The folder shown in the next column and its row.
    pub open: Option<OsString>,
    pub open_row: Option<usize>,
    /// Where the mark of the open folder is drawn, counted in rows.
    pub mark: Glide,
    pub scroll: Glide,
    /// Zero until the column is drawn for the first time.
    pub width: Glide,
    /// The width the user gave it.
    pub fixed: Option<f32>,
    /// What the longest name needs, and the state of the folder it was measured for.
    pub content: f32,
    pub measured: Option<u64>,
    /// Small pictures are shown in front of names, so all names start further to the right.
    pub pictures: bool,
    pub reveal: Option<Reveal>,
    pub sought: Option<Sought>,
    /// The list area as it was drawn last.
    pub area: Rect,
}

/// What a new listing changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Received {
    pub revealed: bool,
    pub rename: bool,
}

impl Column {
    pub fn new(path: PathBuf, id: FolderId, now: Instant) -> Column {
        Column {
            path,
            id,
            only_folders: false,
            listing: None,
            folded: HashSet::new(),
            lines: Lines::default(),
            tiles: None,
            revision: 0,
            failure: None,
            asked: now,
            selection: Selection::default(),
            open: None,
            open_row: None,
            mark: Glide::default(),
            scroll: Glide::default(),
            width: Glide::default(),
            fixed: None,
            content: 0.0,
            measured: None,
            pictures: false,
            reveal: None,
            sought: None,
            area: Rect::default(),
        }
    }

    pub fn entries(&self) -> &[Entry] {
        self.listing.as_ref().map_or(&[], |listing| &listing.entries)
    }

    pub fn entry(&self, row: usize) -> Option<&Entry> {
        self.entries().get(row)
    }

    pub fn lead(&self) -> Option<&Entry> {
        self.entry(self.selection.lead?)
    }

    pub fn chosen(&self) -> impl Iterator<Item = &Entry> {
        self.selection.chosen.iter().filter_map(|row| self.entry(*row))
    }

    pub fn chosen_paths(&self) -> Vec<PathBuf> {
        self.chosen().map(|entry| self.path.join(&entry.name)).collect()
    }

    pub fn row_named(&self, name: &OsStr) -> Option<usize> {
        self.entries().iter().position(|entry| entry.name == name)
    }

    fn rows_named(&self, names: &[OsString]) -> BTreeSet<usize> {
        let names: HashSet<&OsStr> = names.iter().map(OsString::as_os_str).collect();
        let known = self.entries().iter().enumerate().filter(|(_, entry)| names.contains(entry.name.as_os_str()));
        known.map(|(row, _)| row).collect()
    }

    pub fn receive(&mut self, listing: Arc<Listing>) -> Received {
        let old = self.listing.replace(listing.clone());
        self.revision = listing.revision;
        self.failure = None;
        if let Some(old) = old {
            // Size and timestamp changes alone don't affect the longest name or the icon gutter.
            if self.measured == Some(old.revision) && old.entries.iter().map(identity).eq(listing.entries.iter().map(identity)) {
                self.measured = Some(listing.revision);
            }
            self.selection.follow(&old.entries, &listing.entries);
        }
        self.arrange();
        let first = self.open_row.is_none();
        self.find_open(first);
        let mut received = Received::default();
        if let Some(mut reveal) = self.reveal.take() {
            if !reveal.shown.is_empty() && self.rows_named(&reveal.shown) != self.selection.chosen {
                return received;
            }
            let found = self.rows_named(&reveal.names);
            if found.len() > reveal.shown.len() {
                received = Received { revealed: !reveal.stay, rename: reveal.rename };
                if reveal.stay {
                    self.seek(false);
                }
                reveal.shown = found.iter().map(|row| listing.entries[*row].name.clone()).collect();
                let holds: HashSet<_> = found.iter().filter_map(|row| self.lines.section_of(*row)).collect();
                self.fold(|section, folded| folded && !holds.contains(&section));
                self.selection = Selection { lead: found.first().copied(), anchor: found.first().copied(), chosen: found };
            }
            if reveal.shown.len() < reveal.names.len() {
                self.reveal = Some(reveal);
            }
        }
        received
    }

    /// The folder cannot be read any more.
    pub fn fail(&mut self, failure: Failure) {
        self.listing = None;
        self.lines = Lines::default();
        self.tiles = None;
        self.failure = Some(failure);
        self.selection = Selection::default();
    }

    /// Decides for every group whether it is folded, given its number and whether it is folded now.
    pub fn fold(&mut self, folds: impl Fn(usize, bool) -> bool) {
        let Some(listing) = self.listing.clone() else {
            return;
        };
        for (index, section) in listing.sections.iter().enumerate().filter(|(_, group)| group.kind != SectionKind::Folders) {
            if folds(index, self.folded.contains(&section.kind)) {
                self.folded.insert(section.kind.clone());
            } else {
                self.folded.remove(&section.kind);
            }
        }
        self.arrange();
    }

    /// Puts the rows below their headings again. What is folded away is not chosen either.
    fn arrange(&mut self) {
        self.lines = match &self.listing {
            Some(listing) if self.only_folders => Lines::folders(listing),
            Some(listing) => Lines::new(listing, &self.folded),
            None => Lines::default(),
        };
        if let Some(tiles) = &mut self.tiles {
            tiles.arrange(&self.lines);
        }
        self.keep_shown();
    }

    fn keep_shown(&mut self) {
        let (lines, selection) = (&self.lines, &mut self.selection);
        selection.chosen.retain(|row| lines.can_choose(*row));
        selection.lead.take_if(|row| !lines.can_choose(*row));
        selection.anchor.take_if(|row| !lines.can_choose(*row));
    }

    pub fn choose_to(&mut self, row: usize) {
        self.selection.extend_to(row);
        self.keep_shown();
    }

    pub fn choose_all(&mut self) {
        self.selection.all(self.entries().len());
        self.keep_shown();
    }

    /// Chooses the files of a group, beside what is chosen already or instead of it. When all of them are
    /// chosen beside others, they are left out again.
    pub fn choose_section(&mut self, section: usize, beside: bool) {
        let Some(rows) = self.listing.as_ref().and_then(|listing| listing.sections.get(section)) else {
            return;
        };
        let rows = rows.start..rows.start + rows.count;
        self.fold(|index, folded| folded && index != section);
        let chosen = &mut self.selection.chosen;
        if beside && rows.clone().all(|row| chosen.contains(&row)) {
            chosen.retain(|row| !rows.contains(row));
        } else {
            if !beside {
                chosen.clear();
            }
            chosen.extend(rows.clone());
        }
        self.selection.lead = Some(rows.start);
        self.selection.anchor = Some(rows.start);
    }

    pub fn set_open(&mut self, name: Option<OsString>) {
        if self.open != name {
            let first = self.open.is_none();
            self.open = name;
            self.sought = None;
            self.find_open(first);
        }
    }

    fn find_open(&mut self, jump: bool) {
        self.open_row = self.open.as_ref().and_then(|name| {
            let entries = self.entries();
            entries
                .iter()
                .position(|entry| entry.folder && entry.name == *name)
                .or_else(|| entries.iter().position(|entry| entry.folder && same_name(&entry.name, name)))
        });
        if let Some(row) = self.open_row {
            self.mark.to = row as f64;
            if jump {
                self.mark.at = self.mark.to;
            }
        }
    }

    pub fn content_height(&self, row_height: f32) -> f64 {
        self.tiles.as_ref().map_or(self.lines.count() as f64 * f64::from(row_height), |tiles| tiles.content)
    }

    /// Keep the same names in sight when the layout changes, without measuring the whole listing.
    pub fn layout(&mut self, area: Rect, tiled: bool, row_height: f32) {
        let change = tiled != self.tiles.is_some()
            || self.tiles.as_ref().is_some_and(|tiles| area.w != self.area.w || tiles.heading != row_height);
        if change {
            let anchor = self.selection.lead.or_else(|| {
                if let Some(tiles) = &self.tiles {
                    let top = self.scroll.at;
                    tiles.between(top, top + f64::from(self.area.h)).find_map(|(line, _, _)| match line {
                        Line::Row(row) => Some(row),
                        _ => None,
                    })
                } else {
                    let first = (self.scroll.at / f64::from(row_height)) as usize;
                    self.lines.rows_between(first, first + 1).next()
                }
            });
            self.tiles = tiled.then(|| Tiles::new(area.w, row_height, &self.lines));
            self.area = area;
            if let Some(row) = anchor {
                self.bring_row(row, row_height, true);
                self.scroll.at = self.scroll.to;
            }
        }
        self.area = area;
    }

    pub fn max_scroll(&self, row_height: f32) -> f64 {
        (self.content_height(row_height) - f64::from(self.area.h)).max(0.0)
    }

    /// Scrolls just far enough to show a row. A row more than a page away comes to the middle. A folded group
    /// opens for it.
    pub fn show_row(&mut self, row: usize, row_height: f32) {
        self.bring_row(row, row_height, false);
    }

    fn bring_row(&mut self, row: usize, row_height: f32, to_middle: bool) {
        if let Some(holds) = self.lines.section_of(row).filter(|_| !self.lines.can_choose(row)) {
            self.fold(|section, folded| folded && section != holds);
        }
        let Some(line) = self.lines.of_row(row) else {
            return;
        };
        if self.area.h <= 0.0 {
            return;
        }
        let page = f64::from(self.area.h);
        let (top, bottom) = if let Some(tiles) = &self.tiles {
            let Some(top) = tiles.top(row) else { return };
            (top, top + f64::from(tiles.height) - page)
        } else {
            // The heading of its group stays above it.
            let height = f64::from(row_height);
            let top = (line - usize::from(self.lines.has_heading(row))) as f64 * height;
            (top, (line + 1) as f64 * height - page)
        };
        let near = if to_middle { 0.0 } else { page };
        if top < self.scroll.to - near || bottom > self.scroll.to + near {
            self.scroll.to = (top + bottom) / 2.0;
        } else if top < self.scroll.to {
            self.scroll.to = top;
        } else if bottom > self.scroll.to {
            self.scroll.to = bottom;
        }
        self.scroll.to = self.scroll.to.clamp(0.0, self.max_scroll(row_height));
    }

    /// Shows the open folder, or else the row the keyboard is on, as soon as the column has its place and the
    /// listing holds it. It stays in sight until all names are there, unless the user scrolls.
    pub fn seek(&mut self, open: bool) {
        self.sought = Some(Sought { open, fresh: self.measured.is_none(), revision: None });
    }

    /// Call before the column is drawn.
    pub fn bring_sought(&mut self, row_height: f32) {
        let (Some(sought), Some(listing)) = (self.sought, &self.listing) else {
            return;
        };
        if self.area.h <= 0.0 || sought.revision == Some(listing.revision) {
            return;
        }
        self.sought = (!listing.complete).then_some(Sought { revision: Some(listing.revision), ..sought });
        let row = if sought.open { self.open_row } else { self.selection.lead };
        if let Some(row) = row {
            self.bring_row(row, row_height, sought.fresh);
            if sought.fresh {
                self.scroll.at = self.scroll.to;
            }
        }
    }
}

/// A place in the history of a pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot {
    Folder { root: PathBuf, folder: PathBuf, from_drive: bool, chosen: Option<OsString> },
    Computer(Option<char>),
}

/// This PC has no filesystem path. Its selection follows the drive letter even if drives come and go.
#[derive(Default)]
pub struct Computer {
    pub letter: Option<char>,
    pub scroll: Glide,
}

impl Computer {
    pub const HEIGHT: f32 = 90.0;

    pub fn across(width: f32) -> usize {
        ((width / 246.0) as usize).max(1)
    }

    pub fn content(width: f32, count: usize) -> f64 {
        count.div_ceil(Self::across(width)) as f64 * f64::from(Self::HEIGHT)
    }
}

#[derive(Default)]
pub struct Pane {
    pub columns: Vec<Column>,
    pub computer: Option<Computer>,
    /// Its columns are there to choose a folder.
    pub only_folders: bool,
    /// The column the keyboard works in.
    pub focus: usize,
    pub scroll: Glide,
    /// The last column stays in sight until the user scrolls away from it.
    pub at_end: bool,
    /// Reached through a drive of the sidebar, so the drive is marked there.
    pub from_drive: bool,
    pub back: Vec<Spot>,
    pub forward: Vec<Spot>,
    /// What was chosen for the user, such as files that were just pasted. None once he chose something himself.
    pub given: Option<Focus>,
    pub area: Rect,
}

impl Pane {
    pub fn is_open(&self) -> bool {
        self.computer.is_some() || !self.columns.is_empty()
    }

    pub fn show_computer(&mut self, files: &Files, letter: Option<char>) {
        self.close(files);
        self.computer = Some(Computer { letter, ..Computer::default() });
        self.from_drive = false;
        self.focus = 0;
        self.scroll = Glide::default();
        self.given = None;
    }

    pub fn root(&self) -> Option<&Path> {
        self.columns.first().map(|column| column.path.as_path())
    }

    pub fn folder(&self) -> Option<&Path> {
        self.columns.last().map(|column| column.path.as_path())
    }

    pub fn column(&self) -> Option<&Column> {
        self.columns.get(self.focus)
    }

    pub fn column_mut(&mut self) -> Option<&mut Column> {
        self.columns.get_mut(self.focus)
    }

    /// The keyboard goes to a column. Commands work there now, so nothing behind it may still look chosen.
    pub fn work_in(&mut self, column: usize) {
        self.focus = column;
        self.columns.iter_mut().skip(column + 1).for_each(|behind| behind.selection.chosen.clear());
    }

    pub fn focus_now(&self) -> Focus {
        let names = |column: &Column| column.chosen().map(|entry| entry.name.clone()).collect();
        self.column().map(|column| Focus { folder: column.path.clone(), chosen: names(column) }).unwrap_or_default()
    }

    /// Whether this is what is chosen now. Files that are gone make no difference.
    pub fn is_at(&self, focus: &Focus) -> bool {
        self.column()
            .is_some_and(|column| focus.folder == column.path && column.rows_named(&focus.chosen) == column.selection.chosen)
    }

    /// Whether the user chose nothing else since then. What was chosen for him makes no difference.
    pub fn is_still_at(&self, before: &Focus) -> bool {
        self.is_at(before) || self.given.as_ref().is_some_and(|given| self.is_at(given))
    }

    pub fn spot(&self) -> Option<Spot> {
        if let Some(computer) = &self.computer {
            return Some(Spot::Computer(computer.letter));
        }
        let last = self.columns.last()?;
        Some(Spot::Folder {
            root: self.root()?.to_owned(),
            folder: last.path.clone(),
            from_drive: self.from_drive,
            chosen: last.lead().map(|entry| entry.name.clone()),
        })
    }

    /// Shows the folder with one column for each step from the root. Columns that stay keep
    /// their listing, their choice and their scroll position.
    pub fn show(&mut self, files: &Files, view: FolderView, root: &Path, folder: &Path, now: Instant) {
        self.computer = None;
        let mut kept = std::mem::take(&mut self.columns);
        for path in steps(root, folder) {
            let column = match kept.iter().position(|column| same_path(&column.path, &path)) {
                Some(index) => kept.swap_remove(index),
                None => {
                    let id = files.open_folder(&path, view);
                    Column { only_folders: self.only_folders, ..Column::new(path, id, now) }
                }
            };
            self.columns.push(column);
        }
        for column in kept {
            files.close_folder(column.id);
        }
        let before: Vec<Option<OsString>> = self.columns.iter().map(|column| column.open.clone()).collect();
        self.link();
        for (column, before) in self.columns.iter_mut().zip(before) {
            if column.open.is_some() && column.open != before {
                column.seek(true);
            }
        }
        self.focus = self.columns.len().saturating_sub(1);
    }

    /// Opens a folder of a column in the next one and drops the columns behind it.
    pub fn open_in_next(&mut self, files: &Files, view: FolderView, column: usize, name: &OsStr, now: Instant) {
        let Some(parent) = self.columns.get(column) else {
            return;
        };
        let path = parent.path.join(name);
        if self.columns.get(column + 1).is_some_and(|next| next.path == path) {
            self.close_behind(files, column + 1);
            return;
        }
        let shape = self.columns.get(column + 1).map(|next| (next.width, next.fixed));
        self.close_behind(files, column);
        let id = files.open_folder(&path, view);
        let (width, fixed) = shape.unwrap_or_default();
        self.columns.push(Column { only_folders: self.only_folders, width, fixed, ..Column::new(path, id, now) });
        self.link();
    }

    /// Keeps the columns up to this one.
    pub fn close_behind(&mut self, files: &Files, column: usize) {
        for closed in self.columns.drain((column + 1).min(self.columns.len())..) {
            files.close_folder(closed.id);
        }
        self.focus = self.focus.min(self.columns.len().saturating_sub(1));
        self.link();
    }

    pub fn close(&mut self, files: &Files) {
        for column in self.columns.drain(..) {
            files.close_folder(column.id);
        }
    }

    fn link(&mut self) {
        for index in 0..self.columns.len() {
            let next = self.columns.get(index + 1).and_then(|next| next.path.file_name().map(OsStr::to_owned));
            self.columns[index].set_open(next);
        }
    }

    pub fn content_width(&self) -> f32 {
        let widths: f64 = self.columns.iter().map(|column| column.width.to).sum();
        widths as f32 + COLUMN_GAP * self.columns.len().saturating_sub(1) as f32
    }
}

#[derive(Default)]
pub struct Tab {
    pub panes: [Pane; 2],
    pub active: usize,
    pub split: bool,
}

impl Tab {
    pub fn pane(&self) -> &Pane {
        &self.panes[self.active]
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        &mut self.panes[self.active]
    }
}

/// Every folder on the way from the root to the folder, both included.
pub fn steps(root: &Path, folder: &Path) -> Vec<PathBuf> {
    let mut steps: Vec<PathBuf> = Vec::new();
    for step in folder.ancestors() {
        steps.push(step.to_owned());
        if same_path(step, root) {
            steps.reverse();
            return steps;
        }
    }
    vec![folder.to_owned()]
}

pub fn same_name(a: &OsStr, b: &OsStr) -> bool {
    a == b || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    a == b || {
        let plain = |path: &Path| path.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\").to_lowercase();
        plain(a) == plain(b)
    }
}

/// Whether the folder is the root or lies below it.
pub fn is_within(folder: &Path, root: &Path) -> bool {
    folder.ancestors().any(|step| same_path(step, root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use trellis_files::api::{FileTime, Section};

    fn listing(names: &[&str], complete: bool) -> Arc<Listing> {
        let entries: Vec<Entry> = names
            .iter()
            .map(|name| Entry {
                name: name.into(),
                folder: !name.contains('.'),
                size: 1,
                modified: FileTime(0),
                created: FileTime(0),
                attributes: 0,
                hidden: false,
                link: false,
                online_only: false,
            })
            .collect();
        Arc::new(Listing {
            sections: Vec::new(),
            path: "C:\\x".into(),
            folders: 0,
            files: 0,
            bytes: 0,
            complete,
            revision: 0,
            entries,
        })
    }

    /// The same with the files below headings. The names have to be in this order already.
    fn grouped(names: &[&str]) -> Arc<Listing> {
        let mut listing = Arc::unwrap_or_clone(listing(names, true));
        for (start, name) in names.iter().enumerate() {
            let kind = name.rsplit_once('.').map_or(SectionKind::Folders, |(_, end)| SectionKind::Extension(end.to_owned()));
            match listing.sections.last_mut().filter(|section| section.kind == kind) {
                Some(section) => section.count += 1,
                None => listing.sections.push(Section { kind, start, count: 1, bytes: 0 }),
            }
        }
        Arc::new(listing)
    }

    fn column() -> Column {
        Column::new("C:\\x".into(), FolderId(1), Instant::now())
    }

    #[test]
    fn column_width_survives_a_save_but_not_a_rename() {
        let mut column = column();
        let old = listing(&["a.txt", "b.txt"], true);
        column.receive(old.clone());
        column.measured = Some(0);
        let mut saved = (*old).clone();
        saved.revision = 1;
        saved.entries[0].size += 1;
        column.receive(Arc::new(saved));
        assert_eq!(column.measured, Some(1));
        let mut renamed = (*old).clone();
        renamed.revision = 2;
        renamed.entries[1].name = "b.png".into();
        column.receive(Arc::new(renamed));
        assert_ne!(column.measured, Some(2));
    }

    #[test]
    fn the_choice_follows_the_names() {
        let mut column = column();
        column.receive(listing(&["가", "나", "다.txt", "라.txt"], true));
        column.selection.only(2);
        column.receive(listing(&["가", "가나", "나", "다.txt", "라.txt"], true));
        assert_eq!(column.selection.lead, Some(3));
        assert_eq!(column.selection.chosen, BTreeSet::from([3]));
        column.receive(listing(&["가", "가나", "나", "라.txt"], true));
        assert_eq!(column.selection.lead, Some(3));
        assert!(column.selection.chosen.is_empty());
        column.receive(listing(&[], true));
        assert_eq!(column.selection.lead, None);
    }

    #[test]
    fn a_duplicate_name_uses_the_last_matching_row_and_keeps_keyboard_positions() {
        let old = listing(&["a.txt", "b.txt", "c.txt"], true);
        let new = listing(&["b.txt", "a.txt", "a.txt"], true);
        let mut sel = Selection::default();
        sel.only(0);
        sel.follow(&old.entries, &new.entries);
        assert_eq!(sel.chosen, BTreeSet::from([2]));
        assert_eq!((sel.lead, sel.anchor), (Some(2), Some(2)));
        sel.all(3);
        sel.follow(&old.entries, &new.entries);
        assert_eq!(sel.chosen, BTreeSet::from([0, 2]));
        assert_eq!((sel.lead, sel.anchor), (Some(2), Some(2)));
    }

    #[test]
    fn ranges_grow_from_where_they_started() {
        let mut selection = Selection::default();
        selection.only(5);
        selection.extend_to(8);
        selection.extend_to(3);
        assert_eq!(selection.chosen, BTreeSet::from([3, 4, 5]));
        selection.toggle(4);
        assert_eq!(selection.chosen, BTreeSet::from([3, 5]));
    }

    #[test]
    fn a_band_chooses_what_it_touches() {
        let nothing = Selection::default();
        let lines = Lines::plain(10);
        let pulled = nothing.changed_between(2.4, 4.1, &lines);
        assert_eq!((pulled.lead, pulled.anchor), (Some(4), Some(2)));
        assert_eq!(pulled.chosen, BTreeSet::from([2, 3, 4]));
        assert_eq!(nothing.changed_between(12.5, 8.0, &lines).chosen, BTreeSet::from([8, 9]));
        assert_eq!(nothing.changed_between(1.5, -3.0, &lines).chosen, BTreeSet::from([0, 1]));
        assert_eq!(nothing.changed_between(12.5, 10.2, &lines), nothing);
        assert_eq!(nothing.changed_between(0.0, 3.0, &Lines::plain(0)), nothing);
        assert_eq!(pulled.changed_between(4.5, 5.5, &lines).chosen, BTreeSet::from([2, 3, 5]));
    }

    #[test]
    fn a_band_passes_over_headings() {
        let mut column = column();
        column.receive(grouped(&["가", "a.csv", "b.csv", "c.md"]));
        let pulled = column.selection.changed_between(4.9, 1.5, &column.lines);
        assert_eq!(pulled.chosen, BTreeSet::from([1, 2]));
        assert_eq!((pulled.lead, pulled.anchor), (Some(1), Some(2)));
        assert_eq!(column.selection.changed_between(1.1, 1.9, &column.lines), Selection::default());
    }

    #[test]
    fn what_is_folded_away_is_not_chosen() {
        let mut column = column();
        column.receive(grouped(&["가", "a.csv", "b.csv", "c.md", "d.txt"]));
        column.selection.only(1);
        column.fold(|section, _| section == 2);
        column.choose_to(4);
        assert_eq!(column.selection.chosen, BTreeSet::from([1, 2, 4]));
        column.choose_all();
        assert_eq!(column.selection.chosen, BTreeSet::from([0, 1, 2, 4]));
        column.fold(|_, _| true);
        assert_eq!(column.selection.chosen, BTreeSet::from([0]));
        column.receive(grouped(&["가", "a.csv", "b.csv", "c.md", "d.txt", "e.zip"]));
        assert_eq!((column.lines.rows(), column.lines.count()), (2, 6));
    }

    #[test]
    fn a_group_is_chosen_as_a_whole() {
        let mut column = column();
        column.receive(grouped(&["a.csv", "b.csv", "c.md"]));
        column.fold(|_, _| true);
        column.choose_section(0, false);
        assert_eq!(column.selection.chosen, BTreeSet::from([0, 1]));
        column.choose_section(1, true);
        assert_eq!(column.selection.chosen, BTreeSet::from([0, 1, 2]));
        column.choose_section(0, true);
        assert_eq!(column.selection.chosen, BTreeSet::from([2]));
    }

    #[test]
    fn a_folded_group_opens_for_a_file_that_is_shown() {
        let mut column = column();
        column.receive(grouped(&["a.csv", "b.csv", "c.md"]));
        column.area = Rect::new(0.0, 0.0, 200.0, 60.0);
        column.fold(|_, _| true);
        column.show_row(2, 30.0);
        assert_eq!(column.lines.of_row(2), Some(2));
        assert!(!column.lines.can_choose(0));
        column.fold(|_, _| false);
        column.show_row(1, 30.0);
        // The heading stays above the row.
        assert_eq!(column.scroll.to, 30.0);
        column.reveal = Some(Reveal { names: vec!["b.csv".into()], ..Reveal::default() });
        column.fold(|_, _| true);
        assert!(column.receive(grouped(&["a.csv", "b.csv", "c.md"])).revealed);
        assert_eq!(column.selection.chosen, BTreeSet::from([1]));
    }

    #[test]
    fn new_files_are_chosen_when_they_appear() {
        let mut column = column();
        column.reveal = Some(Reveal { names: vec!["새 폴더".into()], rename: true, ..Reveal::default() });
        assert_eq!(column.receive(listing(&["가"], true)), Received::default());
        let received = column.receive(listing(&["가", "새 폴더"], true));
        assert_eq!(received, Received { revealed: true, rename: true });
        assert_eq!(column.selection.lead, Some(1));
        assert!(column.reveal.is_none());
    }

    #[test]
    fn files_that_appear_one_after_the_other_are_all_chosen() {
        let mut column = column();
        let names = ["나.txt", "다.txt", "라.txt"].map(OsString::from).to_vec();
        column.reveal = Some(Reveal { names, ..Reveal::default() });
        assert!(column.receive(listing(&["가", "다.txt"], true)).revealed);
        assert!(column.receive(listing(&["가", "나.txt", "다.txt"], true)).revealed);
        assert_eq!(column.selection.chosen, BTreeSet::from([1, 2]));
        column.selection.only(0);
        assert!(!column.receive(listing(&["가", "나.txt", "다.txt", "라.txt"], true)).revealed);
        assert_eq!(column.selection.chosen, BTreeSet::from([0]));
        assert!(column.reveal.is_none());
    }

    #[test]
    fn the_mark_jumps_first_and_glides_later() {
        let mut column = column();
        column.set_open(Some("나".into()));
        assert_eq!(column.open_row, None);
        column.receive(listing(&["가", "나", "다"], true));
        assert_eq!((column.mark.at, column.mark.to), (1.0, 1.0));
        column.set_open(Some("다".into()));
        assert_eq!((column.mark.at, column.mark.to), (1.0, 2.0));
    }

    #[test]
    fn what_was_asked_for_by_its_path_comes_into_sight() {
        let names: Vec<String> = (0..100).map(|number| format!("{number:03}")).collect();
        let part = |from: usize, revision: u64| {
            let names: Vec<&str> = names[from..].iter().map(String::as_str).collect();
            let listing = listing(&names, from == 0);
            Arc::new(Listing { revision, ..Arc::unwrap_or_clone(listing) })
        };
        let mut column = column();
        column.set_open(Some("080".into()));
        column.seek(true);
        // The names are there before the column has its place.
        column.receive(part(40, 1));
        column.bring_sought(30.0);
        assert_eq!(column.scroll, Glide::default());
        column.area = Rect::new(0.0, 0.0, 200.0, 300.0);
        column.bring_sought(30.0);
        assert_eq!(column.scroll, Glide::still((40.0 * 30.0 + 41.0 * 30.0 - 300.0) / 2.0));
        // More names move it.
        column.receive(part(20, 2));
        column.bring_sought(30.0);
        assert_eq!(column.scroll, Glide::still((60.0 * 30.0 + 61.0 * 30.0 - 300.0) / 2.0));
        // The user scrolls away from it while more names arrive.
        column.scroll = Glide::still(0.0);
        column.sought = None;
        column.receive(part(0, 3));
        column.bring_sought(30.0);
        assert_eq!(column.scroll, Glide::still(0.0));
        // Names that were on screen glide to the next folder. Then it is found, once and for all.
        column.measured = Some(3);
        column.set_open(Some("050".into()));
        assert_eq!(column.sought, None);
        column.seek(true);
        column.bring_sought(30.0);
        assert_eq!((column.scroll.at, column.scroll.to), (0.0, (50.0 * 30.0 + 51.0 * 30.0 - 300.0) / 2.0));
        assert_eq!(column.sought, None);
    }

    #[test]
    fn steps_lead_from_the_root_to_the_folder() {
        let path = |text: &str| PathBuf::from(text);
        assert_eq!(
            steps(Path::new("C:\\"), Path::new("C:\\work\\plans")),
            [path("C:\\"), path("C:\\work"), path("C:\\work\\plans")]
        );
        assert_eq!(steps(Path::new("c:\\WORK"), Path::new("C:\\work\\plans")).len(), 2);
        assert_eq!(steps(Path::new("D:\\"), Path::new("C:\\work")), [path("C:\\work")]);
        let share = Path::new("\\\\server\\share\\");
        assert_eq!(steps(share, Path::new("\\\\server\\share\\a\\b")).len(), 3);
        assert!(is_within(Path::new("C:\\work\\plans"), Path::new("C:\\work")));
        assert!(!is_within(Path::new("C:\\workshop"), Path::new("C:\\work")));
    }
}
