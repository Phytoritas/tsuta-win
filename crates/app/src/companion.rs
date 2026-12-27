//! Messages that depend only on the state of a Trellis window.
use crate::app::{App, Asked};
use crate::model::{Pane, Reveal, Tab};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant, UNIX_EPOCH};
use trellis_actions::api::{ActionId, ActionKind, ActionState, ActionStatus, Deed as Action, Past};
use trellis_words::words;
use tsuta_shell::workspace::link::{Deed, DeedKind, FromTrellis, TrellisTab, Work, WorkState};

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Place {
    computer: bool,
    root: PathBuf,
    folder: PathBuf,
    drive: bool,
    selected: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Rest {
    upper: Place,
    lower: Option<Place>,
    active: usize,
}

impl Place {
    fn of(pane: &Pane) -> Self {
        let selected = pane
            .column()
            .map(|column| {
                if let Some(reveal) = &column.reveal {
                    reveal.names.iter().map(|name| column.path.join(name)).collect()
                } else {
                    column.chosen_paths()
                }
            })
            .unwrap_or_default();
        Self {
            computer: pane.computer.is_some(),
            root: pane.root().map(Path::to_owned).unwrap_or_default(),
            folder: pane.folder().map(Path::to_owned).unwrap_or_default(),
            drive: pane.from_drive,
            selected,
        }
    }

    fn open(self, app: &App, pane: &mut Pane) {
        if self.computer {
            pane.show_computer(&app.engine.files, None);
            return;
        }
        let root = if self.root.is_absolute() && self.folder.starts_with(&self.root) { &self.root } else { &self.folder };
        pane.from_drive = self.drive;
        pane.show(&app.engine.files, app.settings.view(), root, &self.folder, app.now);
        pane.at_end = true;
        if let Some(parent) = self.selected.first().and_then(|path| path.parent())
            && let Some(index) = pane.columns.iter().position(|column| column.path == parent)
        {
            let names = self
                .selected
                .iter()
                .filter(|path| path.parent() == Some(parent))
                .filter_map(|path| path.file_name().map(ToOwned::to_owned))
                .collect();
            pane.focus = index;
            pane.columns[index].reveal = Some(Reveal { names, since: pane.focus_now(), ..Reveal::default() });
        }
    }
}

pub fn snapshot(tab: &Tab) -> TrellisTab {
    let mut rest =
        Rest { upper: Place::of(&tab.panes[0]), lower: tab.split.then(|| Place::of(&tab.panes[1])), active: tab.active };
    let active = if tab.active == 1 { rest.lower.as_mut().unwrap_or(&mut rest.upper) } else { &mut rest.upper };
    let folder = std::mem::take(&mut active.folder);
    let selected = std::mem::take(&mut active.selected);
    TrellisTab { folder, selected, rest: serde_json::to_value(rest).unwrap_or_default() }
}

pub fn restore(app: &mut App, tabs: Vec<TrellisTab>, active: usize) {
    let mut shown = Vec::new();
    for tab in tabs {
        let mut rest: Rest = serde_json::from_value(tab.rest).unwrap_or_default();
        let place = if rest.active == 1 { rest.lower.as_mut().unwrap_or(&mut rest.upper) } else { &mut rest.upper };
        if !place.computer && !tab.folder.is_absolute() {
            continue;
        }
        place.folder = tab.folder;
        place.selected = tab.selected;
        if !rest.upper.computer && !rest.upper.folder.is_absolute() {
            continue;
        }
        let mut open = Tab::default();
        rest.upper.open(app, &mut open.panes[0]);
        if let Some(lower) = rest.lower.filter(|lower| lower.computer || lower.folder.is_absolute()) {
            lower.open(app, &mut open.panes[1]);
            open.split = true;
            open.active = rest.active.min(1);
        }
        shown.push(open);
    }
    if shown.is_empty() {
        return;
    }
    app.leave_view();
    app.close_find();
    for mut tab in std::mem::replace(&mut app.tabs, shown) {
        for pane in &mut tab.panes {
            pane.close(&app.engine.files);
        }
    }
    app.tab = active.min(app.tabs.len() - 1);
    app.tabs_changed();
    app.choice_changed(false);
    app.dirty = true;
}

impl App {
    pub(crate) fn show_files(&mut self, paths: Vec<PathBuf>) {
        if let [only] = paths.as_slice()
            && let Some(place) = only.to_str()
        {
            self.open_outside(place);
            return;
        }
        self.select_files(paths);
    }

    pub(crate) fn select_files(&mut self, paths: Vec<PathBuf>) {
        let mut folders: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
        for path in paths {
            let Some(parent) = path.parent().filter(|p| p.is_absolute()) else { continue };
            if let Some((_, list)) = folders.iter_mut().find(|(folder, _)| folder == parent) {
                list.push(path);
            } else {
                folders.push((parent.to_owned(), vec![path]));
            }
        }
        for (folder, items) in folders.into_iter().rev() {
            let root = self.root_for(&folder, self.tab().active);
            self.add_tab(&root, &folder);
            self.reveal_in(0, &items, false);
        }
    }

    pub(crate) fn win_undo(&mut self, id: ActionId, kind: ActionKind) {
        let Ok(back) = self.engine.actions.undo_record(id) else {
            self.win.say(FromTrellis::Undone { deed: id.0, worked: false });
            return;
        };
        self.started(back, Asked { since: self.focus_of_panes(), undoes: Some(kind), ..Asked::default() });
    }

    pub(crate) fn gather(&mut self, paths: Vec<PathBuf>) {
        if !self.win.connected() {
            self.say(words().win_absent, None, false);
        } else if !paths.is_empty() {
            self.win.say(FromTrellis::Gather { paths });
        }
    }
}

/// What has already reached Win from this window in the present connection.
#[derive(Default)]
pub struct Reports {
    pub sender: Option<Sender<FromTrellis>>,
    pub window: i64,
    deeds: Vec<ActionId>,
    running: Vec<(ActionId, WorkState, Instant)>,
}

impl Reports {
    pub fn connected(&self) -> bool {
        self.sender.is_some()
    }

    pub fn say(&self, message: FromTrellis) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(message);
        }
    }

    pub fn forget(&mut self) {
        for id in self.deeds.drain(..) {
            if let Some(tx) = &self.sender {
                let _ = tx.send(FromTrellis::Undone { deed: id.0, worked: false });
            }
        }
    }

    pub fn history(&mut self, history: Vec<Past>, result: Option<(ActionId, bool)>) {
        let undone = result.map(|(id, _)| id);
        let ids: Vec<_> = history.iter().map(|p| p.id).collect();
        for old in &self.deeds {
            if !ids.contains(old) {
                self.say(FromTrellis::Undone { deed: old.0, worked: result == Some((*old, true)) });
            }
        }
        if let Some(id) = undone
            && ids.contains(&id)
        {
            self.say(FromTrellis::Undone { deed: id.0, worked: false });
        }
        for past in history.into_iter().rev() {
            if !self.deeds.contains(&past.id) || Some(past.id) == undone {
                self.say(FromTrellis::Done(deed(past)));
            }
        }
        self.deeds = ids;
    }

    pub fn status(&mut self, status: &ActionStatus, now: Instant) {
        if !self.connected() {
            return;
        }
        let state = match status.state {
            ActionState::Paused | ActionState::Asking(_) => WorkState::Held,
            ActionState::Finished if status.failures.is_empty() => WorkState::Finished,
            ActionState::Cancelled | ActionState::Finished => WorkState::Failed,
            _ => WorkState::Running,
        };
        let id = status.id;
        if matches!(state, WorkState::Finished | WorkState::Failed) {
            self.running.retain(|(work, ..)| *work != id);
        } else if let Some((_, before, when)) = self.running.iter_mut().find(|(work, ..)| *work == id) {
            if state == *before && now.duration_since(*when) < Duration::from_millis(180) {
                return;
            }
            *before = state;
            *when = now;
        } else {
            self.running.push((id, state, now));
        }
        let title = status
            .current
            .as_deref()
            .and_then(Path::file_name)
            .map_or_else(|| (words().items)(status.items_total), |n| n.to_string_lossy().into_owned());
        let label = match status.kind {
            ActionKind::Copy => words().copying,
            ActionKind::Move => words().moving,
            ActionKind::Attributes => words().changing_attributes,
            ActionKind::Recycle => words().recycling,
            ActionKind::DeleteForever => words().deleting,
            ActionKind::Undo => words().undoing,
            ActionKind::Rename => words().renaming,
            ActionKind::NewFolder => words().creating,
        };
        let text = match status.into.as_deref().and_then(Path::file_name) {
            Some(folder) => format!("{}  ·  {label}", folder.to_string_lossy()),
            None => label.into(),
        };
        let (done, total) = if status.bytes_total > 0 {
            (status.bytes_done, status.bytes_total)
        } else {
            (status.items_done, status.items_total)
        };
        self.say(FromTrellis::Work(Work {
            id: id.0,
            title,
            text,
            done,
            total,
            bytes_per_second: if state == WorkState::Running { status.bytes_per_second } else { 0 },
            state,
            window: self.window,
        }));
    }
}

fn deed(past: Past) -> Deed {
    let n = past.items;
    // Pack and Copy share ActionKind::Copy, but have different signs in Recent actions.
    let kind = match past.deed {
        Action::Copy => Some(DeedKind::Copy),
        Action::Move => Some(DeedKind::Move),
        Action::Rename | Action::RenameMany => Some(DeedKind::Rename),
        Action::Recycle => Some(DeedKind::Recycle),
        Action::Pack => Some(DeedKind::Pack),
        Action::NewFolder => Some(DeedKind::NewFolder),
        Action::Attributes | Action::Unpack | Action::DeleteForever | Action::Undo => None,
    };
    let title = match past.kind {
        ActionKind::Copy => (words().copied)(n),
        ActionKind::Move => (words().moved)(n),
        ActionKind::Recycle => (words().recycled)(n),
        ActionKind::Rename => (words().renamed_many)(n),
        ActionKind::Attributes => words().attributes_changed.into(),
        _ => words().new_folder.into(),
    };
    let text =
        past.into.as_ref().or_else(|| past.names.first()).map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
    Deed {
        id: past.id.0,
        kind,
        title,
        text,
        when: past.time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
        files: past.names,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn progress_throttles_only_repeated_states_and_preserves_byte_rates() {
        let (tx, rx) = channel();
        let mut reports = Reports { sender: Some(tx), window: 77, ..Reports::default() };
        let mut status = ActionStatus {
            id: ActionId(33),
            undoes: None,
            kind: ActionKind::Move,
            state: ActionState::Running,
            items_done: 1,
            items_total: 10,
            bytes_done: 8096,
            bytes_total: 16192,
            bytes_per_second: 4194304,
            remaining: None,
            current: Some("first.mp4".into()),
            into: Some("video".into()),
            results: vec![],
            arrivals: vec![],
            stayed: vec![],
            removed: vec![],
            failures: vec![],
        };
        let now = Instant::now();
        reports.status(&status, now);
        reports.status(&status, now);
        status.state = ActionState::Paused;
        reports.status(&status, now);
        status.state = ActionState::Running;
        reports.status(&status, now);
        status.state = ActionState::Finished;
        reports.status(&status, now);
        let got: Vec<_> = rx
            .try_iter()
            .map(|message| {
                let FromTrellis::Work(work) = message else { panic!("expected a work") };
                assert_eq!((work.id, work.window, work.done, work.total), (33, 77, 8096, 16192));
                (work.state, work.bytes_per_second)
            })
            .collect();
        assert_eq!(
            got,
            [(WorkState::Running, 4194304), (WorkState::Held, 0), (WorkState::Running, 4194304), (WorkState::Finished, 0)]
        );
    }

    #[test]
    fn a_partly_undone_deed_stays_available() {
        let (tx, rx) = channel();
        let mut reports = Reports { sender: Some(tx), ..Reports::default() };
        let mut action = Past {
            id: ActionId(41),
            kind: ActionKind::Rename,
            deed: trellis_actions::api::Deed::RenameMany,
            time: UNIX_EPOCH + Duration::from_secs(1234),
            items: 3,
            names: vec!["first.txt".into()],
            from: None,
            into: None,
            partly: false,
        };
        reports.history(vec![action.clone()], None);
        reports.history(vec![action.clone()], None);
        assert!(matches!(rx.try_recv(), Ok(FromTrellis::Done(Deed { id: 41, kind: Some(DeedKind::Rename), when: 1234, .. }))));
        assert!(rx.try_recv().is_err());
        action.partly = true;
        reports.history(vec![action], Some((ActionId(41), false)));
        assert_eq!(rx.try_recv().unwrap(), FromTrellis::Undone { deed: 41, worked: false });
        assert!(matches!(rx.try_recv(), Ok(FromTrellis::Done(_))));
        reports.history(vec![], Some((ActionId(41), true)));
        assert_eq!(rx.try_recv().unwrap(), FromTrellis::Undone { deed: 41, worked: true });
    }
}
