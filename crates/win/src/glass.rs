//! The windows of the panels. The window procedure only notes what happened, and the loop of the host works through
//! the notes afterwards. So nothing of the program is ever entered twice.

use crate::panel::*;
use crate::program::Frames;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, Once, PoisonError};
use trellis_actions::window::clipboard_text;
use tsuta_shell::system::clipboard::{Content, Destination, drag};
use tsuta_shell::{Rect as Pixels, WindowId};
use tsuta_ui::canvas::{Canvas, Shape};
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::graphics::{Device, Surface};
use tsuta_ui::layers::Stage;
use tsuta_ui::outline::Corner;
use tsuta_ui::theme::Desk;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result, w};

/// Another thread left something for the host.
pub const WM_NEWS: u32 = WM_APP + 1;
/// A result of [Orders::work] or a pasted text is there.
pub const WM_RESULT: u32 = WM_APP + 2;
/// A program that reads the screen aloud pressed something. Its place comes in pixels.
pub const WM_PRESS: u32 = WM_APP + 3;

/// What a window heard. Places are pixels within the window.
#[derive(Clone, Debug)]
pub enum Heard {
    Move(POINT),
    Down(POINT, Button),
    Up(POINT, Button),
    Leave,
    Wheel(POINT, f32),
    Letter(u16),
    Compose(String),
    Commit(String),
    /// The user went to a window of another program.
    Left,
    Close,
    Press(POINT),
    News,
    Result,
    Hotkey(usize),
    /// Monitors or resolutions changed.
    Monitors,
    Wallpaper,
    /// Colours or transparency changed.
    Look,
    /// The user locked the session, or came back.
    Locked(bool),
    /// Windows shuts down.
    End,
}

thread_local! {
    static HEARD: RefCell<VecDeque<(HWND, Heard)>> = const { RefCell::new(VecDeque::new()) };
    /// Answers whether a window has something at a place, and what the pointer looks like there.
    static ANSWERS: RefCell<Option<Box<dyn Answers>>> = const { RefCell::new(None) };
    static TRACKED: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
    static PRESS: Cell<Option<Press>> = const { Cell::new(None) };
    static TRAY: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

/// The program that opened a menu now owns the foreground. The list won't
/// receive another deactivation when the user next clicks away from it.
pub(crate) struct OutsideClick(HHOOK);

impl OutsideClick {
    pub(crate) fn watch(window: WindowId) -> Option<Self> {
        // Offscreen panels have no native window or mouse events.
        if window.0 == 0 {
            return Some(Self(HHOOK::default()));
        }
        if !TRAY.get().is_invalid() {
            return None;
        }
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(outside_click), Some(module.into()), 0).ok()?;
            TRAY.set(window.handle());
            Some(Self(hook))
        }
    }
}

impl Drop for OutsideClick {
    fn drop(&mut self) {
        if self.0.is_invalid() {
            return;
        }
        TRAY.set(HWND::default());
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

unsafe extern "system" fn outside_click(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && matches!(w.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
        let tray = TRAY.get();
        let at = unsafe { (*(l.0 as *const MSLLHOOKSTRUCT)).pt };
        let target = unsafe { WindowFromPoint(at) };
        let mut class = [0u16; 16];
        let n = unsafe { GetClassNameW(target, &mut class) }.max(0) as usize;
        if !tray.is_invalid() && !is_ours(target) && !class[..n].iter().copied().eq("#32768".encode_utf16()) {
            let _ = unsafe { PostMessageW(Some(tray), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// A late worker result must not attach itself to another press in the same window.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Press {
    window: WindowId,
    started: std::time::Instant,
}

impl Press {
    pub fn begin(window: HWND) {
        PRESS.set(Some(Self { window: window.into(), started: std::time::Instant::now() }));
    }

    pub fn carry(self, offer: drag::Offer, quit: Option<HANDLE>) -> Result<()> {
        if PRESS.get() != Some(self) || unsafe { GetCapture() } != self.window.handle() {
            drag::trace("press ended before preparation");
            return Ok(());
        }
        // DoDragDrop takes over the capture and pumps messages on this thread.
        unsafe { ReleaseCapture()? };
        offer.carry(quit)
    }
}

/// Questions that Windows wants answered at once.
pub trait Answers {
    /// None when the program is busy or does not know the window.
    fn holds(&self, window: HWND, at: POINT) -> Option<bool>;
    fn cursor(&self, window: HWND) -> Option<Cursor>;
    /// What a program that reads the screen aloud gets, see [crate::aloud].
    fn aloud(&self, window: HWND, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT>;
}

pub fn answer_with(answers: Option<Box<dyn Answers>>) {
    ANSWERS.with(|own| *own.borrow_mut() = answers);
}

fn ask<R>(question: impl FnOnce(&dyn Answers) -> Option<R>) -> Option<R> {
    ANSWERS.with(|own| question(&**own.try_borrow().ok()?.as_ref()?))
}

fn note(window: HWND, heard: Heard) {
    HEARD.with(|own| {
        let mut waiting = own.borrow_mut();
        // Only the last of several moves counts.
        if let (Heard::Move(_), Some((last, Heard::Move(_)))) = (&heard, waiting.back())
            && *last == window
        {
            waiting.pop_back();
        }
        waiting.push_back((window, heard));
    });
}

pub fn next_heard() -> Option<(HWND, Heard)> {
    HEARD.with(|own| own.borrow_mut().pop_front())
}

/// The two halves of a message parameter as signed numbers.
fn halves(lparam: LPARAM) -> POINT {
    POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 }
}

extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    receive(window, message, wparam, lparam).unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

fn receive(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    const DONE: Option<LRESULT> = Some(LRESULT(0));
    let heard = match message {
        WM_WINDOWPOSCHANGING => {
            let bar = HWND(unsafe { GetWindowLongPtrW(window, GWLP_USERDATA) } as *mut _);
            if is_ours(bar) {
                // Windows supplies a writable WINDOWPOS for the duration of this message.
                keep_under(unsafe { &mut *(lparam.0 as *mut WINDOWPOS) }, bar);
            }
            return None;
        }
        WM_NCHITTEST => {
            let mut at = halves(lparam);
            let _ = unsafe { ScreenToClient(window, &mut at) };
            let holds = ask(|answers| answers.holds(window, at)).unwrap_or(true);
            return Some(LRESULT(if holds { HTCLIENT as isize } else { HTTRANSPARENT as isize }));
        }
        WM_MOUSEACTIVATE => {
            let still = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32 & WS_EX_NOACTIVATE.0 != 0;
            return still.then_some(LRESULT(MA_NOACTIVATE as isize));
        }
        WM_SETCURSOR if lparam.0 as u32 & 0xFFFF == HTCLIENT => {
            show_cursor(ask(|answers| answers.cursor(window)).unwrap_or_default());
            return Some(LRESULT(1));
        }
        WM_ERASEBKGND => return Some(LRESULT(1)),
        WM_GETOBJECT => return ask(|answers| answers.aloud(window, wparam, lparam)),
        WM_MOUSEMOVE => {
            track(window);
            Heard::Move(halves(lparam))
        }
        WM_MOUSELEAVE => {
            TRACKED.set(HWND::default());
            // The final captured move outside the pane starts the export. A
            // leave notification can arrive before that move.
            if PRESS.get().is_some_and(|press| press.window.handle() == window) && unsafe { GetCapture() } == window {
                return DONE;
            }
            Heard::Leave
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            unsafe { SetCapture(window) };
            Heard::Down(halves(lparam), button(message))
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            if message == WM_LBUTTONUP {
                PRESS.set(None);
            }
            if wparam.0 as u32 & (MK_LBUTTON.0 | MK_RBUTTON.0 | MK_MBUTTON.0) == 0 {
                let _ = unsafe { ReleaseCapture() };
            }
            Heard::Up(halves(lparam), button(message))
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            let held = PRESS.get().is_some_and(|press| press.window.handle() == window);
            if held {
                PRESS.set(None);
            }
            if held || message == WM_CANCELMODE {
                note(window, Heard::Leave);
            }
            // DefWindowProc releases any capture on WM_CANCELMODE.
            return None;
        }
        WM_MOUSEWHEEL => {
            let mut at = halves(lparam);
            let _ = unsafe { ScreenToClient(window, &mut at) };
            Heard::Wheel(at, (wparam.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32)
        }
        WM_ACTIVATE => {
            let other = HWND(lparam.0 as *mut _);
            if wparam.0 as u32 & 0xFFFF == WA_INACTIVE && !is_ours(other) {
                note(window, Heard::Left);
            }
            return None;
        }
        // The Alt key opens no menu here.
        WM_SYSCOMMAND if wparam.0 as u32 & 0xFFF0 == SC_KEYMENU => return DONE,
        WM_CHAR => Heard::Letter(wparam.0 as u16),
        // The unfinished syllable is drawn in the text itself, so the input method shows no window for it.
        WM_IME_SETCONTEXT => {
            let shown = LPARAM(lparam.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize));
            return Some(unsafe { DefWindowProcW(window, message, wparam, shown) });
        }
        WM_IME_STARTCOMPOSITION => return DONE,
        WM_IME_COMPOSITION => {
            let parts = IME_COMPOSITION_STRING(lparam.0 as u32);
            if parts.contains(GCS_RESULTSTR) {
                note(window, Heard::Commit(composition(window, GCS_RESULTSTR)));
            }
            if parts.contains(GCS_COMPSTR) || lparam.0 == 0 {
                let text = if lparam.0 == 0 { String::new() } else { composition(window, GCS_COMPSTR) };
                note(window, Heard::Compose(text));
            }
            return DONE;
        }
        WM_IME_ENDCOMPOSITION => Heard::Compose(String::new()),
        WM_CLOSE => Heard::Close,
        WM_NEWS => Heard::News,
        WM_RESULT => Heard::Result,
        WM_PRESS => Heard::Press(halves(lparam)),
        WM_HOTKEY => Heard::Hotkey(wparam.0),
        WM_DISPLAYCHANGE | WM_DPICHANGED => Heard::Monitors,
        WM_SETTINGCHANGE if wparam.0 as u32 == SPI_SETHIGHCONTRAST.0 => Heard::Look,
        WM_SETTINGCHANGE if wparam.0 as u32 == SPI_SETDESKWALLPAPER.0 => Heard::Wallpaper,
        WM_SETTINGCHANGE => {
            let name = PCWSTR(lparam.0 as *const u16);
            let colours = !name.is_null() && unsafe { name.to_string() }.is_ok_and(|name| name == "ImmersiveColorSet");
            if colours {
                Heard::Look
            } else if wparam.0 as u32 == SPI_SETWORKAREA.0 {
                Heard::Monitors
            } else {
                return None;
            }
        }
        WM_WTSSESSION_CHANGE if matches!(wparam.0 as u32, WTS_SESSION_LOCK | WTS_SESSION_UNLOCK) => {
            Heard::Locked(wparam.0 as u32 == WTS_SESSION_LOCK)
        }
        WM_ENDSESSION if wparam.0 != 0 => Heard::End,
        _ => return None,
    };
    if matches!(heard, Heard::Close | Heard::End | Heard::Locked(true)) {
        drag::cancel();
    }
    note(window, heard);
    DONE
}

fn button(message: u32) -> Button {
    match message {
        WM_RBUTTONDOWN | WM_RBUTTONUP => Button::Right,
        WM_MBUTTONDOWN | WM_MBUTTONUP => Button::Middle,
        _ => Button::Left,
    }
}

// Giving the keyboard to a panel can raise it again after show(). Keep its ground
// behind the bar even when the user activates it a second time with the mouse.
fn keep_under(move_to: &mut WINDOWPOS, bar: HWND) {
    if !move_to.flags.contains(SWP_NOZORDER) && matches!(move_to.hwndInsertAfter, HWND_TOP | HWND_TOPMOST) {
        move_to.hwndInsertAfter = bar;
    }
}

#[test]
fn activating_a_panel_keeps_the_bar_above_it() {
    let bar = HWND(9 as *mut _);
    for requested in [HWND_TOP, HWND_TOPMOST] {
        let mut change = WINDOWPOS { hwndInsertAfter: requested, ..Default::default() };
        keep_under(&mut change, bar);
        assert_eq!(change.hwndInsertAfter, bar);
    }
    let mut position_only = WINDOWPOS { flags: SWP_NOZORDER, hwndInsertAfter: HWND_TOP, ..Default::default() };
    keep_under(&mut position_only, bar);
    assert_eq!(position_only.hwndInsertAfter, HWND_TOP);
}

fn is_ours(window: HWND) -> bool {
    !window.is_invalid() && unsafe { GetWindowThreadProcessId(window, None) == GetCurrentThreadId() }
}

/// Asks once to be told when the pointer leaves.
fn track(window: HWND) {
    if TRACKED.get() != window {
        let mut order = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: window,
            dwHoverTime: 0,
        };
        if unsafe { TrackMouseEvent(&mut order) }.is_ok() {
            TRACKED.set(window);
        }
    }
}

pub fn show_cursor(cursor: Cursor) {
    let shape = match cursor {
        Cursor::Arrow => IDC_ARROW,
        Cursor::Hand => IDC_HAND,
        Cursor::Text => IDC_IBEAM,
        Cursor::Move => IDC_SIZEALL,
        Cursor::Sideways => IDC_SIZEWE,
        Cursor::Cross => IDC_CROSS,
    };
    unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
}

fn composition(window: HWND, part: IME_COMPOSITION_STRING) -> String {
    unsafe {
        let input = ImmGetContext(window);
        let bytes = ImmGetCompositionStringW(input, part, None, 0).max(0);
        let mut letters = vec![0u16; bytes as usize / 2];
        ImmGetCompositionStringW(input, part, Some(letters.as_mut_ptr().cast()), bytes as u32);
        let _ = ImmReleaseContext(window, input);
        String::from_utf16_lossy(&letters)
    }
}

fn input_area(caret: Rect, scale: f32) -> (POINT, RECT) {
    let pixels = |length: f32| (length * scale).round() as i32;
    let at = POINT { x: pixels(caret.x), y: pixels(caret.y) };
    let line = RECT { left: at.x, top: at.y, right: pixels(caret.right()).max(at.x + 1), bottom: pixels(caret.bottom()) };
    (at, line)
}

/// The candidate window excludes the text at the caret, in physical client pixels.
fn place_input_method(window: HWND, caret: Rect, scale: f32) {
    let (at, line) = input_area(caret, scale);
    unsafe {
        let input = ImmGetContext(window);
        let _ = ImmSetCompositionWindow(input, &COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: at, rcArea: line });
        let list = CANDIDATEFORM { dwIndex: 0, dwStyle: CFS_EXCLUDE, ptCurrentPos: at, rcArea: line };
        let _ = ImmSetCandidateWindow(input, &list);
        let _ = ImmReleaseContext(window, input);
    }
}

#[test]
fn candidates_follow_the_caret_in_client_pixels() {
    for (scale, x, y, bottom) in [(1.0, 21, 15, 33), (1.25, 26, 18, 41), (1.5, 31, 22, 49), (2.0, 41, 29, 65)] {
        let (at, area) = input_area(Rect::new(20.5, 14.5, 0.25, 18.), scale);
        assert_eq!((at.x, at.y, area.bottom), (x, y, bottom));
        assert!(area.right > area.left);
    }
}

#[test]
#[ignore = "Only prepares a private file and cancels the gesture before OLE. No desktop input."]
fn an_export_returns_to_the_press_thread_and_expires_with_capture() {
    use crate::{drawer::Drawer, state::Command};
    use std::time::{Duration, Instant};
    let home = std::env::temp_dir().join(format!("tsuta-offer-{}", std::process::id()));
    std::fs::create_dir(&home).unwrap();
    let mut drawer = Drawer::default();
    drawer.change(&home, Command::AddContent(Content::Text("leaf".into()), "notes".into())).unwrap();
    // No window is created. The listener is null and the host takes the result directly.
    let mut glass = Glass::new(HWND::default(), false);
    let window = HWND(std::ptr::dangling_mut());
    Press::begin(window);
    let original = PRESS.get().unwrap();
    glass.drag(drawer.things);
    receive(window, WM_CAPTURECHANGED, WPARAM(0), LPARAM(0));
    assert!(matches!(next_heard(), Some((_, Heard::Leave))));
    assert!(PRESS.get().is_none());
    let start = Instant::now();
    let mut results = glass.take();
    while results.is_empty() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
        results = glass.take();
    }
    assert_eq!(results.len(), 1);
    let Made::Carry(press, offer) = results.pop().unwrap() else { panic!("missing prepared drag") };
    assert!(original == press);
    Press::begin(window);
    let next = PRESS.get();
    assert!(next != Some(press));
    press.carry(offer, None).unwrap();
    assert!(PRESS.take() == next);
    std::fs::remove_dir_all(home).unwrap();
}

const CLASS: PCWSTR = w!("TsutaWin");

fn make_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let module = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: module.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&class);
    });
}

/// A window nobody sees. It hears what Windows tells all windows, and what other threads leave.
pub fn listener() -> Result<HWND> {
    make_class();
    unsafe {
        let module = GetModuleHandleW(None)?;
        let (extra, name) = (WS_EX_TOOLWINDOW, w!("Tsuta Win"));
        let window = CreateWindowExW(extra, CLASS, name, WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None)?;
        // Ends with the window. Without it the bar only works on while nobody can see it.
        let _ = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
        Ok(window)
    }
}

/// What other threads made for a panel.
pub enum Made {
    Carry(Press, drag::Offer),
    Dropped(Option<(Content, String)>),
    /// Something is dragged over this window, or no longer.
    Over(WindowId, bool),
    OverApp(WindowId, Option<String>),
    AppDrop(String, Option<(Content, String)>),
    Done(u64, Box<dyn Any + Send>),
    Pasted(u64, String),
}

pub struct Glass {
    listener: HWND,
    made: Arc<Mutex<Vec<Made>>>,
    /// Never takes the keyboard and stays outside the screens, for measuring.
    aside: bool,
    /// Who had the keyboard before one of our screens took it.
    before: Destination,
    /// Hosted diagnostics only. No extra wake-ups.
    draws: Option<(std::time::Instant, u64)>,
}

pub struct Frame {
    pub window: HWND,
    pub surface: Surface,
    drops: Option<drag::Registration>,
}

impl Drop for Frame {
    fn drop(&mut self) {
        self.drops.take();
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

impl Glass {
    pub fn new(listener: HWND, aside: bool) -> Glass {
        let draws = std::env::var_os("TSUTA_DRAG_TRACE").map(|_| (std::time::Instant::now(), 0));
        Glass { listener, made: Arc::default(), aside, before: Destination::default(), draws }
    }

    pub fn take(&self) -> Vec<Made> {
        std::mem::take(&mut *self.made.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn report(&self) -> impl Fn(Made) + Send + Sync + 'static + use<> {
        let (made, listener) = (self.made.clone(), WindowId(self.listener.0 as isize));
        move |result| {
            made.lock().unwrap_or_else(PoisonError::into_inner).push(result);
            let _ = unsafe { PostMessageW(Some(listener.handle()), WM_RESULT, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Runs on a thread of its own. The result wakes the loop.
    fn send(&self, make: impl FnOnce() -> Option<Made> + Send + 'static) {
        let report = self.report();
        let work = move || {
            if let Some(result) = make() {
                report(result);
            }
        };
        let _ = std::thread::Builder::new().name("panel".to_owned()).spawn(work);
    }
}

fn scaled(area: Rect, scale: f32) -> Rect {
    Rect::new(area.x * scale, area.y * scale, area.w * scale, area.h * scale)
}

impl Frames for Glass {
    type Frame = Frame;

    fn make(&mut self, device: &Device, manners: Manners, area: Pixels) -> Result<(Frame, Stage)> {
        make_class();
        let mut extra = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        if !manners.focus || self.aside {
            extra |= WS_EX_NOACTIVATE;
        }
        if manners.through {
            extra |= WS_EX_LAYERED | WS_EX_TRANSPARENT;
        }
        let window = unsafe {
            let module = GetModuleHandleW(None)?;
            let (x, y, width, height) = (area.left, area.top, area.width(), area.height());
            CreateWindowExW(extra, CLASS, w!("Tsuta Win"), WS_POPUP, x, y, width, height, None, None, Some(module.into()), None)?
        };
        // The window goes again when something of the rest is refused.
        let size = (area.width() as u32, area.height() as u32);
        let surface = Surface::without_pictures(window, size).inspect_err(|_| {
            let _ = unsafe { DestroyWindow(window) };
        })?;
        let frame = Frame { window, surface, drops: None };
        let stage = frame.surface.stage(device)?;
        Ok((frame, stage))
    }

    fn window(&self, frame: &Frame) -> WindowId {
        WindowId(frame.window.0 as isize)
    }

    fn place(&mut self, frame: &mut Frame, device: &Device, area: Pixels) -> Result<()> {
        let (width, height) = (area.width(), area.height());
        unsafe { SetWindowPos(frame.window, None, area.left, area.top, width, height, SWP_NOZORDER | SWP_NOACTIVATE)? };
        frame.surface.resize(device, (width as u32, height as u32))
    }

    fn shape(&mut self, frame: &mut Frame, canvas: &Canvas, desk: &Desk, backdrop: &Backdrop) -> Result<()> {
        let scale = canvas.scale();
        let shape: Option<Shape> = match backdrop {
            Backdrop::None => return frame.surface.show_backdrop(None),
            Backdrop::Whole => None,
            Backdrop::Rounds(rounds) => {
                let rounds: Vec<_> = rounds.iter().map(|(area, radius)| (scaled(*area, scale), radius * scale)).collect();
                canvas.rounds(&rounds)
            }
            Backdrop::Shape(corners) => {
                let corner = |corner: &Corner| Corner {
                    at: Point { x: corner.at.x * scale, y: corner.at.y * scale },
                    radius: corner.radius * scale,
                };
                canvas.shape_of(&corners.iter().map(corner).collect::<Vec<_>>())
            }
        };
        frame.surface.shape_backdrop(shape.as_ref().map(Shape::geometry))?;
        frame.surface.show_backdrop(Some(desk.light))
    }

    fn is_ready(&self, frame: &Frame) -> bool {
        frame.surface.is_ready()
    }

    fn draw(
        &mut self,
        frame: &mut Frame,
        canvas: &mut Canvas,
        scale: f32,
        change: Paint,
        paint: &mut dyn FnMut(&mut Canvas, Rect),
    ) -> Result<()> {
        if let Some((since, count)) = &mut self.draws {
            *count += 1;
            let ms = since.elapsed().as_millis();
            if ms >= 1000 {
                drag::trace(format_args!("paint calls={count} elapsed_ms={ms}"));
                (*since, *count) = (std::time::Instant::now(), 0);
            }
        }
        let (device, dpi) = (canvas.device.clone(), 96.0 * scale);
        let size = frame.surface.size();
        match change {
            Paint::All => frame.surface.draw(&device, dpi, |_| {
                paint(canvas, Rect::new(0.0, 0.0, size.0 as f32 / scale, size.1 as f32 / scale));
            }),
            Paint::Only(areas) => frame.surface.draw_parts(&device, dpi, areas.all(), |_, area| paint(canvas, area)),
        }
    }

    fn show(&mut self, frame: &mut Frame, _: Manners, under: Option<&Frame>) {
        let place = under.map_or(HWND_TOPMOST, |under| under.window);
        unsafe { SetWindowLongPtrW(frame.window, GWLP_USERDATA, under.map_or(0, |bar| bar.window.0 as isize)) };
        let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let _ = unsafe { SetWindowPos(frame.window, Some(place), 0, 0, 0, 0, how) };
    }

    fn hide(&mut self, frame: &mut Frame) {
        unsafe {
            let had = GetForegroundWindow() == frame.window;
            if had && let Some(before) = self.before.window() {
                let _ = SetForegroundWindow(before);
            }
            let _ = ShowWindow(frame.window, SW_HIDE);
        }
    }

    fn focus(&mut self, frame: &Frame) {
        if self.aside {
            return;
        }
        unsafe {
            let front = GetForegroundWindow();
            // Going back to the Start menu of Windows would open it.
            if !is_ours(front) && !tsuta_shell::windows::is_start(front) {
                self.before = Destination::remember(front);
            }
            if !SetForegroundWindow(frame.window).as_bool() || GetForegroundWindow() != frame.window {
                // Windows lets only the program with the last input come to the front. After a window was dropped
                // that is its own program. An input without any movement makes it us.
                let nothing = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
                SendInput(&[nothing], size_of::<INPUT>() as i32);
                let _ = SetForegroundWindow(frame.window);
            }
            // Foreground promotion can bypass WM_WINDOWPOSCHANGING.
            let bar = HWND(GetWindowLongPtrW(frame.window, GWLP_USERDATA) as *mut _);
            if is_ours(bar) {
                let _ = SetWindowPos(bar, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    fn take_app_drops(&mut self, frame: &mut Frame, buttons: crate::apps::Buttons) {
        if self.aside {
            return;
        }
        let window = WindowId::from(frame.window);
        let hit = move |at: POINTL| {
            let mut point = POINT { x: at.x, y: at.y };
            unsafe { ScreenToClient(window.handle(), &mut point) }.ok().ok()?;
            buttons.at(Point { x: point.x as f32, y: point.y as f32 })
        };
        let over = self.report();
        let dropped = self.report();
        frame.drops = drag::register_at(
            frame.window,
            hit,
            move |key| over(Made::OverApp(window, key)),
            move |key, item| dropped(Made::AppDrop(key, item)),
        )
        .ok();
    }

    fn take_drops(&mut self, frame: &mut Frame) {
        if self.aside {
            return;
        }
        let window = WindowId::from(frame.window);
        let (over, dropped) = (self.report(), self.report());
        let over = move |on| over(Made::Over(window, on));
        frame.drops = drag::register(frame.window, over, move |item| dropped(Made::Dropped(item))).ok();
    }

    fn drag(&mut self, things: Vec<crate::drawer::Thing>) {
        if self.aside || things.is_empty() {
            return;
        }
        let Some(press) = PRESS.get() else { return };
        drag::trace("preparing");
        self.send(move || {
            let paths = match crate::drawer::sources(&things) {
                Ok(paths) => paths,
                Err(_) => return Some(Made::Dropped(None)),
            };
            use crate::drawer::Kind;
            let mut png = None;
            if let [item] = things.as_slice() {
                match item.kind {
                    Kind::Text => {
                        return Some(match std::fs::read_to_string(&paths[0]) {
                            Ok(text) => Made::Carry(press, drag::writing(&text, None)),
                            Err(_) => Made::Dropped(None),
                        });
                    }
                    Kind::Link => return Some(Made::Carry(press, drag::writing(&item.words, Some(&item.title)))),
                    Kind::Picture
                        if paths.len() == 1
                            && paths[0].extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
                            && paths[0].metadata().is_ok_and(|m| m.len() <= 160 << 20) =>
                    {
                        png = std::fs::read(&paths[0]).ok();
                    }
                    _ => {}
                }
            } else if things.iter().any(|item| matches!(item.kind, Kind::Text | Kind::Link)) {
                // Only a single virtual file is supported. Never fall back to its private path.
                return Some(Made::Dropped(None));
            }
            Some(Made::Carry(press, drag::files(&paths, png)))
        });
    }
    fn recipient(&self) -> Destination {
        self.before
    }
    fn ime(&self, frame: &Frame, caret: Rect, scale: f32) {
        if !self.aside && unsafe { GetForegroundWindow() } == frame.window {
            place_input_method(frame.window, caret, scale);
        }
    }

    fn stop_ime(&self, frame: &Frame) {
        unsafe {
            let input = ImmGetContext(frame.window);
            let _ = ImmNotifyIME(input, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
            let _ = ImmReleaseContext(frame.window, input);
        }
    }

    fn pointed(&self) -> Option<isize> {
        let mut at = POINT::default();
        unsafe { GetCursorPos(&mut at) }.ok()?;
        Some(unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) }.0 as isize)
    }

    fn work(&mut self, pane: u64, job: Job) {
        self.send(move || Some(Made::Done(pane, job())));
    }

    fn paste(&mut self, pane: u64) {
        // Without a text there is an answer, too. The panel counts them.
        self.send(move || Some(Made::Pasted(pane, clipboard_text().ok().flatten().unwrap_or_default())));
    }
}

/// Counts the clicks at one place, with the times and distances the user chose in Windows.
#[derive(Default)]
pub struct Clicks {
    count: u32,
    time: u32,
    at: POINT,
    button: Option<Button>,
}

impl Clicks {
    pub fn count(&mut self, at: POINT, button: Button, time: u32) -> u32 {
        let near = |a: i32, b: i32, limit| (a - b).abs() <= unsafe { GetSystemMetrics(limit) };
        let again = self.button == Some(button)
            && time.wrapping_sub(self.time) <= unsafe { GetDoubleClickTime() }
            && near(at.x, self.at.x, SM_CXDOUBLECLK)
            && near(at.y, self.at.y, SM_CYDOUBLECLK);
        let count = if again { self.count + 1 } else { 1 };
        *self = Clicks { count, time, at, button: Some(button) };
        count
    }
}

pub fn mods() -> Mods {
    let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0.into()) } < 0;
    Mods { ctrl: down(VK_CONTROL), shift: down(VK_SHIFT), alt: down(VK_MENU) }
}

/// The key of a message. None for keys that only write or that nobody uses.
pub fn key_of(code: VIRTUAL_KEY, mods: Mods) -> Option<Key> {
    Some(match code {
        VK_RETURN => Key::Enter,
        VK_ESCAPE => Key::Escape,
        VK_TAB => Key::Tab,
        VK_SPACE => Key::Space,
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_PRIOR => Key::PageUp,
        VK_NEXT => Key::PageDown,
        VK_BACK => Key::Backspace,
        VK_DELETE => Key::Delete,
        VIRTUAL_KEY(code @ 0x70..=0x87) => Key::Function((code - 0x6F) as u8),
        VIRTUAL_KEY(code @ (0x30..=0x39 | 0x41..=0x5A)) if mods.ctrl || mods.alt => Key::Letter(code as u8 as char),
        _ => return None,
    })
}
