//! One busy Explorer call can hold neither the mouse hook nor a queue of stale commands.

use super::{Action, Menu, READY, view::Desktop};
use crate::pump::{Ear, Listener, Pump};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{
    CoCancelCall, CoDisableCallCancellation, CoEnableCallCancellation,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::Result;

pub(super) enum Request {
    Open((i32, i32), bool),
    Act(Action),
}

pub(super) struct Explorer {
    pump: Option<Pump<Worker>>,
    busy: Arc<AtomicBool>,
    rename: Option<Sender<()>>,
    thread: Arc<AtomicU32>,
}

impl Explorer {
    pub fn start() -> std::io::Result<Self> {
        let thread = Arc::<AtomicU32>::default();
        let number = thread.clone();
        let make = move |window| {
            if unsafe { CoEnableCallCancellation(None) }.is_ok() {
                number.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
            }
            let desk = Desktop::open().ok();
            Ok(Worker {
                window,
                desk,
                thread: number,
            })
        };
        let pump = Pump::start("desktop icons", Ear::Messages, make, |_| {})?;
        Ok(Self {
            pump: Some(pump),
            busy: Arc::default(),
            rename: None,
            thread,
        })
    }

    pub fn ask(
        &mut self,
        window: HWND,
        request: Request,
        limit: u32,
    ) -> Option<Receiver<Result<Option<Menu>>>> {
        self.stop_rename();
        let pump = self.pump.as_ref()?;
        // A search for a new icon yields to the next command, even while waiting for Explorer.
        let wait = if matches!(request, Request::Act(Action::Rename(_))) {
            let (hold, interrupted) = channel();
            self.rename = Some(hold);
            Some(interrupted)
        } else if self.busy.swap(true, Ordering::AcqRel) {
            return None;
        } else {
            None
        };
        let busy = self.busy.clone();
        let until = Instant::now() + Duration::from_millis(limit.into());
        let target = window.0 as isize;
        let (tell, told) = channel();
        pump.run(move |worker| {
            let result =
                if let (Request::Act(Action::Rename(path)), Some(interrupted)) = (&request, wait) {
                    let window = worker.window;
                    worker
                        .desktop(until)
                        .and_then(|desktop| desktop.rename(path, window, until, interrupted))
                        .map(|_| None)
                } else {
                    let result = worker.do_now(&request, until);
                    busy.store(false, Ordering::Release);
                    result
                };
            if tell.send(result).is_ok() {
                let _ = unsafe {
                    PostMessageW(Some(HWND(target as *mut _)), READY, WPARAM(0), LPARAM(0))
                };
            }
        });
        Some(told)
    }

    pub fn stop_rename(&mut self) {
        self.rename = None;
    }

    pub fn cancel(&mut self) {
        self.stop_rename();
        let id = self.thread.load(Ordering::Acquire);
        if id != 0 {
            let _ = unsafe { CoCancelCall(id, 0) };
        }
    }
}

impl Drop for Explorer {
    fn drop(&mut self) {
        self.cancel();
        if let Some(pump) = self.pump.take() {
            pump.finish_in_background();
        }
    }
}

struct Worker {
    window: HWND,
    desk: Option<Desktop>,
    thread: Arc<AtomicU32>,
}

impl Worker {
    fn do_now(&mut self, request: &Request, until: Instant) -> Result<Option<Menu>> {
        let mut result = self.try_once(request, until);
        if result.is_err() && Instant::now() < until {
            // The shell may have just recreated the desktop.
            self.desk = None;
            std::thread::sleep(Duration::from_millis(12));
            result = self.try_once(request, until);
        }
        if matches!(result, Ok(Some(_))) && Instant::now() < until {
            crate::keys::menu_focus(self.window);
        }
        result
    }

    fn desktop(&mut self, until: Instant) -> Result<&Desktop> {
        if Instant::now() >= until {
            return Err(E_ABORT.into());
        }
        if !self.desk.as_ref().is_some_and(Desktop::alive) {
            self.desk = Some(Desktop::open()?);
        }
        self.desk.as_ref().ok_or_else(|| E_FAIL.into())
    }

    fn try_once(&mut self, request: &Request, until: Instant) -> Result<Option<Menu>> {
        let desktop = self.desktop(until)?;
        match request {
            Request::Open(at, keyboard) => desktop.read(*at, *keyboard, until).map(Some),
            Request::Act(action) => desktop.act(action, until).map(|_| None),
        }
    }
}

impl Listener for Worker {
    fn message(&mut self, _: HWND, _: u32, _: WPARAM, _: LPARAM) -> Option<LRESULT> {
        None
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.thread.swap(0, Ordering::AcqRel) != 0 {
            let _ = unsafe { CoDisableCallCancellation(None) };
        }
    }
}
