use super::*;
use crate::Rect;
use ::windows::Win32::Foundation::*;
use ::windows::Win32::System::LibraryLoader::GetModuleHandleW;
use ::windows::Win32::System::Threading::GetCurrentThreadId;
use ::windows::Win32::UI::WindowsAndMessaging::*;
use ::windows::core::{HSTRING, PCWSTR, w};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

const SOON: Duration = Duration::from_secs(5);
const RESET_FRAME: u32 = WM_APP + 41;

/// A window outside of every monitor that never takes the keyboard.
pub(crate) struct TestWindow {
    pub id: WindowId,
    thread: u32,
    release: Sender<()>,
}

impl TestWindow {
    pub fn new(title: &str) -> TestWindow {
        TestWindow::made(title, false)
    }

    /// Reproduce a window resetting its own frame, not a change queued
    /// from the thread that is trying to keep the window covered.
    pub(crate) fn reset_frame(&self) {
        assert_ne!(
            unsafe { SendMessageW(self.id.handle(), RESET_FRAME, None, None) }.0,
            0
        );
    }

    /// The thread of a hanging window does not answer until the window is dropped.
    pub fn made(title: &str, hangs: bool) -> TestWindow {
        Self::with_style(
            title,
            hangs,
            WS_OVERLAPPEDWINDOW,
            WINDOW_EX_STYLE::default(),
        )
    }

    /// This fixture is not testing taskbar discovery. Keep it out of the
    /// user's running applications, including on secondary displays.
    pub(crate) fn tool(title: &str) -> TestWindow {
        Self::with_style(
            title,
            false,
            WS_OVERLAPPEDWINDOW,
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        )
    }

    /// No rounded non-client frame. Its region can be reset to default
    /// without Windows immediately installing a new shape of its own.
    pub(crate) fn unframed(title: &str) -> TestWindow {
        Self::with_style(title, false, WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)
    }

    fn with_style(
        title: &str,
        hangs: bool,
        style: WINDOW_STYLE,
        extended: WINDOW_EX_STYLE,
    ) -> TestWindow {
        let (tell, told) = channel();
        let (release, released): (Sender<()>, Receiver<()>) = channel();
        let title = HSTRING::from(title);
        std::thread::spawn(move || unsafe {
            let _pixels = crate::monitors::TruePixels::new();
            let class = w!("Tsuta Shell Test");
            let program: HINSTANCE = GetModuleHandleW(None).unwrap().into();
            let about = WNDCLASSW {
                lpfnWndProc: Some(plain),
                hInstance: program,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&about);
            let (name, far) = (PCWSTR(title.as_ptr()), -30_000);
            let own = Some(program);
            let made = CreateWindowExW(
                extended, class, name, style, far, far, 420, 300, None, None, own, None,
            );
            let window = made.unwrap();
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            tell.send((WindowId::from(window), GetCurrentThreadId()))
                .unwrap();
            if hangs {
                let _ = released.recv();
            }
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
            let _ = DestroyWindow(window);
        });
        let (id, thread) = told.recv_timeout(SOON).unwrap();
        // Wait until a responsive fixture is actually pumping messages.
        if !hangs {
            unsafe {
                SendMessageW(id.handle(), WM_NULL, None, None);
            }
        }
        TestWindow {
            id,
            thread,
            release,
        }
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        let _ = self.release.send(());
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}

unsafe extern "system" fn plain(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == RESET_FRAME {
        return LRESULT(
            unsafe { ::windows::Win32::Graphics::Gdi::SetWindowRgn(window, None, true) } as isize,
        );
    }
    let result = unsafe { DefWindowProcW(window, message, wparam, lparam) };
    if message == WM_GETMINMAXINFO {
        // Windows keeps a window within the size of the desktop, which may be smaller than the places of a test.
        let sizes = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        sizes.ptMaxTrackSize = POINT { x: 8_000, y: 8_000 };
    }
    result
}

fn started() -> (Windows, Receiver<WindowChange>) {
    let (tell, told) = channel();
    let sink: Sink = Arc::new(move |event| {
        if let Event::Windows(change) = event {
            let _ = tell.send(change);
        }
    });
    let windows = Windows::start(sink, Box::new(|error| panic!("{error}"))).unwrap();
    while !matches!(told.recv_timeout(SOON).unwrap(), WindowChange::Ready) {}
    (windows, told)
}

/// Waits until an entry of this window looks as wanted.
fn wait_for(
    told: &Receiver<WindowChange>,
    window: WindowId,
    wanted: impl Fn(&Entry) -> bool,
) -> Entry {
    let end = Instant::now() + SOON;
    loop {
        match told
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            WindowChange::Opened(entry) | WindowChange::Changed(entry)
                if entry.window == window && wanted(&entry) =>
            {
                return entry;
            }
            _ => {}
        }
    }
}

#[test]
fn a_window_is_followed_from_its_beginning_to_its_end() {
    let (windows, told) = started();
    let window = TestWindow::new("Tsuta test window");
    let id = window.id;
    let entry = wait_for(&told, id, |_| true);
    assert_eq!(
        (&*entry.title, entry.process, entry.here),
        ("Tsuta test window", std::process::id(), true)
    );
    assert!(!entry.flashing && !entry.minimized);

    unsafe { SetWindowTextW(id.handle(), w!("Another name")) }.unwrap();
    wait_for(&told, id, |entry| &*entry.title == "Another name");
    windows.minimize(id);
    wait_for(&told, id, |entry| entry.minimized);

    assert!(windows.list().get(id).is_some());
    drop(window);
    let closed = |change| matches!(change, WindowChange::Closed(closed) if closed == id);
    while !closed(told.recv_timeout(SOON).unwrap()) {}
    assert!(windows.list().get(id).is_none());
}

#[test]
fn a_flash_is_a_call_for_attention() {
    let (_windows, told) = started();
    let window = TestWindow::new("Tsuta flashing window");
    wait_for(&told, window.id, |_| true);
    let about = FLASHWINFO {
        cbSize: size_of::<FLASHWINFO>() as u32,
        hwnd: window.id.handle(),
        dwFlags: FLASHW_TRAY,
        uCount: 2,
        dwTimeout: 100,
    };
    let _ = unsafe { FlashWindowEx(&about) };
    wait_for(&told, window.id, |entry| entry.flashing);
}

#[test]
fn a_window_put_away_still_calls_for_attention() {
    let (windows, told) = started();
    let window = TestWindow::new("Tsuta hidden window");
    wait_for(&told, window.id, |_| true);
    let _ = unsafe { ShowWindow(window.id.handle(), SW_HIDE) };
    let until = |wanted: fn(&WindowChange) -> bool| {
        while !wanted(&told.recv_timeout(SOON).unwrap()) {}
    };
    until(|change| matches!(change, WindowChange::Closed(_)));
    let about = FLASHWINFO {
        cbSize: size_of::<FLASHWINFO>() as u32,
        hwnd: window.id.handle(),
        dwFlags: FLASHW_TRAY,
        uCount: 2,
        dwTimeout: 100,
    };
    let _ = unsafe { FlashWindowEx(&about) };
    until(|change| matches!(change, WindowChange::Calls));
    let calls = |windows: &Windows| {
        let list = windows.list();
        list.calls.iter().any(|call| call.window == window.id)
    };
    std::thread::sleep(Duration::from_millis(2_200));
    assert!(calls(&windows), "it stays when the blinking is over");
    windows.answered(std::process::id());
    assert!(!calls(&windows));
}

#[test]
fn a_slow_open_does_not_block_window_actions() {
    let (windows, _events) = started();
    let (busy, wait) = channel();
    let (release, held) = channel();
    windows.open_file(std::env::temp_dir(), move |answer| {
        busy.send(answer.unwrap().is_some()).unwrap();
        let _ = held.recv();
    });
    assert!(wait.recv_timeout(SOON).unwrap());
    let (tell, told) = channel();
    windows.acts.run(move || {
        let _ = tell.send(());
    });
    let completed = told.recv_timeout(SOON);
    release.send(()).unwrap();
    completed.unwrap();
}

#[test]
fn a_hanging_window_holds_nothing_up() {
    let window = TestWindow::made("Tsuta hanging window", true);
    let handle = window.id.handle();
    let before = Instant::now();
    assert_eq!(title(handle), "Tsuta hanging window");
    assert!(Facts::read(handle, |_| true).counts());
    assert_eq!(
        Program::of(handle).path,
        Some(std::env::current_exe().unwrap())
    );
    act::carry_out(Action::Minimize, handle).unwrap();
    act::carry_out(Action::Close, handle).unwrap();
    assert!(
        before.elapsed() < Duration::from_millis(500),
        "{:?}",
        before.elapsed()
    );
    assert!(act::carry_out(Action::Close, HWND(0x7FFF_FFF0 as *mut _)).is_err());
}

#[test]
fn a_small_picture_of_a_window_knows_its_size() {
    let (shown_in, of) = (
        TestWindow::new("Tsuta frame"),
        TestWindow::new("Tsuta source"),
    );
    let picture = Thumbnail::new(shown_in.id, of.id).unwrap();
    let (width, height) = picture.size().unwrap();
    assert!(width > 300 && height > 200, "{width} x {height}");
    picture
        .place(
            Thumbnail::fitted((width, height), Rect::new(0, 0, 200, 200)),
            0.9,
        )
        .unwrap();
    picture.hide().unwrap();
    assert!(Thumbnail::new(shown_in.id, WindowId(0x7FFF_FFF0)).is_err());
}

#[test]
fn a_program_has_a_name_and_an_icon() {
    let _com = crate::pump::Apartment::single();
    let program = Program::new(Some(r"C:\Windows\explorer.exe".into()), None);
    let look = looks::look(&program, None, 48);
    assert!(!look.name.is_empty());
    let icon = look.icon.unwrap();
    assert!(icon.width.max(icon.height) <= 48);
    assert!(icon.pixels.chunks(4).any(|pixel| pixel[3] == 255));
    // Reading the lists of recent files changes nothing. The list may well be empty.
    assert!(recent_of(&program).len() <= 12);
}
