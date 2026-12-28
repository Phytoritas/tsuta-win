//! Wait only for Progman before starting the bar. DefView and the tray can
//! finish in either order, and neither may release logon applications alone.
use crate::pump::lock;
use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;

const VIEW: Duration = Duration::from_secs(15);
const TRAY: Duration = Duration::from_secs(12);

// There is one shell in the process. The tray runs on a different pump and
// can also be created in ordinary bar mode, with no opening to wake.
static CURRENT: Mutex<Weak<Opening>> = Mutex::new(Weak::new());

pub(super) fn root_opened() {
    let opening = lock(&CURRENT).upgrade();
    if let Some(opening) = opening {
        super::note("desktop root");
        opening.change(|state| state.root = true);
    }
}

pub(crate) fn tray_opened() {
    let opening = lock(&CURRENT).upgrade();
    if let Some(opening) = opening {
        super::note("tray ready");
        opening.change(|state| state.tray = true);
    }
}

type Announce = Box<dyn FnOnce() -> io::Result<Vec<OwnedHandle>> + Send>;

#[derive(Default)]
struct Progress {
    announce: Option<Announce>,
    ready: Option<Vec<OwnedHandle>>,
    root: bool,
    desktop: bool,
    tray: bool,
    error: Option<io::Error>,
}

pub(super) struct Opening {
    until: Instant,
    changed: OwnedHandle,
    progress: Mutex<Progress>,
}

impl Opening {
    fn new() -> io::Result<Self> {
        let changed =
            unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, false, false, None)?.0) };
        Ok(Self {
            until: Instant::now() + VIEW,
            changed,
            progress: Mutex::default(),
        })
    }

    pub fn begin() -> io::Result<Arc<Self>> {
        let opening = Arc::new(Self::new()?);
        *lock(&CURRENT) = Arc::downgrade(&opening);
        Ok(opening)
    }

    fn change(&self, update: impl FnOnce(&mut Progress)) {
        // The last of the view, tray and bar host announces readiness. The
        // initial Direct2D draw can still be busy on the bar thread then.
        let announce = {
            let mut state = lock(&self.progress);
            update(&mut state);
            if state.error.is_some() {
                state.announce = None;
                None
            } else if state.desktop && state.tray && state.ready.is_none() {
                state.announce.take()
            } else {
                None
            }
        };
        // Never call Windows or start an application while holding either
        // lock. Only the participant that took this callback can release it.
        if let Some(announce) = announce {
            let result = announce();
            let mut state = lock(&self.progress);
            match result {
                Ok(events) => state.ready = Some(events),
                Err(error) => {
                    state.error.get_or_insert(error);
                }
            }
        }
        // An auto-reset event remembers a change between the state check and
        // the wait. Coalescing is safe because we always re-read every flag.
        let _ = unsafe { SetEvent(HANDLE(self.changed.as_raw_handle())) };
    }

    pub fn desktop(&self, result: io::Result<()>) {
        self.change(|state| match result {
            Ok(()) => state.desktop = true,
            Err(error) => state.error = Some(error),
        });
    }

    pub fn interrupted(&self) {
        self.change(|state| {
            state
                .error
                .get_or_insert_with(|| io::ErrorKind::Interrupted.into());
        });
    }

    pub fn wait_for_root(&self) -> io::Result<()> {
        loop {
            let mut state = lock(&self.progress);
            if let Some(error) = state.error.take() {
                return Err(error);
            }
            if state.root {
                return Ok(());
            }
            drop(state);
            wait(self.until, self.changed.as_handle())?;
        }
    }

    pub fn finish(
        &self,
        announce: impl FnOnce() -> io::Result<Vec<OwnedHandle>> + Send + 'static,
        turn: impl FnMut(Instant, BorrowedHandle<'_>) -> io::Result<bool>,
    ) -> io::Result<Option<Vec<OwnedHandle>>> {
        self.change(|state| state.announce = Some(Box::new(announce)));
        let result = self.wait_for_view(turn);
        // Cancellation, timeouts and errors must disarm a late worker.
        lock(&self.progress).announce = None;
        result
    }

    fn wait_for_view(
        &self,
        mut turn: impl FnMut(Instant, BorrowedHandle<'_>) -> io::Result<bool>,
    ) -> io::Result<Option<Vec<OwnedHandle>>> {
        let mut tray_until = None;
        loop {
            let mut state = lock(&self.progress);
            if let Some(error) = state.error.take() {
                return Err(error);
            }
            if let Some(events) = &mut state.ready {
                return Ok(Some(std::mem::take(events)));
            }
            let until = if state.desktop {
                *tray_until.get_or_insert_with(|| Instant::now() + TRAY)
            } else {
                self.until
            };
            drop(state);
            if Instant::now() >= until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if !turn(until, self.changed.as_handle())? {
                // The desktop worker can signal both its error and quit.
                if let Some(error) = lock(&self.progress).error.take() {
                    return Err(error);
                }
                return Ok(None);
            }
        }
    }
}

pub(super) fn wait(until: Instant, event: BorrowedHandle<'_>) -> io::Result<bool> {
    let ms = until
        .saturating_duration_since(Instant::now())
        .as_micros()
        .div_ceil(1000);
    match unsafe { WaitForSingleObject(HANDLE(event.as_raw_handle()), ms as u32) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Err(io::ErrorKind::TimedOut.into()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_can_run_before_the_view_and_logon_waits_for_both_orders() {
        for tray_first in [true, false] {
            let opening = Opening::new().unwrap();
            opening.change(|state| state.root = true);
            opening.wait_for_root().unwrap();
            let mut turns = 0;
            let ready = opening.finish(
                || Ok(Vec::new()),
                |until, event| {
                    turns += 1;
                    assert!(turns <= 2);
                    if (turns == 1) == tray_first {
                        opening.change(|state| state.tray = true);
                    } else {
                        opening.desktop(Ok(()));
                    }
                    wait(until, event)
                },
            );
            assert!(ready.unwrap().is_some());
            assert_eq!(turns, 2);
            // Multiple notifications may coalesce before the first paint.
            assert!(
                opening
                    .finish(
                        || panic!("duplicate handoff"),
                        |_, _| panic!("already ready")
                    )
                    .unwrap()
                    .is_some()
            );
        }
    }

    #[test]
    fn cancellation_failure_and_expired_view_do_not_release_logon() {
        let mut opening = Opening::new().unwrap();
        opening.change(|state| state.tray = true);
        assert!(
            opening
                .finish(|| panic!("cancelled"), |_, _| Ok(false))
                .unwrap()
                .is_none()
        );
        let failed = opening.finish(
            || panic!("failed"),
            |_, _| {
                opening.desktop(Err(io::ErrorKind::PermissionDenied.into()));
                opening.interrupted();
                Ok(false)
            },
        );
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        opening.until = Instant::now();
        assert_eq!(
            opening
                .finish(|| panic!("expired"), wait)
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(
            opening.wait_for_root().unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }

    #[test]
    fn the_last_worker_can_release_logon_during_the_first_paint() {
        let opening = Opening::new().unwrap();
        let (released, check) = std::sync::mpsc::channel();
        opening.change(|state| state.tray = true);
        let ready = opening.finish(
            move || {
                released.send(()).unwrap();
                Ok(Vec::new())
            },
            |_, _| {
                std::thread::scope(|scope| {
                    scope.spawn(|| opening.desktop(Ok(())));
                });
                check.try_recv().unwrap();
                opening.change(|state| state.tray = true);
                Ok(true)
            },
        );
        assert!(ready.unwrap().is_some());
    }

    #[test]
    fn late_workers_cannot_announce_a_cancelled_or_failed_session() {
        let opening = Opening::new().unwrap();
        opening.change(|state| state.tray = true);
        let cancelled = opening.finish(|| panic!("cancelled"), |_, _| Ok(false));
        assert!(cancelled.unwrap().is_none());
        opening.desktop(Ok(()));
        let failed = opening.finish(
            || Err(io::ErrorKind::Interrupted.into()),
            |_, _| panic!("owner verification has failed"),
        );
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::Interrupted);
    }

    #[test]
    fn an_early_worker_failure_wakes_the_root_waiter() {
        let opening = Opening::new().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| opening.interrupted());
            assert_eq!(
                opening.wait_for_root().unwrap_err().kind(),
                io::ErrorKind::Interrupted
            );
        });
    }

    #[test]
    fn a_cross_thread_change_wakes_the_pump_exactly_once() {
        let opening = Opening::new().unwrap();
        let changed = opening.changed.as_handle();
        std::thread::scope(|scope| {
            let notification = scope.spawn(|| {
                let sent = Instant::now();
                opening.change(|state| state.tray = true);
                sent
            });
            assert!(wait(opening.until, changed).unwrap());
            let woke = Instant::now();
            assert!(lock(&opening.progress).tray);
            assert_eq!(
                wait(woke, changed).unwrap_err().kind(),
                io::ErrorKind::TimedOut
            );
            let latency = woke - notification.join().unwrap();
            eprintln!("tray event wake {} ns", latency.as_nanos());
        });
    }
}
