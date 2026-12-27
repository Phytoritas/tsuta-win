//! 한 줄 찾기. One line that finds files, folders and programs while it is written, counts, makes appointments and
//! carries out what the program can do.
//!
//! The line belongs to the sheet even before there is a question. Its results take the place of the three columns.
//! Every visible row is a small picture in a band that Windows moves. Scrolling paints only the rows that come into sight.

mod band;
mod foot;
mod icons;
mod line;
mod review;
mod rows;
mod run;
mod side;

use crate::panel::*;
use crate::state::{Command, State, What};
use crate::words::{self, either};
use crate::{deeds, parts};
use band::{Band, EDGE};
use icons::Icons;
use rows::{Face, List, Row, Sign};
use std::any::Any;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use trellis_files::api::ThumbnailKey;
use tsuta_index::{Answer, Hit, Kind, Reading};
use tsuta_shell::windows::Thumbnail;
use tsuta_ui::canvas::{Align, Canvas, Keep, Style, Weight};
use tsuta_ui::desk::{BUTTON_HEIGHT, BUTTON_RADIUS, ROW_RADIUS, STEM_WIDTH};
use tsuta_ui::emblems::{Emblem, Tone};
use tsuta_ui::geometry::{Color, Point, Rect};
use tsuta_ui::icons::Icon;
use tsuta_ui::layers::Motion;
use tsuta_ui::motion::Curve;
use tsuta_ui::text_field::TextField;
use windows::Win32::UI::Input::Ime::{CPS_COMPLETE, ImmGetContext, ImmNotifyIME, ImmReleaseContext, NI_COMPOSITIONSTR};

/// Every size, distance and radius of the screen, in device independent pixels. The whole screen gets tighter or wider
/// by changing only this. The glass, the rim and the usual sizes come from [tsuta_ui::desk] and [parts].
struct Layout {
    /// Left end of the texts in the pane.
    left: f32,
    /// Upper end and height of the line, which is also the height of the marks behind the words.
    line: (f32, f32),
    line_left: f32,
    line_right: f32,
    line_icon: f32,
    letters: f32,
    /// Added to every space between words.
    words_apart: f32,
    word_side: f32,
    /// More room behind the last word, for the caret.
    word_end: f32,
    word_radius: f32,
    /// The chips below, with their distance from the upper edge of the pane.
    chips: f32,
    chip_left: f32,
    chip: f32,
    chip_radius: f32,
    chip_apart: f32,
    chip_pad: f32,
    chip_icon: f32,
    chip_folder: f32,
    chip_cut: f32,
    chip_close: f32,
    /// The green stems between words and chips, and the room above and below their lanes when there are many.
    stem: f32,
    stem_crowded: f32,
    stem_turn: f32,
    /// Upper end of the list and the side.
    low: f32,
    list_left: f32,
    list: f32,
    /// Free room below the last row.
    list_end: f32,
    row: f32,
    row_apart: f32,
    row_radius: f32,
    row_pad: f32,
    row_gap: f32,
    row_end: f32,
    /// A heading, and the room above one that is not the first.
    head: f32,
    head_apart: f32,
    /// Two lines for finding nothing.
    nothing: f32,
    photo: (f32, f32),
    photo_radius: f32,
    row_folder: f32,
    row_icon: f32,
    row_sign: f32,
    /// Space between list and side, beyond the side and above it.
    side_gap: f32,
    side_right: f32,
    side_top: f32,
    see_radius: f32,
    see_icon: f32,
    see_sign: f32,
    /// Letters of a name, the room above it, and the heights of the name and the facts.
    name: f32,
    name_above: f32,
    name_line: f32,
    fact_line: f32,
    button: f32,
    button_above: f32,
    button_radius: f32,
    button_pad: f32,
    button_text: f32,
    /// The examples at the lower end of the pane with the line above them.
    foot: f32,
    tip: f32,
    tip_icon: f32,
    /// The largest digits of a result, and the day of an appointment with the height of its hours.
    result: f32,
    day: f32,
    hour: f32,
    /// Beside the lines of the hours, for their names.
    hour_left: f32,
}

const L: Layout = Layout {
    left: 16.0,
    line: (7.0, 32.0),
    line_left: 52.0,
    line_right: 26.0,
    line_icon: 22.0,
    letters: 18.0,
    words_apart: 14.0,
    word_side: 8.0,
    word_end: 4.0,
    word_radius: 8.0,
    chips: 65.0,
    chip_left: 44.0,
    chip: 30.0,
    chip_radius: 8.0,
    chip_apart: 8.0,
    chip_pad: 10.5,
    chip_icon: 15.0,
    chip_folder: 19.0,
    chip_cut: 22.0,
    chip_close: 13.0,
    stem: STEM_WIDTH,
    stem_crowded: 4.5,
    stem_turn: 5.75,
    low: 107.0,
    list_left: 10.0,
    list: 330.0,
    list_end: 4.0,
    row: 32.0,
    row_apart: 2.0,
    row_radius: ROW_RADIUS,
    row_pad: 8.0,
    row_gap: 10.0,
    row_end: 12.0,
    head: 26.0,
    head_apart: 6.0,
    nothing: 74.0,
    photo: (36.0, 26.0),
    photo_radius: 5.0,
    row_folder: 24.0,
    row_icon: 21.0,
    row_sign: 17.0,
    side_gap: 18.0,
    side_right: 14.0,
    side_top: 2.0,
    see_radius: 9.0,
    see_icon: 80.0,
    see_sign: 52.0,
    name: 17.0,
    name_above: 9.0,
    name_line: 24.0,
    fact_line: 20.0,
    button: BUTTON_HEIGHT,
    button_above: 9.0,
    button_radius: BUTTON_RADIUS,
    button_pad: 10.0,
    button_text: 13.0,
    foot: 36.0,
    tip: 28.0,
    tip_icon: 15.0,
    result: 76.0,
    day: 60.0,
    hour: 40.0,
    hour_left: 66.0,
};

/// Hits of the first answer, and the most that are ever listed.
const FIRST: usize = 60;
const MOST: usize = 5_000;
/// The letter waits so long for its results, so that both appear in one picture.
const TOGETHER: Duration = Duration::from_millis(8);
/// Somebody who goes through the list quickly does not want to see every file.
const CALM: Duration = Duration::from_millis(60);
const AGAIN: Duration = Duration::from_millis(400);
/// The colour of every folder on this screen.
const FOLDER: Emblem = Emblem::Folder(Tone::Jade);

/// Something that can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Row(usize),
    /// Takes a part of the line away.
    Cut(usize),
    Act(Act),
    Tip(usize),
    Bar,
}

/// What can be done with the chosen row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Open,
    /// The folder of a file, or another window of a program.
    Beside,
    CopyPath,
    Drawer,
}

/// Where everything is.
#[derive(Clone, Copy, Default)]
struct Places {
    pane: Rect,
    /// The part of the list that can be seen.
    list: Rect,
    side: Rect,
    foot: Rect,
}

impl Places {
    fn of(pane: Rect) -> Places {
        let foot = Rect::new(pane.x + L.left, pane.bottom() - L.foot, pane.w - 2.0 * L.left, L.foot);
        let low = pane.y + L.low;
        let width = L.list.min((pane.w * 0.37).round());
        let list = Rect::new(pane.x + L.list_left, low, width, (foot.y - 5.0 - low).max(0.0));
        let (left, top) = (list.right() + L.side_gap, low + L.side_top);
        let side = Rect::new(left, top, pane.right() - L.side_right - left, (foot.y - 12.0 - top).max(0.0));
        Places { pane, list, side, foot }
    }

    fn line(&self) -> Rect {
        Rect { h: L.low - 4.0, ..self.pane }.inset(4.0, 4.0)
    }

    fn field(&self) -> Rect {
        let pane = self.pane;
        Rect::new(pane.x + L.line_left, pane.y + L.line.0, pane.w - L.line_left - L.line_right, L.line.1)
    }
}

/// Times at which something has to be done.
#[derive(Default)]
struct Later {
    line: Option<Instant>,
    preview: Option<Instant>,
    again: Option<Instant>,
    sweep: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Find {
    review: review::Review,
    whole_command: Option<tsuta_index::Part>,
    pub(super) field: TextField,
    run: Option<run::Run>,
    places: Places,
    /// Also true for the recent files and open windows, reached with Down.
    pub(super) showing: bool,
    /// The text of the newest question, and the one the list answers.
    sent: String,
    answered: String,
    answer: Option<Arc<Answer>>,
    limit: usize,
    known: usize,
    reading: bool,
    building: bool,
    list: List,
    at: usize,
    /// The user went to a row, so it stays when the list grows.
    moved: bool,
    scroll: f32,
    /// Enter came before the letter was finished or the answer was there.
    after: Option<Act>,
    /// The input method still has to give the last letter.
    letter: bool,
    over: Option<Spot>,
    pressed: Option<Spot>,
    /// Reached with the tab key.
    focus: Option<Spot>,
    /// Where the bar of the list was taken.
    held: Option<f32>,
    cuts: Vec<Rect>,
    buttons: Vec<(Act, Rect)>,
    tips: Vec<Rect>,
    icons: Icons,
    thumbnails: Vec<ThumbnailKey>,
    /// The file whose content is shown.
    preview: Option<PathBuf>,
    /// What the side was painted with.
    seen: side::Content,
    /// The chosen window as it is right now, drawn by Windows.
    live: Option<(tsuta_shell::WindowId, Thumbnail)>,
    layers: Option<Band>,
    later: Later,
    clicks: u32,
}

/// The texts of this screen are names and sentences, in which every digit looks best in its own width.
fn flat(style: Style) -> Style {
    Style { tabular: false, ..style }
}

fn overlap(one: Rect, other: Rect) -> bool {
    !one.overlap(other).is_empty()
}

impl Find {
    fn row(&self) -> Option<&Row> {
        self.list.rows.get(self.at)
    }

    /// The chosen file, folder or program.
    fn hit(&self) -> Option<&Hit> {
        match self.row()? {
            Row::Hit(index) => self.answer.as_ref()?.hits.get(*index),
            _ => None,
        }
    }

    fn is_current(&self) -> bool {
        self.answer.is_some() && self.answered == self.sent && self.field.text() == self.sent
    }

    /// The examples at the lower end.
    fn tips(dark: bool) -> [(Icon, &'static str, &'static str); 3] {
        let theme = if dark {
            (Icon::Sunny, either("밝은 테마로", "light theme"))
        } else {
            (Icon::Moon, either("어두운 테마로", "dark theme"))
        };
        [
            (Icon::Calculator, "3840 / 2.4", either("계산하기", "Calculate")),
            (Icon::Calendar, either("내일 오전 9시 회의", "tomorrow 9am meeting"), either("일정 넣기", "Add a plan")),
            (theme.0, theme.1, either("테마 바꾸기", "Change the theme")),
        ]
    }

    // Asking.

    fn ask(&mut self, cx: &mut Cx) {
        self.sent = self.field.text().to_owned();
        cx.send(Command::Find { text: self.sent.clone(), limit: self.limit });
    }

    fn write(&mut self, text: &str, cx: &mut Cx) {
        self.field.select_all();
        self.field.insert(text);
        self.edited(cx);
    }

    fn take(&mut self, answer: Arc<Answer>, cx: &mut Cx) {
        let same = self.answer.is_some() && self.answered == self.sent;
        let entries = answer.entries;
        if self.answer.is_none() {
            // The examples arrive with the first rows, after the field can take input.
            cx.orders.repaint_area(self.places.foot.inset(-L.left, -4.0));
        }
        if self.known != entries && self.sent.is_empty() {
            cx.orders.repaint_area(self.places.line());
        }
        let says = |known: &Answer| {
            (known.total, known.kinds) == (answer.total, answer.kinds) && known.line == answer.line && known.hits == answer.hits
        };

        if same && self.answer.as_deref().is_some_and(says) {
            // Nothing new, as usual when the screen is opened again. Only the number of files may be another one.
            (self.answer, self.known) = (Some(answer), entries);
            self.watch_choice(cx);
            return self.go_on(cx);
        }
        let path = self.hit().map(|hit| hit.path.clone());
        let row = self.row().cloned();
        (self.answer, self.answered, self.known) = (Some(answer), self.sent.clone(), entries);
        self.make_list(cx);
        let mut at = None;
        if same && self.moved {
            // The same file or the same deed, wherever it is now.
            let hits = self.answer.as_ref().map(|answer| &answer.hits[..]).unwrap_or_default();
            at = self.list.rows.iter().position(|known| match (known, &path) {
                (Row::Hit(index), Some(path)) => hits.get(*index).is_some_and(|hit| hit.path == *path),
                (known, None) => Some(known) == row.as_ref(),
                _ => false,
            });
        }
        self.moved = at.is_some();
        self.at = at.or(self.list.first(0)).unwrap_or(0);
        if !self.moved {
            self.scroll = 0.0;
        }
        self.later.line = None;
        self.settle_list(cx);
        cx.orders.repaint_area(self.places.line());
        self.go_on(cx);
    }

    fn make_list(&mut self, cx: &Cx) {
        let answer = self.answer.as_deref().filter(|_| self.answered == self.sent);
        self.list = List::new(rows::read(&self.sent, answer, cx.state));
        // A file filter such as "Word documents" would misdescribe "kill word".
        let first = self.list.first(0).and_then(|i| self.list.rows.get(i));
        let whole = matches!(first, Some(Row::End(_)))
            || matches!(first, Some(Row::Deed(id)) if *id >= deeds::windows::FIRST && answer.is_some_and(|a| a.hits.is_empty()));
        self.whole_command = whole.then_some(tsuta_index::Part { span: 0..self.sent.len(), what: tsuta_index::What::Command });
    }

    /// After the list became another one.
    fn settle_list(&mut self, cx: &mut Cx) {
        if self.layers.is_none() && !self.list.rows.is_empty() {
            self.layers = Some(Band::new(self.places.list, cx));
        }
        self.scroll_to(self.scroll, Motion::AT_ONCE, cx);
        self.show_chosen(Motion::AT_ONCE, cx);
        self.point_at_row(None, cx.now);
        self.look_at_chosen(cx);
    }

    /// Carries out what had to wait.
    fn go_on(&mut self, cx: &mut Cx) {
        if self.field.composing().is_none() {
            self.letter = false;
        }
        if !self.letter
            && self.is_current()
            && let Some(act) = self.after.take()
        {
            self.carry_out(act, cx);
        }
    }

    // The list.

    fn furthest(&self, places: &Places) -> f32 {
        (self.list.height() + L.list_end - places.list.h).max(0.0)
    }

    fn scroll_to(&mut self, to: f32, motion: Motion, cx: &mut Cx) {
        let places = self.places;
        let furthest = self.furthest(&places);
        self.scroll = cx.canvas.snap(to.clamp(0.0, furthest));
        if let Some(layers) = &self.layers {
            let now = layers.at(cx.now);
            // A long way would paint everything that passes. The last screen of it is enough to see where it goes.
            let near = now.clamp(self.scroll - places.list.h, self.scroll + places.list.h);
            if (now - near).abs() > 1.0 && !motion.time.is_zero() {
                layers.scroll_to(near, furthest, Motion::AT_ONCE);
            }
            layers.scroll_to(self.scroll, furthest, motion);
            layers.show_bar(Self::bar(&places, self.list.height(), self.scroll), furthest > 0.0, motion);
        }
        if !motion.time.is_zero() {
            let time = cx.now + motion.time + Duration::from_millis(40);
            self.later.sweep = Some(time);
            cx.orders.wake_at(time);
        }
        self.show_rows(cx);
        self.ask_for_more(&places, cx);
    }

    /// The mark at the right that shows which part of the list is seen.
    fn bar(places: &Places, height: f32, scroll: f32) -> Rect {
        let (area, all) = (places.list, height + L.list_end);
        let track = area.h - L.list_end;
        let length = (track * area.h / all.max(1.0)).clamp(28.0, track);
        let part = scroll / (all - area.h).max(1.0);
        Rect::new(area.right() + 5.0, area.y + (track - length) * part, 3.0, length)
    }

    fn ask_for_more(&mut self, places: &Places, cx: &mut Cx) {
        let Some(answer) = &self.answer else { return };
        let known = answer.hits.len();
        let more = self.is_current() && !self.sent.trim().is_empty() && known >= self.limit && answer.total > known;
        if more && self.limit < MOST && self.scroll + places.list.h * 3.0 > self.list.height() {
            self.limit = (self.limit * 10).min(MOST);
            // What is seen stays where it is while more comes below.
            self.moved = true;
            self.ask(cx);
        }
    }

    fn face(&self, index: usize, view: &View) -> Face {
        let row = &self.list.rows[index];
        let mut face = rows::face(row, self.answer.as_deref(), &self.icons, view);
        (face.chosen, face.height) = (index == self.at && !matches!(row, Row::Head(_)), self.list.span(index).1);
        face
    }

    fn show_rows(&mut self, cx: &mut Cx) {
        let Some(mut layers) = self.layers.take() else { return };
        let (view, height, now) = (cx.view, self.places.list.h, layers.at(cx.now));
        let way = (now.min(self.scroll), now.max(self.scroll));
        layers.show(&self.list, height, way, |index| self.face(index, &view), cx);
        self.layers = Some(layers);
        self.ask_for_signs(self.list.between(way.0, way.1 + height), cx);
    }

    /// Thumbnails and icons of the rows that can be seen, also of those on their way out.
    fn ask_for_signs(&mut self, range: Range<usize>, cx: &mut Cx) {
        let Some(answer) = self.answer.clone() else { return };
        let hits = || {
            self.list.rows[range.clone()].iter().filter_map(|row| match row {
                Row::Hit(index) => answer.hits.get(*index),
                _ => None,
            })
        };
        let photos: Vec<ThumbnailKey> =
            hits().filter(|hit| rows::has_photo(hit)).map(|hit| rows::photo_key(hit, cx.scale)).collect();
        let others: Vec<&Hit> = hits().filter(|hit| !rows::has_photo(hit) || self.lacks_photo(hit, cx)).collect();
        let missing = self.icons.missing(others.into_iter());
        if photos.iter().any(|photo| !self.thumbnails.contains(photo)) {
            self.thumbnails = photos.clone();
            cx.send(Command::Thumbnails(photos));
        }
        if !missing.is_empty() {
            let side = (L.see_icon * cx.scale).round() as u32;
            cx.orders.work(move || icons::read(missing, side));
        }
    }

    fn lacks_photo(&self, hit: &Hit, cx: &Cx) -> bool {
        matches!(cx.state.thumbnails.get(&rows::photo_key(hit, cx.scale)), Some(None))
    }

    fn show_chosen(&mut self, motion: Motion, cx: &mut Cx) {
        let is_entry = self.row().is_some() && self.list.first(self.at) == Some(self.at);
        if let Some(layers) = &self.layers {
            layers.choose(cx.canvas.snap(self.list.span(self.at).0), is_entry, motion, cx.now);
        }
    }

    /// Goes to a row and brings it into sight.
    fn choose(&mut self, index: usize, cx: &mut Cx) {
        if index == self.at {
            return;
        }
        self.interacting();
        (self.at, self.moved) = (index, true);
        self.show_chosen(Motion::new(110, Curve::SETTLE), cx);
        let (top, height) = self.list.span(index);
        let room = self.places.list.h;
        // The heading above the first entry belongs to it.
        let highest = if self.list.first(0) == Some(index) { 0.0 } else { top - EDGE };
        let lowest = top + height + EDGE - room;
        let to = self.scroll.max(lowest).min(highest).clamp(0.0, self.furthest(&self.places));
        if to == self.scroll {
            self.show_rows(cx);
        } else {
            self.scroll_to(to, Motion::new(150, Curve::SETTLE), cx);
        }
        self.look_at_chosen(cx);
    }

    fn interacting(&self) {
        if let Some(answer) = &self.answer {
            answer.interacting();
        }
    }

    fn step(&mut self, by: isize, cx: &mut Cx) {
        if let Some(index) = self.list.step(self.at, by) {
            self.choose(index, cx);
        }
    }

    /// Asks for the content of the chosen file, or shows the chosen window.
    fn look_at_chosen(&mut self, cx: &mut Cx) {
        self.watch_choice(cx);
        let mut live = None;
        if let Some(Row::Window { app, id }) = self.row() {
            let open = cx.state.app(app).and_then(|app| app.windows.iter().find(|open| open.id == *id));
            if cx.window.0 != 0 && open.is_some_and(|open| !open.minimized) {
                live = Some(*id);
            }
        }
        if self.live.as_ref().map(|(id, _)| *id) != live {
            self.live = live.and_then(|id| side::living(id, self.places.side, cx).map(|picture| (id, picture)));
        }
        self.update_side(cx);
        let wanted = self.hit().filter(|hit| hit.kind != Kind::App).map(|hit| &hit.path);
        if wanted != self.preview.as_ref() {
            let time = cx.now + CALM;
            let wants = wanted.is_some();
            self.later.preview = wants.then_some(time);
            if wants {
                cx.orders.wake_at(time);
            }
        }
    }

    fn ask_for_preview(&mut self, cx: &mut Cx) {
        if matches!(self.row(), Some(Row::Plan))
            && let Some(plan) = self.answer.as_deref().and_then(rows::appointment)
            && plan.date.first_of_month() != cx.state.now.date.first_of_month()
            && cx.state.calendars.connected()
        {
            cx.send(Command::Calendar(crate::calendars::Action::Month(plan.date)));
        }
        let path = self.hit().filter(|hit| hit.kind != Kind::App).map(|hit| hit.path.clone());
        if path != self.preview {
            self.preview = path.clone();
            if let Some(path) = path {
                let edge = (self.places.side.w * cx.scale).ceil() as u32;
                cx.send(Command::Preview(path, edge));
            }
        }
    }

    // Doing.

    /// The buttons at the side with their keys. The first one belongs to Enter.
    fn acts(&self) -> Vec<(Act, &'static str, &'static str)> {
        let open = either("열기", "Open");
        let Some(row) = self.row() else { return Vec::new() };
        let one = |name| vec![(Act::Open, name, "Enter")];
        match row {
            Row::Head(_) | Row::Nothing(..) => Vec::new(),
            Row::Hit(_) => match self.hit() {
                Some(hit) if hit.kind == Kind::App => one(open),
                _ => vec![
                    (Act::Open, open, "Enter"),
                    (Act::Beside, either("폴더 열기", "Open folder"), either("Ctrl Enter", "")),
                    (Act::Drawer, either("서랍에 담기", "Add to drawer"), "Ctrl+D"),
                    (Act::CopyPath, either("경로 복사", "Copy path"), ""),
                ],
            },
            Row::Window { .. } => vec![
                (Act::Open, either("창으로 가기", "Go to the window"), "Enter"),
                (Act::Beside, words::new_window(), "Ctrl Enter"),
            ],
            Row::End(_) => self.review.button().map_or_else(Vec::new, one),
            Row::Deed(id) => match deeds::deed(*id).map(|deed| deed.command) {
                Some(Command::System(crate::session::Action::EmptyBin)) => self.review.button().map_or_else(Vec::new, one),
                Some(Command::System(crate::session::Action::Power(_))) if self.review.active() => one(either("확인", "Confirm")),
                Some(Command::System(crate::session::Action::Power(_))) => one(deeds::deed(*id).unwrap().name()),
                Some(Command::System(_)) => one(open),
                Some(Command::Theme(_)) => one(either("바꾸기", "Change")),
                Some(Command::Open(..)) => one(open),
                _ => one(either("하기", "Do it")),
            },
            Row::Copy { .. } => one(either("복사", "Copy")),
            Row::Plan => one(either("일정 넣기", "Add to the calendar")),
            Row::Todo(_) => one(either("할 일에 적기", "Add to the tasks")),
            Row::Words { .. } | Row::Web(_) => one(either("찾기", "Search")),
        }
    }

    /// Does it now, or as soon as the letter is finished and the answer is there.
    fn act(&mut self, act: Act, cx: &mut Cx) {
        if self.field.composing().is_some() {
            (self.after, self.letter) = (Some(act), true);
            if cx.window.0 == 0 {
                self.field.settle();
                self.go_on(cx);
            } else {
                // The letter comes back as a finished one, like after any other key.
                finish_letter(cx);
            }
        } else if self.is_current() || (act != Act::Drawer && self.sent.is_empty() && self.field.text().is_empty()) {
            self.carry_out(act, cx);
        } else {
            self.after = Some(act);
        }
    }

    fn carry_out(&mut self, act: Act, cx: &mut Cx) {
        let hit = self.hit().map(|hit| (hit.path.clone(), hit.kind));
        let Some(row) = self.row().cloned() else { return };
        let mut send = |command| cx.orders.send(command);
        match (row, act) {
            (Row::Hit(_), act) => {
                let Some((path, kind)) = hit else { return };
                match act {
                    Act::Open => send(Command::OpenHit(path)),
                    Act::Beside if kind != Kind::App => send(Command::OpenFolderOf(path)),
                    Act::Drawer if kind != Kind::App => return send(Command::AddToDrawer(vec![path])),
                    Act::CopyPath if kind != Kind::App => {
                        send(Command::CopyText(path.to_string_lossy().into_owned()));
                        return send(Command::Say(either("경로를 복사했어요", "Path copied").to_owned()));
                    }
                    _ => return,
                }
            }
            (Row::Window { id, .. }, Act::Open) => send(Command::Bring(id)),
            (Row::Window { app, .. }, Act::Beside) => send(Command::NewWindow(app)),
            (Row::End(program), Act::Open) => return self.end(program, cx),
            (Row::Deed(id), Act::Open) => {
                let Some(deed) = deeds::deed(id) else { return };
                if let Command::System(action) = deed.command {
                    return self.system(action, cx);
                }
                if matches!(deed.command, Command::Open(super::Screen::Sheet, _)) {
                    // This same window will open the chosen section.
                    return send(deed.command);
                }
                let stays = matches!(deed.command, Command::Theme(_));
                send(deed.command);
                if stays {
                    // The new colours are worth seeing.
                    return self.write("", cx);
                }
            }
            (Row::Copy { text, .. }, Act::Open) => {
                send(Command::CopyText(text));
                send(Command::Say(words::copied().to_owned()));
            }
            (Row::Plan, Act::Open) => {
                let Some(plan) = self.answer.as_deref().and_then(rows::appointment) else { return };
                let title = rows::title(plan).to_owned();
                send(Command::AddPlan { date: plan.date, begin: plan.begin, length: plan.length, title });
            }
            (Row::Todo(text), Act::Open) => send(Command::AddTodo(text)),
            (Row::Words { text, .. }, Act::Open) => return self.write(&text, cx),
            (Row::Web(text), Act::Open) => send(Command::OpenFile(rows::address(&text).into())),
            _ => return,
        }
        cx.orders.close();
    }

    fn press(&mut self, spot: Spot, clicks: u32, cx: &mut Cx) {
        if clicks > 1 && self.review.active() {
            return;
        }
        match spot {
            Spot::Row(index) => {
                let shows_first = matches!(self.list.rows.get(index), Some(Row::Hit(_)))
                    && self.answer.as_ref().is_some_and(|answer| !matches!(answer.line.reading, Reading::Empty));
                self.choose(index, cx);
                // A file is looked at first and opened with the second click. Everything else happens at once.
                if clicks > 1 || !shows_first || self.hit().is_some_and(|hit| hit.kind == Kind::App) {
                    self.act(Act::Open, cx);
                }
            }
            Spot::Cut(index) => {
                if self.whole_command.is_some() && self.is_current() {
                    return self.write("", cx);
                }
                let text = match &self.answer {
                    Some(answer) if self.is_current() => answer.line.without(&self.sent, index),
                    _ => return,
                };
                self.write(&text, cx);
            }
            Spot::Act(act) => self.act(act, cx),
            Spot::Tip(index) => self.write(Self::tips(cx.state.dark)[index].1, cx),
            Spot::Bar => {}
        }
    }

    // Pointing.

    /// Everything beside the rows that can be pressed, in the order of the tab key.
    fn spots(&self) -> Vec<(Spot, Rect)> {
        let cuts = self.cuts.iter().enumerate().map(|(index, area)| (Spot::Cut(index), *area));
        let acts = self.buttons.iter().map(|(act, area)| (Spot::Act(*act), *area));
        let tips = self.tips.iter().enumerate().map(|(index, area)| (Spot::Tip(index), *area));
        cuts.chain(acts).chain(tips).collect()
    }

    fn spot_at(&self, at: Point, cx: &Cx) -> Option<Spot> {
        let places = self.places;
        if places.list.contains(at) {
            let y = at.y - places.list.y + self.layers.as_ref().map_or(0.0, |layers| layers.at(cx.now));
            return self.list.at(y).map(Spot::Row);
        }
        let beside = Rect::new(places.list.right(), places.list.y, 14.0, places.list.h);
        if beside.contains(at) && self.furthest(&places) > 0.0 {
            return Some(Spot::Bar);
        }
        self.spots().into_iter().find(|(_, area)| area.contains(at)).map(|(spot, _)| spot)
    }

    fn area_of(&self, spot: Spot) -> Option<Rect> {
        self.spots().into_iter().find(|(known, _)| *known == spot).map(|(_, area)| area)
    }

    fn point_at_row(&self, row: Option<usize>, now: Instant) {
        let Some(layers) = &self.layers else { return };
        let strength = f32::from(row.is_some_and(|row| row != self.at));
        layers.point_at(row.map(|index| self.list.span(index).0), strength, now);
    }

    /// Paints both the one that was marked and the one that is.
    fn mark(&mut self, spot: Option<Spot>, focus: Option<Spot>, cx: &mut Cx) {
        let before = [self.over, self.focus];
        (self.over, self.focus) = (spot, focus);
        for spot in before.into_iter().chain([spot, focus]).flatten() {
            if before != [self.over, self.focus]
                && let Some(area) = self.area_of(spot)
            {
                cx.orders.repaint_area(area.inset(-5.0, -5.0));
            }
        }
        let row = spot.and_then(|spot| if let Spot::Row(index) = spot { Some(index) } else { None });
        self.point_at_row(row, cx.now);
    }

    fn drag_bar(&mut self, y: f32, cx: &mut Cx) {
        let Some(held) = self.held else { return };
        self.interacting();
        let places = self.places;
        let bar = Self::bar(&places, self.list.height(), self.scroll);
        let way = (places.list.h - L.list_end - bar.h).max(1.0);
        let to = (y - held - places.list.y) / way * self.furthest(&places);
        self.scroll_to(to, Motion::AT_ONCE, cx);
    }

    /// The next one with the tab key, and after the last one the line again.
    fn go_round(&mut self, back: bool, cx: &mut Cx) {
        let spots = self.spots();
        let place = self.focus.and_then(|focus| spots.iter().position(|(spot, _)| *spot == focus));
        let next = match (place, back) {
            (None, false) => Some(0),
            (None, true) => spots.len().checked_sub(1),
            (Some(place), false) => Some(place + 1),
            (Some(place), true) => place.checked_sub(1),
        };
        let focus = next.and_then(|next| spots.get(next)).map(|(spot, _)| *spot);
        self.mark(self.over, focus, cx);
        cx.orders.repaint_area(self.places.line());
    }
}

/// Tells the input method to finish the letter it is working on.
fn finish_letter(cx: &Cx) {
    unsafe {
        let window = cx.window.handle();
        let input = ImmGetContext(window);
        let _ = ImmNotifyIME(input, NI_COMPOSITIONSTR, CPS_COMPLETE, 0);
        let _ = ImmReleaseContext(window, input);
    }
}

fn paint_row(canvas: &mut Canvas, width: f32, face: &Face, view: &View) {
    let (desk, dark) = (view.desk, view.desk.theme.dark);
    let area = Rect::new(0.0, 0.0, width, face.height);
    if face.sign == Sign::None {
        let inside = Rect::new(L.row_pad, 0.0, width - L.row_pad - L.row_end, 24.0);
        if face.small.is_empty() {
            let line = Rect { y: area.h - L.head, ..inside };
            canvas.text(&face.title, line, flat(Style { size: 12.5, ..parts::strong() }), desk.ink_soft);
        } else {
            canvas.text(&face.title, Rect { y: 6.0, ..inside }, Style { size: L.name, ..parts::strong() }, desk.ink);
            canvas.paragraph(&face.small, Rect { y: 34.0, h: 36.0, ..inside }, parts::fact(dark), desk.ink_soft);
        }
        return;
    }
    let (ink, soft) = if face.chosen { (desk.chosen_ink, desk.chosen_ink.fade(0.94)) } else { (desk.ink, desk.ink_soft) };
    let place = Rect::new(L.row_pad, (area.h - L.photo.1) / 2.0, L.photo.0, L.photo.1);
    match &face.sign {
        Sign::None => {}
        Sign::Line(icon) => parts::sign(canvas, *icon, place.centered(L.row_sign, L.row_sign), ink),
        Sign::Emblem(picture) => canvas.emblem(*picture, place.centered(L.row_folder, L.row_folder), 1.0),
        Sign::Icon(icon) => canvas.app_icon(icon, place.centered(L.row_icon, L.row_icon)),
        Sign::Photo(Some(photo)) => {
            canvas.picture(photo, place, L.photo_radius, 1.0);
            canvas.outline(place, L.photo_radius, 0.5, ink.alpha(0.18));
        }
        Sign::Photo(None) => canvas.round(place, L.photo_radius, desk.fill_strong),
    }
    let left = place.right() + L.row_gap;
    let line = Rect::new(left, 0.0, width - left - L.row_end, area.h);
    let title = flat(if face.chosen { parts::strong() } else { parts::body(dark) }).keeping(Keep::Ends);
    if face.small.is_empty() {
        canvas.text(&face.title, line, title, ink);
        return;
    }
    // The name needs its room more than what is said about it.
    let small = flat(parts::small(dark));
    let name = canvas.width(&face.title, title).ceil() + 1.0;
    let width = (canvas.width(&face.small, small).ceil() + 1.0).min((line.w - name - 10.0).max(line.w * 0.36));
    let end = Rect { x: line.right() - width, w: width, ..line };
    canvas.text(&face.small, end, small.aligned(Align::Right), soft);
    canvas.text(&face.title, Rect { w: line.w - width - 10.0, ..line }, title, ink);
}

impl Find {
    pub(super) fn layers(&mut self, pane: Rect, cx: &mut Cx) {
        self.places = Places::of(pane);
        self.field.area = self.places.field();
        if let Some(run) = &mut self.run {
            run.resize(self.places);
        }
        self.layers = None;
        self.live = None;
        self.thumbnails.clear();
        self.preview = None;
        self.icons = Icons::default();
        if !self.list.rows.is_empty() {
            self.settle_list(cx);
        }
    }

    pub(super) fn show(&mut self, cx: &mut Cx) {
        self.showing = true;
        self.limit = FIRST;
        self.reading = cx.state.find.reading;
        self.building = self.reading && cx.state.find.answer.as_deref().is_some_and(Answer::building);
        self.ask(cx);
        cx.orders.repaint_area(self.places.pane);
    }

    pub(super) fn closing(&mut self) {
        self.review = Default::default();
        self.live = None;
        if let Some(run) = &mut self.run {
            run.closing();
        }
    }

    pub(super) fn field(&mut self) -> &mut TextField {
        self.run.as_mut().map_or(&mut self.field, |run| &mut run.field)
    }

    pub(super) fn run(&mut self, cx: &mut Cx) {
        let text = self.field.text().strip_prefix('>').unwrap_or_default().trim_start().to_owned();
        self.clear(cx);
        self.showing = true;
        self.run = Some(run::Run::new(self.places, &text, cx));
    }

    pub(super) fn reset(&mut self, cx: &mut Cx) {
        if self.showing {
            self.clear(cx);
        }
        self.field = TextField::default();
        self.field.area = self.places.field();
    }

    pub(super) fn clear(&mut self, cx: &mut Cx) {
        cx.send(Command::StopFinding);
        if let Some(layers) = self.layers.take() {
            layers.remove(cx.stage);
        }
        let field = if self.field.text().is_empty() { std::mem::take(&mut self.field) } else { TextField::default() };
        *self = Find { field, places: self.places, ..Find::default() };
        self.field.area = self.places.field();
        self.field.stops.clear();
        self.field.scroll = 0.0;
        cx.orders.repaint_area(self.places.pane);
    }

    pub(super) fn paint(&mut self, canvas: &mut Canvas, area: Rect, view: &View) {
        if let Some(run) = &mut self.run {
            return run.paint(canvas, view);
        }
        let places = self.places;
        if overlap(area, places.line()) {
            self.paint_line(canvas, &places, view);
        }
        if !self.showing {
            return;
        }
        if overlap(area, places.side.inset(-4.0, -4.0)) {
            self.paint_side(canvas, &places, area, view);
        }
        if self.answer.is_some() && overlap(area, places.foot.inset(-L.left, 0.0)) {
            self.paint_foot(canvas, &places, view);
        }
    }

    pub(super) fn pointer(&mut self, pointer: Pointer, cx: &mut Cx) {
        if let Some(run) = &mut self.run {
            return run.pointer(pointer, cx);
        }
        match pointer {
            Pointer::Move(at) => {
                if self.held.is_some() {
                    return self.drag_bar(at.y, cx);
                }
                let spot = self.spot_at(at, cx);
                if spot.is_some_and(|spot| spot != Spot::Bar) {
                    cx.orders.cursor(Cursor::Hand);
                }
                if spot != self.over {
                    self.mark(spot, self.focus, cx);
                }
            }
            Pointer::Down(at, Button::Left, clicks) => {
                self.pressed = self.spot_at(at, cx);
                self.clicks = clicks;
                if self.pressed == Some(Spot::Bar) {
                    let bar = Self::bar(&self.places, self.list.height(), self.scroll);
                    let inside = bar.inset(-8.0, 0.0).contains(at);
                    self.held = Some(if inside { at.y - bar.y } else { bar.h / 2.0 });
                    self.drag_bar(at.y, cx);
                }
            }
            Pointer::Up(at, Button::Left) => {
                let held = self.held.take().is_some();
                let pressed = self.pressed.take();
                if let Some(spot) = pressed
                    && !held
                    && self.spot_at(at, cx) == Some(spot)
                {
                    self.press(spot, self.clicks, cx);
                }
            }
            Pointer::Wheel(_, notches) => {
                self.interacting();
                // A wheel comes in steps that want to be smoothed, a touch pad is smooth already.
                let motion = if notches.abs() < 0.9 { Motion::new(60, Curve::STEADY) } else { Motion::new(170, Curve::SETTLE) };
                self.scroll_to(self.scroll - notches * (L.row + L.row_apart) * 2.0, motion, cx);
                self.point_at_row(None, cx.now);
                self.over = None;
            }
            Pointer::Leave => self.mark(None, self.focus, cx),
            _ => {}
        }
    }

    pub(super) fn key(&mut self, key: Key, mods: Mods, cx: &mut Cx) -> bool {
        if let Some(run) = &mut self.run {
            if key == Key::Backspace && run.field.text().is_empty() {
                self.clear(cx);
                return true;
            }
            return run.key(key, mods, cx);
        }
        let page = (self.places.list.h / (L.row + L.row_apart)).floor().max(1.0) as isize;
        match key {
            Key::Enter => match self.focus.filter(|_| !mods.ctrl) {
                Some(spot) => self.press(spot, 1, cx),
                None => self.act(if mods.ctrl { Act::Beside } else { Act::Open }, cx),
            },
            Key::Space if self.focus.is_some() => {
                if let Some(spot) = self.focus {
                    self.press(spot, 1, cx);
                }
            }
            Key::Letter('D') if mods.ctrl && !mods.shift && !mods.alt => self.act(Act::Drawer, cx),
            Key::Letter('C') if mods.ctrl && self.field.selected().is_empty() && self.hit().is_some() => {
                self.act(Act::CopyPath, cx)
            }
            Key::Up => self.step(-1, cx),
            Key::Down => self.step(1, cx),
            Key::PageUp => self.step(-page.max(2), cx),
            Key::PageDown => self.step(page.max(2), cx),
            Key::Home if mods.ctrl => self.list.first(0).into_iter().for_each(|index| self.choose(index, cx)),
            Key::End if mods.ctrl => self.list.last().into_iter().for_each(|index| self.choose(index, cx)),
            Key::Tab => self.go_round(mods.shift, cx),
            Key::Escape if self.review.active() => {
                self.review = Default::default();
                self.watch_choice(cx);
                cx.orders.repaint_area(self.places.side);
            }
            Key::Escape if !self.field.text().is_empty() => self.write("", cx),
            // The list of recent things came up below an empty line.
            Key::Escape if self.showing => self.clear(cx),
            _ => return false,
        }
        true
    }

    pub(super) fn edited(&mut self, cx: &mut Cx) {
        if let Some(run) = &mut self.run {
            return run.edited(cx);
        }
        if self.field.text().starts_with('>') {
            return self.run(cx);
        }
        if self.focus.is_some() {
            self.mark(self.over, None, cx);
        }
        if self.field.text() == self.sent {
            // The caret moved, or a letter was finished as it was.
            cx.orders.repaint_area(self.places.line());
            return self.go_on(cx);
        }
        if self.field.text().is_empty() {
            return self.clear(cx);
        }
        self.review = Default::default();
        if !self.showing {
            return self.show(cx);
        }
        if !self.letter {
            self.after = None;
        }
        self.limit = FIRST;
        self.interacting();
        self.ask(cx);
        self.later.line = Some(cx.now + TOGETHER);
        cx.wake_in(TOGETHER);
    }

    pub(super) fn changed(&mut self, what: What, cx: &mut Cx) {
        if self.run.is_some() {
            return;
        }
        match what {
            What::Find => {
                let find = &cx.state.find;
                let new = find.answer.as_ref().filter(|answer| answer.id == find.asked);
                let new = new.filter(|answer| self.answer.as_ref().is_none_or(|known| !Arc::ptr_eq(known, answer)));
                let finished = self.reading && !find.reading;
                let building = find.reading && find.answer.as_deref().is_some_and(Answer::building);
                if self.building != building || self.reading != find.reading {
                    self.building = building;
                    self.reading = find.reading;
                    cx.orders.repaint_area(self.places.line());
                    if self.is_current() && self.list.rows.iter().any(|row| matches!(row, Row::Nothing(..))) {
                        self.make_list(cx);
                        self.show_rows(cx);
                    }
                }
                if let Some(answer) = new.cloned() {
                    self.take(answer, cx);
                }
                if (finished || find.known > self.known || (new.is_none() && find.known != self.known))
                    && self.later.again.is_none()
                {
                    // More files are known by now, so the same question may have a better answer.
                    let time = cx.now + AGAIN;
                    self.later.again = Some(time);
                    cx.orders.wake_at(time);
                }
            }
            What::Files | What::Icons => {
                self.show_rows(cx);
                self.update_side(cx);
            }
            What::Notes if matches!(self.row(), Some(Row::Plan)) => self.update_side(cx),
            What::Windows => {
                let shows = self.list.rows.iter().any(|row| matches!(row, Row::Window { .. } | Row::End(_)));
                if shows || self.sent.is_empty() {
                    let row = self.row().cloned();
                    self.make_list(cx);
                    let same = self.list.rows.iter().position(|known| Some(known) == row.as_ref());
                    self.at = same.or(self.list.first(0)).unwrap_or(0);
                    self.settle_list(cx);
                }
            }
            What::Settings => cx.orders.repaint(),
            _ => {}
        }
    }

    pub(super) fn woke(&mut self, cx: &mut Cx) {
        if let Some(run) = &mut self.run {
            return run.woke(cx);
        }
        let now = cx.now;
        let due = |time: &mut Option<Instant>| time.take_if(|time| *time <= now).is_some();
        if due(&mut self.later.line) {
            cx.orders.repaint_area(self.places.line());
        }
        if due(&mut self.later.preview) {
            self.ask_for_preview(cx);
            if self.is_current()
                && let Some(band) = &mut self.layers
            {
                band.prepare(&self.list, self.at, cx);
            }
        }
        if due(&mut self.later.again) {
            self.known = cx.state.find.known;
            self.ask(cx);
        }
        if due(&mut self.later.sweep) {
            self.show_rows(cx);
        }
        let later = [self.later.line, self.later.preview, self.later.again, self.later.sweep];
        later.into_iter().flatten().for_each(|time| cx.orders.wake_at(time));
    }

    pub(super) fn done(&mut self, result: Box<dyn Any + Send>, cx: &mut Cx) {
        if result.is::<review::Report>() {
            return self.reviewed(*result.downcast().unwrap(), cx);
        }
        if let Some(run) = &mut self.run {
            return run.done(result, cx);
        }
        if let Ok(read) = result.downcast::<icons::Read>() {
            self.icons.take(*read);
            self.show_rows(cx);
            self.update_side(cx);
        }
    }

    pub(super) fn names(&self, view: &View) -> Vec<Named> {
        if let Some(run) = &self.run {
            return run.names();
        }
        let places = self.places;
        let named = |area, name: &str, role| Named { area, name: name.to_owned(), role };
        let mut names = vec![named(self.field.area, words::find_line(), Role::Field(self.field.text().to_owned()))];
        let labels = self.labels();
        for (label, area) in labels.iter().zip(&self.cuts) {
            let name = if words::is_korean() { format!("{label} 빼기") } else { format!("Remove {label}") };
            names.push(named(*area, &name, Role::Button));
        }
        for index in self.list.between(self.scroll, self.scroll + places.list.h) {
            let (top, height) = self.list.span(index);
            let area = Rect::new(places.list.x, places.list.y + top - self.scroll, places.list.w, height).overlap(places.list);
            let face = self.face(index, view);
            let is_entry = self.list.first(index) == Some(index);
            let role = if is_entry { Role::Entry(index == self.at) } else { Role::Text };
            names.push(named(area, format!("{} {}", face.title, face.small).trim_end(), role));
        }
        for ((_, name, _), (_, area)) in self.acts().into_iter().zip(&self.buttons) {
            if matches!(self.row(), Some(Row::Plan)) && view.state.calendars.connected() {
                names.push(named(*area, &format!("{name} · {}", view.state.destination_label()), Role::Button));
            } else {
                names.push(named(*area, name, Role::Button));
            }
        }
        if let Some(about) = self.review.about() {
            names.push(named(places.side, &about, Role::Text));
        }
        for ((_, words, about), area) in Self::tips(view.state.dark).into_iter().zip(&self.tips) {
            names.push(named(*area, &format!("{about} {words}"), Role::Button));
        }
        names
    }

    /// many:5000 repeats the hits, scroll:400 goes to a place in the list.
    pub(super) fn demo(&mut self, step: &str, cx: &mut Cx) -> bool {
        if let Some(run) = &mut self.run {
            return run.demo(step, cx);
        }
        let Some((name, number)) = step.split_once(':') else { return false };
        let Ok(number) = number.parse::<usize>() else { return false };
        match (name, self.answer.as_deref()) {
            ("many", Some(answer)) if !answer.hits.is_empty() => {
                let mut many = answer.clone();
                many.hits = answer.hits.iter().cycle().take(number).cloned().collect();
                many.total = number;
                self.take(Arc::new(many), cx);
            }
            ("scroll", _) => self.scroll_to(number as f32, Motion::new(170, Curve::SETTLE), cx),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests;
