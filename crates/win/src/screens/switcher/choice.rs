//! Freeze the order for a press. Updates keep each program's selected window by identity.
use crate::state::{App, Open};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tsuta_shell::{SwitchKeys, WindowId};

#[derive(Default)]
pub(crate) struct Switches {
    pub keys: Option<SwitchKeys>,
    pub recent: Vec<WindowId>,
    pub visit: Option<Visit>,
    /// Sample pictures for capture_win, where there is no DWM window.
    pub samples: Vec<std::sync::Arc<trellis_files::api::Picture>>,
    last: u32,
    pending: Option<(Option<WindowId>, WindowId, Instant)>,
}

impl Switches {
    pub fn accept(&mut self, session: u32) -> bool {
        if self.last != 0 && session.wrapping_sub(self.last) as i32 <= 0 {
            return false;
        }
        self.last = session;
        true
    }

    pub fn finish(&mut self, session: u32) {
        if let Some(keys) = &self.keys {
            keys.end(session);
        }
        if self.visit.as_ref().is_some_and(|v| v.session == session) {
            self.visit = None;
        }
    }

    pub fn requested(&mut self, from: Option<WindowId>, to: WindowId, now: Instant) {
        self.pending = Some((from, to, now));
    }

    /// Foreground activation can still be on its way when the next Alt+Tab arrives.
    pub fn origin(&mut self, front: Option<WindowId>, now: Instant) -> Option<WindowId> {
        if let Some((from, to, sent)) = self.pending.take()
            && from == front
            && now.saturating_duration_since(sent) < Duration::from_millis(800)
            && self.recent.contains(&to)
        {
            return Some(to);
        }
        front
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Group {
    pub key: String,
    pub windows: Vec<Open>,
    pub at: usize,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Visit {
    pub session: u32,
    pub monitor: isize,
    pub origin: Option<WindowId>,
    pub local: bool,
    pub(super) groups: Vec<Group>,
    pub(super) app: usize,
    pub(super) revision: u32,
    separate: bool,
    order: HashMap<WindowId, usize>,
}

fn step(at: usize, length: usize, back: bool) -> usize {
    (at + if back { length - 1 } else { 1 }) % length
}

impl Visit {
    pub fn new(session: u32, monitor: isize, local: bool, origin: Option<WindowId>, recent: &[WindowId], apps: &[App]) -> Self {
        let mut order: HashMap<_, _> = recent.iter().copied().enumerate().map(|(i, id)| (id, i + 1)).collect();
        if let Some(front) = origin {
            order.insert(front, 0);
        }
        let mut visit = Self { session, monitor, origin, local, order, ..Default::default() };
        visit.update(apps);
        visit
    }

    pub fn ungroup(&mut self, apps: &[App]) {
        self.separate = true;
        self.update(apps);
    }

    pub fn start(&mut self, windows: bool, back: bool) {
        let current = self.selected().map(|open| open.id) == self.origin;
        if current && (windows || self.groups.len() == 1) {
            self.window(back);
        } else if !windows && (current || back) {
            self.program(back);
        }
    }

    pub fn update(&mut self, apps: &[App]) -> bool {
        let rank = |id| self.order.get(&id).copied().unwrap_or(usize::MAX);
        let mut groups = Vec::new();
        for app in apps {
            let mut windows: Vec<_> =
                app.windows.iter().filter(|open| open.here && (!self.local || open.monitor == self.monitor)).cloned().collect();
            if windows.is_empty() {
                continue;
            }
            // A foreground notification can describe an earlier press. It changes neither the order nor the paint.
            for open in &mut windows {
                open.active = false;
            }
            if self.separate {
                groups.extend(windows.into_iter().map(|open| Group { key: app.key.clone(), windows: vec![open], at: 0 }));
                continue;
            }
            windows.sort_by_key(|open| rank(open.id));
            let before = self.groups.iter().find(|group| group.key == app.key);
            let at = before.map_or(0, |group| {
                let selected = group.windows[group.at].id;
                windows.iter().position(|open| open.id == selected).unwrap_or_else(|| group.at.min(windows.len() - 1))
            });
            groups.push(Group { key: app.key.clone(), windows, at });
        }
        groups.sort_by_key(|group| rank(group.windows[0].id));
        let previous = self.group();
        let keep = previous.and_then(|old| {
            groups.iter().position(|group| {
                if self.separate { group.windows[0].id == old.windows[old.at].id } else { group.key == old.key }
            })
        });
        self.app = keep.unwrap_or_else(|| self.app.min(groups.len().saturating_sub(1)));
        let changed = self.groups != groups;
        if changed {
            self.revision = self.revision.wrapping_add(1);
        }
        self.groups = groups;
        changed
    }

    pub(super) fn group(&self) -> Option<&Group> {
        self.groups.get(self.app)
    }

    pub fn selected(&self) -> Option<&Open> {
        let group = self.group()?;
        group.windows.get(group.at)
    }

    pub fn point(&mut self, id: WindowId) {
        for (app, group) in self.groups.iter_mut().enumerate() {
            if let Some(at) = group.windows.iter().position(|open| open.id == id) {
                self.app = app;
                group.at = at;
                break;
            }
        }
    }

    pub fn program(&mut self, back: bool) {
        if !self.groups.is_empty() {
            self.app = step(self.app, self.groups.len(), back);
        }
    }

    pub fn window(&mut self, back: bool) {
        if let Some(group) = self.groups.get_mut(self.app) {
            group.at = step(group.at, group.windows.len(), back);
        }
    }

    pub fn number(&mut self, index: usize) -> bool {
        if let Some(group) = self.groups.get_mut(self.app)
            && index < group.windows.len()
        {
            group.at = index;
            return true;
        }
        false
    }
}
