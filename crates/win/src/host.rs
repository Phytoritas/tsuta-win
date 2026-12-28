//! The loop around everything. One thread sleeps until a window, an engine or a time wakes it, works through what
//! happened, paints what changed and sleeps again.

use crate::aloud::{self, Page};
use crate::engine::Engine;
use crate::glass::{self, Answers, Clicks, Frame, Glass, Heard, Made, WM_NEWS};
use crate::panel::*;
use crate::program::{Frames, Program, Site};
use crate::screens::Screen;
use crate::shown::Shown;
use crate::state::{Command, Part, State};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tsuta_index::local_now;
use tsuta_shell::bars::{BarChange, same_strip};
use tsuta_shell::{Monitor, Rect as Pixels, leave_out, monitors};
use tsuta_ui::canvas::Canvas;
use tsuta_ui::desk::{BAR_HEIGHT, PANE_RADIUS};
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::graphics::Device;
use tsuta_ui::layers::Stage;
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

/// Where the bars stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stand {
    /// Above other windows, on one monitor and without taking room from anybody.
    Trial { at_bottom: bool },
    /// Where the service of the shell keeps room, on every monitor.
    Reserved,
    /// Outside all screens, for measuring. The size and resolution are given.
    Aside { width: i32, height: i32, dpi: u32 },
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub stand: Stand,
    /// Counted from 0 in the order of Windows. None for the main one.
    pub monitor: Option<usize>,
    /// Whether to take the key for 한 줄 찾기.
    pub keys: bool,
}

const FIND_KEY: usize = 1;
/// Several messages come for one change of the monitors.
const CALM: Duration = Duration::from_millis(250);

type Shared = Rc<RefCell<Program<Glass>>>;

/// A change of theme or DPI repeats only the mask steps. The decoder and the
/// dry run of the sheet are needed once. No window or engine sees the dry run.
#[derive(Default)]
struct Preparation {
    at: Option<Instant>,
    look: Option<(f32, bool)>,
    decoder_started: bool,
    shade: usize,
    draft: Option<(Shown, Canvas)>,
    drawn: bool,
}

impl Preparation {
    fn advance(&mut self, program: &mut Program<Glass>) {
        let Some(&site) = program.sites.get(program.home) else {
            self.at = None;
            self.draft = None;
            return;
        };
        let look = (site.scale, program.state.dark);
        if self.look != Some(look) {
            self.look = Some(look);
            self.shade = 0;
            self.draft = None;
            self.at = None;
        }
        let shades = program.state.desk().shades;
        if !self.drawn && program.screen(Screen::Sheet).is_some() {
            // An early opening did the work already.
            self.draft = None;
            self.drawn = true;
        }
        if self.shade == shades.len() && self.drawn {
            self.at = None;
            return;
        }
        // The edge handle stays visible even when no screen is open.
        if !program.can_prepare() {
            self.draft = None;
            self.at = None;
            return;
        }
        let now = Instant::now();
        let due = self.at.get_or_insert(now + Duration::from_millis(2200));
        if *due > now {
            return;
        }
        let mut input = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, ..Default::default() };
        if !unsafe { GetLastInputInfo(&mut input) }.as_bool() || unsafe { GetTickCount() }.wrapping_sub(input.dwTime) < 300 {
            self.draft = None;
            *due = now + Duration::from_secs(1);
            return;
        }
        if !self.decoder_started {
            // Load WIC away from the message loop. The smallest bundled JPEG is enough.
            let _ = std::thread::Builder::new().name("picture decoder".into()).spawn(|| {
                let _ = crate::assets::small(crate::scenery::Scene::Rooftop);
            });
            self.decoder_started = true;
        } else if self.shade < shades.len() {
            program.canvas.prepare_shade(site.scale, PANE_RADIUS, shades[self.shade]);
            self.shade += 1;
        } else if let Some((mut sheet, mut canvas)) = self.draft.take() {
            let area = sheet.inside();
            let stage = Stage::without_window(&canvas.device, site.scale);
            stage.painted(&mut canvas, area.w, area.h, |canvas| sheet.paint(&program.state, canvas, area));
            // Drop the layers, layouts, pictures and unsent orders before trimming.
            drop((sheet, canvas));
            program.canvas.device.trim();
            self.drawn = true;
        } else {
            let mut canvas = program.canvas.draft();
            let screen = Screen::Sheet;
            let stage = Stage::without_window(&canvas.device, site.scale);
            let mut sheet = Shown::new(Some(screen), screen.panel(), stage, site.room, site.scale, Part::Usual);
            sheet.place(&program.state, &mut canvas);
            sheet.layers(&program.state, &mut canvas);
            sheet.ask(&program.state, &mut canvas, |panel, cx| panel.opened(cx));
            self.draft = Some((sheet, canvas));
        }
        self.at = (self.shade < shades.len() || !self.drawn).then(|| Instant::now() + Duration::from_millis(40));
    }
}

pub struct Host {
    quit: Option<HANDLE>,
    finished: bool,
    first_desktop_frame: bool,
    probe_first_bar: bool,
    preparation: Preparation,
    pub program: Shared,
    options: Options,
    listener: HWND,
    pages: Rc<Pages>,
    clicks: Clicks,
    /// The first half of a letter that Windows sends in two.
    half: Option<u16>,
    minute_at: Instant,
    monitors_at: Option<Instant>,
    placed: Vec<(Monitor, Pixels, bool)>,
    front: Front,
    _ole: Option<tsuta_shell::system::clipboard::drag::Apartment>,
}

/// What windows say to programs that read the screen aloud.
struct Pages {
    program: Shared,
    known: RefCell<HashMap<isize, Arc<Page>>>,
}

impl Pages {
    fn write(&self, program: &Program<Glass>) {
        self.known.borrow_mut().retain(|window, page| {
            let pane = program.panes.iter().find(|pane| pane.frame.window.0 as isize == *window);
            if let Some(pane) = pane.filter(|pane| pane.is_open()) {
                let view = pane.shown.view(&program.state);
                page.write(pane.shown.panel.names(&view), pane.shown.scale);
            } else {
                // Screen readers can hold a provider after its window closes, including private messages.
                page.write(Vec::new(), 1.);
            }
            pane.is_some()
        });
    }
}

/// Answers from within a window message. While the program works it cannot be asked.
struct Direct(Rc<Pages>);

impl Answers for Direct {
    fn holds(&self, window: HWND, at: POINT) -> Option<bool> {
        let program = self.0.program.try_borrow().ok()?;
        let pane = program.panes.iter().find(|pane| pane.frame.window == window)?;
        let scale = pane.shown.scale;
        Some(pane.shown.panel.holds(Point { x: at.x as f32 / scale, y: at.y as f32 / scale }))
    }

    fn cursor(&self, window: HWND) -> Option<Cursor> {
        let program = self.0.program.try_borrow().ok()?;
        program.panes.iter().find(|pane| pane.frame.window == window)?.shown.cursor
    }

    fn aloud(&self, window: HWND, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let program = self.0.program.try_borrow().ok()?;
        let pane = program.panes.iter().find(|pane| pane.frame.window == window)?;
        let page = {
            let mut known = self.0.known.borrow_mut();
            known.entry(window.0 as isize).or_insert_with(|| Page::new(pane.shown.window)).clone()
        };
        self.0.write(&program);
        aloud::answer(&page, wparam, lparam)
    }
}

impl Host {
    /// Whether a real opening can rely on the idle drawing having finished.
    pub fn is_prepared(&self) -> bool {
        self.preparation.drawn && self.preparation.shade == self.program.borrow().state.desk().shades.len()
    }

    /// Shows the bars. The engine is made with the window its news go to.
    /// A caller starting two hosts on the same thread must keep its OLE apartment
    /// alive across both. The compositor and dispatcher belong to that thread.
    pub fn start(
        options: Options,
        make: impl FnOnce(HWND) -> std::io::Result<(Box<dyn Engine>, State)>,
    ) -> std::result::Result<Host, Box<dyn std::error::Error>> {
        let ole = tsuta_shell::system::clipboard::drag::Apartment::enter().ok();
        let listener = glass::listener()?;
        let (engine, state) = make(listener)?;
        // The hardware is only for comparing, because its driver takes more memory than the whole program.
        let device = if std::env::var_os("TSUTA_GPU").is_some() { Device::new()? } else { Device::quick()? };
        let aside = matches!(options.stand, Stand::Aside { .. });
        let program = Rc::new(RefCell::new(Program::new(state, engine, device, Glass::new(listener, aside))?));
        let pages = Rc::new(Pages { program: program.clone(), known: RefCell::default() });
        glass::answer_with(Some(Box::new(Direct(pages.clone()))));
        let mut host = Host {
            quit: None,
            finished: false,
            first_desktop_frame: tsuta_shell::desktop::active(),
            probe_first_bar: tsuta_shell::desktop::active() && std::env::var_os("TSUTA_SHELL_PROBE").is_some(),
            preparation: Preparation::default(),
            program,
            options,
            listener,
            pages,
            clicks: Clicks::default(),
            half: None,
            minute_at: Instant::now(),
            monitors_at: None,
            placed: Vec::new(),
            front: Front::default(),
            _ole: ole,
        };
        host.look();
        host.place_bars();
        let mut guard = host.program.borrow_mut();
        let program = &mut *guard;
        program.engine.begin(&program.state);
        if options.keys && !aside {
            let taken = unsafe { RegisterHotKey(Some(listener), FIND_KEY as i32, MOD_ALT | MOD_NOREPEAT, VK_SPACE.0.into()) };
            if taken.is_err() {
                program.key_taken();
            }
        }
        drop(guard);
        Ok(host)
    }

    /// Runs until somebody ends it. The event does so from another process.
    pub fn run(&mut self, quit: Option<HANDLE>) {
        while self.turn(None, quit) {}
        self.end();
    }

    /// Process placement, paints and input even if the desktop namespace is
    /// still loading. Quit retains its own handle throughout the handoff.
    pub fn run_desktop(
        &mut self,
        quit: HANDLE,
        session: &mut tsuta_shell::desktop::Session,
        sign_in: bool,
    ) -> std::io::Result<()> {
        let ready = session.ready_while(sign_in, |until, changed| {
            Ok(self.turn_with(Some(until), Some(quit), Some(HANDLE(changed.as_raw_handle()))))
        });
        if matches!(ready, Ok(true)) {
            self.run(Some(quit));
        } else {
            self.end();
        }
        ready.map(|_| ())
    }

    fn end(&mut self) {
        // Several windows can receive WM_ENDSESSION before the loop returns.
        // Flush pending work and restore borrowed settings only once.
        if std::mem::replace(&mut self.finished, true) {
            return;
        }
        let mut program = self.program.borrow_mut();
        let program = &mut *program;
        for pane in &mut program.panes {
            program.frames.hide(&mut pane.frame);
        }
        program.engine.finish(&program.state);
    }

    /// Works through everything that waits, then sleeps until there is something new or the time has come.
    /// Returns false at the end.
    pub fn turn(&mut self, until: Option<Instant>, quit: Option<HANDLE>) -> bool {
        self.turn_with(until, quit, None)
    }

    fn turn_with(&mut self, until: Option<Instant>, quit: Option<HANDLE>, changed: Option<HANDLE>) -> bool {
        self.quit = quit;
        self.messages();
        self.quit = None;
        if self.finished {
            return false;
        }
        self.times();
        {
            let mut program = self.program.borrow_mut();
            program.paint();
            if self.probe_first_bar
                && !program.trouble
                && program.is_looked_at()
                && program.panes.iter().any(|pane| {
                    pane.is_bar()
                        && pane.is_open()
                        && !program.waits_to_paint(pane)
                        && unsafe { IsWindowVisible(pane.frame.window) }.as_bool()
                })
            {
                self.probe_first_bar = false;
                tsuta_shell::desktop::bar_painted();
            }
            // Do not wait for visibility or an input event to enable audio
            // and network status, even on a locked or covered desktop.
            if std::mem::take(&mut self.first_desktop_frame) {
                let program = &mut *program;
                program.engine.after_desktop_frame(&program.state);
            }
            self.pages.write(&program);
            if program.trouble {
                self.mend(&mut program);
                self.preparation.look = None;
            }
            if program.ended {
                return false;
            }
            self.preparation.advance(&mut program);
        }
        self.sleep(until, quit, changed)
    }

    fn messages(&mut self) {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            if matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN) && self.key(&message) {
                continue;
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            self.work_through(message.time);
        }
        // Windows sends some messages directly, for example while a window is being shown.
        self.work_through(message.time);
    }

    /// The panel gets a key before Windows makes a letter of it.
    fn key(&mut self, message: &MSG) -> bool {
        let mods = glass::mods();
        let code = VIRTUAL_KEY(message.wParam.0 as u16);
        let digit = matches!(code.0, 0x31..=0x39 | 0x61..=0x69) && mods == Mods::default();
        let key = glass::key_of(code, mods);
        let letter = matches!(code.0, 0x30..=0x39 | 0x41..=0x5a) && !mods.ctrl && !mods.alt;
        if key.is_none() && !digit && !letter {
            return false;
        }
        let mut program = self.program.borrow_mut();
        let Some(pane) = program.panes.iter().find(|pane| pane.frame.window == message.hwnd) else { return false };
        let key = match key {
            Some(key) => key,
            None if letter && pane.shown.screen == Some(Screen::Desktop) => Key::Letter(code.0 as u8 as char),
            // Holding the layout number must never also pick a zone.
            None if digit && pane.shown.screen == Some(Screen::Snap) => {
                if message.lParam.0 & (1 << 30) != 0 {
                    return true;
                }
                Key::Letter((b'0' + (code.0 & 15) as u8) as char)
            }
            None => return false,
        };
        if message.lParam.0 & (1 << 30) != 0 && matches!(key, Key::Enter | Key::Space) && pane.shown.panel.confirming() {
            return true;
        }
        let number = pane.number;
        program.key(number, key, mods)
    }

    fn work_through(&mut self, time: u32) {
        while let Some((window, heard)) = glass::next_heard() {
            let pane = {
                let program = self.program.borrow();
                let pane = program.panes.iter().find(|pane| pane.frame.window == window);
                pane.map(|pane| (pane.number, pane.shown.scale))
            };
            match pane {
                Some((number, scale)) => self.of_pane(number, scale, heard, time),
                None => self.of_all(heard),
            }
        }
    }

    fn of_pane(&mut self, number: u64, scale: f32, heard: Heard, time: u32) {
        let at = |at: POINT| Point { x: at.x as f32 / scale, y: at.y as f32 / scale };
        let mods = glass::mods();
        let mut program = self.program.borrow_mut();
        match heard {
            Heard::Move(place) => {
                program.pointer(number, Pointer::Move(at(place)), mods);
                glass::show_cursor(program.cursor(number));
            }
            Heard::Down(place, button) => {
                if button == Button::Left
                    && let Some(pane) = program.pane(number)
                    && pane.shown.screen == Some(Screen::Drawer)
                {
                    glass::Press::begin(pane.frame.window);
                }
                let clicks = self.clicks.count(place, button, time);
                program.pointer(number, Pointer::Down(at(place), button, clicks), mods);
            }
            Heard::Up(place, button) => program.pointer(number, Pointer::Up(at(place), button), mods),
            Heard::Leave => program.pointer(number, Pointer::Leave, mods),
            Heard::Wheel(place, notches) => program.pointer(number, Pointer::Wheel(at(place), notches), mods),
            Heard::Press(place) => {
                program.pointer(number, Pointer::Down(at(place), Button::Left, 1), Mods::default());
                program.pointer(number, Pointer::Up(at(place), Button::Left), Mods::default());
            }
            Heard::Letter(unit) => {
                let letters = match self.half.take() {
                    Some(half) => char::decode_utf16(vec![half, unit]),
                    None if (0xD800..0xDC00).contains(&unit) => {
                        self.half = Some(unit);
                        return;
                    }
                    None => char::decode_utf16(vec![unit]),
                };
                let letters: String = letters.flatten().collect();
                program.write(number, |shown, state, canvas| shown.letters(state, canvas, &letters));
            }
            Heard::Compose(letters) => {
                program.write(number, |shown, state, canvas| shown.compose(state, canvas, &letters));
            }
            Heard::Commit(letters) => {
                program.write(number, |shown, state, canvas| shown.commit(state, canvas, &letters));
            }
            // A screen that another one has just replaced says this late. It has no word in what is open now.
            Heard::Left if program.pane(number).is_some_and(|pane| pane.is_open()) => {
                program.leave_all();
                program.settle();
            }
            Heard::Left => {}
            Heard::Close => program.close_pane(number),
            Heard::Monitors => {
                // A window of ours that comes to another monitor says the same as Windows does.
                self.monitors_at = Some(Instant::now() + CALM);
            }
            other => {
                drop(program);
                self.of_all(other);
            }
        }
    }

    fn of_all(&mut self, heard: Heard) {
        match heard {
            Heard::News => {
                let changes = {
                    let mut program = self.program.borrow_mut();
                    program.news();
                    program.engine.bars()
                };
                self.of_bars(changes);
                self.look_in_front();
            }
            Heard::Result => {
                let results = self.program.borrow().frames.take();
                for made in results {
                    let mut program = self.program.borrow_mut();
                    match made {
                        Made::Carry(press, offer) => {
                            // OLE dispatches window messages, including accessibility requests.
                            drop(program);
                            if press.carry(offer, self.quit).is_err() {
                                self.program.borrow_mut().command(Command::Say(crate::words::gather_failed().into()));
                            }
                        }
                        Made::Dropped(Some((content, source))) => program.command(Command::AddContent(content, source)),
                        Made::Dropped(None) => program.command(Command::Say(crate::words::gather_failed().into())),
                        Made::AppDrop(key, item) => program.command(crate::apps::dropped(key, item)),
                        Made::OverApp(window, key) => {
                            let bar = program.panes.iter().find(|pane| pane.frame.window == window.handle() && pane.is_bar());
                            if let Some(number) = bar.map(|pane| pane.number) {
                                program.done(number, Box::new(crate::apps::Over(key)));
                            }
                        }
                        Made::Over(window, on) => {
                            let pane = program.panes.iter().find(|pane| pane.frame.window == window.handle());
                            if let Some(number) = pane.map(|pane| pane.number) {
                                program.done(number, Box::new(DragOver(on)));
                            }
                        }
                        Made::Done(pane, result) => program.done(pane, result),
                        Made::Pasted(pane, text) => program.pasted(pane, &text),
                    }
                }
            }
            Heard::Hotkey(FIND_KEY) => self.program.borrow_mut().command(crate::bar::start()),
            Heard::Monitors => self.monitors_at = Some(Instant::now() + CALM),
            Heard::Wallpaper => {
                let program = &mut *self.program.borrow_mut();
                program.engine.desktop_changed(&program.state);
            }
            Heard::Look => self.look(),
            Heard::Locked(locked) => {
                let mut program = self.program.borrow_mut();
                program.lock(locked);
                if !locked {
                    program.engine.refresh_bars();
                    self.monitors_at = Some(Instant::now() + CALM);
                }
            }
            Heard::End if !self.finished => {
                {
                    let program = &mut *self.program.borrow_mut();
                    program.engine.session_ends(&program.state);
                }
                self.end();
                self.program.borrow_mut().ended = true;
            }
            _ => {}
        }
    }

    // Time.

    fn times(&mut self) {
        let now = Instant::now();
        if self.monitors_at.is_some_and(|time| time <= now) {
            self.monitors_at = None;
            self.place_bars();
        }
        let mut program = self.program.borrow_mut();
        if self.minute_at <= now && program.is_looked_at() {
            let seconds = unsafe { GetLocalTime() }.wSecond;
            self.minute_at = now + Duration::from_secs(60 - u64::from(seconds.min(59))) + Duration::from_millis(5);
            if !matches!(self.options.stand, Stand::Aside { .. }) {
                program.minute(local_now());
            }
        }
        if program.next_wake().is_some_and(|time| time <= now) {
            program.wake();
        }
        if program.is_looked_at() && program.engine.next_wake().is_some_and(|time| time <= now) {
            let program = &mut *program;
            let reply = program.engine.wake(&mut program.state);
            program.take_over(reply);
            program.settle();
        }
    }

    fn sleep(&mut self, until: Option<Instant>, quit: Option<HANDLE>, changed: Option<HANDLE>) -> bool {
        let program = self.program.borrow();
        let looked_at = program.is_looked_at();
        let engine = program.engine.next_wake().filter(|_| looked_at);
        let minute = looked_at.then_some(self.minute_at);
        let times = [until, program.next_wake(), engine, self.monitors_at, minute, self.preparation.at];
        let next = times.into_iter().flatten().min();
        let time = next.map_or(INFINITE, |next| {
            // Rounded up, so that the time has really come afterwards.
            next.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000).min(60_000) as u32
        });
        let waiting: Vec<(HANDLE, u64)> = program
            .panes
            .iter()
            .filter(|pane| program.waits_to_paint(pane))
            .filter_map(|pane| Some((pane.frame.surface.turn()?, pane.number)))
            .collect();
        let ready = program.panes.iter().any(|pane| program.waits_to_paint(pane) && pane.frame.surface.turn().is_none());
        let mut handles: Vec<HANDLE> = waiting.iter().map(|(handle, _)| *handle).collect();
        handles.extend(quit);
        handles.extend(changed);
        drop(program);
        let time = if ready { 0 } else { time };
        let woke = unsafe { MsgWaitForMultipleObjectsEx(Some(&handles), time, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        let index = woke.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if index < waiting.len() {
            let program = self.program.borrow();
            if let Some(pane) = program.pane(waiting[index].1) {
                pane.frame.surface.turn_came();
            }
        }
        !(quit.is_some() && index == waiting.len())
    }

    // Monitors and colours.

    fn look(&mut self) {
        let mut program = self.program.borrow_mut();
        if matches!(self.options.stand, Stand::Aside { .. }) {
            let dark = program.state.dark;
            return program.windows_look(dark, true);
        }
        let dark = personal(w!("AppsUseLightTheme")) == 0;
        let glass = personal(w!("EnableTransparency")) != 0 && program.canvas.device.has_card();
        program.windows_look(dark, glass);
    }

    fn place_bars(&mut self) {
        let (sites, screens) = match self.options.stand {
            Stand::Aside { width, height, dpi } => {
                let area = Pixels::new(-30_000, -30_000, width, height);
                let monitor = Monitor { handle: 1, name: String::new(), area, work: area, dpi, primary: true };
                (vec![site(&monitor, bar_at(&monitor, false), false, false)], None)
            }
            Stand::Trial { at_bottom } => {
                leave_out(Vec::new());
                let all = monitors();
                let chosen = self.options.monitor.and_then(|number| all.get(number));
                let chosen = chosen.or(all.iter().find(|monitor| monitor.primary)).or(all.first());
                let chosen = chosen.map(|monitor| (monitor, bar_at(monitor, at_bottom)));
                leave_out(chosen.iter().map(|(_, bar)| *bar).collect());
                let sites = chosen.map(|(monitor, bar)| site(monitor, bar, false, at_bottom)).into_iter().collect();
                (sites, Some(monitors()))
            }
            Stand::Reserved => {
                let all = monitors();
                let slim_ones = self.program.borrow().state.settings.slim_bars;
                let (sites, refresh) = reserved_sites(&mut self.placed, &all, self.options.monitor, slim_ones);
                if refresh && !all.is_empty() {
                    self.program.borrow_mut().engine.refresh_bars();
                }
                (sites, Some(all))
            }
        };
        // The largest place for an icon of a program. The bar draws the same one smaller.
        let side = sites.iter().map(|site| site.scale).fold(1.0, f32::max) * 42.0;
        let mut program = self.program.borrow_mut();
        program.home = sites.iter().position(|site| !site.slim).unwrap_or(0);
        if let Some(screens) = screens {
            program.tidy_monitors(screens);
        }
        program.set_sites(sites);
        if !matches!(self.options.stand, Stand::Aside { .. })
            && !program.state.is_open(Screen::Handle)
            && program.sites.get(program.home).is_some_and(|site| !site.covered)
        {
            program.command(Command::Open(Screen::Handle, Part::Usual));
        }
        if program.state.is_new() && !program.state.is_open(Screen::Welcome) && program.sites.iter().any(|site| !site.covered) {
            program.command(Command::Open(Screen::Welcome, Part::Usual));
        }
        let program = &mut *program;
        program.engine.icon_side(&mut program.state, side.ceil() as u32);
    }

    /// The service for the bars tells where they belong.
    fn of_bars(&mut self, changes: Vec<BarChange>) {
        for change in changes {
            match change {
                BarChange::Placed { monitor, area } => {
                    if let Some((known, before, _)) = self.placed.iter_mut().find(|(known, ..)| known.name == monitor.name) {
                        if *known == monitor && *before == area {
                            continue;
                        }
                        (*known, *before) = (monitor, area);
                    } else {
                        self.placed.push((monitor, area, false));
                    }
                    self.monitors_at = Some(Instant::now());
                }
                BarChange::Gone { monitor } => {
                    self.placed.retain(|(known, ..)| known.name != monitor);
                    self.monitors_at = Some(Instant::now());
                }
                BarChange::Covered { monitor, covered } => {
                    if let Some(place) = self.placed.iter_mut().find(|(known, ..)| known.name == monitor)
                        && place.2 != covered
                    {
                        place.2 = covered;
                        self.program.borrow_mut().cover(place.0.handle, covered);
                    }
                }
                BarChange::Ready | BarChange::ExplorerIsBack | BarChange::TaskbarStays => {}
            }
        }
    }

    /// A trial bar has nobody who tells it about programs that fill the screen, so it looks itself.
    fn look_in_front(&mut self) {
        if matches!(self.options.stand, Stand::Trial { .. }) {
            self.front.follow(self.listener);
            let monitor = self.program.borrow().sites.first().map(|site| site.room.monitor);
            if let Some(monitor) = monitor {
                self.program.borrow_mut().cover(monitor, self.front.fills(monitor));
            }
        }
    }

    /// Screens opened with a key appear where the pointer is, when a bar is there.
    /// Something was refused while drawing. Mostly the device is gone, and everything is made again.
    fn mend(&self, program: &mut Program<Glass>) {
        program.trouble = false;
        if program.canvas.device.is_lost()
            && let Ok(device) = Device::quick()
        {
            let _ = program.change_device(device);
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        glass::answer_with(None);
        self.pages.known.borrow_mut().clear();
        {
            let mut program = self.program.borrow_mut();
            program.panes.clear();
        }
        unsafe {
            let _ = UnregisterHotKey(Some(self.listener), FIND_KEY as i32);
            let _ = DestroyWindow(self.listener);
        }
        while glass::next_heard().is_some() {}
    }
}

/// The work area is measured again after the shell grants the strip. Never apply a new DPI to an old grant.
fn reserved_sites(
    placed: &mut [(Monitor, Pixels, bool)],
    all: &[Monitor],
    chosen: Option<usize>,
    slim_ones: bool,
) -> (Vec<Site>, bool) {
    let chosen = chosen.and_then(|number| all.get(number));
    let mut sites = Vec::new();
    let mut refresh = false;
    for (monitor, area, covered) in placed {
        if let Some(now) = all.iter().find(|now| same_strip(monitor, now)) {
            monitor.work = now.work;
            monitor.primary = now.primary;
        } else {
            // Keep the last matching pair until the service sends its next placement.
            refresh = true;
        }
        let main = chosen.map_or(monitor.primary, |one| one.name == monitor.name);
        if main || slim_ones {
            sites.push(Site { covered: *covered, ..site(monitor, *area, !main, false) });
        }
    }
    (sites, refresh)
}

#[test]
fn a_reserved_bar_follows_dpi_and_work_without_mixing_two_placements() {
    let area = Pixels::new(-3840, 0, 3840, 2160);
    let mut screen = Monitor { name: "left".into(), handle: 2, area, work: area, dpi: 192, primary: false };
    // Another bar already owns the first 12 pixels.
    let grant = |screen: &Monitor| tsuta_shell::bars::strip(screen, BAR_HEIGHT as i32).moved(0, 12);
    let mut placed = [(screen.clone(), grant(&screen), true)];
    for (dpi, height) in [(192, 76), (144, 57), (192, 76)] {
        screen.dpi = dpi;
        let previous = placed[0].0.dpi;
        let (waiting, refresh) = reserved_sites(&mut placed, std::slice::from_ref(&screen), None, true);
        assert_eq!(refresh, previous != dpi);
        assert_eq!(waiting[0].scale, previous as f32 / 96.0);
        // The service measures the monitor before its new reservation changes the work area.
        placed[0] = (screen.clone(), grant(&screen), true);
        screen.work.top = 12 + height;
        let (sites, refresh) = reserved_sites(&mut placed, std::slice::from_ref(&screen), None, true);
        let site = sites[0];
        assert!(!refresh && site.slim && site.covered);
        assert_eq!(site.corner, (-3840, 0));
        assert_eq!(site.room.bar.h, BAR_HEIGHT);
        assert_eq!(site.room.bar.h * site.scale, height as f32);
        assert_eq!(site.room.bar.y * site.scale, 12.0);
        assert_eq!(site.room.free().y * site.scale, screen.work.top as f32);
    }
    screen.primary = true;
    screen.work.right -= 40;
    let (sites, refresh) = reserved_sites(&mut placed, &[screen], None, false);
    assert!(!refresh && !sites[0].slim);
    assert_eq!(sites[0].room.free().w, 1900.0);
}

/// The strip for the bar of a trial, below everything that is reserved at the top.
fn bar_at(monitor: &Monitor, at_bottom: bool) -> Pixels {
    let height = (BAR_HEIGHT * monitor.dpi as f32 / 96.0).round() as i32;
    let work = monitor.work;
    let top = if at_bottom { work.bottom - height } else { work.top };
    Pixels::new(work.left, top, work.width(), height)
}

pub(crate) fn site(monitor: &Monitor, bar: Pixels, slim: bool, at_bottom: bool) -> Site {
    let scale = monitor.dpi as f32 / 96.0;
    let corner = (monitor.area.left, monitor.area.top);
    let units = |area: Pixels| {
        let length = |pixels: i32| pixels as f32 / scale;
        Rect::new(length(area.left - corner.0), length(area.top - corner.1), length(area.width()), length(area.height()))
    };
    let room = Room {
        screen: units(monitor.area),
        work: units(monitor.work),
        bar: units(bar),
        at_bottom,
        anchor: None,
        monitor: monitor.handle,
    };
    Site { room, scale, corner, slim, covered: false }
}

/// A choice from the personal settings of Windows. All of them count as 1 when they are missing.
fn personal(name: PCWSTR) -> u32 {
    let (mut value, mut size) = (1u32, 4);
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let place = (&raw mut value).cast();
    let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, Some(place), Some(&mut size)) };
    if read.is_ok() { value } else { 1 }
}

/// The window in front, whose size is followed while a trial runs.
#[derive(Default)]
struct Front {
    window: HWND,
    hook: Option<HWINEVENTHOOK>,
}

thread_local! {
    static LISTENER: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

impl Front {
    fn follow(&mut self, listener: HWND) {
        let window = unsafe { GetForegroundWindow() };
        if window == self.window {
            return;
        }
        self.leave();
        self.window = window;
        LISTENER.set(listener);
        unsafe {
            let mut process = 0;
            let thread = GetWindowThreadProcessId(window, Some(&mut process));
            if thread != 0 && process != GetCurrentProcessId() {
                let (moves, flags) = (EVENT_OBJECT_LOCATIONCHANGE, WINEVENT_OUTOFCONTEXT);
                let hook = SetWinEventHook(moves, moves, None, Some(moved), process, thread, flags);
                self.hook = (!hook.is_invalid()).then_some(hook);
            }
        }
    }

    fn leave(&mut self) {
        if let Some(hook) = self.hook.take() {
            let _ = unsafe { UnhookWinEvent(hook) };
        }
    }

    /// Whether the window covers the whole monitor. An ordinary large window leaves the bar alone.
    fn fills(&self, monitor: isize) -> bool {
        unsafe {
            let mut area = RECT::default();
            if !IsWindowVisible(self.window).as_bool() || GetWindowRect(self.window, &mut area).is_err() {
                return false;
            }
            let mut name = [0u16; 32];
            let length = GetClassNameW(self.window, &mut name).max(0) as usize;
            let name = String::from_utf16_lossy(&name[..length]);
            let titled = GetWindowLongPtrW(self.window, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
            let shell = ["Progman", "WorkerW", "TsutaWin", "Shell_TrayWnd"].contains(&&*name);
            let screen = monitors().into_iter().find(|known| known.handle == monitor).map(|known| known.area);
            !shell && !titled && screen.is_some_and(|screen| Pixels::from(area).contains(&screen))
        }
    }
}

impl Drop for Front {
    fn drop(&mut self) {
        self.leave();
    }
}

extern "system" fn moved(_: HWINEVENTHOOK, _: u32, window: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object == OBJID_WINDOW.0 && window == unsafe { GetForegroundWindow() } {
        let _ = unsafe { PostMessageW(Some(LISTENER.get()), WM_NEWS, WPARAM(0), LPARAM(0)) };
    }
}

/// The right to be the one Tsuta Win of a data folder, and the event that ends it.
pub struct Only {
    mutex: HANDLE,
    pub quit: HANDLE,
}

fn instance_name(home: &Path) -> String {
    let mut hasher = DefaultHasher::new();
    home.to_string_lossy().to_lowercase().hash(&mut hasher);
    let number = hasher.finish();
    format!("Local\\TsutaWin-{number:x}")
}

fn names(home: &Path) -> (HSTRING, HSTRING) {
    let name = instance_name(home);
    (name.as_str().into(), format!("{name}-quit").into())
}

impl Only {
    /// A second Winlogon or live switch can arrive before Progman exists.
    /// It must not ask the first instance to quit in the middle of startup.
    pub fn starting_desktop() -> Result<Option<windows::core::Owned<HANDLE>>> {
        Self::start_event(w!("Local\\Tsuta-Win-StartingDesktop"))
    }

    fn start_event(name: PCWSTR) -> Result<Option<windows::core::Owned<HANDLE>>> {
        unsafe {
            let event = windows::core::Owned::new(CreateEventW(None, true, false, name)?);
            Ok((GetLastError() != ERROR_ALREADY_EXISTS).then_some(event))
        }
    }

    /// Windows can issue a new --shell as soon as the outgoing shell
    /// closes. Keep the caller's choice alive across that process boundary
    /// without changing what starts at the next sign-in.
    pub fn returning(home: &Path) -> Result<windows::core::Owned<HANDLE>> {
        let name = Self::handoff_name(home);
        unsafe { Ok(windows::core::Owned::new(CreateEventW(None, true, false, &name)?)) }
    }

    fn handoff_name(home: &Path) -> HSTRING {
        HSTRING::from(format!("{}-Explorer", instance_name(home)))
    }

    pub fn returning_now(home: &Path) -> bool {
        let name = Self::handoff_name(home);
        unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, &name).map(|handle| windows::core::Owned::new(handle)).is_ok() }
    }

    /// None when another one runs already.
    pub fn claim(home: &Path) -> Result<Option<Only>> {
        let (mutex, quit) = names(home);
        unsafe {
            let mutex = CreateMutexW(None, false, &mutex)?;
            if !matches!(WaitForSingleObject(mutex, 0), WAIT_OBJECT_0 | WAIT_ABANDONED) {
                CloseHandle(mutex)?;
                return Ok(None);
            }
            match CreateEventW(None, false, false, &quit) {
                Ok(quit) => Ok(Some(Only { mutex, quit })),
                Err(error) => {
                    let _ = ReleaseMutex(mutex);
                    let _ = CloseHandle(mutex);
                    Err(error)
                }
            }
        }
    }

    /// Asks the one that runs to end and waits for it. Returns whether none runs any more.
    pub fn end_the_other(home: &Path) -> bool {
        let (mutex, quit) = names(home);
        unsafe {
            let Ok(quit) = OpenEventW(EVENT_MODIFY_STATE, false, &quit) else { return true };
            let told = SetEvent(quit).is_ok();
            let _ = CloseHandle(quit);
            let Ok(mutex) = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &mutex) else { return true };
            let ended = told && matches!(WaitForSingleObject(mutex, 15_000), WAIT_OBJECT_0 | WAIT_ABANDONED);
            if ended {
                let _ = ReleaseMutex(mutex);
            }
            let _ = CloseHandle(mutex);
            ended
        }
    }
}

impl Drop for Only {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.mutex);
            let _ = CloseHandle(self.mutex);
            let _ = CloseHandle(self.quit);
        }
    }
}

#[test]
fn a_second_desktop_must_not_end_the_first_while_it_is_starting() {
    let storage = HSTRING::from(format!("Local\\Tsuta-Win-StartingDesktop-Test-{}", std::process::id()));
    let name = PCWSTR(storage.as_ptr());
    let first = Only::start_event(name).unwrap().unwrap();
    assert!(Only::start_event(name).unwrap().is_none());
    drop(first);
    assert!(Only::start_event(name).unwrap().is_some());
}

#[test]
fn a_failed_quit_event_releases_the_instance_mutex() {
    let home = std::env::temp_dir().join(format!("tsuta-claim-test-{}", std::process::id()));
    let (instance, quit) = names(&home);
    let collision = unsafe { windows::core::Owned::new(CreateMutexW(None, false, &quit).unwrap()) };
    assert!(Only::claim(&home).is_err());
    drop(collision);
    assert!(unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &instance) }.is_err());
    assert!(Only::claim(&home).unwrap().is_some());
}

/// Whether a program with this name runs, without its ending and in any case.
pub fn is_running(name: &str) -> bool {
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = false;
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        while more && !found {
            let end = entry.szExeFile.iter().position(|letter| *letter == 0).unwrap_or(entry.szExeFile.len());
            let file = String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase();
            found = file.strip_suffix(".exe").unwrap_or(&file) == name.to_lowercase();
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
        found
    }
}

/// For [Program::panes], whose windows the measurements look at.
pub type Pane = crate::program::Pane<Frame>;
