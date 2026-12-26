use super::actions::{self, Action, Affinity};
use super::table::Key;
use super::{Page, Tasks};
use crate::frame::{Context, Tool, tr};
use tsuta_shell::system::{autorun, programs::Id};
use windows::Win32::System::Threading::*;

const PRIMARY: u64 = 1;
const CLOSE: u64 = 2;
const RESTART: u64 = 3;
const EFFICIENCY: u64 = 4;
const PRIORITY: u64 = 5;
const AFFINITY: u64 = 6;
const DUMP: u64 = 7;
const LOCATION: u64 = 8;
const DETAILS: u64 = 9;
const COPY: u64 = 10;
const PROPERTIES: u64 = 11;

fn launch(text: String) -> Result<(), String> {
    if tsuta_shell::run::open(&text, false) {
        Ok(())
    } else {
        Err(tr("항목을 열지 못했어요.", "Could not open the item.").into())
    }
}

impl Tasks {
    fn job(&mut self, cx: &Context, task: impl FnOnce() -> Result<(), String> + Send + 'static) {
        if self.busy {
            return;
        }
        self.error = None;
        match self.monitor.job(cx.hwnd.0 as isize, task) {
            Ok(()) => self.busy = true,
            Err(e) => cx.notice(&self.title(), &e),
        }
    }

    pub(super) fn run(&mut self, cx: &Context) {
        if let Some(text) = cx.prompt(tr("새 작업 실행", "Run new task"), "", false)
            && !text.trim().is_empty()
        {
            self.job(cx, move || launch(text));
        }
    }

    pub(super) fn primary(&self) -> Option<&'static str> {
        Some(match self.table.selected.as_ref()? {
            Key::Process(_) => tr("작업 끝내기", "End task"),
            Key::Group(..) if self.table.expanded.contains(self.table.selected.as_ref()?) => tr("접기", "Collapse"),
            Key::Group(..) => tr("펼치기", "Expand"),
            Key::Session(_) => tr("프로세스 보기", "Show processes"),
            Key::Startup(key) => {
                let entry = self.startup.iter().find(|s| s.key == *key)?;
                if entry.settings {
                    tr("설정에서 변경", "Open Settings")
                } else if entry.on {
                    tr("사용 안 함", "Disable")
                } else {
                    tr("사용", "Enable")
                }
            }
            Key::Service(name) => {
                let service = self.services.iter().find(|s| s.name == *name)?;
                if service.stopped() {
                    tr("시작", "Start")
                } else if service.stoppable() {
                    tr("중지", "Stop")
                } else {
                    return None;
                }
            }
        })
    }

    pub(super) fn menu(&mut self, cx: &mut Context) {
        let Some(key) = self.table.selected.as_ref() else {
            return;
        };
        let mut menu = Vec::new();
        if let Some(primary) = self.primary() {
            menu.push((PRIMARY, primary));
        }
        match key {
            Key::Process(_) => {
                menu.extend([
                    (CLOSE, tr("창 닫기", "Close windows")),
                    (RESTART, tr("앱 다시 시작", "Restart app")),
                    (0, ""),
                    (EFFICIENCY, tr("효율성 모드…", "Efficiency mode…")),
                    (PRIORITY, tr("우선순위 설정…", "Set priority…")),
                    (AFFINITY, tr("CPU 선호도 설정…", "Set CPU affinity…")),
                    (DUMP, tr("진단 덤프 만들기…", "Create diagnostic dump…")),
                    (0, ""),
                    (LOCATION, tr("파일 위치 열기", "Open file location")),
                ]);
                if self.page == Page::Processes {
                    menu.push((DETAILS, tr("세부 정보로 이동", "Go to details")));
                }
            }
            Key::Startup(key) => {
                if self.startup.iter().any(|s| s.key == *key && s.program.path.is_some()) {
                    menu.push((LOCATION, tr("파일 위치 열기", "Open file location")));
                }
            }
            Key::Service(name) => {
                if let Some(service) = self.services.iter().find(|s| s.name == *name) {
                    if service.stoppable() {
                        menu.push((RESTART, tr("다시 시작", "Restart")));
                    }
                    if service.pid != 0 {
                        menu.push((DETAILS, tr("프로세스 보기", "Show process")));
                    }
                }
            }
            _ => {}
        }
        menu.push((PROPERTIES, tr("정보 보기", "Show information")));
        menu.push((COPY, tr("행 복사\tCtrl+C", "Copy row\tCtrl+C")));
        if let Some(item) = cx.menu(&menu) {
            self.choose(cx, item);
        }
    }

    fn text(&self) -> Option<String> {
        let row = self.table.rows.get(self.table.position()?)?;
        Some(row.cells.iter().map(|v| v.format()).collect::<Vec<_>>().join("\t"))
    }

    pub(super) fn copy(&self, cx: &Context) {
        if let Some(text) = self.text() {
            cx.copy(&text);
        }
    }

    pub(super) fn perform_primary(&mut self, cx: &mut Context) {
        if self.primary().is_some() {
            self.choose(cx, PRIMARY);
        }
    }

    pub(super) fn activate(&mut self, cx: &mut Context) {
        match self.table.selected {
            Some(Key::Group(..) | Key::Session(_)) => self.choose(cx, PRIMARY),
            Some(Key::Process(_)) if self.page == Page::Processes => self.choose(cx, DETAILS),
            Some(_) => self.choose(cx, PROPERTIES),
            _ => {}
        }
    }

    fn choose(&mut self, cx: &mut Context, item: u64) {
        let Some(key) = self.table.selected.clone() else {
            return;
        };
        if item == COPY {
            self.copy(cx);
            return;
        }
        if item == PROPERTIES {
            if let Some(index) = self.table.position() {
                let row = &self.table.rows[index];
                let body = self
                    .page
                    .columns()
                    .iter()
                    .zip(&row.cells)
                    .map(|((name, _), value)| format!("{name}    {}", value.format()))
                    .collect::<Vec<_>>()
                    .join("\n");
                cx.notice(self.page.title(), &body);
            }
            return;
        }
        if self.busy {
            return;
        }
        match key {
            Key::Group(..) => self.expand(key),
            Key::Session(id) => {
                self.change(cx, Page::Details);
                self.table.session = Some(id);
                self.rebuild();
            }
            Key::Startup(key) => {
                let Some(entry) = self.startup.iter().find(|s| s.key == key).cloned() else {
                    return;
                };
                if item == LOCATION {
                    if let Some(path) = entry.program.path.clone() {
                        self.job(cx, move || actions::locate(&path));
                    }
                } else if entry.settings {
                    self.job(cx, || launch("ms-settings:startupapps".into()));
                } else {
                    let question = if entry.on {
                        tr("로그인할 때 이 앱을 시작하지 않을까요?", "Disable this app at sign-in?")
                    } else {
                        tr("로그인할 때 이 앱을 시작할까요?", "Enable this app at sign-in?")
                    };
                    if cx.confirm(self.page.title(), &format!("{}\n\n{question}", entry.label)) {
                        self.job(cx, move || autorun::switch(&entry, !entry.on).map_err(|e| e.to_string()));
                    }
                }
            }
            Key::Service(name) => {
                let Some(service) = self.services.iter().find(|s| s.name == name).cloned() else {
                    return;
                };
                if item == DETAILS {
                    if let Some(p) = self.sample.rows.iter().find(|p| p.id.pid == service.pid) {
                        self.details(cx, p.id);
                    } else {
                        cx.notice(self.page.title(), &actions::unavailable());
                    }
                    return;
                }
                let question = if item == RESTART {
                    tr("서비스를 다시 시작할까요?", "Restart the service?")
                } else if service.stopped() {
                    tr("서비스를 시작할까요?", "Start the service?")
                } else {
                    tr("서비스를 중지할까요?", "Stop the service?")
                };
                if cx.confirm(self.page.title(), &format!("{} ({})\n\n{question}", service.display, service.name)) {
                    self.job(cx, move || service.change(item == RESTART));
                }
            }
            Key::Process(id) => {
                if item == DETAILS {
                    self.details(cx, id);
                    return;
                }
                let Some(process) = self.sample.rows.iter().find(|p| p.id == id) else {
                    return;
                };
                let name = format!("{}  ·  PID {}", process.name, id.pid);
                match command(cx, id, &name, item) {
                    Ok(Some(action)) => self.job(cx, move || actions::apply(id, action)),
                    Ok(None) => {}
                    Err(error) => cx.notice(&name, &error),
                }
            }
        }
    }

    fn details(&mut self, cx: &mut Context, id: Id) {
        self.change(cx, Page::Details);
        self.table.selected = Some(Key::Process(id));
        if let Some(index) = self.table.position() {
            self.table.first = index;
        }
    }
}

fn command(cx: &Context, id: Id, name: &str, item: u64) -> Result<Option<Action>, String> {
    let action = match item {
        PRIMARY
            if cx.confirm(
                name,
                tr("강제로 끝내면 저장하지 않은 작업이 사라질 수 있어요. 끝낼까요?", "End this task? Unsaved work may be lost."),
            ) =>
        {
            Action::End
        }
        CLOSE => Action::Close,
        RESTART
            if cx.confirm(
                name,
                tr(
                    "저장하지 않은 작업이 사라질 수 있어요. 앱을 강제로 끝내고 시작 인수 없이 다시 열까요?",
                    "End this app and reopen it without launch arguments? Unsaved work may be lost.",
                ),
            ) =>
        {
            Action::Restart
        }
        EFFICIENCY => {
            let active = actions::efficient(id)?;
            let question = if active {
                tr("효율성 모드를 끌까요?", "Turn off efficiency mode?")
            } else {
                tr(
                    "효율성 모드를 켜면 응답이 느려질 수 있어요. 켤까요?",
                    "Enable efficiency mode? The app may respond more slowly.",
                )
            };
            if !cx.confirm(name, question) {
                return Ok(None);
            }
            Action::Efficiency(!active)
        }
        PRIORITY => {
            let current = actions::priority(id)?;
            let values = [
                (IDLE_PRIORITY_CLASS, tr("낮음", "Low")),
                (BELOW_NORMAL_PRIORITY_CLASS, tr("보통 이하", "Below normal")),
                (NORMAL_PRIORITY_CLASS, tr("보통", "Normal")),
                (ABOVE_NORMAL_PRIORITY_CLASS, tr("보통 이상", "Above normal")),
                (HIGH_PRIORITY_CLASS, tr("높음", "High")),
                (REALTIME_PRIORITY_CLASS, tr("실시간", "Realtime")),
            ];
            let labels = values.map(|(v, text)| if v.0 == current { format!("✓  {text}") } else { text.to_string() });
            let menu = labels.iter().enumerate().map(|(i, s)| (1 + i as u64, s.as_str())).collect::<Vec<_>>();
            let Some(choice) = cx.menu(&menu) else {
                return Ok(None);
            };
            let (value, label) = values[choice as usize - 1];
            let question = tr(
                "우선순위를 변경하면 다른 앱이 느려질 수 있어요. 변경할까요?",
                "Change priority? Other apps may respond more slowly.",
            );
            if current == value.0 || !cx.confirm(name, &format!("{label}\n\n{question}")) {
                return Ok(None);
            }
            Action::Priority(value)
        }
        AFFINITY => {
            let masks = Affinity::read(id)?;
            let Some(text) = cx.prompt(&format!("{name}  ·  {}", masks.title()), &masks.ranges(false), false) else {
                return Ok(None);
            };
            let Some(set) = masks.parse(&text) else {
                return Err(tr(
                    "사용 가능한 CPU 번호나 범위를 쉼표로 구분해 입력해 주세요.",
                    "Enter available CPU numbers or ranges, separated by commas.",
                )
                .into());
            };
            Action::Affinity(set)
        }
        DUMP => {
            if !cx.confirm(
                name,
                tr(
                    "진단 덤프에는 개인 정보가 들어갈 수 있어요. 새 파일에 저장할까요?",
                    "Diagnostic dumps can contain private information. Save to a new file?",
                ),
            ) {
                return Ok(None);
            }
            let Some(path) = cx.save_file("dmp", &format!("task-{}.dmp", id.pid)) else {
                return Ok(None);
            };
            Action::Dump(path)
        }
        LOCATION => Action::Locate,
        _ => return Ok(None),
    };
    Ok(Some(action))
}
