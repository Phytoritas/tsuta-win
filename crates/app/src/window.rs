//! The window. It hands input to the state, shows the pictures and does what only a window can do.

mod questions;
#[cfg(test)]
mod session;
mod win;
use crate::aloud;
use crate::app::{App, Button, Command, Mods, Progress, Request, Target};
use crate::canvas::Canvas;
use crate::choosing::{
    Choosing, Question,
    browser::{BrowserReply, BrowserRequest},
};
use crate::engine::{Engine, Event, Results, WM_RESULTS};
use crate::geometry::Point;
use crate::graphics::{Device, Surface, graphics_card};
use crate::settings::{self, Beginning, Placement, Settings};
use crate::system;
use crate::tray::{Line, Touch, Tray, WM_TRAY};
use std::cell::{Cell, OnceCell, RefCell};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use trellis_actions::api::{Drag, DropEffect, DropHandler, Failure};
use trellis_actions::window as shell;
use trellis_words::words;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_UNICODETEXT, OleInitialize, OleUninitialize};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, HSTRING, PCWSTR, Result, w};

const EXTRA: PCWSTR = w!("TsutaTrellisExtra");
const CLASS: PCWSTR = w!("TsutaTrellisWindow");
/// Marks the single window that accepts IPC for this settings home.
const INBOX: PCWSTR = w!("TsutaTrellis.Inbox");
/// Another class, so nobody who looks for the usual window finds one that only waits for an answer.
const CHOOSER: PCWSTR = w!("TsutaTrellisChooser");
const BROWSER_PICKER: PCWSTR = w!("TsutaTrellisBrowserPicker");
const PROPERTIES: PCWSTR = w!("TsutaTrellisProperties");
const TIMER: usize = 1;
/// Looks whether the window that waits for a folder is still there.
const OWNER_TIMER: usize = 2;
/// Gives memory back once the window has been out of sight for a while.
const REST_TIMER: usize = 3;
/// Posted to the window when the graphics card is ready to draw.
const WM_CARD: u32 = WM_APP + 2;
/// Posted to the window once it is there. What nobody waits for comes after the first picture.
const WM_READY: u32 = WM_APP + 4;
const WM_BIN: u32 = WM_APP + 5;
const HOTKEY: i32 = 1;
/// The part at the top that resizes the window, and the length of its corners.
const EDGE: f32 = 5.0;
const CORNER: f32 = 14.0;
const SMALLEST: (f32, f32) = (640.0, 420.0);
const USUAL: (f32, f32) = (1240.0, 780.0);
const CHOOSING: (f32, f32) = (980.0, 640.0);
/// How long the end waits for the settings to reach a busy disk.
const LAST_WRITE: Duration = Duration::from_secs(3);

/// What was asked for at the start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wish {
    pub place: Option<String>,
    pub selected: Vec<PathBuf>,
    /// The preview of a file begins here.
    pub line: Option<u32>,
    /// Trellis only gets ready, beside the clock.
    pub hidden: bool,
    /// The tabs from before are there again, whatever a start opens otherwise. An update asks for this.
    pub last_tabs: bool,
    /// An explicit tab, independent of the preference for external requests.
    pub new_tab: bool,
}

struct Window {
    handle: HWND,
    bin_watch: u32,
    owner: Option<Owner>,
    state: RefCell<State>,
    /// A synchronous resize arrived while a command or picture held the state.
    resized: Cell<bool>,
    minimized: Cell<bool>,
    drops: RefCell<Option<shell::DropRegistration>>,
    /// When the timer fires.
    timer: Cell<Option<Instant>>,
    card: RefCell<Option<Receiver<ID3D11Device>>>,
    taskbar: OnceCell<Option<ITaskbarList3>>,
    tray: Tray,
    /// Windows sends this when its taskbar begins anew, without any icons.
    taskbar_began: u32,
    /// How the window appears for the first time.
    first_show: Cell<Option<SHOW_WINDOW_CMD>>,
    /// Transferred to the desktop after DispatchMessage. Never build a window inside WM_COPYDATA.
    pending: RefCell<Vec<win::Open>>,
    /// The end has begun, so another start cannot hand its folder over any more.
    closing: Cell<bool>,
    /// Windows asked about logoff. The writer already has the state from that moment.
    session_noted: Cell<bool>,
}

struct State {
    aloud: Option<std::sync::Arc<aloud::Page>>,
    app: App,
    canvas: Canvas,
    surface: Option<Surface>,
    clicks: Clicks,
    /// Windows tells when the mouse leaves.
    tracked: bool,
    /// First half of a character that arrives in two messages.
    half: Option<u16>,
}

/// Presses that follow each other quickly at the same place.
#[derive(Default)]
struct Clicks {
    count: u32,
    time: u32,
    at: POINT,
    button: Option<Button>,
}

/// Shows the window and returns at the end of Trellis.
pub fn run(wish: Wish) -> Result<()> {
    let on_trial = settings::own_home().is_some();
    // A trial with an icon beside the clock behaves like the usual Trellis in everything.
    let alone = on_trial && std::env::var_os("TRELLIS_TRAY").is_none();
    let turn = if alone { Turn::First(None) } else { turn(&wish)? };
    let only = match turn {
        Turn::First(only) => only,
        Turn::Beside => None,
        Turn::Over => return Ok(()),
    };
    begin()?;
    let is_first = alone || only.is_some();
    let mut engine = Engine::start();
    if !is_first {
        engine.store.only_read(words().unresponsive);
    }
    let settings = Settings::load(&mut engine.store);
    let placement = settings.window;
    let resident = is_first && !alone;
    let hidden = wish.hidden && resident;
    let (app, separate) = wish.start(engine, settings, resident);
    let hidden = hidden || (separate.is_some() && resident && app.settings.tray);
    let area = first_area(USUAL, None);
    let opening = Opening { class: CLASS, style: WS_OVERLAPPEDWINDOW, owner: None, area, placement, hidden };
    live(app, opening, only, None, separate).map(|_| ())
}

/// Asks for a folder on behalf of another program. Returns None when the user calls it off. The window lives beside
/// the usual one, so it takes part in nothing that belongs to that.
pub fn choose(question: Question) -> Result<Option<PathBuf>> {
    let Some(waiting) = questions::Waiting::begin()? else { return Ok(None) };
    begin()?;
    let owner = question.owner.map(|owner| HWND(owner as *mut _));
    let owner = owner.filter(|owner| unsafe { IsWindow(Some(*owner)) }.as_bool());
    let mut engine = Engine::for_a_question();
    let settings = Settings::load(&mut engine.store);
    let app = App::to_choose(engine, settings, question, Instant::now());
    let style = WS_OVERLAPPEDWINDOW & !(WS_MINIMIZEBOX | WS_MAXIMIZEBOX);
    let area = first_area(CHOOSING, owner);
    let opening = Opening { class: CHOOSER, style, owner: owner.map(Owner::Folder), area, placement: None, hidden: false };
    Ok(live(app, opening, None, Some(waiting), None)?.and_then(|choice| choice.answer))
}

#[derive(Clone, Copy)]
enum Owner {
    Folder(HWND),
    /// Keep this external dialog enabled and retain its original identity throughout.
    Browser(BrowserOwner),
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct BrowserOwner {
    handle: HWND,
    process: u32,
    thread: u32,
}

impl BrowserOwner {
    fn read(handle: HWND) -> Option<Self> {
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(handle, Some(&mut process)) };
        (thread != 0 && process != 0 && unsafe { IsWindowVisible(handle).as_bool() }).then_some(Self { handle, process, thread })
    }

    fn present(self) -> bool {
        Self::read(self.handle) == Some(self)
    }
}

/// An owned picker beside the original Windows dialog. If that dialog closes,
/// changes identity or loses the foreground during startup, leave it alone.
pub fn browser_picker(request: BrowserRequest) -> Result<Option<BrowserReply>> {
    let Some(dialog) = BrowserOwner::read(HWND(request.owner as *mut _)) else { return Ok(None) };
    let Some(waiting) = questions::Waiting::begin()? else { return Ok(None) };
    begin()?;
    let mut engine = Engine::for_a_question();
    let settings = Settings::load(&mut engine.store);
    let app = App::for_browser(engine, settings, request, Instant::now());
    let style = WS_OVERLAPPEDWINDOW & !(WS_MINIMIZEBOX | WS_MAXIMIZEBOX);
    let area = first_area(CHOOSING, Some(dialog.handle));
    let owner = Some(Owner::Browser(dialog));
    let opening = Opening { class: BROWSER_PICKER, style, owner, area, placement: None, hidden: false };
    if !dialog.present() {
        unsafe { OleUninitialize() };
        return Ok(None);
    }
    let answer = live(app, opening, None, Some(waiting), None)?;
    Ok(answer.filter(|_| dialog.present()).and_then(Choosing::browser_reply))
}

/// No restored tabs, tray icon, hotkey or connection to a running Trellis.
pub fn properties(paths: Vec<PathBuf>) -> Result<()> {
    if paths.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    begin()?;
    let mut engine = Engine::for_a_question();
    let settings = Settings::load(&mut engine.store);
    let height = if paths.len() > 1 {
        342.0
    } else if paths[0].parent().is_none() {
        312.0
    } else {
        456.0
    };
    let app = App::for_properties(engine, settings, paths, Instant::now());
    let area = first_area((514.0, height), None);
    let opening = Opening { class: PROPERTIES, style: WS_POPUP | WS_SYSMENU, owner: None, area, placement: None, hidden: false };
    live(app, opening, None, None, None).map(|_| ())
}

fn begin() -> Result<()> {
    // The folder this was started from stays free.
    if let Some(windows) = std::env::var_os("SystemRoot") {
        let _ = std::env::set_current_dir(windows);
    }
    unsafe { OleInitialize(None) }
}

/// How the window comes up.
struct Opening {
    class: PCWSTR,
    style: WINDOW_STYLE,
    /// It stays above this window. Only the original folder chooser disables its owner.
    owner: Option<Owner>,
    area: RECT,
    /// Where it was the last time.
    placement: Option<Placement>,
    hidden: bool,
}

/// Sibling windows reuse an initialized D3D device but draw through their own Direct2D contexts.
fn create(mut app: App, opening: Opening, warm: Option<ID3D11Device>) -> Result<Rc<Window>> {
    let Opening { class, style, owner, area, placement, hidden } = opening;
    let choosing = app.choosing.is_some();
    let browser = matches!(owner, Some(Owner::Browser(_)));
    let detached = app.detached.is_some();
    let device = warm.and_then(|card| Device::on(card).ok());
    let ready = device.is_some();
    let canvas = Canvas::new(match device {
        Some(device) => device,
        None => Device::quick()?,
    })?;
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        });
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let title = w!("Tsuta Trellis");
        let handle = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            class,
            title,
            style,
            area.left,
            area.top,
            width,
            height,
            owner.map(|owner| match owner {
                Owner::Folder(handle) => handle,
                Owner::Browser(dialog) => dialog.handle,
            }),
            None,
            Some(instance),
            None,
        )?;
        if let Some(placement) = placement {
            place(handle, &placement);
        }
        let round = DWMWCP_ROUND;
        set_look(handle, DWMWA_WINDOW_CORNER_PREFERENCE, &round);
        let none = DWMWA_COLOR_NONE;
        set_look(handle, DWMWA_BORDER_COLOR, &none);

        app.scale = GetDpiForWindow(handle) as f32 / 96.0;
        (app.system_dark, app.see_through) = system_look(&canvas.device);
        app.apply_look();
        app.requests.push(Request::LookChanged);
        let window = Rc::new(Window {
            handle,
            owner,
            state: RefCell::new(State {
                aloud: None,
                app,
                canvas,
                surface: None,
                clicks: Clicks::default(),
                tracked: false,
                half: None,
            }),
            resized: Cell::new(false),
            minimized: Cell::new(false),
            drops: RefCell::new(None),
            bin_watch: if detached || browser || system::trial() { 0 } else { watch_bin(handle) },
            timer: Cell::new(None),
            card: RefCell::new((!ready).then(|| load_card(handle.0 as isize))),
            taskbar: OnceCell::new(),
            tray: Tray::new(handle),
            taskbar_began: RegisterWindowMessageW(w!("TaskbarCreated")),
            first_show: Cell::new(None),
            pending: RefCell::default(),
            closing: Cell::new(false),
            session_noted: Cell::new(false),
        });
        SetWindowLongPtrW(handle, GWLP_USERDATA, Rc::as_ptr(&window) as isize);
        let frame = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        if let Err(error) = SetWindowPos(handle, None, 0, 0, 0, 0, frame) {
            let _ = DestroyWindow(handle);
            return Err(error);
        }
        window.mark_inbox();
        if !choosing && !detached {
            *window.drops.borrow_mut() = shell::accept_drops(handle.0 as isize, Rc::new(Drops(handle))).ok();
        }

        // A tray launch needs no drawing surface until the first Win+E.
        window.with(|state| {
            let events = state.app.engine.results.take();
            state.app.events(events);
            if hidden {
                let fresh = state.app.fresh;
                state.app.hide();
                // This is the initial wait, not a user leaving an open tab.
                state.app.fresh = fresh;
            } else {
                state.paint(handle);
            }
        });
        if window.closing.get() {
            return Ok(window);
        }
        let maximized = placement.is_some_and(|placement| placement.maximized);
        window.first_show.set(Some(first_show(maximized)));
        if let Some(Owner::Browser(dialog)) = owner {
            if !dialog.present() || GetForegroundWindow() != dialog.handle || SetTimer(Some(handle), OWNER_TIMER, 250, None) == 0
            {
                window.cancel_question();
                return Ok(window);
            }
        } else {
            window.hold_owner(true);
        }
        if !hidden {
            if choosing || detached {
                window.appear();
            } else {
                window.show();
            }
        }
        window.state.borrow().app.engine.results.announce_to(handle.0 as isize);
        if !hidden && !detached {
            window.with(|state| state.app.read_places());
        }
        if class != EXTRA && !detached && !browser {
            let _ = PostMessageW(Some(handle), WM_READY, WPARAM(0), LPARAM(0));
        }
        Ok(window)
    }
}

fn watch_bin(handle: HWND) -> u32 {
    unsafe {
        let Ok(pidl) = SHGetKnownFolderIDList(&FOLDERID_RecycleBinFolder, 0, None) else { return 0 };
        let entry = SHChangeNotifyEntry { pidl, fRecursive: true.into() };
        let watch =
            SHChangeNotifyRegister(handle, SHCNRF_ShellLevel | SHCNRF_NewDelivery, SHCNE_ALLEVENTS.0 as i32, WM_BIN, 1, &entry);
        windows::Win32::System::Com::CoTaskMemFree(Some(pidl.cast()));
        watch
    }
}

fn live(
    app: App,
    opening: Opening,
    only: Option<Only>,
    waiting: Option<questions::Waiting>,
    separate: Option<Wish>,
) -> Result<Option<Choosing>> {
    let detached = app.detached.is_some();
    let browser = app.browser_mode().is_some();
    let enabled = !detached && app.choosing.is_none() && (app.resident || settings::own_home().is_some());
    let window = create(app, opening, None)?;
    if let Some(wish) = separate {
        window.pending.borrow_mut().push(win::Open::External(wish));
    }
    let card = detached.then(|| window.clone());
    let question = window.state.borrow().app.choosing.is_some().then(|| window.clone());
    let mut desk = win::Desk::new(window, enabled);
    desk.after();
    desk.call();
    unsafe {
        let mut message = MSG::default();
        while !desk.windows.is_empty() {
            if let Some(waiting) = &waiting {
                if !waiting.next(&mut message) {
                    desk.windows[0].cancel_question();
                    break;
                }
            } else if GetMessageW(&mut message, None, 0, 0).0 <= 0 {
                break;
            }
            if !desk.dispatch(&message) {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            desk.after();
        }
        drop(desk);
        if !browser {
            shell::keep_clipboard();
        }
        // Windows may be busy for a while with work that is done already, or a window of its menu is still open.
        // Another start does not have to wait for that.
        drop(only);
        let answer = question.and_then(|window| window.state.borrow_mut().app.choosing.take());
        let native = card.and_then(|window| window.state.borrow_mut().app.detached.take());
        if let Some(card) = native.filter(|card| !card.native.is_empty()) {
            let _ = trellis_actions::desktop::windows_properties(&card.native);
        }
        trellis_actions::wait_for_shell();
        OleUninitialize();
        // A lost caller may race with the final click, leaving no next message
        // on which the normal cancellation loop would see its signal.
        Ok(answer.filter(|_| !browser || !waiting.as_ref().is_some_and(questions::Waiting::cancelled)))
    }
}

/// Loading the driver of the graphics card takes longer than all the rest of the start. The
/// processor draws until it is ready, and for good when it never is.
fn load_card(window: isize) -> Receiver<ID3D11Device> {
    let (send, card) = channel();
    let load = move || {
        if let Ok(ready) = graphics_card()
            && send.send(ready).is_ok()
        {
            let _ = unsafe { PostMessageW(Some(HWND(window as *mut _)), WM_CARD, WPARAM(0), LPARAM(0)) };
        }
    };
    let _ = std::thread::Builder::new().name("card".to_owned()).spawn(load);
    card
}

/// What a start turns into.
enum Turn {
    /// Without anything to hold when it does not matter how many run.
    First(Option<Only>),
    /// Another one runs and gives no sign of life. The user still gets a window.
    Beside,
    /// The window that is open already took the folder over.
    Over,
}

/// Held by the one Trellis that writes the settings.
struct Only(HANDLE);

impl Drop for Only {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// Belongs to the one Trellis that runs. The others wait for it or give up.
fn instance_name() -> String {
    let mut name = "Local\\TsutaTrellis".to_owned();
    if let Some(home) = settings::own_home() {
        let mut hasher = DefaultHasher::new();
        home.hash(&mut hasher);
        name += &format!("-{:x}", hasher.finish());
    }
    name
}

fn one_at_a_time() -> Result<HANDLE> {
    unsafe { CreateMutexW(None, false, &HSTRING::from(instance_name())) }
}

/// Only one Trellis runs at a time, because all of them would write the same settings. An earlier start that
/// has no window yet, or that is just ending, is waited for.
fn turn(wish: &Wish) -> Result<Turn> {
    let only = one_at_a_time()?;
    let patience = Instant::now() + Duration::from_secs(5);
    let mut wait = 0;
    while unsafe { WaitForSingleObject(only, wait) } == WAIT_TIMEOUT {
        if wish.hidden || send_over(WISH, &wish.write()) {
            return Ok(Turn::Over);
        }
        if Instant::now() > patience {
            return Ok(Turn::Beside);
        }
        wait = 50;
    }
    Ok(Turn::First(Some(Only(only))))
}

/// Asks the Trellis that runs to end, for example before a new version takes its place. Returns whether none
/// runs any more. While files are being copied its window asks the user, and this start does not wait for that.
pub fn end_the_other() -> Result<bool> {
    questions::cancel_all();
    let mutex = one_at_a_time()?;
    let patience = Instant::now() + Duration::from_secs(5);
    let mut told = false;
    while unsafe { WaitForSingleObject(mutex, 20) } == WAIT_TIMEOUT {
        if Instant::now() > patience {
            let _ = unsafe { CloseHandle(mutex) };
            return Ok(false);
        }
        told = told || send_over(END, "");
    }
    let _only = Only(mutex);
    // Choosers do not hold the browser mutex. The installer needs both kinds to finish.
    while questions::cancel_all() {
        if Instant::now() > patience {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(true)
}

/// What a start asks of the window that is there already.
const WISH: usize = 1;
const END: usize = 2;

fn inbox() -> HANDLE {
    let mut hasher = DefaultHasher::new();
    instance_name().hash(&mut hasher);
    HANDLE(((hasher.finish() as usize & 0x7fff_ffff) | 1) as _)
}

/// The original window may have closed. Never send a folder or --quit to another trial.
fn receiver() -> Option<HWND> {
    let wanted = inbox();
    let mut legacy = None;
    for class in [CLASS, EXTRA] {
        let mut after = None;
        while let Ok(window) = unsafe { FindWindowExW(None, after, class, None) } {
            let owner = unsafe { GetPropW(window, INBOX) };
            if owner == wanted {
                return Some(window);
            }
            if owner.0.is_null() && legacy.is_none() {
                legacy = Some(window);
            }
            after = Some(window);
        }
    }
    // An installed version from before the marker still has to accept an installer's --quit.
    legacy.filter(|_| settings::own_home().is_none())
}

/// Gives the text to the window that is there already. Returns false when it does not answer.
fn send_over(what: usize, text: &str) -> bool {
    unsafe {
        let Some(open) = receiver() else {
            return false;
        };
        let mut process = 0;
        GetWindowThreadProcessId(open, Some(&mut process));
        let _ = AllowSetForegroundWindow(process);
        let letters: Vec<u16> = text.encode_utf16().collect();
        let data = COPYDATASTRUCT { dwData: what, cbData: letters.len() as u32 * 2, lpData: letters.as_ptr() as *mut _ };
        let data = LPARAM(&data as *const _ as isize);
        let mut answer = 0;
        SendMessageTimeoutW(open, WM_COPYDATA, WPARAM(0), data, SMTO_ABORTIFHUNG, 3_000, Some(&mut answer)).0 != 0 && answer == 1
    }
}

impl Wish {
    fn has_target(&self) -> bool {
        self.place.is_some() || !self.selected.is_empty()
    }

    fn in_tabs(&self, settings: &Settings) -> bool {
        self.new_tab || settings.external_tabs
    }

    fn start(self, engine: Engine, mut settings: Settings, resident: bool) -> (App, Option<Wish>) {
        // A folder or Win+E can reach us before the login shortcut. Resume the same
        // session in either order, without changing what an ordinary start opens.
        let usual = settings.beginning;
        let interrupted = resident && settings.tray && settings.resume_tabs;
        if self.last_tabs || interrupted {
            settings.beginning = Beginning::Last;
        }
        let mut app = App::new(engine, settings, None, Instant::now());
        app.settings.beginning = usual;
        app.resident = resident;
        if !app.fresh && !interrupted && app.settings.tray {
            app.tabs_changed();
        }
        if !app.fresh && self.has_target() && !self.in_tabs(&app.settings) {
            // A saved session belongs to the primary window, even when the first launch was a download.
            return (app, Some(self));
        }
        let tab = !app.fresh && (self.has_target() || self.new_tab);
        self.apply(&mut app, tab);
        (app, None)
    }

    fn apply(self, app: &mut App, tab: bool) {
        if tab {
            // Even the initial favourite belongs to the user once it is on screen.
            app.fresh = false;
        }
        if !self.selected.is_empty() {
            app.select_files(self.selected);
        } else if let Some(place) = &self.place {
            app.open_at(place, self.line);
        } else if tab {
            app.run(Command::NewTab);
        }
    }

    /// As one text for the window that is there already. No path has a line break in it.
    fn write(&self) -> String {
        let mut text = if !self.selected.is_empty() {
            format!("--select\n{}", self.selected.iter().map(|path| path.to_string_lossy()).collect::<Vec<_>>().join("\n"))
        } else {
            let place = self.place.as_deref().unwrap_or_default();
            self.line.map_or(place.to_owned(), |line| format!("{place}\n{line}"))
        };
        for (flag, on) in [("--new-tab", self.new_tab), ("--last-tabs", self.last_tabs)] {
            if on {
                text = if text.is_empty() { flag.to_owned() } else { format!("{flag}\n{text}") };
            }
        }
        text
    }

    fn read(mut text: &str) -> Wish {
        let mut wish = Wish::default();
        for (flag, set) in [("--last-tabs", &mut wish.last_tabs), ("--new-tab", &mut wish.new_tab)] {
            let (head, rest) = text.split_once('\n').unwrap_or((text, ""));
            if head == flag {
                *set = true;
                text = rest;
            }
        }
        if let Some(paths) = text.strip_prefix("--select\n") {
            wish.selected = paths.lines().map(PathBuf::from).filter(|path| path.is_absolute()).collect();
        } else {
            let (place, line) = text.split_once('\n').unwrap_or((text, ""));
            wish.place = (!place.is_empty()).then(|| place.to_owned());
            wish.line = line.parse().ok();
        }
        wish
    }
}

#[test]
fn a_wish_reaches_the_open_window_whole() {
    let selected = Wish { selected: vec![r"C:\Test\한 곳".into(), r"C:\Test\a.txt".into()], ..Wish::default() };
    assert_eq!(Wish::read(&selected.write()), selected);
    let new_tab = Wish { new_tab: true, ..Wish::default() };
    assert_eq!(Wish::read(&new_tab.write()), new_tab);
    let requested = Wish { new_tab: true, last_tabs: true, ..selected };
    assert_eq!(Wish::read(&requested.write()), requested);
    for (place, line) in [(Some("C:\\가 나\\1.rs"), Some(42)), (Some("C:\\"), None), (None, None)] {
        let wish = Wish { place: place.map(str::to_owned), line, ..Wish::default() };
        assert_eq!(Wish::read(&wish.write()), wish);
        let requested = Wish { new_tab: true, ..wish };
        assert_eq!(Wish::read(&requested.write()), requested);
    }
}

/// In the middle of the window it belongs to, or of the screen the mouse is on.
fn first_area(usual: (f32, f32), owner: Option<HWND>) -> RECT {
    unsafe {
        let mut around = RECT::default();
        let owner = owner.filter(|owner| !IsIconic(*owner).as_bool() && GetWindowRect(*owner, &mut around).is_ok());
        let monitor = match owner {
            Some(owner) => MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
            None => {
                let mut mouse = POINT::default();
                let _ = GetCursorPos(&mut mouse);
                MonitorFromPoint(mouse, MONITOR_DEFAULTTOPRIMARY)
            }
        };
        let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut screen);
        let (mut dpi, mut other) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut other);
        let scale = dpi as f32 / 96.0;
        let work = screen.rcWork;
        let around = if owner.is_some() { around } else { work };
        let fit = |usual: f32, (from, to): (i32, i32), (start, end): (i32, i32)| {
            let length = ((usual * scale) as i32).min((to - from) * 23 / 25);
            let begin = (start + (end - start - length) / 2).min(to - length).max(from);
            (begin, begin + length)
        };
        let (left, right) = fit(usual.0, (work.left, work.right), (around.left, around.right));
        let (top, bottom) = fit(usual.1, (work.top, work.bottom), (around.top, around.bottom));
        RECT { left, top, right, bottom }
    }
}

/// Puts the hidden window where it was. Windows moves it when that screen is gone.
fn place(handle: HWND, placement: &Placement) {
    let (left, top, right, bottom) = (placement.left, placement.top, placement.right, placement.bottom);
    let area = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        showCmd: SW_HIDE.0 as u32,
        rcNormalPosition: RECT { left, top, right, bottom },
        ..Default::default()
    };
    let _ = unsafe { SetWindowPlacement(handle, &area) };
}

/// A shortcut may ask for another way to start, such as minimized.
fn first_show(maximized: bool) -> SHOW_WINDOW_CMD {
    let mut start = STARTUPINFOW::default();
    unsafe { GetStartupInfoW(&mut start) };
    let asked = SHOW_WINDOW_CMD(start.wShowWindow.into());
    if start.dwFlags.contains(STARTF_USESHOWWINDOW) && !matches!(asked, SW_SHOWNORMAL | SW_SHOWDEFAULT | SW_HIDE) {
        return asked;
    }
    if maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL }
}

fn set_look<T>(handle: HWND, attribute: DWMWINDOWATTRIBUTE, value: &T) {
    let _ = unsafe { DwmSetWindowAttribute(handle, attribute, value as *const T as *const _, size_of::<T>() as u32) };
}

/// Whether Windows is dark, and whether it shows transparency effects.
fn system_look(device: &Device) -> (bool, bool) {
    let read = |name: PCWSTR, usual: u32| unsafe {
        let mut value = usual;
        let mut size = 4;
        let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let place = &mut value as *mut u32;
        let result = RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, Some(place.cast()), Some(&mut size));
        if result.is_ok() { value } else { usual }
    };
    (read(w!("AppsUseLightTheme"), 1) == 0, read(w!("EnableTransparency"), 1) != 0 && device.has_card())
}

fn window_of(handle: HWND) -> Option<&'static Window> {
    unsafe { (GetWindowLongPtrW(handle, GWLP_USERDATA) as *const Window).as_ref() }
}

extern "system" fn procedure(handle: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let answer = window_of(handle).and_then(|window| window.receive(message, wparam, lparam));
    answer.unwrap_or_else(|| unsafe { DefWindowProcW(handle, message, wparam, lparam) })
}

fn mods() -> Mods {
    let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0.into()) } < 0;
    Mods { ctrl: down(VK_CONTROL), shift: down(VK_SHIFT), alt: down(VK_MENU) }
}

/// The two halves of a message parameter as signed numbers.
fn halves(lparam: LPARAM) -> POINT {
    POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: (lparam.0 >> 16 & 0xFFFF) as i16 as i32 }
}

impl Window {
    fn mark_inbox(&self) {
        if self.state.borrow().app.resident {
            let _ = unsafe { SetPropW(self.handle, INBOX, Some(inbox())) };
        }
    }

    /// Lets the state react and afterwards does what it asked for. Windows may send further messages
    /// during that work, so the state is free again by then.
    fn with<R>(&self, react: impl FnOnce(&mut State) -> R) -> Option<R> {
        let mut state = self.state.try_borrow_mut().ok()?;
        state.app.now = Instant::now();
        let result = react(&mut state);
        if self.resized.take() {
            // SetWindowPos can deliver several nested size and DPI changes. Use the final window,
            // not a saved message pointer or the scale from an intermediate monitor.
            let dpi = unsafe { GetDpiForWindow(self.handle) };
            if dpi != 0 {
                state.app.scale = dpi as f32 / 96.0;
                if !unsafe { IsIconic(self.handle) }.as_bool() {
                    state.app.maximized = unsafe { IsZoomed(self.handle) }.as_bool();
                }
                state.app.dirty = true;
            }
        }
        let requests = std::mem::take(&mut state.app.requests);
        let (dirty, wake) = (state.app.dirty, state.app.next_wake());
        let hidden = state.app.hidden;
        let ready = state.surface.is_some();
        drop(state);
        let out_of_sight = hidden || self.minimized.get();
        if dirty && !out_of_sight {
            let _ = unsafe { InvalidateRect(Some(self.handle), None, false) };
        } else {
            self.wake_at(if ready || out_of_sight { wake } else { Some(Instant::now() + Duration::from_secs(1)) });
        }
        for request in requests {
            self.fulfil(request);
        }
        Some(result)
    }

    /// The same for input that is meant for what the picture shows. Whatever changed since the last picture is
    /// drawn first, so the places of rows and buttons match the state.
    fn with_picture<R>(&self, react: impl FnOnce(&mut State) -> R) -> Option<R> {
        self.with(|state| {
            if state.app.dirty {
                state.paint(self.handle);
            }
            react(state)
        })
    }

    fn wake_at(&self, time: Option<Instant>) {
        if self.timer.replace(time) == time {
            return;
        }
        match time {
            Some(time) => {
                let wait = time.saturating_duration_since(Instant::now()).as_millis() as u32 + 1;
                unsafe { SetTimer(Some(self.handle), TIMER, wait, None) };
            }
            None => {
                let _ = unsafe { KillTimer(Some(self.handle), TIMER) };
            }
        }
    }

    /// Returns true when the key was used, so it types no letter.
    fn key(&self, message: &MSG) -> bool {
        let key = VIRTUAL_KEY(message.wParam.0 as u16);
        let repeat = message.lParam.0 >> 30 & 1 == 1;
        self.with_picture(|state| state.app.key(key, mods(), repeat)).unwrap_or(false)
    }

    fn take_results(&self) {
        let late = self.with(|state| {
            use trellis_files::api::{FilesEvent, FolderState};
            let events = state.app.engine.results.take();
            let first = events.iter().any(|event| {
                matches!(event, Event::Files(FilesEvent::Folder { state: FolderState::Listing(list), .. }) if list.revision == 1)
            });
            state.app.events(events);
            state.app.dirty && !state.app.hidden && (first || state.app.painted.elapsed() > Duration::from_millis(40))
        });
        // Show the names before a stream of thumbnail results can hold up WM_PAINT.
        if late == Some(true) {
            let _ = unsafe { UpdateWindow(self.handle) };
        }
    }

    /// The answer to a message, or None when Windows should handle it.
    fn receive(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        const DONE: Option<LRESULT> = Some(LRESULT(0));
        let handle = self.handle;
        match message {
            _ if message == self.taskbar_began => {
                self.show_tray();
                DONE
            }
            WM_READY => {
                self.get_ready();
                DONE
            }
            WM_BIN => {
                unsafe {
                    let mut items = std::ptr::null_mut();
                    let mut event = 0;
                    let lock = SHChangeNotification_Lock(
                        HANDLE(wparam.0 as *mut _),
                        lparam.0 as u32,
                        Some(&mut items),
                        Some(&mut event),
                    );
                    if !lock.is_invalid() {
                        let _ = SHChangeNotification_Unlock(lock);
                        self.with(|state| state.app.read_bin());
                    }
                }
                DONE
            }
            WM_TRAY => {
                match Tray::touch(wparam, lparam) {
                    Some(Touch::Click) => self.appear(),
                    Some(Touch::Menu(at)) => self.tray_menu(at),
                    None => {}
                }
                DONE
            }
            WM_HOTKEY => {
                let in_front = unsafe { IsWindowVisible(handle).as_bool() && GetForegroundWindow() == handle };
                if in_front {
                    self.hide()
                } else {
                    self.appear()
                }
                DONE
            }
            WM_PAINT => {
                let _ = unsafe { ValidateRect(Some(handle), None) };
                self.with(|state| state.paint(handle));
                DONE
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_RESULTS => {
                self.take_results();
                DONE
            }
            WM_TIMER if wparam.0 == TIMER => {
                self.wake_at(None);
                // A minimized window has no drawable area. Waiting for paint to run a due task
                // would keep rearming the timer for the same expired deadline.
                self.with(|state| match state.app.hidden || self.minimized.get() {
                    true => state.app.tick(Instant::now()),
                    false => state.app.dirty = true,
                });
                DONE
            }
            WM_TIMER if wparam.0 == OWNER_TIMER => {
                // Windows only cuts the tie when the window of another program goes away.
                match self.owner {
                    Some(Owner::Browser(dialog)) if !dialog.present() => self.cancel_question(),
                    Some(Owner::Folder(owner)) if !unsafe { IsWindow(Some(owner)) }.as_bool() => {
                        self.with(|state| state.app.close());
                    }
                    _ => {}
                }
                DONE
            }
            WM_TIMER if wparam.0 == REST_TIMER => {
                let _ = unsafe { KillTimer(Some(self.handle), REST_TIMER) };
                self.with(|state| {
                    if state.app.hidden {
                        state.rest();
                    } else if self.minimized.get() {
                        // Keep the last surface for taskbar previews. The device may be drawing
                        // another window, so leave its shared driver resources alone.
                        state.canvas.rest();
                        state.app.thumbnails.clear();
                        state.app.asked_thumbnails.clear();
                    }
                });
                DONE
            }
            WM_CARD => {
                if let Some(card) = self.card.take().and_then(|card| card.try_recv().ok()) {
                    self.with(|state| state.draw_with(card));
                }
                DONE
            }
            WM_SIZE => {
                self.minimized.set(wparam.0 as u32 == SIZE_MINIMIZED);
                if self.minimized.get() {
                    unsafe { SetTimer(Some(handle), REST_TIMER, 5000, None) };
                    self.with(|state| state.app.engine.files.set_visible_folders(&[]));
                } else {
                    let updated = self.with(|state| {
                        state.app.maximized = wparam.0 as u32 == SIZE_MAXIMIZED;
                        state.app.dirty = true;
                    });
                    if updated.is_some() {
                        let _ = unsafe { UpdateWindow(handle) };
                    } else {
                        self.resized.set(true);
                    }
                }
                DONE
            }
            WM_NCCALCSIZE if wparam.0 != 0 => Some(self.frame(message, wparam, lparam)),
            WM_NCHITTEST => Some(self.part_at(message, wparam, lparam)),
            WM_GETMINMAXINFO => {
                if self.state.try_borrow().is_ok_and(|state| state.app.detached.is_some()) {
                    return None;
                }
                let scale = unsafe { GetDpiForWindow(handle) } as f32 / 96.0;
                let limits = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                limits.ptMinTrackSize = POINT { x: (SMALLEST.0 * scale) as i32, y: (SMALLEST.1 * scale) as i32 };
                DONE
            }
            WM_DPICHANGED => {
                let updated = self.with(|state| {
                    state.app.scale = (wparam.0 & 0xFFFF) as f32 / 96.0;
                    state.app.dirty = true;
                });
                if updated.is_none() {
                    self.resized.set(true);
                }
                let area = unsafe { *(lparam.0 as *const RECT) };
                let (width, height) = (area.right - area.left, area.bottom - area.top);
                let _ = unsafe { SetWindowPos(handle, None, area.left, area.top, width, height, SWP_NOZORDER | SWP_NOACTIVATE) };
                DONE
            }
            WM_ACTIVATE => {
                if wparam.0 & 0xFFFF == WA_INACTIVE as usize {
                    self.with(|state| {
                        state.app.engine.files.set_visible_folders(&[]);
                        state.app.left_alone();
                    });
                } else {
                    self.with(|state| {
                        state.visible_folders(true);
                        state.app.see_usual_tone();
                        state.app.read_bin();
                    });
                }
                None
            }
            WM_SETTINGCHANGE => {
                let about = PCWSTR(lparam.0 as *const u16);
                let about = if about.is_null() { String::new() } else { unsafe { about.to_string() }.unwrap_or_default() };
                if about == "Environment" && settings::own_home().is_none() {
                    // The broadcast reaches every window, but the environment belongs to the process.
                    if self.state.try_borrow().is_ok_and(|s| s.app.resident) {
                        let _ = std::thread::Builder::new().spawn(system::renew_environment);
                    }
                    self.with(|state| state.app.read_places());
                }
                self.with(|state| {
                    (state.app.system_dark, state.app.see_through) = system_look(&state.canvas.device);
                    state.app.apply_look();
                    state.app.requests.push(Request::LookChanged);
                    state.app.dirty = true;
                });
                if about == "ImmersiveColorSet" {
                    self.show_tray();
                }
                None
            }
            WM_DEVICECHANGE => {
                if matches!(wparam.0 as u32, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE | DBT_DEVNODES_CHANGED) {
                    self.with(|state| state.app.read_devices());
                }
                if matches!(wparam.0 as u32, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE) {
                    self.with(|state| state.app.engine.files.refresh_drives());
                }
                None
            }
            WM_COPYDATA if self.closing.get() || !self.state.try_borrow().is_ok_and(|state| state.app.resident) => DONE,
            WM_COPYDATA => {
                if lparam.0 == 0 {
                    return DONE;
                }
                let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
                if data.dwData == END {
                    self.quit_all();
                    return Some(LRESULT(1));
                }
                if data.dwData != WISH || !data.cbData.is_multiple_of(2) || data.cbData != 0 && data.lpData.is_null() {
                    return DONE;
                }
                let letters: &[u16] = match data.lpData.is_null() {
                    true => &[],
                    false => unsafe { std::slice::from_raw_parts(data.lpData.cast(), data.cbData as usize / 2) },
                };
                let wish = Wish::read(&String::from_utf16_lossy(letters));
                Some(LRESULT(self.queue(win::Open::External(wish)) as isize))
            }
            WM_SYSCOMMAND if wparam.0 as u32 & 0xFFF0 == SC_KEYMENU && lparam.0 == 0 => DONE,
            WM_CONTEXTMENU => DONE,
            // The Trellis X is a client-area button. An external close is not
            // permission to dismiss the browser's original file dialog.
            WM_CLOSE if matches!(self.owner, Some(Owner::Browser(_))) => {
                self.cancel_question();
                DONE
            }
            WM_CLOSE => {
                self.with(|state| state.app.close());
                DONE
            }
            WM_QUERYENDSESSION => {
                // Start the asynchronous write while Windows still asks other applications.
                self.session_noted.set(self.note());
                Some(LRESULT(1))
            }
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    questions::cancel_all();
                    if self.state.try_borrow().is_ok_and(|state| state.app.choosing.is_some()) {
                        self.cancel_question();
                    } else {
                        self.save();
                    }
                }
                self.session_noted.set(false);
                DONE
            }
            WM_DESTROY => {
                let _ = unsafe { RemovePropW(handle, INBOX) };
                if self.bin_watch != 0 {
                    let _ = unsafe { SHChangeNotifyDeregister(self.bin_watch) };
                }
                self.closing.set(true);
                if let Ok(mut state) = self.state.try_borrow_mut() {
                    state.app.win.forget();
                }
                // A synchronous WM_CLOSE can arrive while GetMessage is waiting.
                let _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0)) };
                DONE
            }
            WM_GETOBJECT if lparam.0 as i32 == windows::Win32::UI::Accessibility::UiaRootObjectId => {
                let page = self.with(|state| {
                    let page = state.aloud.get_or_insert_with(|| aloud::Page::new(handle.into())).clone();
                    if state.app.spoken.is_none() {
                        state.app.spoken = Some(Vec::new());
                        state.paint(handle);
                    }
                    page
                })?;
                aloud::answer(&page, wparam, lparam)
            }
            aloud::WM_PRESS => {
                self.with_picture(|state| {
                    let Some(page) = &state.aloud else {
                        return;
                    };
                    let Ok(part) = page.part(wparam.0) else {
                        return;
                    };
                    let point = state.point(halves(lparam));
                    if !part.area.contains(point) {
                        return;
                    }
                    let app = &mut state.app;
                    app.mouse_down(point, Button::Left, Mods::default(), 1);
                    app.mouse_up(point, Button::Left);
                });
                DONE
            }
            WM_CHAR | WM_IME_SETCONTEXT | WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION | WM_IME_ENDCOMPOSITION => {
                self.typing(message, wparam, lparam)
            }
            _ => self.mouse(message, wparam, lparam),
        }
    }

    /// Takes the title bar away and keeps the frame at the other sides, which Windows needs for
    /// resizing, snapping and the shadow.
    fn frame(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        unsafe {
            let area = &mut (*(lparam.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
            let top = area.top;
            let answer = DefWindowProcW(self.handle, message, wparam, lparam);
            area.top = top;
            if IsZoomed(self.handle).as_bool() {
                let dpi = GetDpiForWindow(self.handle);
                area.top += GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                // A taskbar that hides itself only comes back when a line of the screen stays free.
                let mut bar = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() };
                if SHAppBarMessage(ABM_GETSTATE, &mut bar) as u32 & ABS_AUTOHIDE != 0 {
                    area.bottom -= 2;
                }
            }
            answer
        }
    }

    fn part_at(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let part = |code: u32| LRESULT(code as isize);
        let standard = unsafe { DefWindowProcW(self.handle, message, wparam, lparam) };
        if standard != part(HTCLIENT) {
            return standard;
        }
        let Ok(state) = self.state.try_borrow() else {
            return standard;
        };
        let app = &state.app;
        let point = self.client_point(halves(lparam), app.scale);
        if app.detached.is_none() && !app.maximized && point.y < EDGE {
            return match point.x {
                x if x < CORNER => part(HTTOPLEFT),
                x if x > app.width - CORNER => part(HTTOPRIGHT),
                _ => part(HTTOP),
            };
        }
        match app.target_at(point) {
            Some(Target::Title) => part(HTCAPTION),
            Some(Target::Maximize) => part(HTMAXBUTTON),
            _ => standard,
        }
    }

    fn client_point(&self, mut at: POINT, scale: f32) -> Point {
        let _ = unsafe { ScreenToClient(self.handle, &mut at) };
        Point { x: at.x as f32 / scale, y: at.y as f32 / scale }
    }

    fn mouse(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        const DONE: Option<LRESULT> = Some(LRESULT(0));
        let handle = self.handle;
        let over_maximize = wparam.0 == HTMAXBUTTON as usize;
        let button = match message {
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_NCLBUTTONDOWN | WM_NCLBUTTONUP | WM_NCLBUTTONDBLCLK => Button::Left,
            WM_RBUTTONDOWN | WM_RBUTTONUP => Button::Right,
            _ => Button::Middle,
        };
        match message {
            WM_MOUSEMOVE => {
                self.with(|state| {
                    let point = state.point(halves(lparam));
                    state.track(handle, TME_LEAVE);
                    state.app.mouse_move(point, mods());
                    state.show_cursor();
                });
                DONE
            }
            WM_NCMOUSEMOVE => {
                self.with(|state| {
                    if over_maximize {
                        let point = self.client_point(halves(lparam), state.app.scale);
                        state.track(handle, TME_LEAVE | TME_NONCLIENT);
                        state.app.mouse_move(point, mods());
                    } else if state.app.mouse.is_some() {
                        state.app.mouse_leave();
                    }
                });
                if over_maximize { DONE } else { None }
            }
            WM_MOUSELEAVE | WM_NCMOUSELEAVE => {
                self.with(|state| {
                    state.tracked = false;
                    if state.app.press.is_none() {
                        state.app.mouse_leave();
                    }
                });
                DONE
            }
            WM_SETCURSOR if lparam.0 as u32 & 0xFFFF == HTCLIENT => {
                self.with(|state| state.show_cursor());
                Some(LRESULT(1))
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                unsafe { SetCapture(handle) };
                self.press(halves(lparam), button);
                DONE
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                self.with_picture(|state| {
                    let point = state.point(halves(lparam));
                    state.app.mouse_up(point, button);
                });
                let others = wparam.0 as u32 & (MK_LBUTTON.0 | MK_RBUTTON.0 | MK_MBUTTON.0);
                if others == 0 {
                    let _ = unsafe { ReleaseCapture() };
                }
                DONE
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if over_maximize => {
                let mut at = halves(lparam);
                let _ = unsafe { ScreenToClient(handle, &mut at) };
                self.press(at, button);
                DONE
            }
            WM_NCLBUTTONUP if over_maximize => {
                self.with_picture(|state| {
                    let point = self.client_point(halves(lparam), state.app.scale);
                    state.app.mouse_up(point, button);
                });
                DONE
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => {
                self.with(|state| {
                    if state.app.press.take().is_some() {
                        state.app.end_band();
                        state.app.dirty = true;
                    }
                });
                None
            }
            WM_XBUTTONDOWN => Some(LRESULT(1)),
            WM_XBUTTONUP => {
                let forward = (wparam.0 >> 16) as u16 == XBUTTON2;
                self.with(|state| state.app.step(forward));
                Some(LRESULT(1))
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let turned = (wparam.0 >> 16) as i16 as f32 / WHEEL_DELTA as f32;
                let (across, down) = if message == WM_MOUSEWHEEL { (0.0, turned) } else { (turned, 0.0) };
                self.with(|state| {
                    let point = self.client_point(halves(lparam), state.app.scale);
                    state.app.wheel(point, across, down, mods());
                });
                DONE
            }
            _ => None,
        }
    }

    fn press(&self, at: POINT, button: Button) {
        self.with_picture(|state| {
            let point = state.point(at);
            let clicks = state.clicks.count(at, button);
            state.app.mouse_down(point, button, mods(), clicks);
        });
    }

    fn typing(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        const DONE: Option<LRESULT> = Some(LRESULT(0));
        match message {
            WM_CHAR => {
                self.with(|state| {
                    let unit = wparam.0 as u16;
                    let letters = match state.half.take() {
                        Some(half) => char::decode_utf16(vec![half, unit]),
                        None if (0xD800..0xDC00).contains(&unit) => {
                            state.half = Some(unit);
                            return;
                        }
                        None => char::decode_utf16(vec![unit]),
                    };
                    letters.flatten().for_each(|letter| state.app.character(letter));
                });
                DONE
            }
            // The unfinished syllable is drawn in the text itself, not in a window of its own.
            WM_IME_SETCONTEXT => {
                let shown = LPARAM(lparam.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize));
                Some(unsafe { DefWindowProcW(self.handle, message, wparam, shown) })
            }
            WM_IME_STARTCOMPOSITION => {
                self.place_input_method();
                DONE
            }
            WM_IME_COMPOSITION => {
                let parts = IME_COMPOSITION_STRING(lparam.0 as u32);
                if parts.contains(GCS_RESULTSTR) {
                    let text = self.composition(GCS_RESULTSTR);
                    self.with(|state| state.app.commit(&text));
                }
                if parts.contains(GCS_COMPSTR) || lparam.0 == 0 {
                    let text = if lparam.0 == 0 { String::new() } else { self.composition(GCS_COMPSTR) };
                    self.with(|state| state.app.compose(&text));
                }
                self.place_input_method();
                DONE
            }
            WM_IME_ENDCOMPOSITION => {
                self.with(|state| state.app.compose(""));
                DONE
            }
            _ => None,
        }
    }

    fn composition(&self, part: IME_COMPOSITION_STRING) -> String {
        unsafe {
            let input = ImmGetContext(self.handle);
            let bytes = ImmGetCompositionStringW(input, part, None, 0).max(0);
            let mut letters = vec![0u16; bytes as usize / 2];
            ImmGetCompositionStringW(input, part, Some(letters.as_mut_ptr().cast()), bytes as u32);
            let _ = ImmReleaseContext(self.handle, input);
            String::from_utf16_lossy(&letters)
        }
    }

    /// The list of Chinese characters opens at the caret.
    fn place_input_method(&self) {
        let place = self.with_picture(|state| state.app.caret_place().map(|place| (place, state.app.scale))).flatten();
        let Some((place, scale)) = place else { return };
        let pixels = |value: f32| (value * scale) as i32;
        let at = POINT { x: pixels(place.x), y: pixels(place.y) };
        let line = RECT { left: at.x, top: at.y, right: at.x + 2, bottom: pixels(place.bottom()) };
        unsafe {
            let input = ImmGetContext(self.handle);
            let _ = ImmSetCompositionWindow(input, &COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: at, rcArea: line });
            let list = CANDIDATEFORM { dwIndex: 0, dwStyle: CFS_EXCLUDE, ptCurrentPos: at, rcArea: line };
            let _ = ImmSetCandidateWindow(input, &list);
            let _ = ImmReleaseContext(self.handle, input);
        }
    }

    fn fulfil(&self, request: Request) {
        let handle = self.handle;
        let id = handle.0 as isize;
        match request {
            Request::Drag(items) => {
                let _ = unsafe { ReleaseCapture() };
                let done = shell::drag(id, &items);
                self.with(|state| {
                    state.app.press = None;
                    state.app.drag_leave();
                    state.app.mouse_leave();
                    state.tell(done.err());
                });
            }
            Request::WindowsMenu { folder, paths, at } => {
                let (scale, dark) = (self.state.borrow().app.scale, self.state.borrow().app.theme.dark);
                system::darken_menus(dark);
                let mut screen = POINT { x: (at.x * scale) as i32, y: (at.y * scale) as i32 };
                let _ = unsafe { ClientToScreen(handle, &mut screen) };
                match shell::show_windows_menu(id, &folder, &paths, screen.x, screen.y) {
                    Ok(shell::MenuOutcome::Properties) => {
                        self.with(|state| state.app.show_properties(if paths.is_empty() { vec![folder] } else { paths }));
                    }
                    Ok(shell::MenuOutcome::Rename) => {
                        if let Some(path) = paths.first() {
                            self.with(|state| state.app.begin_rename(path));
                        }
                    }
                    Ok(_) => {}
                    Err(failure) => {
                        self.with(|state| state.tell(Some(failure)));
                    }
                }
            }
            Request::CopyFiles { items, cut } => {
                let done = shell::copy_to_clipboard(&items, cut);
                self.with(|state| state.tell(done.err()));
            }
            Request::PasteFiles { into } => {
                let copies = self.state.borrow().app.copies;
                self.ask_clipboard(move |results| {
                    results.push(Event::Pasted { files: shell::clipboard_files(), into, copies });
                });
            }
            Request::CopyText(text) => {
                if self.write_text(&text).is_err() {
                    self.with(|state| state.app.say(words().clipboard_write, None, true));
                }
            }
            Request::PasteText { field } => {
                let (done, answered) = channel();
                self.ask_clipboard(move |results| {
                    results.push(Event::PastedText { text: shell::clipboard_text(), field });
                    let _ = done.send(());
                });
                // The answer nearly always comes at once. Then the next letter follows the text.
                if answered.recv_timeout(Duration::from_millis(40)).is_ok() {
                    self.take_results();
                }
            }
            Request::Minimize => {
                let _ = unsafe { ShowWindow(handle, SW_MINIMIZE) };
            }
            Request::ToggleMaximize => unsafe {
                let next = if IsZoomed(handle).as_bool() { SW_RESTORE } else { SW_MAXIMIZE };
                let _ = ShowWindow(handle, next);
            },
            Request::NewWindow => self.duplicate(),
            Request::QuitAll => self.quit_all(),
            Request::Close => {
                self.closing.set(true);
                self.tray.remove();
                let saved = self.save();
                self.drops.take();
                if !saved {
                    let text = HSTRING::from(words().closing_unsaved);
                    unsafe { MessageBoxW(None, &text, w!("Tsuta Trellis"), MB_OK | MB_ICONWARNING) };
                }
                // Windows brings that window to the front next, which it does only with one that takes input.
                self.hold_owner(false);
                let _ = unsafe { DestroyWindow(handle) };
            }
            Request::Hide => self.hide(),
            Request::Tray => {
                self.show_tray();
                if self.state.try_borrow().is_ok_and(|s| s.app.hidden && !s.app.settings.tray) {
                    // A sibling disabled the tray. Keep this window reachable without stealing focus.
                    self.come_back();
                    self.first_show.set(None);
                    let _ = unsafe { ShowWindow(handle, SW_SHOWNOACTIVATE) };
                }
            }
            Request::Hotkey => {
                if !self.set_hotkey() {
                    self.with(|state| {
                        state.app.settings.hotkey = false;
                        state.app.settings_changed();
                        state.app.say(words().hotkey_taken, None, true);
                    });
                }
            }
            Request::Tell(text) => self.tray.tell(&text),
            Request::EndComposition => unsafe {
                let input = ImmGetContext(handle);
                let _ = ImmNotifyIME(input, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
                let _ = ImmReleaseContext(handle, input);
            },
            Request::LookChanged => {
                let state = self.state.borrow();
                let dark = BOOL::from(state.app.theme.dark);
                set_look(handle, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark);
                if let Some(surface) = &state.surface {
                    let _ = surface.show_backdrop(state.app.light());
                }
            }
            Request::Title(text) => {
                let _ = unsafe { SetWindowTextW(handle, &HSTRING::from(text)) };
            }
            Request::Progress(progress) => self.show_progress(progress),
            Request::Attention => unsafe {
                if !IsWindowVisible(handle).as_bool() {
                    self.come_back();
                    let _ = ShowWindow(handle, SW_SHOWNOACTIVATE);
                }
                if GetForegroundWindow() != handle {
                    let _ = FlashWindowEx(&FLASHWINFO {
                        cbSize: size_of::<FLASHWINFO>() as u32,
                        hwnd: handle,
                        dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
                        uCount: 3,
                        dwTimeout: 0,
                    });
                }
            },
        }
    }

    /// What can wait until the window is there.
    fn get_ready(&self) {
        self.show_tray();
        self.set_hotkey();
        if self.state.try_borrow().is_ok_and(|s| s.app.resident) && settings::own_home().is_none() {
            let work = || {
                system::make_known();
                system::renew_environment();
            };
            let _ = std::thread::Builder::new().name("ready".to_owned()).spawn(work);
        }
        // Also when Trellis runs with more rights than the taskbar.
        let _ = unsafe { ChangeWindowMessageFilterEx(self.handle, self.taskbar_began, MSGFLT_ALLOW, None) };
    }

    /// The icon is there as long as closing the window only hides it.
    fn show_tray(&self) {
        if self.state.try_borrow().is_ok_and(|state| state.app.resident && state.app.settings.tray) {
            self.tray.show();
        } else {
            self.tray.remove();
        }
    }

    /// Returns false when another program uses the keys already.
    fn set_hotkey(&self) -> bool {
        let wanted = self.state.try_borrow().is_ok_and(|state| state.app.resident && state.app.settings.hotkey);
        unsafe {
            let _ = UnregisterHotKey(Some(self.handle), HOTKEY);
            !wanted || RegisterHotKey(Some(self.handle), HOTKEY, MOD_WIN | MOD_ALT | MOD_NOREPEAT, VK_E.0.into()).is_ok()
        }
    }

    /// Shows the window for the first time or once more. Windows takes the first call for the wish of whoever
    /// started Trellis, which may have been to see nothing.
    fn show(&self) {
        let how = self.first_show.take().unwrap_or(SW_SHOW);
        unsafe {
            let _ = ShowWindow(self.handle, how);
            if !IsWindowVisible(self.handle).as_bool() {
                let _ = ShowWindow(self.handle, how);
            }
        }
    }

    /// The program that waits for a folder takes no input until it has the answer.
    fn hold_owner(&self, hold: bool) {
        if let Some(Owner::Folder(owner)) = self.owner {
            let _ = unsafe { EnableWindow(owner, !hold) };
            if hold {
                unsafe { SetTimer(Some(self.handle), OWNER_TIMER, 500, None) };
            }
        }
    }

    /// Takes the window out of sight. Whoever could not call it back finds it in the taskbar.
    fn hide(&self) {
        self.note();
        let handle = self.handle;
        let stays = self.state.try_borrow().is_ok_and(|state| state.app.resident && state.app.settings.tray);
        if !stays || !self.tray.show() {
            let _ = unsafe { ShowWindow(handle, SW_MINIMIZE) };
            return;
        }
        let _ = unsafe { ShowWindow(handle, SW_HIDE) };
        self.with(|state| {
            state.app.hide();
            state.canvas.rest();
        });
        unsafe { SetTimer(Some(handle), REST_TIMER, 5000, None) };
    }

    /// The picture is up to date before anybody sees it.
    fn come_back(&self) {
        let handle = self.handle;
        self.with(|state| {
            if state.app.hidden {
                state.app.appear();
                state.paint(handle);
            }
        });
    }

    /// Brings the window to the user, wherever it is.
    fn appear(&self) {
        let handle = self.handle;
        self.come_back();
        unsafe {
            if !IsWindowVisible(handle).as_bool() {
                self.show();
            }
            // A login shortcut can specify a minimized first show. An interactive open must restore it.
            if IsIconic(handle).as_bool() {
                let _ = ShowWindow(handle, SW_RESTORE);
            }
            if !SetForegroundWindow(handle).as_bool() && GetForegroundWindow() != handle && self.owner.is_none() {
                let _ = FlashWindowEx(&FLASHWINFO {
                    cbSize: size_of::<FLASHWINFO>() as u32,
                    hwnd: handle,
                    dwFlags: FLASHW_TRAY,
                    uCount: 3,
                    dwTimeout: 0,
                });
            }
        }
    }

    /// The menu of the icon beside the clock, with the favourites as the short way to them.
    fn tray_menu(&self, at: POINT) {
        const OPEN: u32 = 1;
        const START: u32 = 2;
        const QUIT: u32 = 3;
        const PLACES: u32 = 10;
        const MOST: usize = 15;
        let Ok(state) = self.state.try_borrow() else { return };
        let favorites = state.app.settings.favorites.iter().filter(|favorite| Path::new(&favorite.path).is_absolute());
        let places: Vec<_> = favorites.take(MOST).cloned().collect();
        system::darken_menus(state.app.theme.dark);
        drop(state);
        let starts = system::starts_with_windows();
        let entry = |id: u32, text: &str, checked: bool| Line::Entry { id, text: text.to_owned(), checked };
        let mut lines = vec![entry(OPEN, words().open_app, false), Line::Between];
        lines.extend((PLACES..).zip(&places).map(|(id, place)| entry(id, &place.name, false)));
        if !places.is_empty() {
            lines.push(Line::Between);
        }
        lines.push(entry(START, words().start_windows, starts));
        lines.push(entry(QUIT, words().exit, false));
        match self.tray.ask(at, &lines) {
            Some(OPEN) => self.appear(),
            Some(START) => {
                if system::start_with_windows(!starts).is_err() {
                    self.tray.tell(words().startup_failed);
                }
            }
            Some(QUIT) => self.quit_all(),
            Some(id) => {
                if let Some(place) = places.get((id - PLACES) as usize) {
                    self.queue(win::Open::External(Wish { place: Some(place.path.clone()), ..Wish::default() }));
                }
            }
            None => {}
        }
    }

    /// Dropping a question is a cancellation even if a folder was still being read.
    fn cancel_question(&self) {
        if self.closing.get() {
            return;
        }
        self.with(|state| {
            if let Some(question) = &mut state.app.choosing {
                question.cancel();
                state.app.requests.push(Request::Close);
            }
        });
    }

    /// A tray or installer request is for the whole application, including any extra desk windows.
    fn quit_all(&self) {
        if unsafe { PostThreadMessageW(GetCurrentThreadId(), win::QUIT_ALL, WPARAM(0), LPARAM(0)) }.is_err() {
            self.quit();
        }
    }

    /// Ends Trellis from outside its window, which comes into sight when it has to ask something first.
    fn quit(&self) {
        let asks = self.with(|state| {
            state.app.quit();
            !state.app.dialogs.is_empty()
        });
        if asks == Some(true) && !self.closing.get() {
            self.appear();
        }
    }

    /// Fills the button in the taskbar.
    fn show_progress(&self, progress: Progress) {
        let taskbar = self.taskbar.get_or_init(|| unsafe {
            let taskbar: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()?;
            taskbar.HrInit().ok().map(|()| taskbar)
        });
        let Some(taskbar) = taskbar else { return };
        let (state, part) = match progress {
            Progress::None => (TBPF_NOPROGRESS, None),
            Progress::Counting => (TBPF_INDETERMINATE, None),
            Progress::Part(part) => (TBPF_NORMAL, Some(part)),
            Progress::Waiting(part) => (TBPF_PAUSED, Some(part)),
        };
        unsafe {
            if let Some(part) = part {
                let _ = taskbar.SetProgressValue(self.handle, part.into(), 1000);
            }
            let _ = taskbar.SetProgressState(self.handle, state);
        }
    }

    /// Keeps what the next start needs.
    fn note(&self) -> bool {
        if !self.state.try_borrow().is_ok_and(|state| state.app.detached.is_none() && state.app.choosing.is_none()) {
            return false;
        }
        let mut area = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        // A window that waited in the tray since the start keeps the place it had the last time.
        let seen = self.first_show.get().is_none();
        let known = seen && unsafe { GetWindowPlacement(self.handle, &mut area) }.is_ok();
        let RECT { left, top, right, bottom } = area.rcNormalPosition;
        let maximized = area.showCmd == SW_SHOWMAXIMIZED.0 as u32 || area.flags.contains(WPF_RESTORETOMAXIMIZED);
        self.with(|state| {
            let app = &mut state.app;
            if known {
                app.settings.window = Some(Placement { left, top, right, bottom, maximized });
            }
            app.keep_window(self.closing.get());
        })
        .is_some()
    }

    /// Returns false when something could not be written.
    fn save(&self) -> bool {
        let current = self.session_noted.take()
            && !self.closing.get()
            && self.state.try_borrow().is_ok_and(|state| state.app.save_due.is_none());
        if !current {
            self.note();
        }
        if self.closing.get() {
            let _ = unsafe { ShowWindow(self.handle, SW_HIDE) };
        }
        self.with(|state| state.app.engine.store.flush(LAST_WRITE)).unwrap_or(true)
    }

    /// Reads the clipboard on another thread, since the program that filled it may take long to answer.
    fn ask_clipboard(&self, question: impl FnOnce(&Results) + Send + 'static) {
        self.with(|state| {
            if !state.app.engine.ask(question) {
                state.app.say(words().clipboard_timeout, None, true);
            }
        });
    }

    fn write_text(&self, text: &str) -> Result<()> {
        let letters: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // Another program may have the clipboard open for a moment.
        let open = |attempt: u64| unsafe {
            std::thread::sleep(Duration::from_millis(attempt.min(1) * 15));
            OpenClipboard(Some(self.handle)).is_ok()
        };
        if !(0..8).any(open) {
            return Err(Error::from_thread());
        }
        unsafe {
            let written = EmptyClipboard().and_then(|()| {
                let memory = GlobalAlloc(GMEM_MOVEABLE, letters.len() * 2)?;
                std::ptr::copy_nonoverlapping(letters.as_ptr(), GlobalLock(memory).cast(), letters.len());
                let _ = GlobalUnlock(memory);
                SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(memory.0)))
            });
            let _ = CloseClipboard();
            written.map(|_| ())
        }
    }
}

impl State {
    fn point(&self, at: POINT) -> Point {
        Point { x: at.x as f32 / self.app.scale, y: at.y as f32 / self.app.scale }
    }

    fn tell(&mut self, failure: Option<Failure>) {
        if let Some(failure) = failure {
            self.app.say(failure.message, None, true);
        }
    }

    /// Asks once to be told when the mouse leaves.
    fn track(&mut self, handle: HWND, flags: TRACKMOUSEEVENT_FLAGS) {
        if !self.tracked {
            let mut order = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: flags,
                hwndTrack: handle,
                dwHoverTime: 0,
            };
            self.tracked = unsafe { TrackMouseEvent(&mut order) }.is_ok();
        }
    }

    fn show_cursor(&self) {
        let held = self.app.press.map(|press| press.target);
        let shape = match held.or(self.app.hover) {
            Some(Target::ColumnEdge { .. } | Target::SidebarEdge | Target::PreviewEdge) => IDC_SIZEWE,
            Some(Target::Field | Target::FindBox) => IDC_IBEAM,
            _ => IDC_ARROW,
        };
        unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
    }

    fn visible_folders(&self, foreground: bool) {
        let app = &self.app;
        let mut visible = Vec::new();
        if foreground && !app.hidden {
            let tab = app.tab();
            for (i, pane) in tab.panes.iter().enumerate() {
                if (i == 1 && !tab.split) || app.find.as_ref().is_some_and(|find| find.pane == i) {
                    continue;
                }
                for column in &pane.columns {
                    if !column.area.overlap(pane.area).is_empty() {
                        visible.push(column.id);
                    }
                }
            }
        }
        app.engine.files.set_visible_folders(&visible);
    }

    fn paint(&mut self, handle: HWND) {
        let mut area = RECT::default();
        let known = unsafe { GetClientRect(handle, &mut area) }.is_ok();
        if !known || area.right <= 0 || area.bottom <= 0 {
            self.app.dirty = false;
            return;
        }
        let size = (area.right as u32, area.bottom as u32);
        if self.draw(size).is_err() {
            // At the start, and when the graphics card was reset, everything on it has to be made anew.
            self.surface = None;
            let made = self.build(handle, size).and_then(|()| self.draw(size));
            if made.is_err() {
                self.surface = None;
                self.app.dirty = false;
            }
        }
        self.visible_folders(unsafe { GetForegroundWindow() == handle && !IsIconic(handle).as_bool() });
    }

    fn build(&mut self, handle: HWND, size: (u32, u32)) -> Result<()> {
        if self.canvas.device.is_lost() {
            self.canvas = Canvas::new(Device::new()?)?;
        }
        let surface = Surface::new(&self.canvas.device, handle, size)?;
        surface.show_backdrop(self.app.light())?;
        self.surface = Some(surface);
        Ok(())
    }

    /// Everything here is made again with the next picture.
    fn rest(&mut self) {
        self.app.thumbnails = Default::default();
        if let Some(surface) = &mut self.surface {
            surface.release();
        }
        self.canvas.rest();
        self.canvas.cool();
    }

    /// The graphics card takes over. When it cannot, everything stays as it is.
    fn draw_with(&mut self, card: ID3D11Device) {
        let Ok(canvas) = Device::on(card).and_then(Canvas::new) else {
            return;
        };
        if let Some(surface) = &mut self.surface
            && surface.change_device(&canvas.device).is_err()
        {
            return;
        }
        self.canvas = canvas;
        self.app.dirty = true;
    }

    fn draw(&mut self, size: (u32, u32)) -> Result<()> {
        let State { app, canvas, surface, .. } = self;
        let surface = surface.as_mut().ok_or_else(Error::empty)?;
        let device = canvas.device.clone();
        surface.resize(&device, size)?;
        surface.wait();
        (app.width, app.height) = (size.0 as f32 / app.scale, size.1 as f32 / app.scale);
        app.tick(Instant::now());
        let mut moving = false;
        surface.draw(&device, 96.0 * app.scale, |_| {
            canvas.begin(app.scale);
            moving = app.paint(canvas);
        })?;
        if let (Some(page), Some(parts)) = (&self.aloud, &app.spoken) {
            page.write(parts.clone(), app.scale);
        }
        app.dirty = moving;
        Ok(())
    }
}

impl Clicks {
    fn count(&mut self, at: POINT, button: Button) -> u32 {
        let time = unsafe { GetMessageTime() } as u32;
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

/// Files that are held over the window.
struct Drops(HWND);

impl Drops {
    fn with<R>(&self, react: impl FnOnce(&Window, &mut State) -> R) -> Option<R> {
        let window = window_of(self.0)?;
        window.with_picture(|state| react(window, state))
    }
}

impl DropHandler for Drops {
    fn over(&self, drag: &Drag) -> DropEffect {
        let effect = self.with(|window, state| {
            let point = window.client_point(POINT { x: drag.x, y: drag.y }, state.app.scale);
            state.app.drag_over(point, drag)
        });
        effect.unwrap_or(DropEffect::None)
    }

    fn words(&self) -> Option<(&'static str, String)> {
        self.with(|_, state| state.app.drop_words()).flatten()
    }

    fn leave(&self) {
        self.with(|_, state| state.app.drag_leave());
    }

    fn dropped(&self, drag: &Drag, effect: DropEffect) {
        self.with(|window, state| {
            let point = window.client_point(POINT { x: drag.x, y: drag.y }, state.app.scale);
            state.app.dropped(point, drag.paths.clone(), effect);
        });
    }
}

/// Writes down what went wrong. When that is the end, the user is told where to find it. Call this on the thread
/// of the window.
pub fn report_crashes() {
    let window = std::thread::current().id();
    std::panic::set_hook(Box::new(move |details| {
        let trace = std::backtrace::Backtrace::force_capture();
        let version = env!("CARGO_PKG_VERSION");
        let mut text = words().crash.to_owned();
        if let Some(folder) = settings::folder() {
            let file = folder.join("crash.txt");
            let _ = std::fs::create_dir_all(folder);
            if std::fs::write(&file, format!("Tsuta Trellis {version}\n{details}\n\n{trace}\n")).is_ok() {
                text += &(words().log_path)(&file.to_string_lossy());
            }
        }
        // The engines tell themselves when one of their threads failed, and go on.
        if std::thread::current().id() != window {
            return;
        }
        let _ = unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Tsuta Trellis"), MB_OK | MB_ICONERROR) };
        trellis_actions::wait_for_shell();
    }));
}
