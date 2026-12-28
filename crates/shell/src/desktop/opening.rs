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
    if let Some(opening) = lock(&CURRENT).upgrade() {
        super::note("desktop root");
        opening.change(|state| state.root = true);
    }
}

pub(crate) fn tray_opened() {
    if let Some(opening) = lock(&CURRENT).upgrade() {
        super::note("tray ready");
        opening.change(|state| state.tray = true);
    }
}

#[derive(Default)]
struct Progress {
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
        update(&mut lock(&self.progress));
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
        mut turn: impl FnMut(Instant, BorrowedHandle<'_>) -> io::Result<bool>,
    ) -> io::Result<bool> {
        let mut tray_until = None;
        loop {
            let mut state = lock(&self.progress);
            if let Some(error) = state.error.take() {
                return Err(error);
            }
            if state.desktop && state.tray {
                return Ok(true);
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
                return Ok(false);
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
            let ready = opening.finish(|until, event| {
                turns += 1;
                assert!(turns <= 2);
                if (turns == 1) == tray_first {
                    opening.change(|state| state.tray = true);
                } else {
                    opening.desktop(Ok(()));
                }
                wait(until, event)
            });
            assert!(ready.unwrap());
            assert_eq!(turns, 2);
            // Multiple notifications may coalesce before the first paint.
            assert!(opening.finish(|_, _| panic!("already ready")).unwrap());
        }
    }

    #[test]
    fn cancellation_failure_and_expired_view_do_not_release_logon() {
        let mut opening = Opening::new().unwrap();
        opening.change(|state| state.tray = true);
        assert!(!opening.finish(|_, _| Ok(false)).unwrap());
        let failed = opening.finish(|_, _| {
            opening.desktop(Err(io::ErrorKind::PermissionDenied.into()));
            opening.interrupted();
            Ok(false)
        });
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        opening.until = Instant::now();
        assert_eq!(
            opening.finish(wait).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(
            opening.wait_for_root().unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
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
