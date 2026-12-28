use super::Page;
use super::sample::{MAX_INTERVAL, Meter, Snapshot};
use super::system::{self, Service, Session};
use crate::frame::wake;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tsuta_shell::system::autorun;

pub(super) enum Update {
    Services(Result<Vec<Service>, String>),
    Sessions(Result<Vec<Session>, String>),
    Startup(Vec<autorun::Entry>, bool),
    Finished(Result<(), String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Mode {
    pub page: Page,
    pub paused: bool,
    pub visible: bool,
    pub hwnd: isize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    Counters,
    Inventory,
}

impl Lane {
    fn active(self, mode: Mode) -> bool {
        mode.visible
            && match self {
                Self::Counters => matches!(mode.page, Page::Processes | Page::Details | Page::Users | Page::Performance),
                Self::Inventory => matches!(mode.page, Page::Users | Page::Services),
            }
    }

    fn interval(self) -> Duration {
        Duration::from_secs(if self == Self::Counters { 1 } else { 3 })
    }
}

fn deadline(target: Instant, now: Instant, period: Duration) -> Instant {
    let next = target + period;
    if next > now { next } else { now + period }
}

// One thread per data source. Service and session enumeration can block
// independently of the process snapshot. Neither worker polls while hidden.
fn watch(commands: Receiver<Mode>, lane: Lane, mut sample: impl FnMut(Option<Mode>)) {
    let mut current: Option<Mode> = None;
    let mut due: Option<Instant> = None;
    loop {
        let request = match due {
            Some(at) => commands.recv_timeout(at.saturating_duration_since(Instant::now())),
            None => commands.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let target = match request {
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => due.unwrap(),
            Ok(mode) => {
                if !lane.active(mode) {
                    if current.take().is_some() {
                        sample(None);
                    }
                    due = None;
                    continue;
                }
                if let Some(before) = current.replace(mode) {
                    // An identical command is an explicit refresh (also
                    // supported while paused). Views share one time series.
                    if mode.paused && !before.paused {
                        due = None;
                        continue;
                    }
                    if lane == Lane::Counters && before.page != mode.page && before.paused == mode.paused {
                        continue;
                    }
                }
                Instant::now()
            }
        };
        let mode = current.unwrap();
        sample(Some(mode));
        due = (!mode.paused).then(|| deadline(target, Instant::now(), lane.interval()));
    }
}

pub(super) struct Reading {
    pub at: Instant,
    pub sample: Option<Snapshot>,
}

impl Reading {
    fn new(meter: &mut Meter) -> Self {
        let begin = Instant::now();
        let sample = meter.read();
        let at = meter.at.filter(|at| *at >= begin).unwrap_or(begin);
        Self { at, sample: sample.filter(|_| at.elapsed() < MAX_INTERVAL) }
    }
}

pub(super) struct Monitor {
    change: Sender<Mode>,
    inventory: Sender<Mode>,
    latest: Arc<Mutex<Option<Reading>>>,
    messages: Receiver<Update>,
    post: Sender<Update>,
    startup: Option<Startup>,
}

struct Startup {
    _watch: autorun::Watch,
    rows: Receiver<Update>,
}

impl Monitor {
    #[cfg(test)]
    pub fn idle() -> Self {
        let (post, messages) = mpsc::channel();
        Self { change: mpsc::channel().0, inventory: mpsc::channel().0, latest: Arc::default(), post, messages, startup: None }
    }

    pub fn begin() -> Result<Self, String> {
        let (change, commands) = mpsc::channel::<Mode>();
        let latest = Arc::new(Mutex::new(None));
        let pending = latest.clone();
        let (post, messages) = mpsc::channel();
        std::thread::Builder::new()
            .name("task counters".into())
            .spawn(move || {
                let mut meter = Meter::default();
                watch(commands, Lane::Counters, |mode| {
                    let Some(mode) = mode else {
                        meter = Meter::default();
                        *pending.lock().unwrap() = None;
                        return;
                    };
                    if meter.at.is_none() {
                        meter.enable_graphics();
                    }
                    // Keep only the newest complete snapshot. Do not hold
                    // the mailbox lock while sampling a busy machine.
                    let reading = Reading::new(&mut meter);
                    *pending.lock().unwrap() = Some(reading);
                    wake(mode.hwnd);
                });
            })
            .map_err(|e| e.to_string())?;
        let (inventory, requests) = mpsc::channel();
        let reply = post.clone();
        std::thread::Builder::new()
            .name("task inventory".into())
            .spawn(move || {
                watch(requests, Lane::Inventory, |mode| {
                    let Some(mode) = mode else { return };
                    let message = match mode.page {
                        Page::Users => Update::Sessions(system::sessions()),
                        Page::Services => Update::Services(system::services()),
                        _ => return,
                    };
                    if reply.send(message).is_ok() {
                        wake(mode.hwnd);
                    }
                });
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { change, inventory, latest, messages, post, startup: None })
    }

    pub fn mode(&mut self, mode: Mode) -> Result<(), String> {
        self.change.send(mode).map_err(|e| e.to_string())?;
        self.inventory.send(mode).map_err(|e| e.to_string())?;
        // A fresh channel keeps a previous scan's final, slower package list
        // from overwriting the result of F5 or a change made in this window.
        self.startup = None;
        if mode.visible && mode.page == Page::Startup {
            let (post, rows) = mpsc::channel();
            let watch = autorun::Watch::start(move |rows, complete| {
                if post.send(Update::Startup(rows, complete)).is_ok() {
                    wake(mode.hwnd);
                }
            })
            .ok_or_else(|| crate::frame::tr("시작 앱을 읽지 못했어요.", "Could not read startup apps.").to_string())?;
            self.startup = Some(Startup { _watch: watch, rows });
        }
        Ok(())
    }

    pub fn job(&self, hwnd: isize, task: impl FnOnce() -> Result<(), String> + Send + 'static) -> Result<(), String> {
        let post = self.post.clone();
        std::thread::Builder::new()
            .name("task action".into())
            .spawn(move || {
                if post.send(Update::Finished(task())).is_ok() {
                    wake(hwnd);
                }
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn reading(&self) -> Option<Reading> {
        self.latest.lock().unwrap().take()
    }
    pub fn messages(&self) -> impl Iterator<Item = Update> + '_ {
        self.messages.try_iter().chain(self.startup.iter().flat_map(|s| s.rows.try_iter()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polling_keeps_its_clock_and_skips_missed_ticks() {
        let start = Instant::now();
        let second = Lane::Counters.interval();
        assert_eq!(second, Duration::from_secs(1));
        assert_eq!(deadline(start, start + Duration::from_millis(25), second), start + second);
        assert_eq!(deadline(start, start + second * 4, second), start + second * 5);
    }

    #[test]
    fn pause_manual_refresh_resume_and_hidden_pages() {
        let run = Mode { visible: true, paused: false, page: Page::Processes, hwnd: 1 };
        let pause = Mode { paused: true, ..run };
        let pages = [
            run,
            pause,
            pause,
            run,
            Mode { page: Page::Performance, ..run },
            Mode { visible: false, ..run },
            Mode { page: Page::Startup, ..run },
            Mode { page: Page::Services, ..run },
            Mode { page: Page::Users, ..run },
            Mode { page: Page::Details, ..run },
        ];
        let events = |lane| {
            let (tx, rx) = mpsc::channel();
            for page in pages {
                tx.send(page).unwrap();
            }
            drop(tx);
            let mut seen = Vec::new();
            watch(rx, lane, |mode| seen.push(mode.map(|m| (m.page, m.paused))));
            seen
        };
        let active = Some((Page::Processes, false));
        let users = Some((Page::Users, false));
        assert_eq!(events(Lane::Counters), [active, Some((Page::Processes, true)), active, None, users]);
        assert_eq!(events(Lane::Inventory), [Some((Page::Services, false)), users, None]);
    }
}
