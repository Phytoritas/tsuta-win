//! Reads one line in Korean or English and says what every word was taken for.
//!
//! Nothing here looks at the disk or the clock. The present time, the folders that exist and the
//! commands of the program come from the caller.

use crate::{
    civil::{Date, Moment},
    commands::{Called, Commands},
    keys,
    kind::{Kind, Kinds},
    sum::{self, Sum},
    units::{self, Converted},
    when::{self, Days, Toward},
};
use std::ops::Range;
use trellis_words::Language;

/// A line with the meaning that fits best.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub reading: Reading,
    /// What the words were read as, in the order of the text and without overlap.
    pub parts: Vec<Part>,
    /// Other meanings, for lines that can be taken in more than one way.
    pub also: Vec<Line>,
    /// Commands whose names hold the words of the line.
    pub commands: Vec<Called>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    Empty,
    Files(Files),
    Sum(Sum),
    Units(Converted),
    Day(Counted),
    When(Appointment),
    Note(Note),
    /// The first of the commands is meant.
    Command,
}

/// Files that are looked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Files {
    pub words: Vec<String>,
    pub kinds: Kinds,
    pub kind_word: Option<String>,
    /// First and last day.
    pub time: Option<(Date, Date)>,
    /// How the time was written, when names could hold it as well.
    pub time_word: Option<String>,
    pub folder: Option<String>,
}

/// A day that was asked for, and how far it is from today.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counted {
    pub date: Date,
    pub days: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appointment {
    pub date: Date,
    /// Minutes since midnight. None for the whole day.
    pub begin: Option<u16>,
    /// Minutes after the begin.
    pub length: u16,
    /// Empty when the line names none.
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub text: String,
    /// Whether it is something to do.
    pub task: bool,
}

/// Some words of the line and their meaning. The span counts bytes of the text.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub span: Range<usize>,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    /// First and last day.
    Time(Date, Date),
    Folder(String),
    Name(String),
    Kind(Topic),
    Sum,
    Units,
    Day(Date),
    /// Begin and end in minutes since midnight.
    Clock(u16, Option<u16>),
    /// Minutes.
    Length(u16),
    Title(String),
    Note,
    Command,
}

macro_rules! topics {
    ($($name:ident: [$($kind:ident),+], $korean:literal, $english:literal, [$($word:literal),+ $(,)?];)+) => {
        /// A word for kinds of files.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Topic { $($name),+ }

        impl Topic {
            fn called(word: &str) -> Option<Topic> {
                match word {
                    $($($word)|+ => Some(Topic::$name),)+
                    _ => None,
                }
            }

            pub fn kinds(self) -> Kinds {
                match self { $(Topic::$name => Kinds::of(&[$(Kind::$kind),+])),+ }
            }

            pub fn label(self, language: Language) -> &'static str {
                match (self, language) {
                    $((Topic::$name, Language::Korean) => $korean, (Topic::$name, _) => $english,)+
                }
            }
        }
    };
}

topics! {
    Pictures: [Picture], "사진", "Pictures", [
        "사진", "그림", "이미지", "photo", "photos", "picture", "pictures", "image", "images",
    ];
    Movies: [Movie], "동영상", "Videos", [
        "동영상", "영상", "비디오", "영화", "video", "videos", "movie", "movies",
    ];
    Music: [Music], "음악", "Music", ["음악", "노래", "오디오", "music", "song", "songs", "audio"];
    Documents: [Word, Hangul, Pdf, Text], "문서", "Documents", [
        "문서", "document", "documents", "doc", "docs",
    ];
    WordFiles: [Word], "워드 문서", "Word documents", ["워드", "word"];
    HangulFiles: [Hangul], "한글 문서", "Hangul documents", ["hwp", "hwpx", "아래아한글"];
    Pdfs: [Pdf], "PDF", "PDF", ["pdf", "pdfs", "피디에프"];
    Tables: [Excel, Table], "표", "Spreadsheets", [
        "표", "엑셀", "스프레드시트", "excel", "sheet", "sheets", "spreadsheet", "spreadsheets",
    ];
    Slides: [Slides], "발표", "Slides", [
        "발표", "피피티", "파워포인트", "ppt", "pptx", "slides", "slide", "presentation",
        "presentations", "powerpoint",
    ];
    Code: [Code], "코드", "Code", ["코드", "소스", "code", "script", "scripts"];
    Archives: [Archive], "압축 파일", "Archives", ["압축", "압축파일", "zip", "archive", "archives"];
    Folders: [Folder], "폴더", "Folders", ["폴더", "folder", "folders", "directory"];
    Apps: [App, Program], "프로그램", "Programs", [
        "프로그램", "앱", "어플", "app", "apps", "program", "programs",
    ];
    Fonts: [Font], "글꼴", "Fonts", ["글꼴", "폰트", "font", "fonts"];
}

/// Which words a line may give a meaning beyond a name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Plain {
    #[default]
    Nothing,
    Folders,
    FoldersAndKinds,
    Everything,
}

/// What a line is read with.
pub struct Reader<'a> {
    pub now: Moment,
    /// Gives the name of the folder that a word calls.
    pub folder: &'a dyn Fn(&str) -> Option<String>,
    pub commands: &'a Commands,
}

struct Token<'a> {
    raw: &'a str,
    span: Range<usize>,
    text: String,
    /// The same keys in the other keyboard layout, when that makes whole syllables.
    other: Option<String>,
    quoted: bool,
}

/// Longest run of words that can mean one thing together.
const TOGETHER: usize = 4;

fn split(text: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let Some(first) = rest.chars().next() else {
            break;
        };
        if first.is_whitespace() {
            at += first.len_utf8();
            continue;
        }
        let quoted = first == '"' && rest[1..].contains('"');
        let (begin, end, next) = if quoted {
            let end = at + 1 + rest[1..].find('"').unwrap_or(0);
            (at + 1, end, end + 1)
        } else {
            let end = rest
                .find(char::is_whitespace)
                .map_or(text.len(), |length| at + length);
            (at, end, end)
        };
        let raw = &text[begin..end];
        if !raw.trim().is_empty() {
            let whole =
                |text: &String| !text.is_ascii() && !text.chars().any(|c| matches!(c, 'ㄱ'..='ㅣ'));
            tokens.push(Token {
                raw,
                span: at..next,
                text: raw.to_lowercase(),
                other: keys::other_layout(raw).filter(whole).or_else(|| latin(raw)),
                quoted,
            });
        }
        at = next;
    }
    tokens
}

/// English typed in the Korean layout leaves loose letters behind.
fn latin(raw: &str) -> Option<String> {
    let loose = raw.chars().any(|letter| matches!(letter, 'ㄱ'..='ㅣ'));
    loose.then(|| keys::other_layout(raw)).flatten()
}

/// The first reading that a run of words allows, the longest run first.
fn longest<T>(tokens: &[Token], at: usize, read: impl Fn(&str) -> Option<T>) -> Option<(T, usize)> {
    let most = tokens[at..]
        .iter()
        .take(TOGETHER)
        .take_while(|token| !token.quoted)
        .count();
    for length in (1..=most).rev() {
        let run = &tokens[at..at + length];
        let joined: String = run.iter().map(|token| &token.text[..]).collect();
        let found = read(&joined).or_else(|| {
            run.iter().any(|token| token.other.is_some()).then(|| {
                let other = run
                    .iter()
                    .map(|token| token.other.as_ref().unwrap_or(&token.text));
                read(&other.map(String::as_str).collect::<String>())
            })?
        });
        if let Some(found) = found {
            return Some((found, length));
        }
    }
    None
}

fn span(tokens: &[Token], at: usize, length: usize) -> Range<usize> {
    tokens[at].span.start..tokens[at + length - 1].span.end
}

impl Line {
    fn new(reading: Reading, parts: Vec<Part>) -> Line {
        Line {
            reading,
            parts,
            also: Vec::new(),
            commands: Vec::new(),
        }
    }

    /// The files this line looks for, also when that is not its first meaning.
    pub fn files(&self) -> Option<&Files> {
        match &self.reading {
            Reading::Files(files) => Some(files),
            _ => self.also.iter().find_map(Line::files),
        }
    }

    /// The text without one of its parts.
    pub fn without(&self, text: &str, part: usize) -> String {
        let Some(part) = self.parts.get(part) else {
            return text.to_owned();
        };
        let before = text.get(..part.span.start).unwrap_or(text);
        let after = text.get(part.span.end..).unwrap_or("");
        format!("{before} {after}")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl Reader<'_> {
    pub fn read(&self, text: &str) -> Line {
        if let Some(phrase) = crate::inside::phrase(text) {
            return crate::inside::meaning(phrase);
        }
        self.read_as(text, Plain::Nothing)
    }

    pub(crate) fn read_as(&self, text: &str, plain: Plain) -> Line {
        let tokens = split(text);
        let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
            return Line::new(Reading::Empty, Vec::new());
        };
        let all = first.span.start..last.span.end;
        let whole = |what| {
            vec![Part {
                span: all.clone(),
                what,
            }]
        };
        let names = || self.files(&tokens, Plain::Everything);
        let commands = self.commands.find(text);
        let sure = commands.first().is_some_and(|called| called.sure);

        let mut line = if let Some(line) = note(text, &tokens) {
            line.or(names())
        } else if let Some(sum) = sum::read(text) {
            Line::new(Reading::Sum(sum), whole(What::Sum)).or(names())
        } else if let Some(converted) = units::read(text) {
            Line::new(Reading::Units(converted), whole(What::Units)).or(names())
        } else if let Some(date) = self.asked_day(&tokens) {
            let days = date.days() - self.now.date.days();
            Line::new(Reading::Day(Counted { date, days }), whole(What::Day(date))).or(names())
        } else if sure {
            Line::new(Reading::Command, whole(What::Command)).or(self.files(&tokens, plain))
        } else {
            let files = self.files(&tokens, plain);
            match self.plan(&tokens) {
                Some((plan, true)) => plan.or(names()),
                Some((plan, false)) => files.or(plan),
                None => files,
            }
        };
        line.commands = commands;
        line
    }

    /// The day in "1월 1일까지 며칠", "9월 1일부터 며칠 지났어" or "how many days until jan 1".
    fn asked_day(&self, tokens: &[Token]) -> Option<Date> {
        let today = self.now.date;
        let ends = |end: &str| tokens.iter().any(|token| token.text.ends_with(end));
        let over = tokens
            .iter()
            .any(|token| token.text == "since" || token.text.starts_with("지났"));
        let toward = if over || ends("부터") && !ends("까지") {
            Toward::Past
        } else {
            Toward::Future
        };
        let day = |text: &str| {
            let text = ["까지", "부터"]
                .iter()
                .find_map(|end| text.strip_suffix(end))
                .unwrap_or(text);
            let known = match text {
                "크리스마스" | "성탄절" | "christmas" => "12월25일",
                "새해" | "newyear" => "1월1일",
                text => text,
            };
            when::days(known, today, toward).map(|days| days.exact.unwrap_or(days.from))
        };
        (0..tokens.len()).find_map(|at| {
            let (date, length) = longest(tokens, at, day)?;
            let others: Vec<&Token> = tokens[..at].iter().chain(&tokens[at + length..]).collect();
            asks_for_days(&others).then_some(date)
        })
    }

    /// Reads a day, an hour and a title. Tells as well whether nothing else is likely.
    fn plan(&self, tokens: &[Token]) -> Option<(Line, bool)> {
        let today = self.now.date;
        let mut parts = Vec::new();
        let mut used = vec![false; tokens.len()];
        let mut mark = |parts: &mut Vec<Part>, at: usize, length: usize, what: What| {
            used[at..at + length].fill(true);
            parts.push(Part {
                span: span(tokens, at, length),
                what,
            });
        };

        let mut begin = None;
        let mut until = None;
        let mut moved = None;
        let mut guessed = false;
        for at in 0..tokens.len() {
            if let Some((moment, length)) =
                longest(tokens, at, |text| when::from_now(text, self.now))
            {
                begin = Some(moment.minute);
                moved = Some(moment.date);
                mark(&mut parts, at, length, What::Clock(moment.minute, None));
                break;
            }
            if let Some(((from, to), length)) = longest(tokens, at, clock_range) {
                begin = Some(from.minute);
                until = to;
                guessed = from.guessed;
                mark(&mut parts, at, length, What::Clock(from.minute, to));
                break;
            }
        }

        let free = |at: usize, length: usize, parts: &[Part]| {
            let span = span(tokens, at, length);
            parts
                .iter()
                .all(|part| part.span.end <= span.start || part.span.start >= span.end)
        };
        let mut day: Option<Days> = None;
        for at in 0..tokens.len() {
            let ahead = |text: &str| {
                when::days(text, today, Toward::Future).filter(|days| days.exact.is_some())
            };
            if let Some((days, length)) = longest(tokens, at, ahead)
                && free(at, length, &parts)
            {
                mark(
                    &mut parts,
                    at,
                    length,
                    What::Day(days.exact.unwrap_or(days.from)),
                );
                day = Some(days);
                break;
            }
        }
        let date = moved.or(day.and_then(|day| day.exact));
        if begin.is_none() && date.is_none() || date.is_some_and(|date| date < today) {
            // "3일 전" alone is a question about the calendar.
            let (date, day) = (date?, day?);
            let alone = parts.len() == 1 && parts[0].span == span(tokens, 0, tokens.len());
            return (alone && begin.is_none() && is_count(tokens)).then(|| {
                let days = date.days() - today.days();
                debug_assert!(day.exact == Some(date));
                (Line::new(Reading::Day(Counted { date, days }), parts), true)
            });
        }

        let mut minutes = until
            .zip(begin)
            .map(|(until, begin)| (until + 1440 - begin) % 1440);
        if begin.is_some() && minutes.is_none() {
            for at in 0..tokens.len() {
                if let Some((length, taken)) = longest(tokens, at, when::length)
                    && free(at, taken, &parts)
                {
                    mark(&mut parts, at, taken, What::Length(length));
                    minutes = Some(length);
                    break;
                }
            }
        }

        const LINKS: [&str; 11] = [
            "at", "on", "from", "until", "for", "by", "부터", "까지", "동안", "~", "-",
        ];
        let mut rest = Vec::new();
        for (at, token) in tokens.iter().enumerate() {
            if !used[at] && !LINKS.contains(&&token.text[..]) {
                rest.push(at);
            }
        }
        let title: Vec<&str> = rest.iter().map(|&at| tokens[at].raw).collect();
        for run in rest.chunk_by(|a, b| a + 1 == *b) {
            let text: Vec<&str> = run.iter().map(|&at| tokens[at].raw).collect();
            parts.push(Part {
                span: span(tokens, run[0], run.len()),
                what: What::Title(text.join(" ")),
            });
        }
        parts.sort_by_key(|part| part.span.start);
        let title = title.join(" ");

        let Some(minute) = begin else {
            let (date, day) = (date?, day?);
            if title.is_empty() {
                let days = date.days() - today.days();
                let line = Line::new(Reading::Day(Counted { date, days }), parts);
                // The files of today are asked for more often than its date.
                return (days > 0).then_some((line, !day.calendar));
            }
            let plan = Appointment {
                date,
                begin: None,
                length: 1440,
                title,
            };
            let sure = !day.calendar && date > today;
            return Some((Line::new(Reading::When(plan), parts), sure));
        };
        let date = date.unwrap_or_else(|| {
            // An hour that is over means the one of tomorrow.
            let over = minute <= self.now.minute;
            today.plus(i64::from(over))
        });
        let bare = guessed && title.is_empty() && parts.len() == 1 && tokens.len() == 1;
        let plan = Appointment {
            date,
            begin: Some(minute),
            length: minutes.unwrap_or(60),
            title,
        };
        Some((
            Line::new(Reading::When(plan), parts),
            !bare || tokens[0].text.contains('시'),
        ))
    }

    fn files(&self, tokens: &[Token], plain: Plain) -> Line {
        let mut files = Files::default();
        let mut parts = Vec::new();
        let mut names: Vec<usize> = Vec::new();
        let mut at = 0;
        while at < tokens.len() {
            let token = &tokens[at];
            if plain < Plain::Everything
                && !token.quoted
                && let Some((days, length)) = self.past(tokens, at)
            {
                let (from, to) = files.time.map_or((days.from, days.to), |(from, to)| {
                    // "올해 3월" is the month within the year.
                    (from.max(days.from), to.min(days.to))
                });
                files.time = Some((from, to));
                if days.calendar {
                    let words = &tokens[at..at + length];
                    files.time_word = Some(
                        words
                            .iter()
                            .map(|token| token.raw)
                            .collect::<Vec<_>>()
                            .join(" "),
                    );
                }
                parts.push(Part {
                    span: span(tokens, at, length),
                    what: What::Time(days.from, days.to),
                });
                at += length;
                continue;
            }
            if plain < Plain::FoldersAndKinds
                && !token.quoted
                && let Some(topic) = topic(token)
            {
                files.kinds = files.kinds.union(topic.kinds());
                files.kind_word = Some(
                    token
                        .other
                        .clone()
                        .filter(|_| Topic::called(&token.text).is_none())
                        .unwrap_or_else(|| token.raw.to_owned()),
                );
                let more = tokens.get(at + 1).is_some_and(|next| is_filler(&next.text));
                let length = 1 + usize::from(more);
                parts.push(Part {
                    span: span(tokens, at, length),
                    what: What::Kind(topic),
                });
                at += length;
                continue;
            }
            names.push(at);
            at += 1;
        }
        // "파일" says nothing where something else does.
        if plain < Plain::Everything && names.len() + parts.len() > 1 {
            names.retain(|&at| !is_filler(&tokens[at].text) || tokens[at].quoted);
        }
        let narrowed = files.time.is_some() || !files.kinds.is_empty();
        for at in names {
            let token = &tokens[at];
            let folder =
                (narrowed && plain < Plain::Folders && files.folder.is_none() && !token.quoted)
                    .then(|| {
                        (self.folder)(token.raw).or_else(|| (self.folder)(token.other.as_deref()?))
                    })
                    .flatten();
            let what = match folder {
                Some(folder) => {
                    files.folder = Some(folder.clone());
                    What::Folder(folder)
                }
                None => {
                    files.words.push(token.raw.to_owned());
                    What::Name(token.raw.to_owned())
                }
            };
            parts.push(Part {
                span: token.span.clone(),
                what,
            });
        }
        parts.sort_by_key(|part| part.span.start);
        Line::new(Reading::Files(files), parts)
    }

    /// Days in the past or a range of them.
    fn past(&self, tokens: &[Token], at: usize) -> Option<(Days, usize)> {
        let today = self.now.date;
        let day =
            |text: &str| when::days(text, today, Toward::Past).filter(|days| days.from <= today);
        // The end of a range may leave out the month.
        let end_day = |from: Days, text: &str| {
            let text = text.strip_suffix("까지").unwrap_or(text);
            day(text).or_else(|| {
                let number = text.strip_suffix('일').unwrap_or(text).parse().ok()?;
                let date = Date::new(from.from.year, from.from.month, number)?;
                Some(Days {
                    from: date,
                    to: date,
                    exact: Some(date),
                    calendar: false,
                })
            })
        };
        let join = |from: Days, to: Days| {
            (from.from <= to.to).then_some(Days {
                from: from.from,
                to: to.to,
                exact: None,
                calendar: false,
            })
        };
        let in_one = |text: &str| {
            let (from, to) = text.split_once('~')?;
            let from = day(from)?;
            join(from, end_day(from, to)?)
        };
        if let Some(found) = longest(tokens, at, in_one) {
            return Some(found);
        }
        let skip = usize::from(tokens[at].text == "from");
        if at + skip < tokens.len()
            && let Some((from, taken)) =
                longest(tokens, at + skip, |text| match text.strip_suffix("부터") {
                    Some(text) => day(text),
                    None if skip == 1 => day(text),
                    None => None,
                })
        {
            let mut next = at + skip + taken;
            if tokens
                .get(next)
                .is_some_and(|token| matches!(&token.text[..], "to" | "until" | "~" | "-"))
            {
                next += 1;
            }
            if next < tokens.len()
                && let Some((to, taken)) = longest(tokens, next, |text| end_day(from, text))
                && let Some(both) = join(from, to)
            {
                return Some((both, next + taken - at));
            }
            let open = Days {
                from: from.from,
                to: today,
                exact: None,
                calendar: false,
            };
            return Some((open, skip + taken));
        }
        let until = |text: &str| {
            let to = day(text.strip_suffix("까지")?)?;
            Some(Days {
                from: Date {
                    year: 1970,
                    month: 1,
                    day: 1,
                },
                to: to.to,
                exact: None,
                calendar: false,
            })
        };
        longest(tokens, at, until).or_else(|| longest(tokens, at, day))
    }
}

impl Line {
    fn or(mut self, other: Line) -> Line {
        self.also.push(other);
        self
    }
}

fn topic(token: &Token) -> Option<Topic> {
    let called = |text: &str| {
        Topic::called(text).or_else(|| {
            ["들", "만", "은", "는", "을", "를", "파일"]
                .iter()
                .find_map(|end| Topic::called(text.strip_suffix(end)?))
        })
    };
    called(&token.text).or_else(|| called(token.other.as_deref()?))
}

fn is_filler(text: &str) -> bool {
    matches!(text, "파일" | "파일들" | "file" | "files")
}

/// Whether words ask how many days there are, and nothing else.
fn asks_for_days(tokens: &[&Token]) -> bool {
    const ASKING: [&str; 6] = ["며칠", "몇일", "몇", "남은", "디데이", "d-day"];
    const BESIDE: [&str; 11] = [
        "남았",
        "남아",
        "남지",
        "지났",
        "일이",
        "일남",
        "얼마나",
        "날",
        "더",
        "오늘부터",
        "지금부터",
    ];
    const ENGLISH: [&str; 16] = [
        "how",
        "many",
        "until",
        "till",
        "to",
        "left",
        "since",
        "is",
        "it",
        "are",
        "there",
        "from",
        "now",
        "more",
        "remaining",
        "the",
    ];
    let mut asked = false;
    let fits = tokens.iter().all(|token| {
        let fits = |text: &str| {
            let text = text.trim_end_matches(['?', '!', '.']);
            let asks = ASKING.iter().any(|word| text.starts_with(word)) || text == "days";
            (
                asks,
                asks || text == "일"
                    || BESIDE.iter().any(|word| text.starts_with(word))
                    || ENGLISH.contains(&text),
            )
        };
        let (asks, fits) = match (fits(&token.text), &token.other) {
            ((_, false), Some(other)) => fits(other),
            (found, _) => found,
        };
        asked |= asks;
        fits && !token.quoted
    });
    asked && fits
}

/// Whether a line counts days, as in "3일 전", and does not name one, as in "어제".
fn is_count(tokens: &[Token]) -> bool {
    tokens.iter().any(|token| {
        let text = token.other.as_ref().unwrap_or(&token.text);
        ["전", "ago"]
            .iter()
            .any(|end| text.ends_with(end) && !matches!(&text[..], "오전" | "이전"))
    })
}

/// "3시", "3시~5시", "3시부터 5시까지" or "3-5pm".
fn clock_range(text: &str) -> Option<(when::Clock, Option<u16>)> {
    if let Some(clock) = when::clock(text) {
        return Some((clock, None));
    }
    for link in ["부터", "~", "-", "to", "에서"] {
        let Some((from, to)) = text.split_once(link) else {
            continue;
        };
        let Some(end) = when::clock(to) else { continue };
        let begin = when::clock(from).or_else(|| {
            // "3-5pm" and "3~5시" name the hour once.
            ["시", "pm", "am"]
                .iter()
                .filter(|unit| to.contains(**unit))
                .find_map(|unit| when::clock(&format!("{from}{unit}")))
        });
        let Some(mut begin) = begin else { continue };
        let mut until = end.minute;
        // "11-1pm" begins in the morning and "오후 3시부터 5시" ends in the afternoon.
        if until <= begin.minute
            && begin.minute >= 720
            && !to.contains("시")
            && begin.minute - 720 < until
        {
            begin.minute -= 720;
        } else if until <= begin.minute && end.guessed && until < 720 {
            until += 720;
        }
        return Some((begin, Some(until)));
    }
    None
}

fn note(text: &str, tokens: &[Token]) -> Option<Line> {
    const HEADS: [(&str, bool); 6] = [
        ("메모", false),
        ("노트", false),
        ("note", false),
        ("할일", true),
        ("todo", true),
        ("to-do", true),
    ];
    let ((head, task), taken) = longest(tokens, 0, |joined| {
        let bare = joined.trim_end_matches(':');
        HEADS
            .into_iter()
            .find(|&(head, _)| head == bare)
            .or_else(|| {
                // "메모:우유" has no space behind the mark.
                let (head, _) = joined.split_once(':')?;
                HEADS.into_iter().find(|&(known, _)| known == head)
            })
    })?;
    debug_assert!(!head.is_empty());
    let head = span(tokens, 0, taken);
    let begin = match text[head.clone()].find(':') {
        Some(mark) => head.start + mark + 1,
        None => head.end,
    };
    let rest = text[begin..].trim();
    (!rest.is_empty()).then(|| {
        let parts = vec![Part {
            span: head.start..text.trim_end().len(),
            what: What::Note,
        }];
        Line::new(
            Reading::Note(Note {
                text: rest.to_owned(),
                task,
            }),
            parts,
        )
    })
}

impl Part {
    /// The words of its chip.
    pub fn label(&self, language: Language) -> String {
        let korean = language == Language::Korean;
        match &self.what {
            &What::Time(from, to) => range_label(from, to, korean),
            What::Folder(name) if korean => format!("{name} 폴더"),
            What::Folder(name) => format!("Folder {name}"),
            What::Name(name) if korean => format!("이름에 {name}"),
            What::Name(name) => format!("Name has {name}"),
            What::Kind(topic) => topic.label(language).to_owned(),
            What::Sum if korean => "계산".to_owned(),
            What::Sum => "Sum".to_owned(),
            What::Units if korean => "단위 바꾸기".to_owned(),
            What::Units => "Units".to_owned(),
            &What::Day(date) => day_label(date, korean),
            &What::Clock(from, None) => clock_label(from, korean),
            &What::Clock(from, Some(to)) if korean => {
                format!(
                    "{}부터 {}까지",
                    clock_label(from, true),
                    clock_label(to, true)
                )
            }
            &What::Clock(from, Some(to)) => {
                format!("{} to {}", clock_label(from, false), clock_label(to, false))
            }
            &What::Length(minutes) => length_label(minutes, korean),
            What::Title(title) if korean => format!("제목 {title}"),
            What::Title(title) => format!("Title {title}"),
            What::Note if korean => "메모".to_owned(),
            What::Note => "Note".to_owned(),
            What::Command if korean => "명령".to_owned(),
            What::Command => "Command".to_owned(),
        }
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn day_label(date: Date, korean: bool) -> String {
    const KOREAN: [&str; 7] = ["월", "화", "수", "목", "금", "토", "일"];
    const ENGLISH: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let weekday = usize::from(date.weekday());
    if korean {
        format!("{}월 {}일 {}요일", date.month, date.day, KOREAN[weekday])
    } else {
        format!(
            "{}, {} {}",
            ENGLISH[weekday],
            MONTHS[usize::from(date.month) - 1],
            date.day
        )
    }
}

fn range_label(from: Date, to: Date, korean: bool) -> String {
    if from == to {
        return day_label(from, korean);
    }
    let month = MONTHS[usize::from(from.month) - 1];
    let end = MONTHS[usize::from(to.month) - 1];
    if from.month == 1 && from.day == 1 && to.month == 12 && to.day == 31 && from.year == to.year {
        return if korean {
            format!("{}년", from.year)
        } else {
            from.year.to_string()
        };
    }
    if from.year == 1970 {
        return if korean {
            format!("{}월 {}일까지", to.month, to.day)
        } else {
            format!("Until {end} {}", to.day)
        };
    }
    let years = from.year != to.year;
    match (korean, (from.year, from.month) == (to.year, to.month)) {
        (true, true) => format!("{}월 {}일부터 {}일까지", from.month, from.day, to.day),
        (true, false) if years => format!(
            "{}년 {}월 {}일부터 {}년 {}월 {}일까지",
            from.year, from.month, from.day, to.year, to.month, to.day
        ),
        (true, false) => {
            format!(
                "{}월 {}일부터 {}월 {}일까지",
                from.month, from.day, to.month, to.day
            )
        }
        (false, true) => format!("{month} {} to {}", from.day, to.day),
        (false, false) if years => {
            format!(
                "{month} {}, {} to {end} {}, {}",
                from.day, from.year, to.day, to.year
            )
        }
        (false, false) => format!("{month} {} to {end} {}", from.day, to.day),
    }
}

fn clock_label(minute: u16, korean: bool) -> String {
    let (hour, minute) = (minute / 60 % 24, minute % 60);
    let shown = if hour % 12 == 0 { 12 } else { hour % 12 };
    match (korean, hour < 12) {
        (true, true) => format!("오전 {shown}:{minute:02}"),
        (true, false) => format!("오후 {shown}:{minute:02}"),
        (false, true) => format!("{shown}:{minute:02} AM"),
        (false, false) => format!("{shown}:{minute:02} PM"),
    }
}

fn length_label(minutes: u16, korean: bool) -> String {
    let (hours, minutes) = (minutes / 60, minutes % 60);
    match (hours, minutes, korean) {
        (0, _, true) => format!("{minutes}분"),
        (_, 0, true) => format!("{hours}시간"),
        (_, _, true) => format!("{hours}시간 {minutes}분"),
        (0, _, false) => format!("{minutes} min"),
        (_, 0, false) => format!("{hours} h"),
        (_, _, false) => format!("{hours} h {minutes} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thursday, 2026-12-24, 18:24.
    fn read(text: &str) -> Line {
        let mut commands = Commands::default();
        commands.add(1, &["밝은 테마로 바꾸기", "Light theme"]);
        commands.add(2, &["어두운 테마로 바꾸기", "Dark theme"]);
        let folder = |word: &str| {
            ["온실", "관찰 기록", "토마토 안내서"]
                .into_iter()
                .find(|name| *name == word || name.split(' ').next() == Some(word))
                .map(str::to_owned)
        };
        let now = Moment {
            date: Date {
                year: 2026,
                month: 12,
                day: 24,
            },
            minute: 18 * 60 + 24,
        };
        let line = Reader {
            now,
            folder: &folder,
            commands: &commands,
        }
        .read(text);
        check_parts(text, &line);
        line
    }

    fn check_parts(text: &str, line: &Line) {
        let mut end = 0;
        for part in &line.parts {
            assert!(
                part.span.start >= end && part.span.end > part.span.start,
                "{text}: {line:?}"
            );
            assert!(text.get(part.span.clone()).is_some(), "{text}: {line:?}");
            assert!(
                !part.label(Language::Korean).is_empty()
                    && !part.label(Language::English).is_empty()
            );
            end = part.span.end;
        }
        line.also.iter().for_each(|line| check_parts(text, line));
    }

    /// Every part as its text and its chip.
    fn chips(text: &str) -> Vec<String> {
        let line = read(text);
        line.parts
            .iter()
            .map(|part| {
                format!(
                    "{}={}",
                    &text[part.span.clone()],
                    part.label(Language::Korean)
                )
            })
            .collect()
    }

    fn files(text: &str) -> Files {
        read(text).files().cloned().unwrap_or_default()
    }

    #[test]
    fn the_line_of_the_picture() {
        assert_eq!(
            chips("지난주 온실 사진"),
            [
                "지난주=12월 14일부터 20일까지",
                "온실=온실 폴더",
                "사진=사진"
            ]
        );
        let line = read("지난주 온실 사진");
        assert_eq!(line.without("지난주 온실 사진", 1), "지난주 사진");
        let labels = |text| {
            read(text)
                .parts
                .iter()
                .map(|part| part.label(Language::English))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels("last week 온실 photos"),
            ["Dec 14 to 20", "Folder 온실", "Pictures"]
        );
    }

    #[test]
    fn files_by_time_folder_kind_and_name() {
        assert_eq!(
            chips("지난 주 사진"),
            ["지난 주=12월 14일부터 20일까지", "사진=사진"]
        );
        assert_eq!(
            chips("온실 보고서"),
            ["온실=이름에 온실", "보고서=이름에 보고서"]
        );
        assert_eq!(
            chips("어제 엑셀 파일"),
            ["어제=12월 23일 수요일", "엑셀 파일=표"]
        );
        assert_eq!(chips("관찰 표"), ["관찰=관찰 기록 폴더", "표=표"]);
        assert_eq!(
            chips("12월 14일부터 20일까지 사진"),
            ["12월 14일부터 20일까지=12월 14일부터 20일까지", "사진=사진"]
        );
        assert_eq!(
            chips("12/1~12/5 문서"),
            ["12/1~12/5=12월 1일부터 5일까지", "문서=문서"]
        );
        assert_eq!(
            chips("from dec 1 to dec 5 pdf"),
            ["from dec 1 to dec 5=12월 1일부터 5일까지", "pdf=PDF"]
        );
        assert_eq!(
            chips("월요일부터 사진"),
            ["월요일부터=12월 21일부터 24일까지", "사진=사진"]
        );
        assert_eq!(
            chips("wlskswn 온실 tkwls"),
            chips_as(&["wlskswn", "온실", "tkwls"], "지난주 온실 사진")
        );
        assert_eq!(
            chips("\"지난주\" 사진"),
            ["\"지난주\"=이름에 지난주", "사진=사진"]
        );
        assert_eq!(files("3월 보고서").time_word.as_deref(), Some("3월"));
        assert_eq!(files("지난주 보고서").time_word, None);
        assert_eq!(
            files("작년 사진 영상").kinds,
            Kinds::of(&[Kind::Picture, Kind::Movie])
        );
        assert_eq!(files("excel").kind_word.as_deref(), Some("excel"));
        assert_eq!(files("파일").words, ["파일"]);
        assert_eq!(read("  "), Line::new(Reading::Empty, Vec::new()));
    }

    fn chips_as(words: &[&str], like: &str) -> Vec<String> {
        chips(like)
            .iter()
            .zip(words)
            .map(|(chip, word)| format!("{word}={}", chip.split_once('=').map_or("", |two| two.1)))
            .collect()
    }

    #[test]
    fn appointments_have_a_day_an_hour_and_a_title() {
        let plan = |text: &str| match read(text).reading {
            Reading::When(plan) => {
                let hour = plan.begin.map_or("all day".to_owned(), |m| {
                    format!("{}:{:02}", m / 60, m % 60)
                });
                format!(
                    "{}-{} {hour} {} {}",
                    plan.date.month, plan.date.day, plan.length, plan.title
                )
            }
            other => format!("{other:?}"),
        };
        for (text, expected) in [
            ("내일 3시 회의", "12-25 15:00 60 회의"),
            ("내일 오전 9시 회의", "12-25 9:00 60 회의"),
            (
                "다음 주 월요일 오후 2시 반 온실 점검",
                "12-28 14:30 60 온실 점검",
            ),
            ("금요일 3시부터 5시까지 세미나", "12-25 15:00 120 세미나"),
            ("모레 10시~12시 발표 연습", "12-26 10:00 120 발표 연습"),
            ("내일 3시 회의 2시간", "12-25 15:00 120 회의"),
            ("3시 회의", "12-25 15:00 60 회의"),
            ("밤 9시 전화", "12-24 21:00 60 전화"),
            ("28일 회의 2시", "12-28 14:00 60 회의"),
            ("12월 28일 14:00 세미나", "12-28 14:00 60 세미나"),
            ("tomorrow 3pm meeting", "12-25 15:00 60 meeting"),
            ("meeting on friday at 10:30", "12-25 10:30 60 meeting"),
            ("lunch 12-1pm", "12-25 12:00 60 lunch"),
            ("2시간 뒤 알림", "12-24 20:24 60 알림"),
            ("내일 회의", "12-25 all day 1440 회의"),
            ("내일 3시", "12-25 15:00 60 "),
            ("sodlf 3시 회의", "12-25 15:00 60 회의"),
        ] {
            assert_eq!(plan(text), expected, "{text}");
        }
        assert_eq!(
            chips("내일 3시 회의"),
            ["내일=12월 25일 금요일", "3시=오후 3:00", "회의=제목 회의"]
        );
        let line = read("12월 28일 세미나");
        assert!(
            matches!(line.reading, Reading::Files(_))
                && matches!(line.also[0].reading, Reading::When(_))
        );
        assert!(matches!(read("어제 3시 사진").reading, Reading::Files(_)));
    }

    #[test]
    fn days_are_counted() {
        let days = |text: &str| match read(text).reading {
            Reading::Day(counted) => Some((counted.date.month, counted.date.day, counted.days)),
            _ => None,
        };
        assert_eq!(days("3일 뒤"), Some((12, 27, 3)));
        assert_eq!(days("100일 전"), Some((9, 15, -100)));
        assert_eq!(days("2주 뒤"), Some((1, 7, 14)));
        assert_eq!(days("다음 주 월요일"), Some((12, 28, 4)));
        assert_eq!(days("어제"), None);
        assert_eq!(days("3일 전 사진"), None);
        for text in [
            "1월 1일까지 며칠",
            "1월 1일까지 며칠 남았어?",
            "1월 1일 며칠 남았지",
            "1/1까지 몇 일",
            "새해까지 며칠",
        ] {
            assert_eq!(days(text), Some((1, 1, 8)), "{text}");
        }
        for text in [
            "how many days until jan 1",
            "days to january 1",
            "1월 1일까지 남은 날",
        ] {
            assert_eq!(days(text), Some((1, 1, 8)), "{text}");
        }
        assert_eq!(days("금요일까지 며칠"), Some((12, 25, 1)));
        assert_eq!(days("크리스마스까지 며칠"), Some((12, 25, 1)));
        assert_eq!(days("오늘까지 며칠"), Some((12, 24, 0)));
        assert_eq!(days("9월 1일부터 며칠"), Some((9, 1, -114)));
        assert_eq!(days("9월 1일부터 며칠 지났어"), Some((9, 1, -114)));
        assert_eq!(
            chips("1월 1일까지 며칠"),
            ["1월 1일까지 며칠=1월 1일 금요일"]
        );
        for text in [
            "며칠",
            "며칠 전 사진",
            "1월 1일까지 사진",
            "1월 1일까지",
            "days",
            "how many days",
        ] {
            assert_eq!(days(text), None, "{text}");
        }
    }

    #[test]
    fn sums_units_notes_and_commands() {
        assert!(matches!(read("3840 / 2.4").reading, Reading::Sum(_)));
        assert!(matches!(read("25평").reading, Reading::Units(_)));
        assert_eq!(
            read("메모 우유 사기").reading,
            Reading::Note(Note {
                text: "우유 사기".into(),
                task: false
            })
        );
        assert_eq!(
            read("할 일: 표지 인쇄").reading,
            Reading::Note(Note {
                text: "표지 인쇄".into(),
                task: true
            })
        );
        assert_eq!(
            read("note:buy milk").reading,
            Reading::Note(Note {
                text: "buy milk".into(),
                task: false
            })
        );
        assert!(matches!(read("메모").reading, Reading::Files(_)));
        let line = read("어두운 테마로");
        assert_eq!((line.reading, line.commands[0].id), (Reading::Command, 2));
        assert!(matches!(read("테마").reading, Reading::Files(_)));
        assert_eq!(read("테마").commands.len(), 2);
    }

    #[test]
    fn no_line_breaks_the_reader() {
        let pieces = [
            "지난", "주", "3", "시", "일", "전", "~", "-", "부터", "까지", " ", " ", "\"", "사진",
            "메모", ":", "온실", "to", "from", "pm", "ㅇㅅ", "🌱", "％", "만", ".", "/", "12",
            "월", "2026", "내일", "(", "é", "\u{3000}",
        ];
        let mut random = crate::testing::Random::new(7);
        for _ in 0..20_000 {
            let text: String = (0..random.below(9))
                .map(|_| pieces[random.below(pieces.len())])
                .collect();
            read(&text);
        }
    }
}
