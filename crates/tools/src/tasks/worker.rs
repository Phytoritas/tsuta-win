use super::Page;
use super::sample::{Meter, Snapshot};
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

#[derive(Clone, Copy)]
pub(super) struct Mode {
    pub page: Page,
    pub paused: bool,
    pub hwnd: isize,
}

pub(super) struct Reading {
    pub at: Instant,
    pub sample: Option<Snapshot>,
}

impl Reading {
    fn new(meter: &mut Meter) -> Self {
        let sample = meter.read();
        Self { at: Instant::now(), sample }
    }
}

pub(super) struct Monitor {
    change: Sender<Mode>,
    first: Receiver<Reading>,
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
        Self { change: mpsc::channel().0, first: mpsc::channel().1, latest: Arc::default(), post, messages, startup: None }
    }

    pub fn begin() -> Result<Self, String> {
        let (change, commands) = mpsc::channel::<Mode>();
        let (tell, first) = mpsc::sync_channel(1);
        let latest = Arc::new(Mutex::new(None));
        let pending = latest.clone();
        let (post, messages) = mpsc::channel();
        let reply = post.clone();
        std::thread::Builder::new()
            .name("task counters".into())
            .spawn(move || {
                let mut meter = Meter::default();
                let mut next = Instant::now() + Duration::from_secs(1);
                if tell.send(Reading::new(&mut meter)).is_err() {
                    return;
                }
                let Ok(mut mode) = commands.recv() else {
                    return;
                };
                meter.enable_graphics();
                let mut inventory = Instant::now();
                loop {
                    if Instant::now() >= inventory {
                        let message = match mode.page {
                            Page::Users => Some(Update::Sessions(system::sessions())),
                            Page::Services => Some(Update::Services(system::services())),
                            _ => None,
                        };
                        inventory = Instant::now() + Duration::from_secs(3);
                        if let Some(message) = message {
                            if reply.send(message).is_err() {
                                return;
                            }
                            wake(mode.hwnd);
                        }
                    }
                    let request = if mode.paused {
                        commands.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    } else {
                        commands.recv_timeout(next.saturating_duration_since(Instant::now()))
                    };
                    match request {
                        Err(RecvTimeoutError::Disconnected) => return,
                        Ok(new) => {
                            let refresh = new.page == mode.page && new.paused == mode.paused;
                            mode = new;
                            inventory = Instant::now();
                            if !refresh && mode.paused {
                                continue;
                            }
                            if !refresh && next > Instant::now() {
                                continue;
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                    next = Instant::now() + Duration::from_secs(1);
                    // Keep only the newest sample while a dialog is open.
                    let reading = Reading::new(&mut meter);
                    *pending.lock().unwrap() = Some(reading);
                    wake(mode.hwnd);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { change, first, latest, messages, post, startup: None })
    }

    pub fn first(&self) -> Option<Reading> {
        self.first.recv().ok()
    }

    pub fn mode(&mut self, mode: Mode) -> Result<(), String> {
        self.change.send(mode).map_err(|e| e.to_string())?;
        // A fresh channel keeps a previous scan's final, slower package list
        // from overwriting the result of F5 or a change made in this window.
        self.startup = None;
        if mode.page == Page::Startup {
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
