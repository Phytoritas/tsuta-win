//! Device Manager. Sort by setup class and fetch the full driver information only on demand.
mod query;
mod setup;

use crate::{admin::*, frame::*};
use setup::{Action, Device};
use std::{collections::HashSet, ffi::OsString};

const MENU: u64 = 1;
const REFRESH: u64 = 2;
const SCAN: u64 = 3;
const HIDDEN: u64 = 4;
const FIELD: u64 = 5;
const INFO: u64 = 6;
const CHANGE: u64 = 7;
const UPDATE: u64 = 8;
const ROLLBACK: u64 = 9;
const REMOVE: u64 = 10;
const COPY: u64 = 11;
const EJECT: u64 = 12;
const PROBLEMS: u64 = 13;

pub fn open(args: &[OsString]) -> Result<Option<Box<dyn Tool>>> {
    let mut view = Manager::default();
    for arg in args {
        let s = arg.to_string_lossy();
        if s.to_ascii_lowercase().starts_with("/deviceid:") {
            view.find = s[10..].into();
        }
    }
    Ok(Some(Box::new(view)))
}

enum Reply {
    List(Result<Vec<Device>>),
    Detail(String, Result<String>),
    Change(Result<bool>),
}
enum Line {
    Class(String, usize),
    Item(usize),
}

#[derive(Default)]
struct Manager {
    devices: Vec<Device>,
    lines: Vec<Line>,
    collapsed: HashSet<String>,
    find: String,
    hidden: bool,
    problems: bool,
    error: String,
    shown: usize,
    rows: Rows,
    work: Work<Reply>,
    busy: bool,
    changing: bool,
}

impl Manager {
    fn current(&self) -> Option<&Device> {
        match self.lines.get(self.rows.selected)? {
            Line::Item(i) => self.devices.get(*i),
            _ => None,
        }
    }

    fn filter(&mut self, selected: Option<String>) {
        self.lines.clear();
        let term = self.find.to_lowercase();
        let mut class = None;
        let mut restore = None;
        let mut count = 0;
        for (i, dev) in self.devices.iter().enumerate() {
            if self.problems && !matches!(dev.problem,Some(n) if n!=0) {
                continue;
            }
            if !term.is_empty()
                && ![&dev.name, &dev.id, &dev.class, &dev.maker, &dev.version].iter().any(|s| s.to_lowercase().contains(&term))
            {
                continue;
            }
            if !matches!(class,Some(idx) if matches!(self.lines.get(idx),Some(Line::Class(name,_)) if name==&dev.class)) {
                class = Some(self.lines.len());
                self.lines.push(Line::Class(dev.class.clone(), 0));
            }
            if let Line::Class(_, n) = &mut self.lines[class.unwrap()] {
                *n += 1;
            }
            count += 1;
            if !term.is_empty() || !self.collapsed.contains(&dev.class) {
                if selected.as_ref() == Some(&dev.id) {
                    restore = Some(self.lines.len());
                }
                self.lines.push(Line::Item(i));
            }
        }
        self.rows.show(restore.unwrap_or_default());
        self.shown = count;
    }

    fn hidden_label(&self) -> &'static str {
        if self.hidden { tr("연결된 장치만", "Present only") } else { tr("숨긴 장치 표시", "Show hidden") }
    }

    fn refresh(&mut self, cx: &Context) {
        self.busy = true;
        let hidden = self.hidden;
        self.work.run(cx, move || Reply::List(setup::list(hidden)));
    }

    fn replies(&mut self, cx: &Context) {
        while let Some(reply) = self.work.receive() {
            self.busy = false;
            match reply {
                Reply::List(Ok(items)) => {
                    let selected = self.current().map(|d| d.id.clone());
                    self.error.clear();
                    self.devices = items;
                    self.filter(selected);
                }
                Reply::List(Err(e)) => self.error = e,
                Reply::Detail(name, Ok(details)) => {
                    let _ = cx.prompt(&name, &details, true);
                }
                Reply::Detail(_, Err(e)) => failed(cx, &e),
                Reply::Change(result) => {
                    self.changing = false;
                    match result {
                        Err(e) => failed(cx, &e),
                        Ok(true) => cx.notice(
                            &self.title(),
                            tr(
                                "변경을 적용하려면 Windows를 다시 시작해 주세요",
                                "Restart Windows to finish applying the change.",
                            ),
                        ),
                        Ok(false) => (),
                    }
                    self.refresh(cx);
                }
            }
        }
    }

    fn toggle(&mut self) {
        let index = self.rows.selected;
        if let Some(Line::Class(name, _)) = self.lines.get(index)
            && self.find.is_empty()
        {
            if !self.collapsed.remove(name) {
                self.collapsed.insert(name.clone());
            }
            self.filter(None);
            self.rows.show(index);
        }
    }

    fn command(&mut self, cx: &Context, id: u64) {
        if self.busy {
            return;
        }
        match id {
            REFRESH => self.refresh(cx),
            HIDDEN => {
                self.hidden = !self.hidden;
                self.refresh(cx);
            }
            PROBLEMS => {
                self.problems = !self.problems;
                self.filter(None);
            }
            SCAN => {
                self.busy = true;
                self.changing = true;
                self.work.run(cx, || Reply::Change(setup::rescan()));
            }
            MENU => {
                let mut items = vec![(
                    PROBLEMS,
                    if self.problems {
                        tr("모든 장치", "All devices")
                    } else {
                        tr("문제 있는 장치", "Devices with problems")
                    },
                )];
                items.push((SCAN, tr("하드웨어 변경 검색", "Scan hardware")));
                items.push((HIDDEN, self.hidden_label()));
                if let Some(dev) = self.current() {
                    items.extend([(INFO, tr("속성", "Properties")), (COPY, tr("인스턴스 ID 복사", "Copy instance ID"))]);
                    if dev.problem.is_some() {
                        items.extend([
                            (CHANGE, if dev.disabled() { tr("사용", "Enable") } else { tr("사용 안 함", "Disable") }),
                            (UPDATE, tr("드라이버 업데이트", "Update driver")),
                            (ROLLBACK, tr("드라이버 롤백", "Roll back driver")),
                            (EJECT, tr("꺼내기", "Eject")),
                        ]);
                    }
                    items.push((REMOVE, tr("장치 제거", "Uninstall device")));
                }
                if let Some(id) = command_menu(cx, Window::Devices, items) {
                    self.command(cx, id);
                }
            }
            _ => {
                let Some(dev) = self.current() else {
                    if id == INFO {
                        self.toggle();
                    }
                    return;
                };
                let instance = dev.id.clone();
                let name = dev.name.clone();
                let (action, title) = match id {
                    INFO => {
                        self.busy = true;
                        self.work.run(cx, move || Reply::Detail(name, setup::properties(&instance)));
                        return;
                    }
                    COPY => {
                        cx.copy(&instance);
                        return;
                    }
                    CHANGE if dev.disabled() => (Action::Enable, tr("장치를 사용할까요?", "Enable device?")),
                    CHANGE => (Action::Disable, tr("장치 사용을 중지할까요?", "Disable device?")),
                    UPDATE => (Action::Update, tr("드라이버를 업데이트할까요?", "Update driver?")),
                    ROLLBACK => (Action::Rollback, tr("이전 드라이버로 돌아갈까요?", "Roll back driver?")),
                    REMOVE => (Action::Uninstall, tr("장치를 제거할까요?", "Uninstall device?")),
                    EJECT => (Action::Eject, tr("장치를 꺼낼까요?", "Eject device?")),
                    _ => return,
                };
                if cx.confirm(title, &format!("{name}\n{instance}")) {
                    let hwnd = cx.hwnd.0 as isize;
                    self.busy = true;
                    self.changing = true;
                    self.work.run(cx, move || Reply::Change(setup::change(&instance, action, hwnd)));
                }
            }
        }
    }
}

impl Tool for Manager {
    fn title(&self) -> String {
        tr("장치 관리자", "Device Manager").into()
    }
    fn can_close(&mut self, _: &mut Context) -> bool {
        !self.changing
    }
    fn draw(&mut self, ui: &mut Ui<'_>) {
        let area = ui.area.inset(10.0, 6.0);
        let buttons = [
            (MENU, tr("메뉴", "Menu"), 62.0),
            (REFRESH, "↻", 36.0),
            (SCAN, tr("하드웨어 변경 검색", "Scan hardware"), 133.0),
            (HIDDEN, self.hidden_label(), 115.0),
        ];
        let rest = bar(ui, area, if area.w < 540.0 { &buttons[..2] } else { &buttons });
        ui.field(rest, FIELD, &self.find, tr("장치, 제조업체, 드라이버 찾기", "Find a device, manufacturer or driver"));
        let mut list = body(area);
        let w = list.w - 11.0;
        let (a, b, c) = (w * 0.48, w * 0.18, w * 0.18);
        let d = w - a - b - c;
        let mut x = list.x;
        for (title, width) in [
            (tr("장치", "Device"), a),
            (tr("제조업체", "Manufacturer"), b),
            (tr("드라이버", "Driver"), c),
            (tr("상태", "Status"), d),
        ] {
            ui.label(Rect::new(x + 7.0, list.y, width, ROW), title);
            x += width;
        }
        list.y += ROW;
        list.h -= ROW;
        self.rows.draw(ui, list, self.lines.len(), SCROLL, |ui, r, i, selected| {
            let id = FIRST + i as u64;
            match &self.lines[i] {
                Line::Class(name, n) => ui.tree(
                    r,
                    id,
                    &format!("{name}  ·  {n}{}", tr("개", "")),
                    0,
                    self.find.is_empty().then(|| !self.collapsed.contains(name)),
                    selected,
                ),
                Line::Item(i) => {
                    let dev = &self.devices[*i];
                    ui.columns(
                        r,
                        id,
                        &[(&format!("      {}", dev.name), a), (&dev.maker, b), (&dev.version, c), (&dev.state(), d)],
                        selected,
                    );
                }
            }
        });
        if self.busy {
            status(ui, area, tr("확인 중", "Working"));
        } else if self.error.is_empty() {
            status(
                ui,
                area,
                &format!("{}    {}", quantity(self.shown, "장치", "device"), self.current().map_or("", |d| d.id.as_str())),
            );
        } else {
            status(ui, area, &self.error);
        }
    }

    fn event(&mut self, cx: &mut Context, event: Event) {
        use Event::*;
        let double = matches!(event, Double(_));
        let right = matches!(event, Right(_));
        match event {
            Start => self.refresh(cx),
            Tick => self.replies(cx),
            Click(i) | Double(i) | Right(i) if i >= FIRST => {
                self.rows.show((i - FIRST) as usize);
                if right {
                    self.command(cx, MENU);
                } else if self.current().is_none() && !double {
                    self.toggle();
                } else if double && self.current().is_some() {
                    self.command(cx, INFO);
                }
            }
            Click(id) => self.command(cx, id),
            Input(FIELD, text) => {
                self.find = text;
                self.filter(None);
            }
            Submit(FIELD) => cx.blur(),
            Wheel(n) => self.rows.wheel(n),
            Scroll(SCROLL, n) => self.rows.first = n,
            Key(0x74) => self.command(cx, REFRESH),
            Key(0x46) if cx.ctrl => cx.focus(FIELD),
            Key(_) if cx.focused == Some(FIELD) => (),
            Key(13) => self.command(cx, INFO),
            Key(0x2e) => self.command(cx, REMOVE),
            Key(0x43) if cx.ctrl => self.command(cx, COPY),
            Key(code) => {
                self.rows.key(code, self.lines.len());
            }
            _ => (),
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture() -> Box<dyn Tool> {
    let mut view = Manager::default();
    for (class, name, code) in
        [("Displays", "Display", 0), ("Keyboards", "Keyboard", 0), ("Storage", "Drive", 0), ("Storage", "Adapter", 22)]
    {
        view.devices.push(Device {
            id: format!("Example\\{name}"),
            name: name.into(),
            class: class.into(),
            maker: "Example".into(),
            problem: Some(code),
            version: "1.0.0".into(),
        });
    }
    view.filter(None);
    Box::new(view)
}
