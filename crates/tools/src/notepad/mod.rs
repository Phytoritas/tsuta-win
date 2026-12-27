mod document;
mod encoding;
mod lines;
mod markdown;
mod printing;
mod search;
mod session;
mod view;

use crate::frame::{Context, Event, Icon, Rect, Style, Tool, Ui, Weight, tr};
use document::Document;
use encoding::Encoding;
use session::Journal;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const NEW: u64 = 1;
const OPEN: u64 = 2;
const SAVE: u64 = 3;
const SAVE_AS: u64 = 4;
const PRINT: u64 = 5;
const CLOSE: u64 = 6;
const FIND: u64 = 7;
const NEXT: u64 = 8;
const REPLACE: u64 = 9;
const ALL: u64 = 10;
const REGEX: u64 = 11;
const CASE: u64 = 12;
const WRAP: u64 = 13;
const NUMBERS: u64 = 14;
const ENCODING: u64 = 15;
const QUERY: u64 = 16;
const WITH: u64 = 17;
const FILE: u64 = 18;
const TOOLS: u64 = 19;
const VIEW: u64 = 20;
const EDIT: u64 = 21;
const SCROLL: u64 = 22;
const UNDO: u64 = 23;
const REDO: u64 = 24;
const COPY: u64 = 25;
const CUT: u64 = 26;
const PASTE: u64 = 27;
const SELECT: u64 = 28;
const GOTO: u64 = 29;
const ZOOM_IN: u64 = 30;
const ZOOM_OUT: u64 = 31;
const RESET: u64 = 32;
const LIST: u64 = 33;
const REOPEN: u64 = 34;
const TOGGLE: u64 = 35;
const SPLIT: u64 = 36;
const PREVIEW: u64 = 37;
const DEFAULTS: u64 = 38;
const READ_SCROLL: u64 = 39;
const TAB: u64 = 100;
const ENCODINGS: [Encoding; 6] =
    [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Le, Encoding::Be, Encoding::Korean, Encoding::Western];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Source,
    Preview,
    Split,
}

struct Notepad {
    tabs: Vec<Document>,
    active: usize,
    rows: Vec<view::Row>,
    journal: Option<Journal>,
    changed: bool,
    follow: bool,
    lines: lines::Lines,
    status: String,
    message: String,
    finding: bool,
    query: String,
    empty_match: Option<usize>,
    replacement: String,
    regex: bool,
    case: bool,
    wrap: bool,
    numbers: bool,
    zoom: u16,
    preview: markdown::Preview,
    reading: bool,
    last_edit: Option<Instant>,
}

impl Default for Notepad {
    fn default() -> Self {
        Self {
            tabs: vec![Document::default()],
            active: 0,
            rows: Vec::new(),
            journal: None,
            changed: false,
            follow: false,
            lines: Default::default(),
            status: String::new(),
            message: String::new(),
            finding: false,
            query: String::new(),
            empty_match: None,
            replacement: String::new(),
            regex: false,
            case: false,
            wrap: true,
            numbers: true,
            zoom: 15,
            preview: Default::default(),
            reading: false,
            last_edit: None,
        }
    }
}

pub fn open(args: &[OsString]) -> crate::Opening {
    let mut pad = Notepad::default();
    pad.tabs.clear();
    let mut force = None;
    let mut print = None;
    let mut paths = Vec::new();
    for arg in args {
        match arg.to_string_lossy().to_lowercase().as_str() {
            "/p" | "-p" => print = Some(false),
            "/pt" | "-pt" => print = Some(true),
            "/a" | "-a" => force = Some(Encoding::Korean),
            "/w" | "-w" => force = Some(Encoding::Le),
            _ => paths.push(PathBuf::from(arg)),
        }
    }
    if let Some(named) = print {
        // A print command must never restore and print a different tab when
        // its file is missing. The spooler resolves the installed driver.
        let Some(path) = paths.first() else {
            return Err(tr("인쇄할 파일이 필요해요.", "Specify a file to print.").into());
        };
        let printer = if named {
            let Some(name) = paths.get(1).filter(|p| !p.as_os_str().is_empty()) else {
                return Err(tr("프린터 이름이 필요해요.", "Specify a printer name.").into());
            };
            Some(name.as_os_str())
        } else {
            None
        };
        let doc = Document::open(path, force).map_err(|e| e.to_string())?;
        printing::send(&doc, printer).map_err(|e| e.to_string())?;
        return Ok(None);
    }
    match Journal::new() {
        Ok(mut journal) => {
            if let Err(e) = journal.reopen(&mut pad.tabs, &mut pad.active) {
                pad.message = e.to_string();
            }
            pad.journal = Some(journal);
        }
        Err(e) => pad.message = e.to_string(),
    }
    for path in paths {
        if let Err(e) = pad.add(&path, force) {
            pad.message = e.to_string();
        }
    }
    if pad.tabs.is_empty() {
        pad.tabs.push(Document::default());
    }
    pad.active = pad.active.min(pad.tabs.len() - 1);
    pad.follow = true;
    Ok(Some(Box::new(pad)))
}

impl Notepad {
    fn doc(&self) -> &Document {
        &self.tabs[self.active]
    }
    fn doc_mut(&mut self) -> &mut Document {
        &mut self.tabs[self.active]
    }

    fn select(&mut self, index: usize) {
        self.active = index.min(self.tabs.len() - 1);
        self.preview = Default::default();
        self.reading = false;
        self.lines = Default::default();
        self.rows.clear();
        self.follow = true;
        self.changed = true;
        self.empty_match = None;
    }

    fn add(&mut self, path: &Path, force: Option<Encoding>) -> io::Result<()> {
        let absolute = std::path::absolute(path)?;
        if let Some(index) = self.tabs.iter().position(|d| d.path() == Some(&absolute)) {
            self.select(index);
            return Ok(());
        }
        self.tabs.push(Document::open(path, force)?);
        self.select(self.tabs.len() - 1);
        Ok(())
    }

    fn save(&mut self, cx: &Context, choose: bool) -> io::Result<bool> {
        let doc = self.doc();
        let path = if choose || doc.path().is_none() {
            let Some(path) = cx.save_file("txt", &doc.name()) else {
                return Ok(false);
            };
            path
        } else {
            doc.path().unwrap().to_owned()
        };
        if doc.changed_on_disk(&path)
            && !cx.confirm(&doc.name(), tr("원본이 바뀌었어요. 덮어쓸까요?", "The file changed on disk. Overwrite it?"))
        {
            return Ok(false);
        }
        let moved = doc.path() != Some(&path);
        self.doc_mut().save(&path)?;
        if moved {
            self.preview = Default::default();
        }
        self.changed = true;
        self.flush()?;
        Ok(true)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.journal.is_none() {
            self.journal = Some(Journal::new()?);
        }
        if let Some(journal) = &mut self.journal {
            journal.write(&self.tabs, self.active)?;
        }
        self.changed = false;
        Ok(())
    }

    fn text(&mut self, text: &str) -> io::Result<()> {
        let selection = self.doc().selected();
        self.doc_mut().replace(selection, text)?;
        self.edited();
        Ok(())
    }

    fn edited(&mut self) {
        self.preview.edited();
        self.last_edit = Some(Instant::now());
        self.empty_match = None;
        self.changed = true;
        self.follow = true;
        self.lines.edited(self.doc().top);
    }

    fn search(&mut self, action: u64) -> io::Result<()> {
        let pattern = Document::search(&self.query, self.regex, self.case).map_err(io::Error::other)?;
        if action == REPLACE || action == ALL {
            self.edit_source();
            let replacement = self.replacement.clone();
            let regex = self.regex;
            let count = self.doc_mut().substitute(&pattern, &replacement, regex, action == ALL)?;
            if count != 0 {
                self.edited();
            }
            self.message = format!("{} {count}", tr("바꾼 횟수", "Replacements"));
            if action == ALL {
                return Ok(());
            }
        }
        let mut start = self.doc().selected().end;
        if self.empty_match.take() == Some(start) {
            start = if start == self.doc().len() { 0 } else { self.doc().next(start) };
        }
        let Some(found) = self.doc().find(&pattern, start)? else {
            self.message = tr("일치하는 내용이 없어요.", "No matches.").into();
            return Ok(());
        };
        self.doc_mut().anchor = found.start;
        self.doc_mut().caret = found.end;
        self.empty_match = found.is_empty().then_some(found.start);
        self.follow = true;
        Ok(())
    }

    fn edit_menu(&self, cx: &Context) -> Option<u64> {
        cx.menu(&[
            (UNDO, tr("실행 취소", "Undo")),
            (REDO, tr("다시 실행", "Redo")),
            (0, ""),
            (CUT, tr("잘라내기", "Cut")),
            (COPY, tr("복사", "Copy")),
            (PASTE, tr("붙여넣기", "Paste")),
            (SELECT, tr("모두 선택", "Select all")),
            (0, ""),
            (FIND, tr("찾기 및 바꾸기", "Find and replace")),
            (GOTO, tr("줄로 이동", "Go to line")),
        ])
    }

    fn choose_defaults(&self, cx: &Context) -> io::Result<()> {
        use tsuta_takeover::settings::{self, NOTEPAD_EXTENSIONS};
        if !settings::notepad_registered() {
            cx.notice(
                "Tsuta Notepad",
                tr(
                    "먼저 Tsuta Win의 ‘Windows 대신’에서 메모장을 켜고 적용해 주세요.",
                    "First enable Notepad in Tsuta Win under “In place of Windows” and select Apply.",
                ),
            );
            return Ok(());
        }
        let labels = std::iter::zip(NOTEPAD_EXTENSIONS, settings::notepad_defaults())
            .map(|(ext, selected)| {
                let state = match selected {
                    Some(true) => tr("Tsuta 메모장이 기본 앱이에요", "Tsuta Notepad is the default"),
                    Some(false) => tr("다른 앱으로 열려요", "Opens in another app"),
                    None => tr("기본 앱을 확인할 수 없어요", "Default unavailable"),
                };
                format!("{ext}     {state}")
            })
            .collect::<Vec<_>>();
        let mut entries = vec![(DEFAULTS, tr("Windows에서 기본 앱 선택", "Choose defaults in Windows")), (0, "")];
        entries.extend(labels.iter().map(|s| (DEFAULTS, s.as_str())));
        if cx.menu(&entries) == Some(DEFAULTS) {
            settings::choose_notepad()?;
        }
        Ok(())
    }

    fn command(&mut self, cx: &mut Context, id: u64) -> io::Result<()> {
        self.message.clear();
        let choice = match id {
            FILE => cx.menu(&[
                (NEW, tr("새 탭", "New tab")),
                (OPEN, tr("열기", "Open")),
                (REOPEN, tr("인코딩을 지정해 다시 열기", "Reopen with encoding")),
                (SAVE, tr("저장", "Save")),
                (SAVE_AS, tr("다른 이름으로 저장", "Save as")),
                (PRINT, tr("인쇄", "Print")),
                (DEFAULTS, tr("기본 앱 설정", "Default apps")),
                (CLOSE, tr("탭 닫기", "Close tab")),
            ]),
            TOOLS => self.edit_menu(cx),
            VIEW => {
                let mut entries = Vec::new();
                if self.doc().is_markdown() {
                    entries.extend([
                        (TOGGLE, tr("원문과 미리 보기 전환\tCtrl+Shift+V", "Toggle preview\tCtrl+Shift+V")),
                        (SPLIT, tr("나란히 보기\tCtrl+Alt+V", "Side by side\tCtrl+Alt+V")),
                        (0, ""),
                    ]);
                }
                entries.extend([
                    (WRAP, tr("자동 줄 바꿈", "Word wrap")),
                    (NUMBERS, tr("줄 번호", "Line numbers")),
                    (ZOOM_IN, tr("확대", "Zoom in")),
                    (ZOOM_OUT, tr("축소", "Zoom out")),
                    (RESET, tr("기본 크기", "Reset zoom")),
                    (ENCODING, tr("문자 인코딩", "Encoding")),
                ]);
                cx.menu(&entries)
            }
            LIST => {
                let names = self.tabs.iter().map(Document::name).collect::<Vec<_>>();
                let entries = names.iter().enumerate().map(|(i, s)| (TAB + i as u64, s.as_str())).collect::<Vec<_>>();
                cx.menu(&entries)
            }
            _ => Some(id),
        };
        let Some(id) = choice else { return Ok(()) };
        match id {
            NEW => {
                self.tabs.push(Document::default());
                self.select(self.tabs.len() - 1);
            }
            OPEN => {
                if let Some(path) = cx.open_file("") {
                    self.add(&path, None)?;
                }
            }
            SAVE | SAVE_AS => {
                self.save(cx, id == SAVE_AS)?;
            }
            PRINT => printing::print(cx.hwnd, self.doc(), self.reading()).map_err(io::Error::other)?,
            DEFAULTS => self.choose_defaults(cx)?,
            TOGGLE | SPLIT => self.switch(id),
            CLOSE => {
                if self.doc().dirty()
                    && !cx.confirm(
                        &self.doc().name(),
                        tr("이 탭의 저장하지 않은 내용을 버릴까요?", "Discard unsaved edits in this tab?"),
                    )
                {
                    return Ok(());
                }
                self.tabs.remove(self.active);
                if self.tabs.is_empty() {
                    self.tabs.push(Document::default());
                }
                self.select(self.active);
                self.flush()?;
            }
            FIND => {
                let selected = self.doc().selected();
                if selected.len() <= 4096 && !selected.is_empty() {
                    self.query = self.selection();
                }
                self.finding = true;
                cx.focus(QUERY);
                return Ok(());
            }
            NEXT | REPLACE | ALL => self.search(id)?,
            REGEX => {
                self.empty_match = None;
                self.regex = !self.regex;
            }
            CASE => {
                self.empty_match = None;
                self.case = !self.case;
            }
            WRAP => {
                self.wrap = !self.wrap;
                self.follow = true;
            }
            NUMBERS => self.numbers = !self.numbers,
            ENCODING | REOPEN => {
                let choices = ENCODINGS.iter().enumerate().map(|(i, e)| (i as u64, e.label())).collect::<Vec<_>>();
                if let Some(i) = cx.menu(&choices) {
                    let encoding = ENCODINGS[i as usize];
                    if id == REOPEN {
                        let Some(path) = self.doc().path() else {
                            return Err(io::Error::other(tr("먼저 파일을 열어 주세요.", "Open a file first.")));
                        };
                        if self.doc().dirty()
                            && !cx.confirm(
                                &self.doc().name(),
                                tr(
                                    "이 탭의 저장하지 않은 내용을 버리고 다시 열까요?",
                                    "Discard unsaved edits and reopen this file?",
                                ),
                            )
                        {
                            return Ok(());
                        }
                        self.tabs[self.active] = Document::open(path, Some(encoding))?;
                        self.select(self.active);
                        self.flush()?;
                    } else {
                        self.doc_mut().convert(encoding)?;
                        self.edited();
                    }
                }
            }
            UNDO | REDO => {
                self.edit_source();
                self.doc_mut().undo(id == REDO);
                self.edited();
            }
            COPY | CUT => {
                let selection = self.doc().selected();
                if !selection.is_empty() && cx.copy_text(&self.selection()) && id == CUT && !self.reading() {
                    self.text("")?;
                }
            }
            PASTE => {
                if !self.reading()
                    && let Some(s) = cx.paste()
                {
                    self.text(&s)?;
                }
            }
            SELECT => {
                self.doc_mut().anchor = 0;
                self.doc_mut().caret = self.doc().len();
            }
            GOTO => {
                if let Some(n) = cx.prompt(tr("줄 번호", "Line number"), "1", false).and_then(|s| s.parse::<usize>().ok()) {
                    let mut at = 0;
                    for _ in 1..n {
                        if at >= self.doc().len() {
                            break;
                        }
                        at = self.doc().next(self.doc().line_end(at));
                    }
                    self.doc_mut().set(at, false);
                    self.follow = true;
                }
            }
            ZOOM_IN => self.zoom = self.zoom.saturating_add(1).min(90),
            ZOOM_OUT => self.zoom = self.zoom.saturating_sub(1).max(6),
            RESET => self.zoom = 15,
            id if id >= TAB => self.select((id - TAB) as usize),
            _ => {}
        }
        cx.blur();
        Ok(())
    }

    fn key(&mut self, cx: &mut Context, key: u16) -> io::Result<()> {
        if cx.ctrl {
            let id = match key {
                78 | 84 => NEW,
                79 => OPEN,
                83 if cx.shift => SAVE_AS,
                83 => SAVE,
                80 => PRINT,
                87 => CLOSE,
                70 | 72 => FIND,
                90 if cx.shift => REDO,
                90 => UNDO,
                89 => REDO,
                67 => COPY,
                88 => CUT,
                86 if cx.shift && self.doc().is_markdown() => TOGGLE,
                86 if cx.alt && self.doc().is_markdown() => SPLIT,
                86 => PASTE,
                65 => SELECT,
                71 => GOTO,
                187 | 107 => ZOOM_IN,
                189 | 109 => ZOOM_OUT,
                48 => RESET,
                9 => {
                    TAB + if cx.shift {
                        (self.active + self.tabs.len() - 1) % self.tabs.len()
                    } else {
                        (self.active + 1) % self.tabs.len()
                    } as u64
                }
                _ => 0,
            };
            if id != 0 {
                return self.command(cx, id);
            }
        }
        if self.reading() {
            match key {
                38 | 40 | 33 | 34 => {
                    self.read_scroll(key);
                    return Ok(());
                }
                8 | 46 | 13 | 9 => return Ok(()),
                _ => {}
            }
        }
        let doc = self.doc();
        let caret = doc.caret;
        let selected = doc.selected();
        let position = match key {
            37 if !cx.shift && !selected.is_empty() => selected.start,
            39 if !cx.shift && !selected.is_empty() => selected.end,
            37 => doc.previous(caret),
            39 => doc.next(caret),
            36 if cx.ctrl => 0,
            35 if cx.ctrl => doc.len(),
            36 => doc.line_start(caret),
            35 => doc.line_end(caret),
            38 | 40 => {
                self.vertical(key == 38, cx.shift);
                return Ok(());
            }
            33 | 34 => {
                let page = self.rows.len() as i32;
                self.scroll(if key == 33 { page } else { -page });
                return Ok(());
            }
            8 | 46 => {
                if selected.is_empty() {
                    let pos = if key == 8 { doc.previous(caret) } else { doc.next(caret) };
                    self.doc_mut().anchor = pos;
                }
                return self.text("");
            }
            13 => {
                let eol = doc.eol().to_owned();
                return self.text(&eol);
            }
            9 => return self.text("\t"),
            27 => {
                self.finding = false;
                cx.blur();
                return Ok(());
            }
            114 => return self.command(cx, NEXT),
            _ => return Ok(()),
        };
        self.doc_mut().set(position, cx.shift);
        self.follow = true;
        Ok(())
    }
}

impl Tool for Notepad {
    #[cfg(test)]
    fn identity(&self) -> Option<tsuta_takeover::Tool> {
        Some(tsuta_takeover::Tool::Notepad)
    }

    fn title(&self) -> String {
        format!("{}{} · {}", if self.doc().dirty() { "● " } else { "" }, self.doc().name(), tr("메모장", "Notepad"))
    }
    fn size(&self) -> (i32, i32) {
        (870, 620)
    }
    fn accepts_tab(&self) -> bool {
        true
    }
    fn interval(&self) -> Option<Duration> {
        self.changed.then_some(Duration::from_millis(1250))
    }
    fn can_close(&mut self, cx: &mut Context) -> bool {
        if let Err(e) = self.flush() {
            let text = format!("{}\n{}", e, tr("복구본 없이 닫을까요?", "Close without a recovery copy?"));
            return cx.confirm(&self.title(), &text);
        }
        true
    }

    fn draw(&mut self, ui: &mut Ui<'_>) {
        let area = ui.area.inset(5., 3.);
        let button = |x, y, w| Rect::new(area.x + x, area.y + y, w, 27.);
        let slots = (((area.w - 96.) / 126.) as usize).max(1);
        let first = (self.active / slots) * slots;
        let width = ((area.w - 96.) / slots as f32).min(200.);
        let mut right = 0.;
        for (i, tab) in self.tabs.iter().enumerate().skip(first).take(slots) {
            let name = format!("{}{}", if tab.dirty() { "● " } else { "" }, tab.name());
            ui.tab(button(right, 0., width - 2.), TAB + i as u64, &name, i == self.active);
            right += width;
        }
        ui.icon_button(button(right, 0., 28.), NEW, Icon::Plus, tr("새 탭", "New tab"));
        ui.icon_button(button(area.w - 61., 0., 29.), LIST, Icon::Down, tr("탭 목록", "List tabs"));
        ui.icon_button(button(area.w - 30., 0., 29.), CLOSE, Icon::Close, tr("탭 닫기", "Close tab"));
        for (i, (id, label)) in [
            (FILE, tr("파일", "File")),
            (TOOLS, tr("편집", "Edit")),
            (VIEW, tr("보기", "View")),
            (SAVE, tr("저장", "Save")),
            (FIND, tr("찾기", "Find")),
        ]
        .into_iter()
        .enumerate()
        {
            ui.tab(button(i as f32 * 57., 32., 55.), id, label, id == FIND && self.finding);
        }
        let mut y = 64.;
        if self.doc().is_markdown() {
            let mode = self.doc().mode();
            let (x, row) = if area.w < 490. {
                y += 31.;
                (0., 63.)
            } else {
                (area.w - 204., 32.)
            };
            let label = if mode == Mode::Preview { tr("원문 편집", "Edit source") } else { tr("미리 보기", "Preview") };
            ui.button(button(x, row, 101.), TOGGLE, label);
            ui.tab(button(x + 104., row, 100.), SPLIT, tr("나란히 보기", "Side by side"), mode == Mode::Split);
        } else if area.w > 460. {
            ui.tab(button(area.w - 114., 32., 112.), WRAP, tr("자동 줄 바꿈", "Word wrap"), self.wrap);
        }
        if self.finding {
            let split = area.w < 610.;
            let width = if split { area.w * 0.5 } else { (area.w - 318.) * 0.5 };
            ui.field(button(0., y, width - 4.), QUERY, &self.query, tr("찾을 내용", "Find"));
            ui.field(button(width, y, width - 4.), WITH, &self.replacement, tr("바꿀 내용", "Replace with"));
            let mut x = if split {
                y += 31.;
                0.
            } else {
                2. * width
            };
            for (id, label, w, active) in [
                (REGEX, ".*", 35., self.regex),
                (CASE, "Aa", 35., self.case),
                (NEXT, tr("다음", "Next"), 51., false),
                (REPLACE, tr("바꾸기", "Replace"), 72., false),
                (ALL, tr("모두 바꾸기", "Replace all"), 95., false),
            ] {
                ui.tab(button(x, y, w - 2.), id, label, active);
                x += w;
            }
            ui.icon_button(button(area.w - 27., y, 27.), 55, Icon::Close, tr("찾기 닫기", "Close search"));
            y += 31.;
        }
        self.draw_document(ui, Rect::new(area.x, area.y + y, area.w, area.h - y - 29.));
        let bottom = area.h - 27.;
        let eol = match self.doc().eol() {
            "\n" => "LF",
            "\r" => "CR",
            _ => "CRLF",
        };
        let summary = if !self.message.is_empty() {
            self.message.clone()
        } else {
            format!("{}     {}%     {eol}", self.status, u32::from(self.zoom) * 100 / 15)
        };
        ui.canvas.text(&summary, button(5., bottom, area.w - 117.), Style::new(12., Weight::Regular), ui.theme.ink_soft);
        ui.button(button(area.w - 109., bottom, 108.), ENCODING, self.doc().encoding().label());
    }

    fn event(&mut self, cx: &mut Context, event: Event) {
        let tick = matches!(event, Event::Tick);
        let result = (|| -> io::Result<()> {
            match event {
                // Rendering also wakes the window with Tick. Wait for typing to pause before journaling.
                Event::Tick if self.changed && self.last_edit.is_none_or(|t| t.elapsed() >= Duration::from_millis(1100)) => {
                    self.flush()?
                }
                Event::Key(key) => self.key(cx, key)?,
                Event::Text(text) if !self.reading() => self.text(&text)?,
                Event::Input(QUERY, value) => {
                    self.empty_match = None;
                    self.query = value;
                }
                Event::Input(WITH, value) => self.replacement = value,
                Event::Submit(QUERY) => self.search(NEXT)?,
                Event::Submit(WITH) => self.search(REPLACE)?,
                Event::Click(EDIT) | Event::Drag(EDIT) | Event::Double(EDIT) => {
                    self.reading = false;
                    let at = self.index_at(cx.point);
                    if matches!(event, Event::Double(_)) {
                        let start = self.doc().line_start(at);
                        let end = self.doc().line_end(at);
                        self.doc_mut().anchor = start;
                        self.doc_mut().caret = end;
                    } else {
                        self.doc_mut().set(at, cx.shift || matches!(event, Event::Drag(_)));
                    }
                    cx.blur();
                }
                Event::Right(EDIT) => {
                    self.reading = false;
                    cx.blur();
                    if let Some(id) = self.edit_menu(cx) {
                        self.command(cx, id)?;
                    }
                }
                Event::Click(PREVIEW)
                | Event::Drag(PREVIEW)
                | Event::Double(PREVIEW)
                | Event::Right(PREVIEW)
                | Event::Release(PREVIEW) => self.preview_pointer(cx, event)?,
                Event::Click(55) => {
                    self.finding = false;
                    cx.blur();
                }
                Event::Click(id) => self.command(cx, id)?,
                Event::Wheel(steps) if cx.ctrl => self.command(cx, if steps > 0 { ZOOM_IN } else { ZOOM_OUT })?,
                Event::Wheel(steps) if self.doc().mode() == Mode::Preview || self.preview.contains(cx.point) => {
                    self.scroll_preview(-steps as f32 * self.zoom as f32 * 4.5)
                }
                Event::Wheel(steps) => self.scroll(steps * 3),
                Event::Scroll(SCROLL | READ_SCROLL, pos) => {
                    let at = self.doc().boundary(pos);
                    self.doc_mut().top =
                        if matches!(event, Event::Scroll(READ_SCROLL, _)) { at } else { self.doc().nearby_start(at, 4096) };
                    self.follow = false;
                }
                Event::Drop(files) => {
                    for path in files {
                        self.add(&path, None)?;
                    }
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(err) = result {
            self.message = err.to_string();
            if tick {
                self.changed = false;
            } else {
                cx.notice(&self.title(), &self.message);
            }
        }
    }
}

#[cfg(test)]
mod tests;
