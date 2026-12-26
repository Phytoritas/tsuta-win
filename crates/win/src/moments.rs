//! A queue of prompts. Work and undo IDs are only unique within the program that issued them.
use crate::words::{self, either};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use trellis_actions::api::{Deed as Action, Past};
use tsuta_shell::workspace::{
    downloads::Received,
    link::{Deed, DeedKind, Work, WorkState},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Id {
    Win(u64),
    Trellis(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Moment {
    Download { file: Received, folder: Option<PathBuf> },
    Work(Id),
    Reading(String),
    Deeds,
}

#[derive(Clone, Debug)]
pub struct Running {
    pub id: Id,
    pub work: Work,
    /// The latest 48 samples, in bytes per second.
    pub speeds: VecDeque<u64>,
}

impl Running {
    pub fn fraction(&self) -> Option<f32> {
        let w = &self.work;
        (w.total > 0).then(|| (w.done.min(w.total) as f64 / w.total as f64) as f32)
    }
    pub fn seconds_left(&self) -> Option<u64> {
        let w = &self.work;
        (w.total > 0 && w.bytes_per_second > 0 && w.state == WorkState::Running)
            .then(|| w.total.saturating_sub(w.done).div_ceil(w.bytes_per_second))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Moments {
    pub queue: VecDeque<Moment>,
    /// Accessible from Recent actions. These do not block or reopen over the next arrival.
    pub(crate) missed: VecDeque<Moment>,
    /// Quiet hours route arrivals to history even while the user is looking at it.
    quiet: bool,
    /// Live actions report Finished before Done. Reconnecting replays only Done.
    trellis_finished: Option<u64>,
    pub works: Vec<Running>,
    pub deeds: Vec<(Id, Deed)>,
    pub(crate) folders: HashMap<String, PathBuf>,
    /// The bar loses its ring at once, but the pane can still tell how this work ended.
    ended: Option<Running>,
    received: VecDeque<Received>,
}

fn kind(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

impl Moments {
    pub fn front(&self) -> Option<&Moment> {
        self.queue.front()
    }
    pub fn work(&self, id: Id) -> Option<&Running> {
        self.works
            .iter()
            .find(|w| w.id == id)
            .or_else(|| self.ended.as_ref().filter(|w| w.id == id && self.front() == Some(&Moment::Work(id))))
    }

    /// Put away existing offers on entering quiet hours. Keep an open Recent actions pane.
    pub(crate) fn quiet_hours(&mut self, on: bool) -> bool {
        let began = on && !self.quiet;
        self.quiet = on;
        if !began {
            return false;
        }
        let reading_history = self.front() == Some(&Moment::Deeds);
        let changed = self.defer();
        if reading_history {
            self.show(Moment::Deeds);
        }
        changed
    }

    /// History itself already survives in deeds. Never replay a hidden prompt on leaving quiet mode.
    pub(crate) fn defer(&mut self) -> bool {
        let changed = !self.queue.is_empty();
        while let Some(item) = self.queue.pop_front() {
            self.miss(item);
        }
        self.ended = None;
        changed
    }

    fn miss(&mut self, item: Moment) {
        if item != Moment::Deeds
            && !self.missed.contains(&item)
            && !self.ended.as_ref().is_some_and(|r| item == Moment::Work(r.id))
        {
            self.missed.push_front(item);
            self.missed.truncate(64);
        }
    }

    pub(crate) fn offer(&mut self, file: Received) {
        if self.received.contains(&file) {
            return;
        }
        self.received.retain(|old| old.path != file.path);
        self.received.push_front(file.clone());
        self.received.truncate(64);
        let folder = self.folders.get(&kind(&file.path)).cloned();
        self.missed.retain(|m| !matches!(m, Moment::Download{file:old,..} if old.path==file.path));
        self.queue.retain(|m| !matches!(m,Moment::Download{file:old,..} if old.path==file.path));
        self.enqueue(Moment::Download { file, folder });
    }

    /// The completed move reports its actual destination. A changed name means KeepBoth was used.
    pub(crate) fn moved(&mut self, path: &Path, result: &Path) -> bool {
        let Some(folder) = result.parent() else { return false };
        self.received.retain(|old| old.path != path);
        let ext = kind(path);
        self.folders.insert(ext.clone(), folder.to_owned());
        self.queue.retain(|m| !matches!(m,Moment::Download{file,..} if file.path==path));
        self.missed.retain(|m| !matches!(m, Moment::Download{file,..} if file.path==path));
        for m in self.queue.iter_mut().chain(&mut self.missed) {
            if let Moment::Download { file, folder: to } = m
                && kind(&file.path) == ext
            {
                *to = Some(folder.to_owned())
            }
        }
        path.file_name() != result.file_name()
    }

    pub(crate) fn enqueue(&mut self, m: Moment) {
        // Undo is the answer to a file action the user just took.
        if self.quiet && m != Moment::Deeds {
            self.miss(m);
        } else if !self.queue.contains(&m) {
            if self.queue.len() >= 64 {
                self.queue.remove(1);
            }
            self.queue.push_back(m);
        }
    }

    pub(crate) fn show(&mut self, m: Moment) {
        self.missed.retain(|known| *known != m);
        if let Some(ended) = &self.ended
            && m != Moment::Work(ended.id)
        {
            self.queue.retain(|item| *item != Moment::Work(ended.id));
            self.ended = None;
        }
        self.queue.retain(|known| *known != m);
        self.queue.push_front(m);
    }

    pub(crate) fn update(&mut self, id: Id, work: Work) {
        self.report(id, work, true);
    }

    /// The bar always follows the work. Trellis already shows it in its own foreground window.
    pub(crate) fn report(&mut self, id: Id, work: Work, offer: bool) {
        if let Id::Trellis(number) = id {
            self.trellis_finished = (work.state == WorkState::Finished).then_some(number);
        }
        if matches!(work.state, WorkState::Finished | WorkState::Failed) {
            self.missed.retain(|item| *item != Moment::Work(id));
            if let Some(index) = self.works.iter().position(|r| r.id == id) {
                let mut running = self.works.remove(index);
                if self.front() == Some(&Moment::Work(id)) {
                    running.work = work;
                    self.ended = Some(running);
                } else {
                    self.queue.retain(|m| *m != Moment::Work(id));
                }
            }
            return;
        }
        if self.ended.as_ref().is_some_and(|old| old.id == id) {
            self.ended = None;
        }
        if let Some(running) = self.works.iter_mut().find(|r| r.id == id) {
            if running.speeds.len() == 48 {
                running.speeds.pop_front();
            }
            running.speeds.push_back(work.bytes_per_second);
            running.work = work;
        } else {
            let speeds = VecDeque::from([work.bytes_per_second]);
            self.works.push(Running { id, work, speeds });
            if offer {
                self.enqueue(Moment::Work(id));
            }
        }
    }

    pub(crate) fn forget_trellis(&mut self) {
        self.trellis_finished = None;
        self.missed.retain(|m| !matches!(m, Moment::Work(Id::Trellis(_))));
        self.ended = self.ended.take().filter(|r| matches!(r.id, Id::Win(_)));
        self.queue.retain(|m| !matches!(m, Moment::Work(Id::Trellis(_))));
        self.works.retain(|r| matches!(r.id, Id::Win(_)));
        self.deeds.retain(|(id, _)| matches!(id, Id::Win(_)));
        self.close_empty_history();
    }

    pub(crate) fn close_empty_history(&mut self) {
        if self.deeds.is_empty() && self.front() != Some(&Moment::Deeds) {
            self.queue.retain(|m| *m != Moment::Deeds);
        }
    }

    pub(crate) fn trellis_deed(&mut self, deed: Deed, in_front: bool) {
        let live = self.trellis_finished.take_if(|id| *id == deed.id).is_some();
        self.done(Id::Trellis(deed.id), deed);
        if !in_front && (live || !self.quiet) {
            self.enqueue(Moment::Deeds);
        }
    }

    pub(crate) fn done(&mut self, id: Id, deed: Deed) {
        self.deeds.retain(|(other, _)| *other != id);
        self.deeds.insert(0, (id, deed));
        self.deeds.sort_by_key(|(_, d)| std::cmp::Reverse(d.when));
        self.deeds.truncate(64);
    }

    pub(crate) fn history(&mut self, past: Vec<Past>) {
        self.deeds.retain(|(id, _)| matches!(id, Id::Trellis(_)));
        for p in past.into_iter().rev() {
            let title = match p.deed {
                Action::Move => either("파일 옮김", "Moved files"),
                Action::Pack => either("ZIP으로 묶음", "Created ZIP"),
                _ => either("폴더에 모음", "Collected files"),
            };
            let text = p.into.map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
            let deed = Deed {
                id: p.id.0,
                kind: match p.deed {
                    Action::Move => Some(DeedKind::Move),
                    Action::Copy => Some(DeedKind::Copy),
                    Action::Pack => Some(DeedKind::Pack),
                    Action::Recycle => Some(DeedKind::Recycle),
                    Action::Rename | Action::RenameMany => Some(DeedKind::Rename),
                    Action::NewFolder => Some(DeedKind::NewFolder),
                    Action::Attributes | Action::Unpack | Action::DeleteForever | Action::Undo => None,
                },
                title: format!("{title} ({})", p.items),
                text,
                when: p.time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs(),
                files: p.names,
            };
            self.done(Id::Win(deed.id), deed);
        }
        self.close_empty_history();
    }
}

pub(crate) fn action_error(reason: trellis_actions::api::Reason) -> &'static str {
    use trellis_actions::api::Reason;
    match reason {
        Reason::DiskFull => words::no_space(),
        Reason::NotFound => words::missing_item(),
        _ => words::move_failed(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(crate) fn work(state: WorkState) -> Work {
        Work { id: 2, title: String::new(), text: String::new(), done: 64, total: 100, bytes_per_second: 10, state, window: 0 }
    }

    #[test]
    fn trellis_undo_depends_on_the_foreground_at_completion_and_always_stays_in_history() {
        let id = Id::Trellis(2);
        for quiet in [false, true] {
            for in_front in [false, true] {
                let mut m = Moments::default();
                m.quiet_hours(quiet);
                // Started in Trellis. The user might have switched away while it ran.
                m.report(id, work(WorkState::Running), false);
                assert_eq!(m.work(id).unwrap().fraction(), Some(0.64));
                assert!(m.front().is_none());
                m.update(id, work(WorkState::Finished));
                m.trellis_deed(
                    Deed {
                        id: 2,
                        kind: Some(DeedKind::Copy),
                        title: "Copied 1 item.".into(),
                        text: String::new(),
                        when: 1,
                        files: vec![],
                    },
                    in_front,
                );
                assert!(m.works.is_empty());
                assert_eq!(m.front(), (!in_front).then_some(&Moment::Deeds));
                assert_eq!(m.deeds[0].0, id);
            }
        }
    }

    #[test]
    fn prompts_keep_order_and_a_dismissed_work_stays_quiet() {
        let mut m = Moments::default();
        let id = Id::Win(2);
        m.update(id, work(WorkState::Running));
        m.enqueue(Moment::Reading("글".into()));
        m.update(Id::Trellis(2), work(WorkState::Running));
        m.done(Id::Win(7), Deed { id: 7, kind: None, title: "files".into(), text: String::new(), when: 1, files: Vec::new() });
        m.enqueue(Moment::Deeds);
        assert_eq!(m.queue.pop_front(), Some(Moment::Work(id)));
        m.update(id, work(WorkState::Held));
        assert_eq!(m.queue.len(), 3);
        m.forget_trellis();
        assert_eq!(m.queue.len(), 2);
        assert_eq!(m.deeds[0].0, Id::Win(7));
        m.history(vec![]);
        assert_eq!(m.queue.len(), 1);
        assert!(m.work(id).is_some());
        m.update(id, work(WorkState::Finished));
        assert!(m.works.is_empty());
        assert_eq!(m.front(), Some(&Moment::Reading("글".into())));
    }

    #[test]
    fn the_ring_is_bounded_and_ends_with_its_work() {
        let mut m = Moments::default();
        let id = Id::Win(2);
        let mut w = work(WorkState::Running);
        m.update(id, w.clone());
        let r = m.work(id).unwrap();
        assert_eq!(r.fraction(), Some(0.64));
        assert_eq!(r.seconds_left(), Some(4));
        w.total = 0;
        m.update(id, w.clone());
        assert_eq!(m.work(id).unwrap().fraction(), None);
        w.total = 10;
        m.update(id, w);
        assert_eq!(m.work(id).unwrap().fraction(), Some(1.0));
        m.update(id, work(WorkState::Failed));
        assert!(m.works.is_empty());
    }

    #[test]
    fn a_quiet_download_can_be_recalled_without_holding_up_the_next_one() {
        let mut m = Moments::default();
        let file = Received { path: "a.txt".into(), bytes: 23, from: None };
        m.offer(file.clone());
        m.enqueue(Moment::Deeds);
        m.update(Id::Trellis(2), work(WorkState::Running));
        assert!(m.defer());
        assert!(!m.defer());
        assert!(m.front().is_none());
        assert_eq!(m.missed.len(), 2);
        m.offer(Received { path: "b.txt".into(), ..file });
        assert!(matches!(m.front(),Some(Moment::Download{file,..}) if file.path==Path::new("b.txt")));
        m.update(Id::Trellis(2), work(WorkState::Finished));
        assert_eq!(m.missed.len(), 1);
        m.show(m.missed[0].clone());
        assert!(m.missed.is_empty());
        assert!(matches!(m.front(),Some(Moment::Download{file,..}) if file.path==Path::new("a.txt")));
    }

    #[test]
    fn a_received_file_is_offered_once_and_a_rename_still_teaches_its_folder() {
        let mut m = Moments::default();
        let file = Received { path: "notes.txt".into(), bytes: 25, from: None };
        m.offer(file.clone());
        m.queue.pop_front();
        m.offer(file.clone());
        assert!(m.queue.is_empty());
        m.offer(Received { bytes: 38, ..file.clone() });
        assert!(m.moved(&file.path, Path::new("desk/notes (2).txt")));
        assert!(m.queue.is_empty());
        m.offer(file);
        assert!(matches!(m.front(),Some(Moment::Download{folder:Some(folder),..}) if folder==Path::new("desk")));
    }

    #[test]
    fn only_completed_moves_teach_the_next_download() {
        let mut m = Moments::default();
        let file = Received { path: "A.JPG".into(), bytes: 500, from: None };
        m.offer(file.clone());
        assert!(matches!(m.front(), Some(Moment::Download { folder: None, .. })));
        assert!(!m.moved(&file.path, Path::new("photos/A.JPG")));
        m.offer(Received { path: "B.jpg".into(), ..file });
        assert!(matches!(m.front(),Some(Moment::Download{folder:Some(folder),..}) if folder==Path::new("photos")));
    }
}
