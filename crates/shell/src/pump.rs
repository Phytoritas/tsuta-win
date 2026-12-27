//! A thread that waits for messages of Windows with a hidden window of its own. It sleeps until something happens.

use crate::monitors::TruePixels;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::thread::JoinHandle;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

const WM_JOBS: u32 = WM_APP + 1;
/// Something happened to a window. The first value is the event, the second one the window.
pub(crate) const WM_SEEN: u32 = WM_APP + 2;
/// Messages for the listeners themselves start here.
pub(crate) const WM_OWN: u32 = WM_APP + 16;

const CLASS: PCWSTR = w!("Tsuta Shell Listener");
/// How long a stopped service may take before it is left to end alone.
const PATIENCE: u32 = 2_000;

/// Handles what arrives at the hidden window. None leaves the message to Windows.
pub(crate) trait Listener: 'static {
    fn message(
        &mut self,
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT>;
}

type Job<L> = Box<dyn FnOnce(&mut L) + Send>;

struct Shared<L> {
    jobs: Mutex<VecDeque<Job<L>>>,
    window: AtomicIsize,
    leaving: AtomicBool,
}

pub(crate) struct Pump<L: Listener> {
    shared: Arc<Shared<L>>,
    thread: Option<JoinHandle<()>>,
}

/// What kind of window waits for the messages.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Ear {
    /// Gets what Windows tells all programs, like new monitors or a new Explorer.
    Broadcasts,
    Messages,
}

impl<L: Listener> Pump<L> {
    /// Starts the thread at once and makes the listener there. What Windows refuses goes to the last function.
    pub fn start(
        name: &str,
        ear: Ear,
        make: impl FnOnce(HWND) -> Result<L> + Send + 'static,
        refused: impl FnOnce(windows::core::Error) + Send + 'static,
    ) -> std::io::Result<Pump<L>> {
        let shared = Arc::new(Shared {
            jobs: Mutex::default(),
            window: AtomicIsize::new(0),
            leaving: AtomicBool::new(false),
        });
        let own = shared.clone();
        let run = move || {
            if let Err(error) = listen(&own, ear, make) {
                refused(error);
            }
        };
        let thread = std::thread::Builder::new()
            .name(name.into())
            .stack_size(512 * 1024)
            .spawn(run)?;
        Ok(Pump {
            shared,
            thread: Some(thread),
        })
    }

    /// Lets the thread do something with its listener.
    pub fn run(&self, job: impl FnOnce(&mut L) + Send + 'static) {
        lock(&self.shared.jobs).push_back(Box::new(job));
        self.shared.wake();
    }

    /// Ask a read-only listener to finish without joining a blocked COM call at exit.
    pub(crate) fn finish_in_background(mut self) {
        self.thread.take();
    }
}

impl<L: Listener> Drop for Pump<L> {
    fn drop(&mut self) {
        self.shared.leaving.store(true, Ordering::SeqCst);
        self.shared.wake();
        if let Some(thread) = self.thread.take() {
            wait_for(thread);
        }
    }
}

/// Waits for a thread, but not forever, because another program may hold it up.
pub(crate) fn wait_for(thread: JoinHandle<()>) {
    if unsafe { WaitForSingleObject(HANDLE(thread.as_raw_handle()), PATIENCE) } == WAIT_OBJECT_0 {
        let _ = thread.join();
    }
}

pub(crate) fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<L> Shared<L> {
    fn wake(&self) {
        let window = self.window.load(Ordering::SeqCst);
        if window != 0 {
            let _ = unsafe {
                PostMessageW(Some(HWND(window as *mut _)), WM_JOBS, WPARAM(0), LPARAM(0))
            };
        }
    }
}

/// What the window procedure finds behind the window.
trait Behind {
    fn answer(&self, window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM)
    -> Option<LRESULT>;
}

struct Held<L: Listener> {
    listener: RefCell<L>,
    shared: Arc<Shared<L>>,
    missed: RefCell<Vec<(u32, WPARAM, LPARAM)>>,
}

impl<L: Listener> Behind for Held<L> {
    fn answer(
        &self,
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        let Ok(mut listener) = self.listener.try_borrow_mut() else {
            // The listener waits for another program right now, so the news come again when it is done.
            // The text behind a changed setting does not last that long.
            match message {
                WM_SETTINGCHANGE => self.missed.borrow_mut().push((message, wparam, LPARAM(0))),
                WM_DISPLAYCHANGE | WM_TIMER | WM_CLIPBOARDUPDATE | WM_APP.. => {
                    self.missed.borrow_mut().push((message, wparam, lparam));
                }
                _ => {}
            }
            return None;
        };
        let answer = if message == WM_JOBS {
            loop {
                let Some(job) = lock(&self.shared.jobs).pop_front() else {
                    break;
                };
                job(&mut listener);
            }
            if self.shared.leaving.load(Ordering::SeqCst) {
                unsafe { PostQuitMessage(0) };
            }
            Some(LRESULT(0))
        } else {
            listener.message(window, message, wparam, lparam)
        };
        for (message, wparam, lparam) in self.missed.take() {
            let _ = unsafe { PostMessageW(Some(window), message, wparam, lparam) };
        }
        answer
    }
}

fn listen<L: Listener>(
    shared: &Arc<Shared<L>>,
    ear: Ear,
    make: impl FnOnce(HWND) -> Result<L>,
) -> Result<()> {
    let _pixels = TruePixels::new();
    let _apartment = Apartment::single();
    let window = Hidden::new(ear)?;
    let held = Held {
        listener: RefCell::new(make(window.0)?),
        shared: shared.clone(),
        missed: RefCell::default(),
    };
    let behind: Box<dyn Behind> = Box::new(held);
    let place: *const Box<dyn Behind> = &behind;
    unsafe { SetWindowLongPtrW(window.0, GWLP_USERDATA, place as isize) };
    shared.window.store(window.0.0 as isize, Ordering::SeqCst);
    shared.wake();
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    shared.window.store(0, Ordering::SeqCst);
    unsafe { SetWindowLongPtrW(window.0, GWLP_USERDATA, 0) };
    Ok(())
}

struct Hidden(HWND);

impl Hidden {
    fn new(ear: Ear) -> Result<Hidden> {
        static CLASS_MADE: Once = Once::new();
        unsafe {
            let program = GetModuleHandleW(None)?;
            CLASS_MADE.call_once(|| {
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(procedure),
                    hInstance: program.into(),
                    lpszClassName: CLASS,
                    ..Default::default()
                };
                RegisterClassExW(&class);
            });
            let parent = (ear == Ear::Messages).then_some(HWND_MESSAGE);
            let (style, kind) = (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_POPUP);
            let own = Some(program.into());
            CreateWindowExW(
                style, CLASS, None, kind, 0, 0, 0, 0, parent, None, own, None,
            )
            .map(Hidden)
        }
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let behind = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Box<dyn Behind>;
        let answer = behind
            .as_ref()
            .and_then(|behind| behind.answer(window, message, wparam, lparam));
        answer.unwrap_or_else(|| DefWindowProcW(window, message, wparam, lparam))
    }
}

/// COM on this thread, until this is dropped.
pub(crate) struct Apartment(bool);

impl Apartment {
    pub fn single() -> Apartment {
        Apartment(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }

    pub fn many() -> Apartment {
        Apartment(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

thread_local! {
    static WATCHER: Cell<isize> = const { Cell::new(0) };
}

/// Asks Windows to tell about windows of other programs. What it tells arrives as WM_SEEN.
pub(crate) struct Watch(Vec<HWINEVENTHOOK>);

impl Watch {
    /// File dialogs can be shown before the foreground notification arrives.
    /// Discard ordinary controls here rather than waking the pump for each one.
    pub fn created_dialogs(window: HWND) -> Watch {
        unsafe extern "system" fn created(
            hook: HWINEVENTHOOK,
            event: u32,
            w: HWND,
            object: i32,
            child: i32,
            thread: u32,
            time: u32,
        ) {
            if object == OBJID_WINDOW.0
                && child == 0
                && !w.is_invalid()
                && unsafe { GetClassLongW(w, GCW_ATOM) } == 32770
            {
                unsafe { seen(hook, event, w, object, child, thread, time) };
            }
        }
        WATCHER.set(window.0 as isize);
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_CREATE,
                None,
                Some(created),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        Watch(if hook.is_invalid() {
            Vec::new()
        } else {
            vec![hook]
        })
    }

    /// Each pair is the first and the last event of a range. A process of 0 means all of them.
    pub fn new(window: HWND, process: u32, ranges: &[(u32, u32)]) -> Watch {
        WATCHER.set(window.0 as isize);
        let hook = |&(first, last): &(u32, u32)| unsafe {
            SetWinEventHook(
                first,
                last,
                None,
                Some(seen),
                process,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        Watch(
            ranges
                .iter()
                .map(hook)
                .filter(|hook| !hook.is_invalid())
                .collect(),
        )
    }

    pub fn is_complete(&self, ranges: usize) -> bool {
        self.0.len() == ranges
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        for hook in &self.0 {
            let _ = unsafe { UnhookWinEvent(*hook) };
        }
    }
}

unsafe extern "system" fn seen(
    _: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if event == EVENT_SYSTEM_DESKTOPSWITCH
        || (object == OBJID_WINDOW.0 && child == 0 && !window.is_invalid())
    {
        let own = HWND(WATCHER.get() as *mut _);
        let _ = unsafe {
            PostMessageW(
                Some(own),
                WM_SEEN,
                WPARAM(event as usize),
                LPARAM(window.0 as isize),
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    struct Counter(u32);

    impl Listener for Counter {
        fn message(&mut self, _: HWND, message: u32, _: WPARAM, _: LPARAM) -> Option<LRESULT> {
            self.0 += u32::from(message == WM_OWN);
            None
        }
    }

    #[test]
    fn jobs_run_in_order_and_the_thread_ends() {
        let (tell, told) = channel();
        let make = |window: HWND| {
            let _ = unsafe { PostMessageW(Some(window), WM_OWN, WPARAM(0), LPARAM(0)) };
            Ok(Counter(0))
        };
        let pump = Pump::start("test", Ear::Messages, make, |_| ()).unwrap();
        for number in 0..3 {
            let tell = tell.clone();
            pump.run(move |counter| tell.send((number, counter.0)).unwrap());
        }
        let first: Vec<_> = (0..3)
            .map(|_| told.recv_timeout(Duration::from_secs(5)).unwrap().0)
            .collect();
        assert_eq!(first, [0, 1, 2]);
        drop(pump);
        drop(tell);
        assert!(told.recv_timeout(Duration::from_secs(5)).is_err());
    }

    #[test]
    fn a_refused_listener_is_reported() {
        let (tell, told) = channel();
        let make = |_: HWND| Err::<Counter, _>(E_FAIL.into());
        let _pump = Pump::start("test", Ear::Messages, make, move |error| {
            tell.send(error.code()).unwrap()
        })
        .unwrap();
        assert_eq!(told.recv_timeout(Duration::from_secs(5)).unwrap(), E_FAIL);
    }
}
