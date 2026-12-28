//! The sheet keeps its field, rail and keyboard focus. Only the answers under the line change.
mod input;
mod paint;

use super::*;
use crate::session::Action;
use std::io;
use std::sync::Weak;
use tsuta_shell::run::{self, Change, Completion, History};

const PAUSE: Duration = Duration::from_millis(120);
const PITCH: f32 = L.row + L.row_apart;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Recent,
    Folder,
    File,
}

#[derive(Clone, PartialEq, Eq)]
struct Row {
    line: String,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Spot {
    Open,
    Row(usize),
    Remove(usize),
}

#[derive(Default, PartialEq, Eq)]
enum Note {
    #[default]
    None,
    Opening,
    Failed,
    Trial,
    History,
}

struct Answer {
    session: Weak<()>,
    what: What,
}

enum What {
    History(io::Result<History>),
    Paths(u64, Vec<Completion>),
    Opened(u64, Option<Action>, Option<io::Result<History>>),
}

// Never discard arguments, an explicit path or a request for elevation.
// A catalog match is an action, not text to be executed as a command.
fn control_panel(line: &str, admin: bool) -> Option<Action> {
    if admin {
        return None;
    }
    let line = line.trim();
    if let Some(uri) = tsuta_takeover::settings::page(line) {
        return crate::screens::settings::action_for_uri(uri);
    }
    let program = line.split_ascii_whitespace().next()?;
    if line.eq_ignore_ascii_case("uac")
        || line.eq_ignore_ascii_case("UserAccountControlSettings")
        || line.eq_ignore_ascii_case("UserAccountControlSettings.exe")
    {
        return Some(Action::Tool("UserAccountControlSettings.exe"));
    }
    let control = program.eq_ignore_ascii_case("control") || program.eq_ignore_ascii_case("control.exe");
    let words = line.split_ascii_whitespace().collect::<Vec<_>>();
    let applet = match words.as_slice() {
        [item] | [_, item] if (control || words.len() == 1) && item.to_ascii_lowercase().ends_with(".cpl") => Some(*item),
        [_, flag, item] if control && flag.eq_ignore_ascii_case("/name") => Some(*item),
        _ => None,
    };
    if let Some(item) = applet {
        return deeds::windows::ENTRIES.iter().find_map(|entry| {
            let Action::Applet(id) = entry.action else { return None };
            (id.eq_ignore_ascii_case(item)
                || item.to_ascii_lowercase().ends_with(".cpl")
                    && entry.names.iter().any(|alias| alias.eq_ignore_ascii_case(item)))
            .then_some(entry.action)
        });
    }
    if !control {
        return None;
    }
    let name = words.join(" ");
    deeds::windows::ENTRIES.iter().find_map(|entry| {
        (matches!(entry.action, Action::Page(_) | Action::Tool("control.exe"))
            && entry.names.iter().any(|alias| alias.eq_ignore_ascii_case(&name)))
        .then_some(entry.action)
    })
}

#[derive(Default)]
pub(super) struct Run {
    pub(super) field: TextField,
    places: Places,
    real: bool,
    session: Arc<()>,
    history: History,
    rows: Vec<Row>,
    chosen: Option<usize>,
    top: usize,
    hovering: Option<Spot>,
    held: Option<Spot>,
    clicks: u32,
    remove: Option<usize>,
    wheel: f32,
    note: Note,
    // Enter while the input method is still composing.
    after: Option<bool>,
    text: String,
    revision: u64,
    // Drop this token when the line changes. Old directories stop enumerating.
    wanted: Arc<()>,
    due: Option<Instant>,
    // Only the current line can be waiting, even when older reads have yet to return.
    waiting: bool,
    reading: u8,
    tab: bool,
}

impl Run {
    pub(super) fn new(places: Places, text: &str, cx: &mut Cx) -> Self {
        let real = cx.window.0 != 0
            && cx.state.starts.is_some()
            && cx.state.switches.keys.is_some()
            && std::env::var_os("TSUTA_HOME").is_none();
        let mut run = Self { real, ..Self::default() };
        run.resize(places);
        if real {
            run.work(cx, || What::History(run::history(&crate::settings::home(), Change::Read)));
        }
        run.write(text, cx);
        run
    }

    pub(super) fn resize(&mut self, places: Places) {
        self.places = places;
        self.field.area = self.field_area();
        self.follow();
    }

    pub(super) fn closing(&mut self) {
        self.wanted = Arc::default();
        self.session = Arc::default();
        self.due = None;
        self.waiting = false;
    }

    fn work(&self, cx: &mut Cx, task: impl FnOnce() -> What + Send + 'static) {
        let session = Arc::downgrade(&self.session);
        cx.orders.work(move || Answer { session, what: task() });
    }

    fn write(&mut self, text: &str, cx: &mut Cx) {
        self.field.select_all();
        self.field.insert(text);
        self.edited(cx);
    }

    pub(super) fn edited(&mut self, cx: &mut Cx) {
        self.chosen = None;
        self.remove = None;
        self.tab = false;
        if self.field.text() != self.text {
            self.text = self.field.text().to_owned();
            self.revision += 1;
            self.note = Note::None;
            self.wanted = Arc::default();
            self.rows.clear();
            self.top = 0;
            self.filter();
            self.due = None;
            self.waiting = self.real && self.text.contains(['\\', '/', '%']);
            if self.waiting {
                self.due = Some(cx.now + PAUSE);
                cx.wake_in(PAUSE);
            }
        }
        if self.field.composing().is_none()
            && let Some(admin) = self.after.take()
        {
            self.open(admin, cx);
        }
        cx.orders.repaint_area(self.places.pane);
    }

    fn filter(&mut self) {
        let old = self.chosen.and_then(|index| self.rows.get(index)).cloned();
        let query = self.text.trim().to_lowercase();
        let recent = self.history.commands.iter().filter(|line| line.to_lowercase().contains(&query));
        self.rows.retain(|row| row.kind != Kind::Recent);
        let mut rows: Vec<_> = recent.map(|line| Row { line: line.clone(), kind: Kind::Recent }).collect();
        self.rows.retain(|row| !rows.iter().any(|known| known.line == row.line));
        rows.append(&mut self.rows);
        self.rows = rows;
        self.chosen = old.and_then(|row| self.rows.iter().position(|item| *item == row));
        // A folder may finish loading between Shift+Delete and Enter.
        self.remove = self.remove.and(self.chosen);
        self.hovering = None;
        self.held = None;
        self.follow();
    }

    pub(super) fn woke(&mut self, cx: &mut Cx) {
        let Some(due) = self.due else { return };
        if cx.now < due {
            cx.orders.wake_at(due);
            return;
        }
        // Let a local path pass a sleeping drive. Never make one thread per letter.
        if self.reading >= 3 {
            return;
        }
        self.due = None;
        self.reading += 1;
        let wanted = Arc::downgrade(&self.wanted);
        let (id, line) = (self.revision, self.text.clone());
        self.work(cx, move || What::Paths(id, run::complete(&line, || wanted.strong_count() != 0)));
    }

    fn open(&mut self, admin: bool, cx: &mut Cx) {
        if self.note == Note::Opening {
            return;
        }
        if self.field.composing().is_some() {
            if cx.window.0 == 0 {
                self.field.settle();
            } else {
                self.after = Some(admin);
                return finish_letter(cx);
            }
        }
        if self.chosen.is_some() {
            self.complete(cx);
        }
        let text = self.field.text().trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.tab = false;
        self.note = if self.real { Note::Opening } else { Note::Trial };
        cx.orders.repaint_area(self.places.pane);
        if self.real {
            let id = self.revision;
            self.work(cx, move || {
                let hub = control_panel(&text, admin);
                let saved = (hub.is_some() || run::open(&text, admin))
                    .then(|| run::history(&crate::settings::home(), Change::Ran(&text)));
                What::Opened(id, hub, saved)
            });
        }
    }

    fn take_history(&mut self, result: io::Result<History>) {
        match result {
            Ok(history) if history.revision >= self.history.revision => {
                self.history = history;
                self.filter();
            }
            Err(_) if self.note == Note::None => self.note = Note::History,
            _ => {}
        }
    }

    pub(super) fn done(&mut self, result: Box<dyn Any + Send>, cx: &mut Cx) {
        let Ok(answer) = result.downcast::<Answer>() else { return };
        if !answer.session.ptr_eq(&Arc::downgrade(&self.session)) {
            return;
        }
        match answer.what {
            What::History(result) => self.take_history(result),
            What::Opened(id, hub, saved) => {
                if let Some(history) = saved {
                    if id == self.revision {
                        if history.is_err() {
                            cx.send(Command::Say(history_error().to_owned()));
                        }
                        if let Some(action) = hub {
                            cx.send(Command::System(action));
                        }
                        cx.orders.close();
                        return;
                    }
                    self.take_history(history);
                } else if id == self.revision {
                    self.note = Note::Failed;
                }
            }
            What::Paths(id, files) => {
                self.reading -= 1;
                self.woke(cx);
                if id != self.revision {
                    return;
                }
                self.waiting = false;
                self.rows.extend(
                    files
                        .into_iter()
                        .map(|file| Row { line: file.line, kind: if file.folder { Kind::Folder } else { Kind::File } }),
                );
                self.filter();
                if self.tab {
                    self.tab = false;
                    self.complete(cx);
                }
            }
        }
        cx.orders.repaint_area(self.places.pane);
    }

    pub(super) fn demo(&mut self, step: &str, cx: &mut Cx) -> bool {
        if self.real {
            return false;
        }
        match step {
            "run-list" => {
                self.history.commands = ["notepad", "ms-settings:display", "%TEMP%", "shell:Downloads", "https://example.org"]
                    .map(str::to_owned)
                    .to_vec();
            }
            "run-many" => {
                self.history.commands = (1..=26).rev().map(|n|
                    format!(r#"notepad "D:\관찰 기록\겨울 온실에서 자라는 토마토의 잎과 열매\환경을 바꾼 뒤에 기록한 온도와 습도의 변화와 관수량에 따른 생육 비교\12월 {n}일.txt""#)
                ).collect();
            }
            "run-paths" => {
                self.rows = [(Kind::Folder, "온실 사진\\"), (Kind::Folder, "관찰 기록\\"), (Kind::File, "일정.txt")]
                    .into_iter()
                    .map(|(kind, name)| Row { kind, line: format!("{}{name}", self.text) })
                    .collect();
            }
            "run-error" => self.note = Note::Failed,
            _ => return false,
        }
        self.filter();
        cx.orders.repaint_area(self.places.pane);
        true
    }
}

fn history_error() -> &'static str {
    either("실행 기록을 저장하거나 읽을 수 없어요", "Couldn’t read or save the Run history")
}

#[test]
fn control_names_use_the_hub_but_explicit_windows_targets_keep_their_arguments() {
    use crate::screens::settings::{Page, destination};
    for name in ["UAC", "useraccountcontrolsettings", "UserAccountControlSettings.exe"] {
        assert_eq!(control_panel(name, false), Some(Action::Tool("UserAccountControlSettings.exe")));
        assert_eq!(control_panel(name, true), None);
    }
    for (name, page) in [
        ("control", Page::Control),
        ("Control.EXE", Page::Control),
        ("control Mouse", Page::Mouse),
        ("CONTROL.EXE   keyboard", Page::Keyboard),
        ("control sound", Page::Sound),
        ("control.exe power", Page::Power),
        ("control power options", Page::Power),
        ("control display", Page::Display),
        ("ms-settings:", Page::Home),
        ("MS-SETTINGS:DisPlay", Page::Display),
        ("control main.cpl", Page::Mouse),
        ("control.exe /name Microsoft.Mouse", Page::Mouse),
        ("powercfg.cpl", Page::Power),
        ("MMSYS.CPL", Page::Sound),
    ] {
        let action = control_panel(name, false).unwrap();
        assert_eq!(destination(&Command::System(action)), Some(page));
        assert_eq!(control_panel(name, true), None);
    }
    for address in [
        "control.exe /name Microsoft.Mouse /page 1",
        "control unknown.cpl",
        "control.exe /name not.registered",
        r"C:\Windows\System32\control.exe",
        "ms-settings:display?unrecognized=1",
        "control mouse extra",
        "control mmsys.cpl,,1",
        r"C:\other\powercfg.cpl",
        "control.exe /?",
        "mouse",
    ] {
        assert_eq!(control_panel(address, false), None);
    }
}

#[test]
fn a_late_answer_cannot_change_which_command_enter_will_remove() {
    let mut run = Run::default();
    run.history.commands.push("first".to_owned());
    run.filter();
    run.chosen = Some(0);
    run.remove = run.chosen;
    run.rows.push(Row { line: "another".to_owned(), kind: Kind::File });
    run.filter();
    assert_eq!(run.remove, Some(0));
    run.history.commands.insert(0, "new".to_owned());
    run.filter();
    assert_eq!(run.remove, Some(1));
    run.history.commands.pop();
    run.filter();
    assert_eq!((run.remove, run.chosen), (None, None));
}
