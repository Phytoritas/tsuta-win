//! One connection serves all the windows on this thread. An absent Win costs one failed call after first paint.
use super::*;
use crate::companion::{Reports, restore, snapshot};
use std::sync::mpsc::Sender;
use trellis_actions::api::ActionId;
use tsuta_shell::workspace::link::{self, FromTrellis, LinkToWin, ToTrellis, TrellisTab, TrellisWindow};

pub(super) const MAIL: u32 = WM_APP + 8;
pub(super) const QUIT_ALL: u32 = WM_APP + 10;

pub(super) enum Open {
    External(Wish),
    Copy(TrellisTab),
}

/// Coalesce only identical targets still waiting to be handed off. Repeated Home requests,
/// explicit tabs and a second launch after dispatch are separate user actions.
pub(super) fn queued(pending: &[Open], wish: &Wish) -> bool {
    wish.has_target() && !wish.new_tab && pending.iter().any(|open| matches!(open, Open::External(other) if other == wish))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Destination {
    Primary,
    Tab,
    Window,
}

fn unused(app: &App) -> bool {
    app.hidden && app.fresh && app.looking.is_none() && app.may_go() && !app.is_busy()
}

/// Reuse the login placeholder, never a hidden session. The first Home request can also
/// bring the saved session back exactly as it was, without manufacturing another tab.
pub(super) fn destination(wish: &Wish, primary: &App, front: &App) -> Destination {
    if unused(primary) || !wish.has_target() && (wish.last_tabs || !wish.new_tab && front.hidden) {
        Destination::Primary
    } else if wish.in_tabs(&primary.settings) && front.may_go() {
        Destination::Tab
    } else {
        Destination::Window
    }
}

pub(super) fn show(paths: Vec<PathBuf>) -> Wish {
    if let [one] = paths.as_slice()
        && let Some(path) = one.to_str()
    {
        return Wish { place: Some(path.to_owned()), ..Wish::default() };
    }
    Wish { selected: paths, ..Wish::default() }
}

pub(super) struct Desk {
    pub windows: Vec<Rc<Window>>,
    pub here: u32,
    incoming: Option<Receiver<Option<ToTrellis>>>,
    outgoing: Option<Sender<FromTrellis>>,
    joined: bool,
    again: bool,
    /// Trellis was asked to end, so its open questions end with it. Closing a window leaves them alone.
    ending: bool,
    /// Keep the primary session and other windows alive until the transfer dialog is resolved.
    waiting: Option<HWND>,
    front: HWND,
}

impl Desk {
    pub fn new(window: Rc<Window>, enabled: bool) -> Self {
        let here = if enabled { link::here_message() } else { 0 };
        let front = window.handle;
        let (joined, again, ending) = (false, false, false);
        Self { windows: vec![window], here, incoming: None, outgoing: None, joined, again, ending, waiting: None, front }
    }

    pub fn call(&mut self) {
        if self.here == 0 {
            return;
        }
        if self.incoming.is_some() {
            self.again = true;
            return;
        }
        let trial = settings::own_home().is_some();
        let name = if trial {
            let Ok(name) = std::env::var("TRELLIS_TEST_PIPE") else {
                return;
            };
            if !name.starts_with("Trellis test ") {
                return;
            }
            Some(name)
        } else {
            None
        };
        let (say, listen) = channel();
        let (send, receive) = channel();
        let thread = unsafe { GetCurrentThreadId() };
        let run = move || {
            let tell = move |message| {
                if send.send(message).is_ok() {
                    let _ = unsafe { PostThreadMessageW(thread, MAIL, WPARAM(0), LPARAM(0)) };
                }
            };
            let heard = tell.clone();
            let name = name.or_else(|| link::usual_name().ok());
            let Some(connection) = name.and_then(|name| LinkToWin::connect(&name, heard).ok()) else {
                tell(None);
                return;
            };
            for message in listen {
                connection.say(&message);
            }
        };
        if std::thread::Builder::new().name("Trellis to Win".into()).stack_size(512 * 1024).spawn(run).is_ok() {
            self.incoming = Some(receive);
            self.outgoing = Some(say);
        }
    }

    pub fn receive(&mut self) {
        while let Some(message) = self.incoming.as_ref().and_then(|rx| rx.try_recv().ok()) {
            match message {
                None => {
                    self.incoming = None;
                    self.outgoing = None;
                    if self.joined {
                        for window in &self.windows {
                            window.connect(None);
                        }
                    }
                    self.joined = false;
                    if std::mem::take(&mut self.again) {
                        self.call();
                    }
                }
                Some(ToTrellis::Hello { version: link::VERSION }) if !self.joined => {
                    self.joined = true;
                    for window in &self.windows {
                        window.connect(self.outgoing.clone());
                    }
                }
                Some(message) if self.joined => self.answer(message),
                _ => (),
            }
        }
    }

    fn answer(&mut self, message: ToTrellis) {
        if self.windows.is_empty() {
            return;
        }
        match message {
            ToTrellis::TellWindows { question } => {
                let windows = self.windows.iter().filter_map(|window| window.snapshot()).collect();
                if let Some(out) = &self.outgoing {
                    let _ = out.send(FromTrellis::Windows { question, windows });
                }
            }
            ToTrellis::Hold { work, on } => {
                let id = ActionId(work);
                for window in &self.windows {
                    let state = window.state.borrow();
                    if state.app.asked.contains_key(&id) {
                        let actions = &state.app.engine.actions;
                        if on {
                            actions.pause(id);
                        } else {
                            actions.resume(id);
                        }
                        break;
                    }
                }
            }
            ToTrellis::Undo { deed } => {
                let id = ActionId(deed);
                for window in &self.windows {
                    let kind = window
                        .state
                        .borrow()
                        .app
                        .engine
                        .actions
                        .history()
                        .iter()
                        .find(|past| past.id == id)
                        .map(|past| past.kind);
                    if let Some(kind) = kind {
                        window.with(|state| state.app.win_undo(id, kind));
                        return;
                    }
                }
                if let Some(out) = &self.outgoing {
                    let _ = out.send(FromTrellis::Undone { deed, worked: false });
                }
            }
            ToTrellis::Show { paths } => self.external(show(paths)),
            ToTrellis::Select { paths } => self.external(Wish { selected: paths, ..Wish::default() }),
            ToTrellis::OpenWindows { windows } => {
                for saved in windows {
                    if !saved.tabs.iter().any(|tab| tab.folder.is_absolute()) {
                        continue;
                    }
                    let hidden = self.windows.iter().find(|w| !w.closing.get() && unused(&w.state.borrow().app)).cloned();
                    if let Some(window) = hidden.or_else(|| self.additional(None)) {
                        window.reopen(saved);
                    }
                }
            }
            _ => (),
        }
    }

    fn external(&mut self, wish: Wish) {
        let Some(primary) = self.windows.first().cloned() else { return };
        if queued(&primary.pending.borrow(), &wish) {
            return;
        }
        let visible = |w: &&Rc<Window>| !w.closing.get() && !w.state.borrow().app.hidden;
        let front = self
            .windows
            .iter()
            .filter(visible)
            .find(|w| w.handle == self.front)
            .or_else(|| self.windows.iter().find(visible))
            .unwrap_or(&primary)
            .clone();
        let target = if primary.closing.get() {
            Destination::Window
        } else {
            destination(&wish, &primary.state.borrow().app, &front.state.borrow().app)
        };
        let window = match target {
            Destination::Primary => primary,
            Destination::Tab => front,
            Destination::Window => {
                let Some(window) = self.additional(None) else { return };
                window
            }
        };
        window.with(|state| wish.apply(&mut state.app, target == Destination::Tab));
        window.appear();
        self.front = window.handle;
    }

    fn additional(&mut self, beside: Option<HWND>) -> Option<Rc<Window>> {
        let (mut settings, tags, preferences, warm) = {
            let first = self.windows.first()?;
            let state = first.state.borrow();
            let device = &state.canvas.device;
            let warm = (first.card.borrow().is_none() && !device.is_lost()).then(|| device.d3d.clone());
            (state.app.settings.clone(), state.app.tags.clone(), state.app.preferences, warm)
        };
        let beginning = settings.beginning;
        settings.beginning = Beginning::First;
        settings.tabs.clear();
        settings.tab = 0;
        settings.window = None;
        settings.resume_tabs = false;
        let mut app = App::with_tags(Engine::for_a_question(), settings, None, None, Instant::now(), Some(tags));
        app.settings.beginning = beginning;
        app.preferences = preferences;
        app.siblings = true;
        let opening = Opening {
            class: EXTRA,
            style: WS_OVERLAPPEDWINDOW,
            owner: None,
            area: self.next_area(beside),
            placement: None,
            hidden: true,
        };
        let Ok(window) = create(app, opening, warm) else {
            let first = self.windows.first()?;
            first.with(|state| state.app.say(words().window_failed, None, true));
            first.appear();
            return None;
        };
        window.first_show.set(Some(SW_SHOWNORMAL));
        if self.joined {
            window.connect(self.outgoing.clone());
        }
        self.windows[0].state.borrow_mut().app.siblings = true;
        self.windows.push(window.clone());
        Some(window)
    }

    fn next_area(&self, beside: Option<HWND>) -> RECT {
        let area = first_area(USUAL, beside);
        let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dpi, mut other) = (96, 96);
        unsafe {
            let monitor = MonitorFromRect(&area, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, &mut screen).as_bool() {
                return area;
            }
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut other);
        }
        let occupied: Vec<_> = self
            .windows
            .iter()
            .filter_map(|window| {
                let mut other = RECT::default();
                unsafe {
                    if window.state.borrow().app.hidden || IsIconic(window.handle).as_bool() {
                        return None;
                    }
                    GetWindowRect(window.handle, &mut other).ok()?;
                }
                Some(other)
            })
            .collect();
        cascade(area, screen.rcWork, (28 * dpi / 96).max(1) as i32, &occupied)
    }

    fn quit_all(&mut self) {
        self.ending = true;
        let live = self.windows.iter().rev().filter(|w| !w.closing.get());
        if let Some(window) = live.clone().find(|w| w.state.borrow().app.is_busy()) {
            self.waiting = Some(window.handle);
            window.quit();
        } else {
            self.waiting = None;
            for window in live {
                window.quit();
            }
        }
    }

    pub fn dispatch(&mut self, message: &MSG) -> bool {
        if message.message == QUIT_ALL && message.hwnd == HWND::default() {
            self.quit_all();
            return true;
        }
        if message.message == MAIL {
            self.receive();
            return true;
        }
        if self.here != 0 && message.message == self.here {
            if self.windows.first().is_some_and(|window| window.handle == message.hwnd) {
                self.call();
            }
            return true;
        }
        if matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
            return self.windows.iter().find(|w| w.handle == message.hwnd).is_some_and(|w| w.key(message));
        }
        false
    }

    pub fn after(&mut self) {
        if let Some(waiting) = self.waiting {
            match self.windows.iter().find(|w| w.handle == waiting && !w.closing.get()) {
                None => self.quit_all(),
                Some(w) if w.state.borrow().app.leaving == crate::app::Leaving::No => {
                    self.waiting = None;
                    self.ending = false;
                }
                _ => {}
            }
        }
        // A synchronous handoff may have woken GetMessage just as the user closed the old window.
        // Create its replacement before retiring the last owner of the settings store.
        let pending: Vec<_> =
            self.windows.iter().flat_map(|w| w.pending.take().into_iter().map(|open| (w.handle, open))).collect();
        for (source, open) in pending {
            match open {
                Open::External(wish) => self.external(wish),
                Open::Copy(tab) => {
                    if let Some(window) = self.additional(Some(source)) {
                        window.with(|state| restore(&mut state.app, vec![tab], 0));
                        window.appear();
                        self.front = window.handle;
                    }
                }
            }
        }
        if self.windows.len() > 1 {
            let preferences = |w: &Rc<Window>| w.state.borrow().app.preferences;
            let changed = self.windows.iter().max_by_key(|w| preferences(w)).unwrap();
            let latest = preferences(changed);
            for window in &self.windows {
                if !window.closing.get() && preferences(window) != latest {
                    window.with(|state| state.app.accept_preferences(&changed.state.borrow().app));
                }
            }
            // Only one store writes tags. Siblings begin with the same revision and
            // handle one message at a time, so only the writer has a newer copy.
            let revision = |w: &Rc<Window>| w.state.borrow().app.tags.revision;
            let newest = self.windows.iter().max_by_key(|w| revision(w)).unwrap();
            let latest = revision(newest);
            for window in &self.windows {
                if revision(window) != latest {
                    window.with(|state| {
                        state.app.tags = newest.state.borrow().app.tags.clone();
                        state.app.tags.keep(&state.app.engine.store);
                        state.app.tags_arrived();
                    });
                }
            }
            let first = &self.windows[0];
            if first.closing.get()
                && let Some(next) = self.windows.iter().find(|w| !w.closing.get())
            {
                {
                    let mut old = first.state.borrow_mut();
                    let mut new = next.state.borrow_mut();
                    std::mem::swap(&mut old.app.engine.store, &mut new.app.engine.store);
                    new.app.resident = old.app.resident;
                }
                next.mark_inbox();
                next.show_tray();
                next.set_hotkey();
            }
        }
        let had_siblings = self.windows.len() > 1;
        self.windows.retain(|window| !window.closing.get());
        if had_siblings && let [only] = self.windows.as_slice() {
            only.state.borrow_mut().app.siblings = false;
        }
        if self.ending && self.windows.is_empty() {
            questions::cancel_all();
        }
        if self.windows.len() > 1 {
            let handle = unsafe { GetActiveWindow() };
            if self.windows.iter().any(|w| w.handle == handle) {
                self.front = handle;
            }
        }
    }
}

/// Keep the whole window on this monitor and avoid laying it exactly over another one.
pub(super) fn cascade(area: RECT, work: RECT, step: i32, occupied: &[RECT]) -> RECT {
    let mut next = area;
    for _ in 0..occupied.len() {
        if !occupied.iter().any(|other| (other.left - next.left).abs() < step / 2 && (other.top - next.top).abs() < step / 2) {
            break;
        }
        let dx = if next.right + step > work.right { work.left - next.left } else { step };
        let dy = if next.bottom + step > work.bottom { work.top - next.top } else { step };
        next = RECT { left: next.left + dx, right: next.right + dx, top: next.top + dy, bottom: next.bottom + dy };
    }
    next
}

impl Window {
    pub(super) fn queue(&self, open: Open) -> bool {
        if let Open::External(wish) = &open
            && queued(&self.pending.borrow(), wish)
        {
            return true;
        }
        // A synchronous send can arrive while GetMessage is blocked. Wake it even if
        // there is no mouse input, paint or outstanding file enumeration.
        if unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0)) }.is_err() {
            return false;
        }
        self.pending.borrow_mut().push(open);
        true
    }

    pub(super) fn duplicate(&self) {
        let tab = snapshot(self.state.borrow().app.tab());
        if !self.queue(Open::Copy(tab)) {
            self.with(|state| state.app.say(words().window_failed, None, true));
        }
    }

    fn connect(&self, sender: Option<Sender<FromTrellis>>) {
        self.with(|state| {
            let app = &mut state.app;
            app.win = Reports::default();
            app.win.sender = sender;
            app.win.window = self.handle.0 as i64;
            if app.win.connected() {
                for job in &app.jobs {
                    app.win.status(&job.status, app.now);
                }
                app.win.history(app.engine.actions.history(), None);
            } else if app.menu.as_ref().is_some_and(|m| m.entries.iter().any(|e| e.command == crate::app::Command::Gather)) {
                app.menu = None;
                app.dirty = true;
            }
        });
    }

    fn snapshot(&self) -> Option<TrellisWindow> {
        let state = self.state.try_borrow().ok()?;
        if state.app.hidden || self.closing.get() {
            return None;
        }
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe { GetWindowPlacement(self.handle, &mut p).ok()? };
        let mut frame = p.rcNormalPosition;
        let minimized = unsafe { IsIconic(self.handle).as_bool() };
        let maximized = unsafe { IsZoomed(self.handle).as_bool() } || (minimized && p.flags.contains(WPF_RESTORETOMAXIMIZED));
        let (dx, dy) = workspace_offset(&frame);
        unsafe {
            let _ = OffsetRect(&mut frame, dx, dy);
        }
        if !minimized
            && !maximized
            && let Some(seen) = self.visible_frame()
        {
            frame = seen;
        }
        let mut tabs: Vec<_> = state.app.tabs.iter().map(snapshot).collect();
        if state.app.found().is_some()
            && let Some(context) = state.app.context()
            && let Some(tab) = tabs.get_mut(state.app.tab)
        {
            tab.selected = context.paths();
        }
        Some(TrellisWindow {
            window: self.handle.0 as i64,
            frame: frame.into(),
            maximized,
            minimized,
            active: state.app.tab,
            tabs,
        })
    }

    fn visible_frame(&self) -> Option<RECT> {
        let mut seen = RECT::default();
        unsafe {
            DwmGetWindowAttribute(self.handle, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut seen).cast(), size_of::<RECT>() as u32)
        }
        .ok()?;
        (seen.right > seen.left && seen.bottom > seen.top).then_some(seen)
    }

    // DWM reports the visible edges. Windows sizes the whole frame, including
    // the transparent resize border. Measure that border at the destination DPI.
    fn fit_frame(&self, frame: tsuta_shell::Rect) {
        let Some(seen) = self.visible_frame() else { return };
        let mut outer = RECT::default();
        if unsafe { GetWindowRect(self.handle, &mut outer) }.is_err() {
            return;
        }
        let left = frame.left.saturating_add(outer.left - seen.left);
        let top = frame.top.saturating_add(outer.top - seen.top);
        let width = frame.right.saturating_sub(frame.left) + (outer.right - seen.right) + (seen.left - outer.left);
        let height = frame.bottom.saturating_sub(frame.top) + (outer.bottom - seen.bottom) + (seen.top - outer.top);
        unsafe {
            let _ = SetWindowPos(self.handle, None, left, top, width, height, SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }

    fn reopen(&self, saved: TrellisWindow) {
        let frame = saved.frame;
        let placeable = (200..=100000).contains(&frame.right.saturating_sub(frame.left))
            && (200..=100000).contains(&frame.bottom.saturating_sub(frame.top))
            && !unsafe { MonitorFromRect(&frame.into(), MONITOR_DEFAULTTONULL) }.is_invalid();
        if placeable {
            let (x, y) = workspace_offset(&frame.into());
            place(
                self.handle,
                &Placement {
                    left: frame.left.saturating_sub(x),
                    top: frame.top.saturating_sub(y),
                    right: frame.right.saturating_sub(x),
                    bottom: frame.bottom.saturating_sub(y),
                    maximized: saved.maximized,
                },
            );
        }
        self.with(|state| restore(&mut state.app, saved.tabs, saved.active));
        self.come_back();
        self.first_show.set(Some(if saved.maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL }));
        if saved.minimized {
            self.first_show.set(None);
            unsafe {
                let _ = ShowWindow(self.handle, SW_SHOWMINNOACTIVE);
                if saved.maximized {
                    let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                    if GetWindowPlacement(self.handle, &mut placement).is_ok() {
                        placement.flags |= WPF_RESTORETOMAXIMIZED;
                        placement.showCmd = SW_SHOWMINNOACTIVE.0 as u32;
                        let _ = SetWindowPlacement(self.handle, &placement);
                    }
                }
            }
        } else {
            self.show();
            if placeable && !saved.maximized {
                self.fit_frame(frame);
            }
        }
    }
}

/// WINDOWPLACEMENT uses work-area coordinates. The wire uses screen pixels.
fn workspace_offset(frame: &RECT) -> (i32, i32) {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let monitor = MonitorFromRect(frame, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(monitor, &mut info);
    }
    (info.rcWork.left - info.rcMonitor.left, info.rcWork.top - info.rcMonitor.top)
}
