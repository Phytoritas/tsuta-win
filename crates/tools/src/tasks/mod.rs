//! Native task manager. Only visible rows are turned into strings.
mod actions;
#[cfg(test)]
mod fixture;
mod gpu;
#[cfg(test)]
mod hosted;
mod icons;
mod menu;
mod performance;
mod sample;
mod system;
mod table;
mod view;
mod worker;

use crate::frame::{Context, Event, Tool, Ui, tr};
use performance::{COUNT, GRAPH, History};
use sample::Snapshot;
use std::ffi::OsString;
use system::{Service, Session};
use table::{Key, Table};
use tsuta_shell::system::autorun;
use view::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use worker::{Mode, Monitor, Update};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Processes,
    Performance,
    Startup,
    Users,
    Details,
    Services,
}
const PAGES: [Page; 6] = [Page::Processes, Page::Performance, Page::Startup, Page::Users, Page::Details, Page::Services];

pub(crate) fn page_request(args: &[OsString]) -> usize {
    for arg in args {
        let Some(text) = arg.to_str() else {
            continue;
        };
        let page = match text.to_ascii_lowercase().as_str() {
            "/startup" | "/startupapps" => Page::Startup,
            "/performance" => Page::Performance,
            "/users" => Page::Users,
            "/details" => Page::Details,
            "/services" => Page::Services,
            "/processes" => Page::Processes,
            _ => continue,
        };
        return page as usize + 1;
    }
    // A launch marker such as /7 may also precede /Startup.
    0
}

fn requested(number: usize) -> Option<Page> {
    PAGES.get(number.checked_sub(1)?).copied()
}

fn initial(args: &[OsString]) -> Page {
    requested(page_request(args)).unwrap_or(Page::Processes)
}

pub fn open(args: &[OsString]) -> Result<Option<Box<dyn Tool>>, String> {
    Ok(Some(Box::new(Tasks::new(Monitor::begin()?, initial(args)))))
}

struct Tasks {
    icons: icons::Icons,
    monitor: Monitor,
    sample: Snapshot,
    history: History,
    table: Table,
    page: Page,
    paused: bool,
    visible: bool,
    busy: bool,
    loading: bool,
    complete: bool,
    error: Option<String>,
    services: Vec<Service>,
    pending_service: Option<Service>,
    sessions: Vec<Session>,
    startup: Vec<autorun::Entry>,
}

impl Tasks {
    fn new(monitor: Monitor, page: Page) -> Self {
        let mut tasks = Self {
            icons: icons::Icons::default(),
            monitor,
            sample: Snapshot::default(),
            history: History::default(),
            page,
            paused: false,
            visible: false,
            busy: false,
            loading: matches!(page, Page::Startup | Page::Users | Page::Services),
            complete: true,
            error: None,
            table: Table::default(),
            services: Vec::new(),
            pending_service: None,
            sessions: Vec::new(),
            startup: Vec::new(),
        };
        tasks.table.reset(page);
        tasks
    }

    fn update(&mut self, cx: &Context) {
        let mode = Mode { page: self.page, paused: self.paused, visible: self.visible, hwnd: cx.hwnd.0 as isize };
        if let Err(error) = self.monitor.mode(mode) {
            self.error = Some(error);
            self.loading = false;
        }
    }

    fn tick(&mut self, cx: &Context) {
        let mut rebuild = false;
        if let Some(reading) = self.monitor.reading()
            && self.visible
            && !matches!(self.page, Page::Startup | Page::Services)
        {
            if matches!(self.page, Page::Processes | Page::Details | Page::Performance) {
                self.loading = false;
                self.error = None;
            }
            let fresh = reading.sample.filter(|_| reading.at.elapsed() < sample::MAX_INTERVAL);
            if fresh.is_none() {
                self.error = Some(tr("프로세스 목록을 새로 고치지 못했어요.", "Could not refresh the process list.").into());
            }
            self.sample = fresh.unwrap_or_default();
            self.history.add(reading.at, &self.sample);
            rebuild = matches!(self.page, Page::Processes | Page::Details | Page::Users);
        }
        let mut finished = false;
        for update in self.monitor.messages() {
            match update {
                Update::Startup(rows, complete) if self.page == Page::Startup => {
                    self.error = None;
                    self.complete = complete;
                    self.startup = rows;
                }
                Update::Services(rows) if self.page == Page::Services => match rows {
                    Ok(rows) => {
                        self.error = None;
                        self.services = rows;
                    }
                    Err(e) => self.error = Some(e),
                },
                Update::Sessions(rows) if self.page == Page::Users => match rows {
                    Ok(rows) => {
                        self.error = None;
                        self.sessions = rows;
                    }
                    Err(e) => self.error = Some(e),
                },
                Update::Finished(result) => {
                    self.busy = false;
                    finished = true;
                    if let Err(e) = result {
                        cx.notice(&self.title(), &e);
                    }
                    continue;
                }
                _ => continue,
            }
            self.loading = false;
            rebuild = true;
        }
        if finished {
            self.update(cx);
        }
        if rebuild {
            self.rebuild();
            self.select_pending_service();
        }
    }

    fn select_pending_service(&mut self) {
        let Some(service) = self.pending_service.take() else { return };
        // A process started after service enumeration is a reused PID.
        if let Some(index) = self.table.rows.iter().position(|row| {
            matches!(row.key, Key::Process(id) if id.pid == service.pid && id.started != 0 && id.started <= service.observed)
        }) {
            self.table.select(index);
            self.table.first = index;
        } else {
            self.error = Some(actions::unavailable());
        }
    }

    fn change(&mut self, cx: &mut Context, page: Page) {
        self.pending_service = None;
        if matches!(page, Page::Startup | Page::Services) && !self.sample.rows.is_empty() {
            self.sample = Snapshot::default();
            self.history.add(std::time::Instant::now(), &self.sample);
        }
        self.page = page;
        self.table.reset(page);
        self.history.focus = None;
        self.error = None;
        self.loading = self.sample.rows.is_empty() || matches!(page, Page::Startup | Page::Users | Page::Services);
        cx.blur();
        self.update(cx);
        self.rebuild();
    }

    fn expand(&mut self, group: Key) {
        if !self.table.expanded.remove(&group) {
            self.table.expanded.insert(group);
        }
        self.rebuild();
    }

    fn click(&mut self, cx: &mut Context, id: u64, double: bool, right: bool) {
        if (right || double) && id < ROW {
            return;
        }
        if let Some(page) = id.checked_sub(TABS).and_then(|i| PAGES.get(i as usize)) {
            self.change(cx, *page);
        } else if id >= ROW {
            let Some(key) = self.table.hits.get(&id).cloned() else {
                return;
            };
            if !self.table.rows.iter().any(|r| r.key == key) {
                return;
            }
            self.table.selected = Some(key.clone());
            if right {
                self.menu(cx);
            } else if matches!(key, Key::Group(..)) {
                if !double {
                    self.expand(key);
                }
            } else if double {
                self.activate(cx);
            }
        } else if (GRAPH..GRAPH + COUNT as u64).contains(&id) {
            let index = (id - GRAPH) as usize;
            self.history.focus = (self.history.focus != Some(index)).then_some(index);
        } else if (HEADER..GRAPH).contains(&id) {
            let index = (id - HEADER) as usize;
            self.table.reverse = if self.table.sort == index {
                !self.table.reverse
            } else {
                matches!(self.page, Page::Processes | Page::Details | Page::Users) && index > 1
            };
            self.table.sort = index;
            self.table.first = 0;
            self.rebuild();
        } else {
            match id {
                MENU => {
                    let items = PAGES.iter().enumerate().map(|(i, page)| (TABS + i as u64, page.title())).collect::<Vec<_>>();
                    if let Some(id) = cx.menu(&items) {
                        self.click(cx, id, false, false);
                    }
                }
                RUN => self.run(cx),
                PAUSE => {
                    if self.page != Page::Startup {
                        self.paused = !self.paused;
                    }
                    self.update(cx);
                }
                CLEAR => {
                    self.table.session = None;
                    self.search(String::new());
                    cx.blur();
                }
                MORE => self.menu(cx),
                PRIMARY => self.perform_primary(cx),
                GROUPING => {
                    self.table.flat = !self.table.flat;
                    self.table.first = 0;
                    self.rebuild();
                }
                PREV => self.table.offset = self.table.offset.saturating_sub(1),
                NEXT => self.table.offset += 1,
                ALL => self.history.focus = None,
                _ => {}
            }
        }
    }

    fn search(&mut self, text: String) {
        self.table.search = text;
        self.table.first = 0;
        self.rebuild();
    }

    fn key(&mut self, cx: &mut Context, key: VIRTUAL_KEY) {
        if let Some(id) = cx.focused.filter(|&id| id >= ROW)
            && let Some(target) = self.table.hits.get(&id).filter(|key| self.table.rows.iter().any(|r| &r.key == *key))
        {
            self.table.selected = Some(target.clone());
        }
        let index = self.table.position();
        let total = self.table.rows.len();
        let page = self.table.visible.max(1);
        let last = total.saturating_sub(1);
        let next = match key {
            VK_TAB if cx.ctrl => {
                let i = PAGES.iter().position(|&p| p == self.page).unwrap_or_default();
                self.change(cx, PAGES[(i + if cx.shift { PAGES.len() - 1 } else { 1 }) % PAGES.len()]);
                return;
            }
            VK_F if cx.ctrl && self.page != Page::Performance => {
                cx.focus(SEARCH);
                return;
            }
            VK_G if cx.ctrl && self.page == Page::Processes => {
                self.click(cx, GROUPING, false, false);
                return;
            }
            VK_N if cx.ctrl => {
                self.run(cx);
                return;
            }
            VK_C if cx.ctrl => {
                self.copy(cx);
                return;
            }
            VK_F5 => {
                self.error = None;
                self.update(cx);
                return;
            }
            VK_ESCAPE => {
                if self.history.focus.is_some() {
                    self.history.focus = None;
                } else if self.table.session.is_some() || !self.table.search.is_empty() {
                    self.click(cx, CLEAR, false, false);
                } else {
                    self.table.selected = None;
                    cx.blur();
                }
                return;
            }
            VK_UP => index.map_or(last, |v| v.saturating_sub(1)),
            VK_DOWN => index.map_or(0, |v| (v + 1).min(last)),
            VK_HOME => 0,
            VK_END => last,
            VK_PRIOR => index.unwrap_or(self.table.first).saturating_sub(page),
            VK_NEXT => (index.unwrap_or(self.table.first) + page).min(last),
            VK_RETURN => {
                self.activate(cx);
                return;
            }
            VK_DELETE if matches!(self.table.selected, Some(Key::Process(_))) => {
                self.perform_primary(cx);
                return;
            }
            VK_APPS | VK_F10 if key == VK_APPS || cx.shift => {
                self.menu(cx);
                return;
            }
            VK_LEFT | VK_RIGHT => {
                if let Some(group @ Key::Group(..)) = &self.table.selected
                    && (key == VK_RIGHT) != self.table.expanded.contains(group)
                {
                    self.expand(group.clone());
                }
                return;
            }
            _ => return,
        };
        if total > 0 {
            cx.blur();
            self.table.select(next);
        }
    }
}

impl Tool for Tasks {
    fn title(&self) -> String {
        tr("작업 관리자", "Task Manager").into()
    }
    fn size(&self) -> (i32, i32) {
        (1060, 678)
    }
    fn draw(&mut self, ui: &mut Ui<'_>) {
        self.paint(ui);
    }
    fn event(&mut self, cx: &mut Context, event: Event) {
        match event {
            Event::Start => self.loading = true,
            Event::Visibility(visible) if self.visible != visible => {
                self.visible = visible;
                self.update(cx);
            }
            Event::Reopen(number) => {
                if let Some(page) = requested(number)
                    && page != self.page
                {
                    self.change(cx, page);
                }
            }
            Event::Tick => self.tick(cx),
            Event::Input(SEARCH, text) => self.search(text),
            Event::Submit(SEARCH) => {
                cx.blur();
                self.table.select(0);
            }
            Event::Click(id) => self.click(cx, id, false, false),
            Event::Right(id) => self.click(cx, id, false, true),
            Event::Double(id) => self.click(cx, id, true, false),
            Event::Wheel(n) => {
                self.table.first = self.table.first.saturating_add_signed(-(n as isize) * 3);
            }
            Event::Scroll(SCROLL, first) => self.table.first = first,
            Event::Key(key) => self.key(cx, VIRTUAL_KEY(key)),
            _ => {}
        }
    }
    fn can_close(&mut self, cx: &mut Context) -> bool {
        if self.busy {
            cx.notice(&self.title(), tr("진행 중인 작업이 끝나면 닫을 수 있어요.", "Close after the current action finishes."));
        }
        !self.busy
    }
}
