//! What stands in the list under the line, and what each entry says.

use super::L;
use super::icons::Icons;
use crate::panel::View;
use crate::state::{Command, State};
use crate::words::{self, either, is_korean};
use crate::{deeds, when};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use trellis_files::api::{FileTime, Picture, ThumbnailKey};
use trellis_words::Language;
use tsuta_index::{Answer, Appointment, CommandId, Hit, Kind, Moment, Number, Reading};
use tsuta_shell::WindowId;
use tsuta_ui::icons::Icon;

/// How many of a kind the empty line shows, and how many stand between the best hit and the others.
const RECENT: usize = 5;
const WINDOWS: usize = 6;
const BESIDE: usize = 3;
/// Deeds for an empty line, by their number in [deeds::all].
const USUAL: [CommandId; 6] = [13, 8, 3, 11, 25, 12];

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Head(String),
    /// Two lines for finding nothing.
    Nothing(&'static str, &'static str),
    /// By its place in the answer.
    Hit(usize),
    Window {
        app: String,
        id: WindowId,
    },
    Deed(CommandId),
    End(super::review::Program),
    Copy {
        name: &'static str,
        text: String,
    },
    Plan,
    Todo(String),
    /// Puts other words into the line.
    Words {
        name: String,
        text: String,
        icon: Icon,
    },
    Web(String),
}

impl Row {
    fn is_entry(&self) -> bool {
        !matches!(self, Row::Head(_) | Row::Nothing(..))
    }
}

/// The entries with their places, measured from the upper end of the list.
#[derive(Default)]
pub struct List {
    pub rows: Vec<Row>,
    /// One more than there are rows, the last one is the lower end.
    tops: Vec<f32>,
}

impl List {
    pub fn new(rows: Vec<Row>) -> List {
        let mut tops = Vec::with_capacity(rows.len() + 1);
        let mut top = 0.0;
        for (index, row) in rows.iter().enumerate() {
            tops.push(top);
            top += match row {
                Row::Head(_) if index == 0 => L.head,
                Row::Head(_) => L.head + L.head_apart,
                Row::Nothing(..) => L.nothing,
                _ => L.row + L.row_apart,
            };
        }
        tops.push(top);
        List { rows, tops }
    }

    pub fn height(&self) -> f32 {
        self.tops.last().copied().unwrap_or(0.0)
    }

    /// Upper end and height of a row.
    pub fn span(&self, index: usize) -> (f32, f32) {
        let top = self.tops.get(index).copied().unwrap_or(0.0);
        let apart = if self.rows.get(index).is_some_and(Row::is_entry) { L.row_apart } else { 0.0 };
        (top, self.tops.get(index + 1).map_or(0.0, |end| end - top - apart))
    }

    /// The rows that touch this part of the list.
    pub fn between(&self, from: f32, to: f32) -> Range<usize> {
        let first = self.tops.partition_point(|top| *top <= from).saturating_sub(1);
        let end = self.tops.partition_point(|top| *top < to).min(self.rows.len());
        first.min(end)..end
    }

    pub fn at(&self, y: f32) -> Option<usize> {
        let index = self.tops.partition_point(|top| *top <= y).checked_sub(1)?;
        self.rows.get(index).filter(|row| row.is_entry()).map(|_| index)
    }

    /// The first entry at or behind this place.
    pub fn first(&self, from: usize) -> Option<usize> {
        (from..self.rows.len()).find(|index| self.rows[*index].is_entry())
    }

    pub fn last(&self) -> Option<usize> {
        self.rows.iter().rposition(Row::is_entry)
    }

    /// So many entries further, and around the ends when it is one step.
    pub fn step(&self, at: usize, by: isize) -> Option<usize> {
        let (first, last) = (self.first(0)?, self.last()?);
        let mut place = at as isize;
        for _ in 0..by.unsigned_abs() {
            let next = |place: isize| {
                let ahead = |place: &isize| self.rows.get(*place as usize).is_some_and(Row::is_entry);
                if by > 0 { (place + 1..self.rows.len() as isize).find(ahead) } else { (0..place.max(0)).rev().find(ahead) }
            };
            match next(place) {
                Some(next) => place = next,
                None if by.abs() == 1 => return Some(if by > 0 { first } else { last }),
                None => break,
            }
        }
        Some(place as usize)
    }
}

// An app can arrive both from the catalog and from the built-in Windows
// commands. Only merge the exact system target, never another copy with
// the same leaf name, or a file result that has a different context menu.
fn offer_command(id: CommandId, hits: &[Hit], state: &State) -> bool {
    let Some(deed) = deeds::windows::deed(id) else { return true };
    let Command::System(action) = deed.command else { return true };
    if !action.available(state) {
        return false;
    }
    let crate::session::Action::Tool(tool) = action else { return true };
    !hits.iter().any(|hit| is_system_app(hit, tool))
}

fn is_system_app(hit: &Hit, tool: &str) -> bool {
    hit.kind == Kind::App
        && hit.path.file_name().is_some_and(|leaf| leaf.eq_ignore_ascii_case(tool))
        && crate::session::tool_location(tool).is_some_and(|path| hit.path.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
}

/// Only complete catalog requests outrank files. A normal filename, a
/// fuzzy match or a type filter still selects the best file first.
fn exact_setting(text: &str, hits: &[Hit], state: &State) -> Option<CommandId> {
    use deeds::windows::{id_for_action, settings_command};
    let id = id_for_action(settings_command(text)?)?;
    offer_command(id, hits, state).then_some(id)
}

// Programs and Features and Installed apps have different explicit Windows
// exits, but the same Tsuta screen. List it once without dropping any files.
fn different_setting(id: CommandId, first: Option<CommandId>) -> bool {
    use deeds::windows::{ENTRIES, FIRST, shared_page};
    let Some(first) = first else { return true };
    let Some(entry) = id.checked_sub(FIRST).and_then(|n| ENTRIES.get(n as usize)) else { return true };
    shared_page(entry.action) != shared_page(ENTRIES[(first - FIRST) as usize].action)
}

/// The list for a line. Without an answer there is only what the program knows by itself.
pub fn read(text: &str, answer: Option<&Answer>, state: &State) -> Vec<Row> {
    if text.trim().is_empty() {
        return at_first(answer, state);
    }
    let Some(answer) = answer else { return Vec::new() };
    if let Some(rows) = super::review::programs(text, state) {
        return rows;
    }
    let mut rows = match &answer.line.reading {
        Reading::Empty => return at_first(Some(answer), state),
        Reading::Files(_) => return files(text, answer, state),
        Reading::Command => {
            let first = exact_setting(text, &answer.hits, state);
            first
                .into_iter()
                .chain(
                    answer
                        .line
                        .commands
                        .iter()
                        .map(|called| called.id)
                        .filter(|&id| different_setting(id, first) && offer_command(id, &answer.hits, state)),
                )
                .take(2 * BESIDE)
                .map(Row::Deed)
                .collect()
        }
        reading => told(text, reading),
    };
    if !answer.hits.is_empty() {
        rows.push(Row::Head(count(answer)));
        rows.extend((0..answer.hits.len()).map(Row::Hit));
    }
    rows
}

/// What the line means beside a search. Files that are looked for can be a day or a sum as well.
pub fn meant(answer: &Answer) -> &Reading {
    let also = || answer.line.also.iter().map(|line| &line.reading).find(|other| !told("", other).is_empty());
    match &answer.line.reading {
        files @ Reading::Files(_) => also().unwrap_or(files),
        reading => reading,
    }
}

/// What can be done with a result.
fn told(text: &str, reading: &Reading) -> Vec<Row> {
    let mut rows = Vec::new();
    match reading {
        Reading::Empty | Reading::Files(_) | Reading::Command => {}
        Reading::Sum(sum) => {
            if let Some(value) = sum.value {
                copies(value, &mut rows);
                rows.push(Row::Todo(format!("{} = {}", asked(text), value.grouped())));
            }
        }
        Reading::Units(units) => {
            let (from, to) = (units.from.grouped(), units.to.grouped());
            let result = format!("{to} {}", units.to_unit);
            let whole = format!("{from} {} = {result}", units.from_unit);
            rows.push(Row::Copy { name: either("결과 복사", "Copy the result"), text: result });
            rows.push(Row::Copy { name: either("숫자만 복사", "Copy the number"), text: units.to.plain() });
            rows.push(Row::Copy { name: either("모두 복사", "Copy both"), text: whole.clone() });
            rows.push(Row::Todo(whole));
        }
        Reading::Day(counted) => {
            let date = counted.date;
            let copy = |name, text| Row::Copy { name, text };
            rows.push(copy(either("날짜 복사", "Copy the date"), words::day_long(date)));
            rows.push(copy(either("남은 날 복사", "Copy the days"), days(counted.days)));
            let digits = format!("{}-{:02}-{:02}", date.year, date.month, date.day);
            rows.push(copy(either("숫자로 복사", "Copy as digits"), digits));
        }
        Reading::When(plan) => {
            rows.push(Row::Plan);
            rows.push(Row::Todo(until(plan)));
        }
        Reading::Note(note) => rows.push(Row::Todo(note.text.clone())),
    }
    rows
}

fn at_first(answer: Option<&Answer>, state: &State) -> Vec<Row> {
    let mut rows = Vec::new();
    let hits = answer.map_or(0, |answer| answer.hits.len().min(RECENT));
    if hits > 0 {
        rows.push(Row::Head(either("최근에 고친 파일", "Changed lately").to_owned()));
        rows.extend((0..hits).map(Row::Hit));
    }
    section(either("열린 창", "Open windows"), windows(state, |_| true).take(WINDOWS), &mut rows);
    section(either("할 수 있는 일", "Things to do"), USUAL.into_iter().map(Row::Deed), &mut rows);
    let all = Row::Words {
        name: either("프로그램 모두 보기", "Show all programs").to_owned(),
        text: either("프로그램", "programs").to_owned(),
        icon: Icon::Windows,
    };
    rows.insert(rows.len() - USUAL.len(), all);
    rows
}

fn windows<'a>(state: &'a State, wanted: impl Fn(&str) -> bool + 'a) -> impl Iterator<Item = Row> + 'a {
    let all = state.apps.iter().flat_map(|app| app.windows.iter().map(move |open| (app, open)));
    let fits = all.filter(move |(app, open)| wanted(&format!("{} {}", open.title, app.name).to_lowercase()));
    fits.map(|(app, open)| Row::Window { app: app.key.clone(), id: open.id })
}

fn section(name: &str, entries: impl Iterator<Item = Row>, rows: &mut Vec<Row>) {
    let place = rows.len();
    rows.extend(entries);
    if rows.len() > place {
        rows.insert(place, Row::Head(name.to_owned()));
    }
}

/// Keep every file and its context menu, including when a setting comes first.
fn files(text: &str, answer: &Answer, state: &State) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut beside = Vec::new();
    if let Some(files) = answer.line.files().filter(|files| !files.words.is_empty()) {
        let plain = files.kinds.is_empty() && files.time.is_none() && files.folder.is_none();
        let wanted: Vec<String> = files.words.iter().map(|word| word.to_lowercase()).collect();
        let open = windows(state, move |name| plain && wanted.iter().all(|word| name.contains(&word[..])));
        section(either("열린 창", "Open windows"), open.take(BESIDE), &mut beside);
    }
    // A file-type filter such as “사진” is not an invitation to edit the
    // Pictures permission. Keep the shortcut for explicit permission searches.
    let by_kind =
        !answer.hits.is_empty() && answer.line.files().is_some_and(|files| !files.kinds.is_empty() && files.words.is_empty());
    let first = if by_kind { None } else { exact_setting(text, &answer.hits, state) };
    let deeds = answer
        .line
        .commands
        .iter()
        .filter(|called| different_setting(called.id, first))
        .filter(|called| {
            !by_kind
                || !matches!(
                    deeds::windows::deed(called.id).map(|d| d.command),
                    Some(Command::System(crate::session::Action::Page(name))) if name.starts_with("privacy-")
                )
        })
        .filter(|called| offer_command(called.id, &answer.hits, state))
        .take(BESIDE)
        .map(|called| Row::Deed(called.id));
    section(either("할 수 있는 일", "Things to do"), deeds, &mut beside);
    let also = told(text, meant(answer)).into_iter().take(BESIDE);
    section(either("이런 뜻일 수도 있어요", "It can also mean"), also, &mut beside);
    let hits = answer.hits.len();
    if let Some(id) = first {
        rows.push(Row::Head(either("가장 가까운 것", "Best match").to_owned()));
        rows.push(Row::Deed(id));
        rows.append(&mut beside);
        if hits > 0 {
            rows.push(Row::Head(count(answer)));
            rows.extend((0..hits).map(Row::Hit));
        }
        return rows;
    }
    match (hits, beside.is_empty()) {
        (0, true) => nothing(text, answer, state, &mut rows),
        (0, false) => rows = beside,
        (_, true) => {
            rows.push(Row::Head(count(answer)));
            rows.extend((0..hits).map(Row::Hit));
        }
        (_, false) => {
            rows.push(Row::Head(either("가장 가까운 것", "Best match").to_owned()));
            rows.push(Row::Hit(0));
            rows.append(&mut beside);
            if hits > 1 {
                rows.push(Row::Head(count(answer)));
                rows.extend((1..hits).map(Row::Hit));
            }
        }
    }
    rows
}

/// Other ways to go on, one for each word that could be left out.
fn nothing(text: &str, answer: &Answer, state: &State, rows: &mut Vec<Row>) {
    let parts = &answer.line.parts;
    let advice = if state.find.reading {
        either("파일을 아직 모으고 있어요. 곧 더 나올 수 있어요", "Files are still being read, so more may come")
    } else if parts.len() > 1 {
        either("낱말을 하나 빼 보세요", "Try with one word less")
    } else {
        either("다른 말로 적어 보세요", "Try other words")
    };
    rows.push(Row::Nothing(either("찾은 파일이 없어요", "No files found"), advice));
    if parts.len() > 1 {
        rows.extend(parts.iter().enumerate().take(4).map(|(index, part)| {
            let label = part.label(Language::current());
            let name = if is_korean() { format!("{label} 빼고 찾기") } else { format!("Search without {label}") };
            Row::Words { name, text: answer.line.without(text, index), icon: Icon::Search }
        }));
    }
    rows.push(Row::Todo(text.trim().to_owned()));
    rows.push(Row::Web(text.trim().to_owned()));
}

/// 사진 6장.
fn count(answer: &Answer) -> String {
    let number = grouped(answer.total);
    let one = answer.total == 1;
    let (korean, single, several) = match answer.kinds.only() {
        Some(Kind::Picture) => (("사진", "장"), "picture", "pictures"),
        Some(Kind::Folder) => (("폴더", "개"), "folder", "folders"),
        Some(Kind::App) => (("프로그램", "개"), "program", "programs"),
        _ => (("파일", "개"), "file", "files"),
    };
    if is_korean() {
        format!("{} {number}{}", korean.0, korean.1)
    } else {
        format!("{number} {}", if one { single } else { several })
    }
}

pub fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut words = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            words.push(',');
        }
        words.push(digit);
    }
    words
}

fn copies(value: Number, rows: &mut Vec<Row>) {
    let mut copy = |name, text: Option<String>| {
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            rows.push(Row::Copy { name, text });
        }
    };
    let (grouped, plain) = (value.grouped(), value.plain());
    copy(either("결과 복사", "Copy the result"), Some(grouped.clone()));
    if is_korean() {
        copy("한글로 복사", value.spelled());
        copy("만 단위로 복사", value.korean());
    }
    let differs = plain != grouped;
    let name = either("쉼표 없이 복사", "Copy without commas");
    copy(if plain.contains('.') { either("숫자 그대로 복사", "Copy all digits") } else { name }, differs.then_some(plain));
}

/// The line without the sign at its end.
pub fn asked(text: &str) -> String {
    text.trim().trim_end_matches('=').trim_end().replace('*', "×").replace('/', "÷")
}

/// 7일 남았어요.
pub fn days(days: i64) -> String {
    let count = grouped(days.unsigned_abs() as usize);
    match (days, is_korean()) {
        (0, _) => words::today().to_owned(),
        (1.., true) => format!("{count}일 남음"),
        (_, true) => format!("{count}일 지남"),
        (1, _) => "in 1 day".to_owned(),
        (1.., _) => format!("in {count} days"),
        (-1, _) => "1 day ago".to_owned(),
        _ => format!("{count} days ago"),
    }
}

pub fn title(plan: &Appointment) -> &str {
    if plan.title.is_empty() { either("새 일정", "New plan") } else { &plan.title }
}

/// An appointment as something to do.
fn until(plan: &Appointment) -> String {
    let day = words::day(plan.date);
    if is_korean() { format!("{} {day}까지", title(plan)) } else { format!("{} by {day}", title(plan)) }
}

pub fn begins(plan: &Appointment) -> String {
    let time = plan.begin.map_or_else(|| words::all_day().to_owned(), words::clock);
    format!("{} {time}", words::day_long(plan.date))
}

/// What is drawn at the left of an entry.
#[derive(Clone, Debug)]
pub enum Sign {
    None,
    Line(Icon),
    Emblem(tsuta_ui::emblems::Emblem),
    /// An icon in its own shape.
    Icon(Arc<Picture>),
    /// A photo that fills the place. None as long as it is being read.
    Photo(Option<Arc<Picture>>),
}

impl PartialEq for Sign {
    fn eq(&self, other: &Sign) -> bool {
        match (self, other) {
            (Sign::None, Sign::None) | (Sign::Photo(None), Sign::Photo(None)) => true,
            (Sign::Emblem(one), Sign::Emblem(other)) => one == other,
            (Sign::Line(one), Sign::Line(other)) => one == other,
            (Sign::Icon(one), Sign::Icon(other)) | (Sign::Photo(Some(one)), Sign::Photo(Some(other))) => Arc::ptr_eq(one, other),
            _ => false,
        }
    }
}

/// Everything that can be seen of an entry. As long as it is the same nothing has to be painted.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub title: String,
    pub small: String,
    pub sign: Sign,
    pub chosen: bool,
    pub height: f32,
}

pub fn face(row: &Row, answer: Option<&Answer>, icons: &Icons, view: &View) -> Face {
    let state = view.state;
    let plain = |title: &str, small: String, icon| (title.to_owned(), small, Sign::Line(icon));
    let (title, small, sign) = match row {
        Row::Head(title) => (title.clone(), String::new(), Sign::None),
        Row::Nothing(title, small) => ((*title).to_owned(), (*small).to_owned(), Sign::None),
        Row::Hit(index) => match answer.and_then(|answer| answer.hits.get(*index)) {
            Some(hit) => (name(hit), shortly(hit, answer, state.now), sign(hit, icons, view)),
            None => (String::new(), String::new(), Sign::None),
        },
        Row::Window { app, id } => {
            let app = state.app(app);
            let icon = app.and_then(|app| app.icon.clone()).map_or(Sign::Line(Icon::App), Sign::Icon);
            let icon = if app.is_some_and(|app| app.is_trellis()) { Sign::Emblem(super::FOLDER) } else { icon };
            (state.title(*id).to_owned(), app.map_or(String::new(), |app| app.name.clone()), icon)
        }
        Row::Deed(id) => match deeds::deed(*id) {
            Some(deed) => {
                let icon = crate::session::tool_picture(&deed.command, state).map_or(Sign::Line(deed.icon), Sign::Emblem);
                (deed.name().to_owned(), deed_about(&deed.command), icon)
            }
            None => (String::new(), String::new(), Sign::None),
        },
        Row::End(program) => plain(&program.title(), program.count(), Icon::Close),
        Row::Copy { name, text } => plain(name, text.clone(), Icon::Copy),
        Row::Plan => {
            let small = answer.and_then(appointment).map(begins).unwrap_or_default();
            plain(either("일정 넣기", "Add to the calendar"), small, Icon::Calendar)
        }
        Row::Todo(text) => plain(either("할 일에 적기", "Add to the tasks"), text.clone(), Icon::Clipboard),
        Row::Words { name, text, icon } => plain(name, text.clone(), *icon),
        Row::Web(text) => plain(either("웹에서 찾기", "Search the web"), text.clone(), Icon::Share),
    };
    Face { title, small, sign, chosen: false, height: L.row }
}

pub fn deed_about(command: &Command) -> String {
    if crate::screens::settings::destination(command).is_some() {
        return crate::words::hub().to_owned();
    }
    match command {
        Command::System(crate::session::Action::Page(_) | crate::session::Action::NativePage(_)) => {
            either("Windows 설정", "Windows Settings")
        }
        Command::System(crate::session::Action::Applet(_) | crate::session::Action::NativeApplet(_)) => {
            either("제어판", "Control Panel")
        }
        Command::System(crate::session::Action::Tool(_)) => either("Windows 도구", "Windows Tools"),
        Command::System(crate::session::Action::EmptyBin) => either("영구 삭제", "Permanent deletion"),
        Command::System(crate::session::Action::Power(_)) => either("전원", "Power"),
        Command::Open(..) => either("화면 열기", "Open a screen"),
        Command::Quit => either("바와 함께 닫혀요", "Closes the bar as well"),
        _ => either("지금 바로", "Right now"),
    }
    .to_owned()
}

pub fn appointment(answer: &Answer) -> Option<&Appointment> {
    match meant(answer) {
        Reading::When(plan) => Some(plan),
        _ => None,
    }
}

pub fn name(hit: &Hit) -> String {
    hit.name.to_string_lossy().into_owned()
}

/// 12월 19일 토요일 오전 10:12.
pub fn about(hit: &Hit, now: Moment) -> String {
    match hit.kind {
        Kind::App => either("프로그램", "Program").to_owned(),
        _ if hit.modified <= 0 => String::new(),
        _ => {
            let changed = when::moment(hit.modified);
            let year = changed.date.year;
            match (year == now.date.year, is_korean()) {
                (true, _) => words::moment(changed),
                (false, true) => format!("{year}년 {}", words::moment(changed)),
                (false, false) => format!("{}, {year}", words::day_long(changed.date)),
            }
        }
    }
}

/// 토요일 오전 10:12, beside a name. A weekday is enough as long as only one day can be meant.
fn shortly(hit: &Hit, answer: Option<&Answer>, now: Moment) -> String {
    if hit.kind == Kind::App || hit.modified <= 0 {
        return about(hit, now);
    }
    let changed = when::moment(hit.modified);
    let (date, clock) = (changed.date, words::clock(changed.minute));
    let ago = now.date.days() - date.days();
    let asked = answer.and_then(|answer| answer.line.files()).and_then(|files| files.time);
    let one_week = asked.is_some_and(|(from, to)| to.days() - from.days() < 7);
    if ago == 0 {
        format!("{} {clock}", words::today())
    } else if one_week || (1..7).contains(&ago) {
        let weekday = words::weekday(date);
        if is_korean() { format!("{weekday}요일 {clock}") } else { format!("{weekday} {clock}") }
    } else if date.year == now.date.year {
        words::day(date)
    } else if is_korean() {
        format!("{}년 {}", date.year, words::day(date))
    } else {
        format!("{}, {}", words::day(date), date.year)
    }
}

fn sign(hit: &Hit, icons: &Icons, view: &View) -> Sign {
    if has_photo(hit) {
        match view.state.thumbnails.get(&photo_key(hit, view.scale)) {
            Some(Some(photo)) => return Sign::Photo(Some(photo.clone())),
            Some(None) => {}
            None => return Sign::Photo(None),
        }
    }
    if let Some(icon) = icons.of(hit, view.state) {
        return Sign::Icon(icon);
    }
    icons.emblem(hit, view.state).map_or(Sign::Line(line_icon(hit.kind)), Sign::Emblem)
}

/// Whether the list shows the content itself.
pub fn has_photo(hit: &Hit) -> bool {
    matches!(hit.kind, Kind::Picture | Kind::Movie)
}

pub fn photo_key(hit: &Hit, scale: f32) -> ThumbnailKey {
    // Windows counts from 1601 and in tenths of microseconds.
    let modified = FileTime((hit.modified + 11_644_473_600).max(0) as u64 * 10_000_000);
    ThumbnailKey { path: hit.path.clone(), modified, size: hit.size, edge: (L.photo.0 * 1.4 * scale).ceil() as u32 }
}

pub fn line_icon(kind: Kind) -> Icon {
    match kind {
        Kind::Other => Icon::Page,
        Kind::Folder => Icon::Folder,
        Kind::App | Kind::Program => Icon::App,
        Kind::Picture => Icon::Photo,
        Kind::Movie => Icon::Movie,
        Kind::Music => Icon::Note,
        Kind::Pdf => Icon::Pdf,
        Kind::Excel => Icon::Excel,
        Kind::Table => Icon::Sheet,
        Kind::Word => Icon::Word,
        Kind::Slides => Icon::Slides,
        Kind::Hangul => Icon::Hangul,
        Kind::Text => Icon::TextLines,
        Kind::Code => Icon::Code,
        Kind::Archive => Icon::Zip,
        Kind::Shortcut => Icon::Link,
        Kind::Font => Icon::Letter,
    }
}

/// 1.6 MB.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut size, mut unit) = (bytes as f64, 0);
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        (size, unit) = (size / 1024.0, unit + 1);
    }
    let places = usize::from(unit > 1 && size < 100.0);
    format!("{size:.places$} {}", UNITS[unit])
}

/// The folders on the way to a file. Below the folder of the user the way begins there.
pub fn way(path: &Path) -> Vec<String> {
    let folder = path.parent().unwrap_or(path);
    let home = std::env::var_os("USERPROFILE");
    let short = home.as_ref().and_then(|home| folder.strip_prefix(home).ok()).filter(|rest| rest.components().count() > 0);
    let mut way: Vec<String> = Vec::new();
    for part in short.unwrap_or(folder).components() {
        match part {
            std::path::Component::RootDir => {}
            part => way.push(part.as_os_str().to_string_lossy().trim_end_matches('\\').to_owned()),
        }
    }
    way
}

/// The address of a search. Everything but plain letters is written as numbers.
pub fn address(text: &str) -> String {
    let mut address = "https://www.google.com/search?q=".to_owned();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            address.push(byte as char);
        } else {
            address.push_str(&format!("%{byte:02X}"));
        }
    }
    address
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_and_features_is_one_exact_match_not_a_fuzzy_file_override() {
        let _turn = words::speak(Language::Korean);
        let state = crate::demo::state(false);
        let file = Hit {
            name: "appwiz.cpl".into(),
            path: r"D:\Backup\appwiz.cpl".into(),
            kind: Kind::Program,
            modified: 0,
            size: 0,
            points: 0,
        };
        let hits = &[file];
        let installed = exact_setting("ms-settings:appsfeatures", hits, &state).unwrap();
        for text in [
            "프로그램 및 기능",
            "프로그램 제거 또는 변경",
            "설치된 앱",
            "control appwiz.cpl",
            "appwiz.cpl",
            "Uninstall or change a program",
        ] {
            let id = exact_setting(text, hits, &state).expect(text);
            assert!(!different_setting(id, Some(installed)), "{text}");
            assert!(different_setting(id, exact_setting("control.exe", hits, &state)));
        }
        for text in
            ["사진", "프로그램", "앱 제", "uninstall", "ms-settings:appsfeatures?a", r"D:\Backup\appwiz.cpl", "appwiz.cpl /other"]
        {
            assert_eq!(exact_setting(text, hits, &state), None, "{text}");
        }
    }

    #[test]
    fn only_the_exact_installed_app_suppresses_a_duplicate_uac_command() {
        let tool = "UserAccountControlSettings.exe";
        let path = crate::session::tool_location(tool).unwrap();
        let mut hit = Hit { name: "UAC".into(), path, kind: Kind::App, modified: 0, size: 0, points: 0 };
        assert!(is_system_app(&hit, tool));
        hit.kind = Kind::Program;
        assert!(!is_system_app(&hit, tool));
        hit.kind = Kind::App;
        hit.path = Path::new(r"D:\Portable").join(tool);
        assert!(!is_system_app(&hit, tool));
    }

    #[test]
    fn steps_leave_headings_out_and_go_around() {
        let head = || Row::Head(String::new());
        let list = List::new(vec![head(), Row::Hit(0), Row::Hit(1), head(), Row::Deed(1)]);
        assert_eq!((list.first(0), list.last()), (Some(1), Some(4)));
        assert_eq!((list.step(2, 1), list.step(4, 1), list.step(1, -1)), (Some(4), Some(1), Some(4)));
        assert_eq!((list.step(1, 8), list.step(4, -8)), (Some(4), Some(1)));
        assert_eq!(list.at(L.head + 1.0), Some(1));
        assert_eq!(list.at(5.0), None);
        assert_eq!(list.between(0.0, L.head + L.row + L.row_apart), 0..2);
        assert_eq!(list.between(L.head + 1.0, L.head + L.row + L.row_apart + 1.0), 1..3);
        assert_eq!(List::new(vec![head()]).step(0, 1), None);
    }

    #[test]
    fn sizes_and_numbers_are_short() {
        assert_eq!((size(1_677_721), size(1_003_520), size(12)), ("1.6 MB".into(), "980 KB".into(), "12 B".into()));
        assert_eq!((grouped(6), grouped(1_234_567)), ("6".into(), "1,234,567".into()));
        assert_eq!(address("a 온"), "https://www.google.com/search?q=a%20%EC%98%A8");
    }

    #[test]
    fn a_weekday_stands_only_where_one_day_can_be_meant() {
        let _turn = words::speak(Language::Korean);
        let day = |year, month, day| Moment { date: tsuta_index::Date { year, month, day }, minute: 612 };
        let said = |changed: Moment| {
            let path = std::path::PathBuf::from("C:/a.jpg");
            let modified = when::seconds(changed);
            let hit = Hit { name: "a.jpg".into(), path, kind: Kind::Picture, modified, size: 1, points: 0 };
            shortly(&hit, None, day(2026, 12, 24))
        };
        assert_eq!(said(day(2026, 12, 24)), "오늘 오전 10:12");
        assert_eq!(said(day(2026, 12, 18)), "금요일 오전 10:12");
        assert_eq!(said(day(2026, 12, 17)), "12월 17일");
        assert_eq!(said(day(2025, 12, 17)), "2025년 12월 17일");
    }

    #[test]
    fn the_usual_deeds_are_the_ones_that_are_meant() {
        let _turn = words::speak(Language::Korean);
        let names: Vec<&str> = USUAL.iter().filter_map(|id| deeds::deed(*id)).map(|deed| deed.name()).collect();
        let wanted = ["창 정리 열기", "풍경 소리 열기", "가득 펼침 열기", "작업 이어하기", "화면 캡처", "오늘 하루 보기"];
        assert_eq!(names, wanted);
    }
}
