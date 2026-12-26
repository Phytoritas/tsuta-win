//! Event Viewer. Keep one live result set while paging through a channel or an archive.
mod log;

use crate::{admin::*, frame::*};
use log::{PAGE, Query, Record, Source};
use std::{
    ffi::OsString,
    sync::mpsc::{self, Sender},
};

const MENU: u64 = 1;
const REFRESH: u64 = 2;
const PREV: u64 = 3;
const NEXT: u64 = 4;
const INPUT: u64 = 5;
const FILTER: u64 = 6;
const CHANNEL: u64 = 7;
const OPEN: u64 = 8;
const EXPORT: u64 = 9;
const CLEAR: u64 = 10;
const COPY: u64 = 11;
const DETAIL: u64 = 12;
const XML: u64 = 13;
const ORDER: u64 = 14;
const IMPORTANT: u64 = 15;
const RESET: u64 = 16;

pub fn open(args: &[OsString]) -> Result<Option<Box<dyn Tool>>> {
    let mut view = Viewer::default();
    for arg in args {
        let arg = arg.to_string_lossy();
        let lower = arg.to_ascii_lowercase();
        if lower.starts_with("/c:") || lower.starts_with("/l:") {
            view.source.file = lower.starts_with("/l:");
            view.source.path = arg[3..].into();
        } else if lower.starts_with("/q:") {
            view.source.filter = arg[3..].into();
        } else if lower.ends_with(".evtx") {
            view.source.file = true;
            view.source.path = arg.into_owned();
        }
    }
    view.filter = view.source.filter.clone();
    Ok(Some(Box::new(view)))
}

enum Request {
    Page(usize),
    Detail(usize, String),
}
enum Reply {
    Channels(Result<Vec<String>>),
    Page(u64, usize, Result<(Vec<Record>, bool)>),
    Detail(u64, usize, Result<String>),
    Saved(Result<()>, bool),
}

#[derive(Default)]
struct Viewer {
    source: Source,
    channels: Vec<String>,
    names: Vec<usize>,
    records: Vec<Record>,
    filter: String,
    find: String,
    info: String,
    saved: bool,
    rows: Rows,
    side: Rows,
    width: f32,
    page: usize,
    next: bool,
    loading: bool,
    writing: bool,
    serial: u64,
    request: Option<Sender<Request>>,
    work: Work<Reply>,
}

impl Viewer {
    fn refresh(&mut self, cx: &Context) {
        self.serial += 1;
        self.page = 0;
        self.records.clear();
        self.rows = Rows::default();
        self.next = false;
        self.loading = true;
        self.info.clear();
        self.saved = false;
        let (send, recv) = mpsc::channel();
        self.request = Some(send);
        let (serial, source, out) = (self.serial, self.source.clone(), self.work.sender(cx));
        std::thread::spawn(move || {
            let mut query = match Query::new(&source) {
                Ok(q) => q,
                Err(e) => {
                    out.post(Reply::Page(serial, 0, Err(e)));
                    return;
                }
            };
            if !out.post(Reply::Page(serial, 0, query.page(0))) {
                return;
            }
            while let Ok(request) = recv.recv() {
                let reply = match request {
                    Request::Page(n) => Reply::Page(serial, n, query.page(n)),
                    Request::Detail(i, name) => Reply::Detail(serial, i, query.message(i, &name)),
                };
                if !out.post(reply) {
                    break;
                }
            }
        });
    }

    fn pick(&mut self, cx: &Context, path: String, file: bool) {
        self.source = Source { path, file, ..Default::default() };
        self.filter.clear();
        self.refresh(cx);
    }

    fn channel_names(&mut self) {
        let needle = self.find.to_lowercase();
        self.names =
            self.channels.iter().enumerate().filter_map(|(i, s)| s.to_lowercase().contains(&needle).then_some(i)).collect();
        self.side = Rows::default();
        if let Some(n) = self.names.iter().position(|&i| self.channels[i].eq_ignore_ascii_case(&self.source.path)) {
            self.side.show(n);
        }
    }

    fn send(&mut self, request: Request) {
        if !self.loading
            && let Some(tx) = &self.request
            && tx.send(request).is_ok()
        {
            self.loading = true;
        }
    }

    fn replies(&mut self, cx: &Context) {
        while let Some(reply) = self.work.receive() {
            match reply {
                Reply::Channels(channels) => match channels {
                    Ok(items) => {
                        self.channels = items;
                        self.channel_names();
                    }
                    Err(e) => failed(cx, &e),
                },
                Reply::Page(s, n, result) if s == self.serial => {
                    self.loading = false;
                    self.saved = false;
                    match result {
                        Ok((items, more)) => {
                            self.records = items;
                            self.next = more;
                            self.page = n;
                            self.rows = Rows::default();
                            self.info = if self.records.is_empty() {
                                String::new()
                            } else {
                                format!("{}–{}", self.page * PAGE + 1, self.page * PAGE + self.records.len())
                            };
                        }
                        Err(e) => self.info = e,
                    }
                }
                Reply::Detail(s, i, result) if s == self.serial => {
                    self.loading = false;
                    if let Some(r) = self.records.get(i) {
                        let detail = result.unwrap_or_else(|e| format!("{e}\r\n\r\n{}", r.xml));
                        let _ = cx.prompt(&format!("{} · {} · {}", r.provider, r.id, r.date), &detail, true);
                    }
                }
                Reply::Saved(result, clear) => {
                    self.writing = false;
                    match result {
                        Err(e) => failed(cx, &e),
                        Ok(()) if clear => self.refresh(cx),
                        Ok(()) => self.saved = true,
                    }
                }
                _ => (),
            }
        }
    }

    fn command(&mut self, cx: &mut Context, id: u64) {
        let row = self.records.get(self.rows.selected);
        match id {
            MENU => {
                let mut items = vec![
                    (DETAIL, tr("이벤트 보기", "View event")),
                    (XML, "XML"),
                    (COPY, tr("XML 복사", "Copy XML")),
                    (IMPORTANT, tr("위험, 오류, 경고", "Critical, errors, warnings")),
                    (RESET, tr("필터 해제", "Clear filter")),
                    (ORDER, tr("시간순 뒤집기", "Reverse order")),
                    (OPEN, tr("저장된 로그 열기", "Open saved log")),
                    (EXPORT, tr("이벤트 저장", "Save events")),
                ];
                if !self.source.file {
                    items.push((CLEAR, tr("백업 후 로그 지우기", "Back up and clear log")));
                }
                if let Some(choice) = command_menu(cx, Window::Events, items) {
                    self.command(cx, choice);
                }
            }
            PREV if self.page > 0 => self.send(Request::Page(self.page - 1)),
            NEXT if self.next => self.send(Request::Page(self.page + 1)),
            DETAIL => {
                if let Some(r) = row {
                    self.send(Request::Detail(self.rows.selected, r.provider.clone()));
                }
            }
            COPY => {
                if let Some(r) = row {
                    cx.copy(&r.xml);
                }
            }
            XML => {
                if let Some(r) = row {
                    let _ = cx.prompt("XML", &r.xml, true);
                }
            }
            REFRESH => self.refresh(cx),
            ORDER => {
                self.source.reverse = !self.source.reverse;
                self.refresh(cx);
            }
            FILTER | RESET | IMPORTANT => {
                if id == RESET {
                    self.filter.clear();
                }
                if id == IMPORTANT {
                    self.filter = "*[System[(Level=1 or Level=2 or Level=3)]]".into();
                }
                self.source.filter = self.filter.clone();
                self.refresh(cx);
            }
            OPEN => {
                if let Some(path) = cx.open_file("evtx") {
                    self.pick(cx, path.to_string_lossy().into_owned(), true);
                }
            }
            EXPORT | CLEAR => {
                let clear = id == CLEAR;
                let source = self.source.clone();
                if clear
                    && (source.file
                        || !cx.confirm(tr("전체 로그를 백업하고 지울까요?", "Back up and clear the entire log?"), &source.path))
                {
                    return;
                }
                let Some(file) = cx.save_file("evtx", "Events.evtx") else { return };
                self.writing = true;
                self.work.run(cx, move || Reply::Saved(if clear { source.clear(&file) } else { source.export(&file) }, clear));
            }
            _ => (),
        }
    }
}

impl Tool for Viewer {
    fn title(&self) -> String {
        tr("이벤트 뷰어", "Event Viewer").into()
    }
    fn can_close(&mut self, _: &mut Context) -> bool {
        !self.writing
    }

    fn draw(&mut self, ui: &mut Ui<'_>) {
        let area = ui.area.inset(10.0, 6.0);
        let rest = bar(ui, area, &[(MENU, tr("메뉴", "Menu"), 64.0), (REFRESH, "↻", 35.0), (PREV, "‹", 35.0), (NEXT, "›", 35.0)]);
        let w = (rest.w - 70.0).max(0.0);
        ui.field(
            Rect::new(rest.x, rest.y, w, rest.h),
            INPUT,
            &self.filter,
            tr("이벤트 ID, 공급자 또는 XPath", "Event IDs, provider or XPath"),
        );
        ui.button(Rect::new(rest.x + w + 5.0, rest.y, 65.0, rest.h), FILTER, tr("필터", "Filter"));
        let list = body(area);
        let width = (list.w * 0.28).min(330.0);
        self.width = list.x + width;
        ui.field(Rect::new(list.x, list.y, width - 7.0, ROW), CHANNEL, &self.find, tr("로그 찾기", "Find log"));
        let side = Rect::new(list.x, list.y + BAR, width, list.h - BAR);
        self.side.draw(ui, side, self.names.len(), SIDE_SCROLL, |ui, r, i, _| {
            let name = &self.channels[self.names[i]];
            ui.row(r, FIRST + i as u64, name, !self.source.file && self.source.path.eq_ignore_ascii_case(name));
        });
        let x = side.right() + 6.0;
        let w = (list.right() - x - 11.0).max(0.0);
        let compact = w < 500.0;
        let cols = if compact {
            [w * 0.18, w * 0.24, w * 0.25, w * 0.15, w * 0.18]
        } else {
            [w * 0.15, w * 0.28, w * 0.35, w * 0.1, w * 0.12]
        };
        let mut left = x;
        for (name, width) in [tr("수준", "Level"), tr("시간", "Time"), tr("공급자", "Provider"), "ID", tr("레코드", "Record")]
            .into_iter()
            .zip(cols)
        {
            ui.label(Rect::new(left + 7.0, list.y, width, ROW), name);
            left += width;
        }
        self.rows.draw(ui, Rect::new(x, side.y, w + 11.0, side.h), self.records.len(), SCROLL, |ui, r, i, selected| {
            let m = &self.records[i];
            let date = if compact { m.date.rsplit_once(' ').map_or(m.date.as_str(), |(_, time)| time) } else { m.date.as_str() };
            ui.columns(
                r,
                SECOND + i as u64,
                &[(m.level(compact), cols[0]), (date, cols[1]), (&m.provider, cols[2]), (&m.id, cols[3]), (&m.record, cols[4])],
                selected,
            );
        });
        let state = if self.writing {
            tr("저장 중", "Saving")
        } else if self.loading {
            tr("불러오는 중", "Loading")
        } else if self.saved {
            tr("저장했어요", "Saved")
        } else if self.info.is_empty() {
            tr("이벤트 없음", "No events")
        } else {
            &self.info
        };
        let machine = self.records.get(self.rows.selected).map_or("", |r| r.computer.as_str());
        let date = if compact { self.records.get(self.rows.selected).map_or("", |r| r.date.as_str()) } else { "" };
        status(ui, area, &format!("{} · {state}    {date}    {machine}", self.source.path));
    }

    fn event(&mut self, cx: &mut Context, event: Event) {
        use Event::*;
        let double = matches!(event, Double(_));
        let right = matches!(event, Right(_));
        match event {
            Start => {
                self.refresh(cx);
                self.work.run(cx, || Reply::Channels(log::channels()));
            }
            Tick => self.replies(cx),
            _ if self.writing => (),
            Click(i) | Double(i) | Right(i) if i >= SECOND => {
                self.rows.show((i - SECOND) as usize);
                if double {
                    self.command(cx, DETAIL);
                }
                if right {
                    self.command(cx, MENU);
                }
            }
            Click(i) if i >= FIRST => {
                let n = (i - FIRST) as usize;
                if let Some(&i) = self.names.get(n) {
                    self.pick(cx, self.channels[i].clone(), false);
                }
            }
            Click(id) => self.command(cx, id),
            Input(INPUT, text) => self.filter = text,
            Input(CHANNEL, text) => {
                self.find = text;
                self.channel_names();
            }
            Submit(INPUT) => {
                cx.blur();
                self.command(cx, FILTER);
            }
            Submit(CHANNEL) => {
                if let Some(&i) = self.names.first() {
                    self.pick(cx, self.channels[i].clone(), false);
                    cx.blur();
                }
            }
            Wheel(n) if cx.point.x < self.width => self.side.wheel(n),
            Wheel(n) => self.rows.wheel(n),
            Scroll(SIDE_SCROLL, n) => self.side.first = n,
            Scroll(SCROLL, n) => self.rows.first = n,
            Key(0x74) => self.refresh(cx),
            Key(0x46) if cx.ctrl => cx.focus(INPUT),
            Key(_) if matches!(cx.focused, Some(INPUT | CHANNEL)) => (),
            Key(0x43) if cx.ctrl => self.command(cx, COPY),
            Key(0x25) => self.command(cx, PREV),
            Key(0x27) => self.command(cx, NEXT),
            Key(13) => self.command(cx, DETAIL),
            Key(code) => {
                self.rows.key(code, self.records.len());
            }
            Drop(files) => {
                if let Some(path) = files.first() {
                    self.pick(cx, path.to_string_lossy().into_owned(), true);
                }
            }
            _ => (),
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture() -> Box<dyn Tool> {
    let mut view =
        Viewer { channels: vec!["Application".into(), "Security".into(), "Setup".into(), "System".into()], ..Default::default() };
    view.channel_names();
    for i in 0..7 {
        view.records.push(Record {
            date: format!("2026-01-02 12:0{}:15", 6 - i),
            level: if i == 1 { 3 } else { 4 },
            provider: "Example".into(),
            id: (100 + i).to_string(),
            record: (1000 - i).to_string(),
            computer: "Test".into(),
            xml: String::new(),
        });
    }
    view.info = "1–7".into();
    Box::new(view)
}
