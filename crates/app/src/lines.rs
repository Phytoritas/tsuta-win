//! Which line of a column shows what. Files that are put together stand below a heading, and of a folded group
//! only the heading is left. Where a folder is chosen, the files are there to look at and nothing more.

use std::collections::HashSet;
use trellis_files::api::{Listing, SectionKind};

mod tiles;
pub use tiles::Tiles;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// Number of an entry in the listing.
    Row(usize),
    /// Number of a section in the listing.
    Heading(usize),
}

/// Rows that follow each other in the list as well as on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Part {
    section: usize,
    /// The line of the heading, or of the first row where there is none.
    line: usize,
    has_heading: bool,
    row: usize,
    count: usize,
    /// None of its rows are shown.
    folded: bool,
    /// Its rows are shown, but nobody can choose them.
    idle: bool,
    /// So many rows can be chosen above.
    before: usize,
}

impl Part {
    fn shown(&self) -> usize {
        if self.folded { 0 } else { self.count }
    }

    /// How many of its rows can be chosen.
    fn free(&self) -> usize {
        if self.idle { 0 } else { self.shown() }
    }

    fn first_row_line(&self) -> usize {
        self.line + usize::from(self.has_heading)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lines {
    parts: Vec<Part>,
    count: usize,
    rows: usize,
}

impl Lines {
    /// Rows without any headings.
    pub fn plain(count: usize) -> Lines {
        Lines { parts: vec![Part { count, ..Part::default() }], count, rows: count }
    }

    /// Folders to choose from, and the files below them.
    pub fn folders(listing: &Listing) -> Lines {
        let (count, folders) = (listing.entries.len(), listing.folders);
        let files = Part { line: folders, row: folders, count: count - folders, idle: true, before: folders, ..Part::default() };
        Lines { parts: vec![Part { count: folders, ..Part::default() }, files], count, rows: folders }
    }

    pub fn new(listing: &Listing, folded: &HashSet<SectionKind>) -> Lines {
        if listing.sections.is_empty() {
            return Lines::plain(listing.entries.len());
        }
        let mut lines = Lines::default();
        for (section, about) in listing.sections.iter().enumerate() {
            let has_heading = about.kind != SectionKind::Folders;
            let part = Part {
                section,
                line: lines.count,
                has_heading,
                row: about.start,
                count: about.count,
                folded: has_heading && folded.contains(&about.kind),
                idle: false,
                before: lines.rows,
            };
            lines.count += usize::from(has_heading) + part.shown();
            lines.rows += part.free();
            lines.parts.push(part);
        }
        lines
    }

    pub fn count(&self) -> usize {
        self.count
    }

    /// How many rows can be chosen.
    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn at(&self, line: usize) -> Option<Line> {
        let part = self.last(|part| part.line <= line).filter(|_| line < self.count)?;
        match line.checked_sub(part.first_row_line()) {
            Some(step) => Some(Line::Row(part.row + step)),
            None => Some(Line::Heading(part.section)),
        }
    }

    /// None for a row that is folded away.
    pub fn of_row(&self, row: usize) -> Option<usize> {
        let part = self.part_of(row).filter(|part| !part.folded)?;
        Some(part.first_row_line() + row - part.row)
    }

    pub fn can_choose(&self, row: usize) -> bool {
        self.part_of(row).is_some_and(|part| part.free() > 0)
    }

    /// Whether the group of a row stands below a heading.
    pub fn has_heading(&self, row: usize) -> bool {
        self.part_of(row).is_some_and(|part| part.has_heading)
    }

    /// The line a section starts with.
    pub fn of_section(&self, section: usize) -> Option<usize> {
        self.parts.iter().find(|part| part.section == section).map(|part| part.line)
    }

    /// The group that a line belongs to, and the first line after it. The heading stays in sight that long.
    pub fn group_at(&self, line: usize) -> Option<(usize, usize)> {
        let part = self.last(|part| part.line <= line).filter(|part| part.has_heading && line < self.count)?;
        Some((part.section, part.first_row_line() + part.shown()))
    }

    /// The section a row belongs to.
    pub fn section_of(&self, row: usize) -> Option<usize> {
        self.part_of(row).map(|part| part.section)
    }

    /// So many rows can be chosen above this one.
    pub fn place_of(&self, row: usize) -> usize {
        let place = self.part_of(row).map_or(0, |part| part.before + if part.folded { 0 } else { row - part.row });
        place.min(self.rows.saturating_sub(1))
    }

    /// The row at a place among those that can be chosen.
    pub fn row_at(&self, place: usize) -> Option<usize> {
        let part = self.last(|part| part.before <= place && part.free() > 0).filter(|_| place < self.rows)?;
        Some(part.row + place - part.before)
    }

    /// The rows shown from one line to another, both included.
    pub fn rows_between(&self, first: usize, last: usize) -> impl Iterator<Item = usize> {
        (first..=last).filter_map(|line| match self.at(line)? {
            Line::Row(row) => Some(row),
            Line::Heading(_) => None,
        })
    }

    fn part_of(&self, row: usize) -> Option<&Part> {
        self.last(|part| part.row <= row).filter(|part| row < part.row + part.count)
    }

    /// The last part for which this holds. It holds for all parts up to some place, apart from empty ones.
    fn last(&self, holds: impl Fn(&Part) -> bool) -> Option<&Part> {
        self.parts.iter().rfind(|part| holds(part))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trellis_files::api::{Entry, FileTime, Section};

    /// Two folders, three text files and one table.
    fn listing() -> Listing {
        let named = |name: &str| SectionKind::Extension(name.to_owned());
        let section = |kind, start, count| Section { kind, start, count, bytes: 0 };
        let sections = vec![section(SectionKind::Folders, 0, 2), section(named("csv"), 2, 3), section(named("md"), 5, 1)];
        let entry = |row: usize| Entry {
            name: row.to_string().into(),
            folder: row < 2,
            size: 0,
            modified: FileTime(0),
            created: FileTime(0),
            attributes: 0,
            hidden: false,
            link: false,
            online_only: false,
        };
        Listing {
            sections,
            path: "C:\\x".into(),
            entries: (0..6).map(entry).collect(),
            folders: 2,
            files: 4,
            bytes: 0,
            complete: true,
            revision: 0,
        }
    }

    fn lines(folded: &[&str]) -> Lines {
        Lines::new(&listing(), &folded.iter().map(|name| SectionKind::Extension((*name).to_owned())).collect())
    }

    #[test]
    fn files_stand_below_the_heading_of_their_group() {
        let lines = lines(&[]);
        assert_eq!((lines.count(), lines.rows()), (8, 6));
        let shown: Vec<_> = (0..9).filter_map(|line| lines.at(line)).collect();
        use Line::*;
        assert_eq!(shown, [Row(0), Row(1), Heading(1), Row(2), Row(3), Row(4), Heading(2), Row(5)]);
        assert_eq!(
            (0..7).map(|row| lines.of_row(row)).collect::<Vec<_>>(),
            [0, 1, 3, 4, 5, 7, 99].map(|line| (line < 9).then_some(line))
        );
        assert_eq!(lines.rows_between(1, 6).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert_eq!((lines.section_of(4), lines.section_of(5)), (Some(1), Some(2)));
        assert_eq!([1, 2, 5, 6, 8].map(|line| lines.group_at(line)), [None, Some((1, 6)), Some((1, 6)), Some((2, 8)), None]);
        assert_eq!((lines.of_section(2), lines.has_heading(1), lines.has_heading(2)), (Some(6), false, true));
    }

    #[test]
    fn a_folded_group_leaves_only_its_heading() {
        let lines = lines(&["csv"]);
        use Line::*;
        let shown: Vec<_> = (0..9).filter_map(|line| lines.at(line)).collect();
        assert_eq!(shown, [Row(0), Row(1), Heading(1), Heading(2), Row(5)]);
        assert_eq!((lines.of_row(3), lines.of_row(5)), (None, Some(4)));
        assert_eq!((0..4).map(|place| lines.row_at(place)).collect::<Vec<_>>(), [Some(0), Some(1), Some(5), None]);
        assert_eq!((lines.place_of(1), lines.place_of(3), lines.place_of(5)), (1, 2, 2));
        assert!(!lines.can_choose(4) && lines.can_choose(5));
    }

    #[test]
    fn files_are_only_shown_where_a_folder_is_chosen() {
        let lines = Lines::folders(&listing());
        assert_eq!((lines.count(), lines.rows()), (6, 2));
        assert_eq!((lines.at(1), lines.at(4), lines.at(6)), (Some(Line::Row(1)), Some(Line::Row(4)), None));
        assert_eq!((0..3).map(|place| lines.row_at(place)).collect::<Vec<_>>(), [Some(0), Some(1), None]);
        assert!(lines.can_choose(1) && !lines.can_choose(2));
        assert_eq!(lines.group_at(3), None);
        let files = Listing { folders: 0, ..listing() };
        assert_eq!((Lines::folders(&files).rows(), Lines::folders(&files).row_at(0)), (0, None));
    }

    #[test]
    fn plain_rows_are_their_own_lines() {
        let lines = Lines::plain(3);
        assert_eq!((lines.at(2), lines.at(3), lines.of_row(2)), (Some(Line::Row(2)), None, Some(2)));
        assert_eq!(Lines::plain(0).row_at(0), None);
    }
}
