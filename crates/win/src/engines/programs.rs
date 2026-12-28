//! A visit owns the two listeners. Late answers from a previous visit cannot
//! replace the current list or the user's selection.
use super::*;
use crate::screens::load::{Page, Wish};
use crate::words::either;
use tsuta_shell::system::{autorun, programs as running};

#[derive(Default)]
pub(super) struct Watch {
    visit: u64,
    pub(super) running: Option<running::Running>,
    startup: Option<autorun::Watch>,
}

pub(super) enum Update {
    Running(u64, Option<Vec<running::Group>>),
    Startup(u64, Vec<autorun::Entry>, bool),
    Switched(autorun::Key, bool, bool),
    Own(bool, bool),
    Refused(bool),
}

impl Engines {
    /// The bar, hover readings and the running-programs charts consume
    /// one timestamped sample, never a mix of three polling intervals.
    pub(super) fn watch_rings(&mut self, state: &State) {
        if self.screen_on && (state.settings.gauges || self.watched || self.program_watch.running.is_some()) {
            if self.watch.is_none() {
                self.watch = self.shell.load().watch().ok();
            }
        } else {
            self.watch = None;
        }
    }

    pub(super) fn own_entry(&self, state: &State, on: Option<bool>) {
        if !personal::allowed(self.keeps_room) || state.starts.is_none() {
            return;
        }
        let post = self.post.clone();
        self.run(move || {
            if let Some(item) = Startup::of_this(PROGRAM) {
                let success = on.is_none_or(|on| item.set(on).is_ok());
                post.put(News::Programs(Update::Own(item.is_on(), success)));
            }
        });
    }

    fn visit_programs(&mut self, page: Option<Page>, state: &mut State, reply: &mut Reply) {
        // Pressing another ring only changes the order of the current list.
        if page == Some(Page::Running) && self.program_watch.running.is_some() {
            return;
        }
        let visit = self.program_watch.visit.wrapping_add(1);
        self.program_watch = Watch { visit, ..Default::default() };
        let history = std::mem::take(&mut state.programs.history);
        state.programs = Default::default();
        if let Some(page) = page {
            let post = self.post.clone();
            match page {
                Page::Running => {
                    state.programs.history = history;
                    let list = self.shell.windows().map(|w| w.list()).unwrap_or_default();
                    self.program_watch.running = running::Running::watch(&list, &self.pins, move |rows| {
                        post.put(News::Programs(Update::Running(visit, rows)))
                    })
                    .ok();
                    state.programs.failed = self.program_watch.running.is_none();
                }
                Page::Startup => {
                    self.program_watch.startup = autorun::Watch::start(move |rows, complete| {
                        post.put(News::Programs(Update::Startup(visit, rows, complete)))
                    });
                    state.programs.failed = self.program_watch.startup.is_none();
                }
            }
            reply.change(What::Programs);
        }
        self.watch_rings(state);
    }

    pub(super) fn program_wish(&mut self, wish: Wish, state: &mut State, reply: &mut Reply) {
        let post = self.post.clone();
        match wish {
            Wish::Visit(page) => self.visit_programs(page, state, reply),
            Wish::Visible { icons, pids } => {
                if let Some(running) = &self.program_watch.running {
                    running.visible(pids);
                }
                for program in icons {
                    let key = &program.key;
                    if !state.icons.contains_key(key)
                        && !self.asked.contains(key)
                        && (program.app_id.is_some() || program.path.as_deref().is_some_and(Path::is_absolute))
                    {
                        self.programs.entry(key.clone()).or_insert_with(|| program.clone());
                        self.ask_look(key, None);
                    }
                }
            }
            _ if !personal::allowed(self.keeps_room) || state.starts.is_none() => {
                reply.say(either("체험 중에는 Windows를 바꿀 수 없어요", "Windows changes are unavailable in a trial"));
            }
            Wish::TaskManager => self.run(move || {
                let mut folder = [0; 512];
                let n = unsafe { windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut folder)) } as usize;
                if n == 0
                    || n >= folder.len()
                    || !shell_open(&HSTRING::from(format!(r"{}\Taskmgr.exe", String::from_utf16_lossy(&folder[..n]))))
                {
                    post.put(News::NotOpened);
                }
            }),
            Wish::Settings => reply.commands.push(Command::System(crate::session::Action::Page("startupapps"))),
            Wish::Close(key, ids, force) => {
                let group = state.programs.running.iter().flatten().find(|g| g.program.key == key);
                if group.is_none_or(|g| g.protected() || !g.members.iter().map(|m| m.id).eq(ids.iter().copied())) {
                    reply.say(either("프로그램이 바뀌었어요. 다시 확인해 주세요", "The program changed. Review it again."));
                    return;
                }
                self.run(move || {
                    if !running::close(&ids, force) {
                        post.put(News::Programs(Update::Refused(force)));
                    }
                });
            }
            Wish::Switch(key, on) => {
                let Some(entry) = state.programs.startup.iter().flatten().find(|e| e.key == key).cloned() else {
                    return;
                };
                if entry.settings {
                    // Only this row explicitly promises the Windows-only switch.
                    reply.commands.push(Command::System(crate::session::Action::NativePage("startupapps")));
                } else if state.programs.busy.is_none() {
                    state.programs.busy = Some(key.clone());
                    reply.change(What::Programs);
                    self.run(move || {
                        let success = autorun::switch(&entry, on).is_ok();
                        post.put(News::Programs(Update::Switched(key, on, success)));
                    });
                }
            }
        }
    }

    pub(super) fn program_update(&mut self, update: Update, state: &mut State, reply: &mut Reply) {
        let ours = |k: &autorun::Key| !k.machine && k.source == autorun::Source::Run && k.name.eq_ignore_ascii_case(PROGRAM);
        let programs = &mut state.programs;
        match update {
            Update::Running(visit, rows) if self.program_watch.visit == visit => {
                programs.failed = rows.is_none();
                programs.running = rows;
                programs.names.clear();
                for g in programs.running.iter().flatten() {
                    let key = &g.program.key;
                    if let Some(name) = self.names.get(key) {
                        programs.names.insert(key.clone(), name.clone());
                    }
                }
            }
            Update::Startup(visit, rows, complete) if self.program_watch.visit == visit => {
                if state.starts.is_some() {
                    state.starts = Some(rows.iter().any(|e| ours(&e.key) && e.on));
                }
                if !complete && !programs.failed {
                    reply.say(either("일부 시작 프로그램을 읽지 못했어요", "Some startup programs could not be read"));
                }
                programs.failed = !complete;
                programs.startup = Some(rows);
            }
            Update::Own(on, success) => {
                if state.starts.is_some() {
                    state.starts = Some(on);
                }
                if !success {
                    reply.say(words::startup_failed());
                }
                if let Some(entry) = programs.startup.iter_mut().flatten().find(|e| ours(&e.key)) {
                    entry.on = on;
                }
            }
            Update::Switched(key, on, success) => {
                if programs.busy.as_ref() == Some(&key) {
                    programs.busy = None;
                }
                if success {
                    if ours(&key) && state.starts.is_some() {
                        state.starts = Some(on);
                    }
                    if let Some(entry) = programs.startup.iter_mut().flatten().find(|e| e.key == key) {
                        entry.on = on;
                    }
                } else {
                    reply.say(words::startup_failed());
                }
            }
            Update::Refused(force) => {
                reply.say(if force {
                    either("프로그램을 끝내지 못했어요", "Could not end the program")
                } else {
                    either("창을 닫을 수 없어요", "Could not close the windows")
                });
                return;
            }
            _ => return,
        }
        reply.change(What::Programs);
    }
}
