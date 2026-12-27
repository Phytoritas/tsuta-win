//! A quick chord and a visible switcher use the same choice. Only Show creates a window.
use super::*;
use crate::screens::switcher::Visit;
use tsuta_shell::{Shortcut, Switch, SwitchAction as Action, WinKey};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor, GetForegroundWindow};

impl<F: Frames> Program<F> {
    pub(super) fn allow_switching(&mut self) {
        let Some(keys) = &self.state.switches.keys else { return };
        keys.enable_bar(self.bar_ready().then_some(self.state.apps.len()));
        let ready = !self.locked
            && !self.trouble
            && self.state.settings.instead
            && (self.state.settings.group_alt_tab || tsuta_shell::desktop::active())
            && !self.sites.is_empty()
            && self.state.apps.iter().any(|app| !app.windows.is_empty());
        keys.enable(ready);
        if !ready && let Some(visit) = &self.state.switches.visit {
            self.end_switch(visit.session);
        }
    }

    fn bar_ready(&self) -> bool {
        !self.locked
            && !self.trouble
            && self.state.settings.instead
            && self.state.settings.notification_shortcuts
            && (tsuta_shell::desktop::active() || (self.state.starts.is_some() && std::env::var_os("TSUTA_HOME").is_none()))
            && self.sites.iter().any(|site| !site.slim)
    }

    pub(super) fn shortcut(&mut self, shortcut: Shortcut) {
        let desktop_settings =
            shortcut.action == WinKey::Settings && tsuta_shell::desktop::active() && !self.locked && !self.trouble;
        if (self.bar_ready() || desktop_settings) && self.press_shortcut(shortcut.action) && !self.trouble {
            return;
        }
        if let Some(keys) = &self.state.switches.keys {
            keys.failed_shortcut(shortcut);
        }
    }

    fn press_shortcut(&mut self, action: WinKey) -> bool {
        let part = match action {
            WinKey::Run => Part::Run,
            WinKey::Search => Part::Search,
            WinKey::Clipboard => Part::Clips,
            WinKey::Settings => Part::Usual,
            WinKey::Desktop(_) => return false,
            WinKey::Program(_) | WinKey::NewWindow(_) | WinKey::Menu(_) => {
                let Some(main) = self.sites.iter().find(|site| !site.slim) else { return false };
                let Some(bar) = self.panes.iter_mut().find(|p| p.is_bar() && p.shown.room.monitor == main.room.monitor) else {
                    return false;
                };
                if !bar.shown.ask(&self.state, &mut self.canvas, |panel, cx| panel.shortcut(action, cx)) {
                    return false;
                }
                if matches!(action, WinKey::Menu(_)) {
                    self.settle();
                    return self.state.is_open(Screen::Menu);
                }
                return true;
            }
        };
        if let Some(monitor) = self.frames.pointed()
            && let Some(place) = self.sites.iter().position(|site| site.room.monitor == monitor)
        {
            self.home = place;
        }
        let screen = if action == WinKey::Settings { Screen::Settings } else { Screen::Sheet };
        self.open(screen, part, None);
        self.state.is_open(screen)
    }

    pub(super) fn refresh_switch(&mut self) {
        let Some(visit) = &mut self.state.switches.visit else { return };
        if visit.update(&self.state.apps) {
            if visit.selected().is_none() {
                let session = visit.session;
                self.end_switch(session);
            } else {
                self.tell(What::Switcher);
            }
        }
    }

    fn end_switch(&mut self, session: u32) {
        self.state.switches.finish(session);
        self.close(Screen::Switcher);
    }

    fn failed_switch(&mut self, session: u32) {
        if let Some(keys) = &self.state.switches.keys {
            keys.failed(session);
        }
        self.end_switch(session);
    }

    fn front(&self) -> (Option<WindowId>, Option<isize>) {
        let known = |id| self.state.apps.iter().flat_map(|app| &app.windows).any(|open| open.id == id);
        let window = unsafe { GetForegroundWindow() };
        let front = [window, unsafe { GetAncestor(window, GA_ROOTOWNER) }].into_iter().map(WindowId::from).find(|id| known(*id));
        let monitor = (!window.is_invalid()).then(|| unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }.0 as isize);
        (front, monitor)
    }

    fn begin_switch(&mut self, session: u32, windows: bool, back: bool) {
        if !self.state.switches.accept(session) {
            return;
        }
        if let Some(old) = &self.state.switches.visit {
            self.end_switch(old.session);
        }
        let (front, monitor) = self.front();
        let origin = self.state.switches.origin(front, layers::now());
        let monitor = monitor
            .filter(|&id| self.switch_site(id).is_some())
            .or_else(|| front.and_then(|id| self.state.screen_of(id)))
            .or_else(|| self.frames.pointed())
            .or_else(|| self.sites.get(self.home).map(|site| site.room.monitor));
        let Some(monitor) = monitor else {
            self.failed_switch(session);
            return;
        };
        let state = &mut self.state;
        let mut visit =
            Visit::new(session, monitor, state.settings.switch_this_monitor, origin, &state.switches.recent, &state.apps);
        // There is no Explorer switcher to delegate to when grouping is off.
        if !state.settings.group_alt_tab && !windows {
            visit.ungroup(&state.apps);
        }
        if visit.selected().is_none() || (windows && (origin.is_none() || visit.selected().map(|open| open.id) != origin)) {
            self.failed_switch(session);
            return;
        }
        visit.start(windows, back);
        tsuta_shell::desktop::switch_probe(session, origin, visit.selected().map(|open| open.id));
        state.switches.visit = Some(visit);
    }

    pub(super) fn switch(&mut self, Switch { session, action }: Switch) {
        if let Action::Begin { windows, back, .. } = action {
            if !self.locked
                && self.state.settings.instead
                && (self.state.settings.group_alt_tab || tsuta_shell::desktop::active())
            {
                self.begin_switch(session, windows, back);
            } else {
                self.state.switches.finish(session);
            }
            return;
        }
        let Some(visit) = self.state.switches.visit.as_mut().filter(|visit| visit.session == session) else { return };
        let monitor = visit.monitor;
        let before = visit.selected().map(|open| open.id);
        match action {
            Action::Begin { .. } => unreachable!(),
            Action::Show => {
                if self.state.switches.keys.as_ref().is_some_and(|keys| !keys.current(session)) {
                    return;
                }
                self.close(Screen::Preview);
                self.open(Screen::Switcher, Part::Usual, None);
                if self.trouble || !self.state.is_open(Screen::Switcher) {
                    self.failed_switch(session);
                }
                return;
            }
            Action::Cancel => return self.end_switch(session),
            Action::Click(x, y) => {
                let inside =
                    self.screen(Screen::Switcher).filter(|pane| pane.is_open()).zip(self.switch_site(monitor)).is_some_and(
                        |(pane, site)| site.pixels(crate::parts::inner(pane.shown.area)).contains(&Pixels::new(x, y, 1, 1)),
                    );
                if !inside {
                    self.end_switch(session);
                }
                return;
            }
            Action::Scope => {
                visit.local = !visit.local;
                visit.update(&self.state.apps);
                let command = Command::SwitchThisMonitor(visit.local);
                self.run(command, None);
            }
            Action::App(back) => visit.program(back),
            Action::Window(back) => visit.window(back),
            Action::Point(id) => visit.point(id),
            Action::Close => {
                // Keep the choice until Windows confirms the close. A save prompt may veto it.
                if let Some(id) = before {
                    self.run(Command::CloseWindow(id), None);
                }
                return;
            }
            Action::Number(_) | Action::Choose { .. } => {
                if let Action::Number(index) = action
                    && !visit.number(index)
                {
                    return;
                }
                let target = visit.selected().map(|open| (open.id, open.monitor));
                let origin = visit.origin;
                self.end_switch(session);
                if let Some((window, from)) = target {
                    self.state.switches.requested(origin, window, layers::now());
                    if action == (Action::Choose { bring_here: true }) && from != monitor {
                        self.run(Command::BringHere { window, from, to: monitor }, None);
                    } else {
                        self.run(Command::Bring(window), None);
                    }
                }
                return;
            }
        }
        let after = self.state.switches.visit.as_ref().and_then(Visit::selected).map(|open| open.id);
        if action == Action::Scope || after != before {
            self.tell(What::Switcher);
        }
    }

    /// A secondary monitor can have its own taskbar space but no slim bar.
    pub(super) fn switch_site(&self, monitor: isize) -> Option<Site> {
        self.sites.iter().copied().find(|site| site.room.monitor == monitor).or_else(|| {
            let screen = self.state.tidying.monitors.iter().find(|one| one.handle == monitor)?;
            let top = Pixels::new(screen.work.left, screen.work.top, screen.work.width(), 0);
            Some(crate::host::site(screen, top, true, false))
        })
    }
}
