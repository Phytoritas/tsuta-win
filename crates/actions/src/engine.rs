use crate::{
    api::*,
    journal::Journal,
    native::{self, fail},
    operations,
    recycle::{self, Task},
    rename, shell,
    undo::{Facts, History, Record, Step},
};
use std::{
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use trellis_words::words;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
struct Input {
    paused: bool,
    cancelled: bool,
    asking: bool,
    answer: Option<Answer>,
}
#[derive(Default)]
struct Control {
    input: Mutex<Input>,
    changed: Condvar,
}
struct Active {
    control: Arc<Control>,
    deed: Deed,
}
struct Shared {
    shell: Arc<recycle::Shell>,
    journal: Option<Arc<Journal>>,
    sink: Box<dyn Fn(ActionEvent) + Send + Sync>,
    make_way: Box<dyn Fn(&Path) + Send + Sync>,
    active: Mutex<HashMap<ActionId, Active>>,
    history: Mutex<History>,
}
impl Shared {
    fn emit(&self, event: ActionEvent) -> bool {
        catch_unwind(AssertUnwindSafe(|| (self.sink)(event))).is_ok()
    }
}
/// Cheap, thread-safe handle. An action owns its worker and its own wait queue.
#[derive(Clone)]
pub struct Actions {
    shared: Arc<Shared>,
    _shutdown: Arc<recycle::Shutdown>,
}
static NEXT: AtomicU64 = AtomicU64::new(1);
impl Actions {
    /// make_way is called on engine threads right before an existing item is renamed, moved, replaced or deleted.
    /// It returns when this process no longer holds handles at or below the path.
    /// When supplied, journal records unpublished files of 8 MiB or more for restart recovery.
    pub fn start(
        sink: impl Fn(ActionEvent) + Send + Sync + 'static,
        make_way: impl Fn(&Path) + Send + Sync + 'static,
        journal: Option<PathBuf>,
    ) -> Actions {
        let shell = Arc::new(recycle::Shell::default());
        let journal = journal.map(Journal::start);
        Actions {
            _shutdown: Arc::new(recycle::Shutdown {
                shell: shell.clone(),
                journal: journal.clone(),
            }),
            shared: Arc::new(Shared {
                shell,
                journal,
                sink: Box::new(sink),
                make_way: Box::new(make_way),
                active: Mutex::default(),
                history: Mutex::default(),
            }),
        }
    }
    #[cfg(test)]
    pub(crate) fn move_job(&self) -> Job {
        let id = ActionId(NEXT.fetch_add(1, Ordering::Relaxed));
        let control = Arc::new(Control::default());
        self.enter(id, control.clone(), Deed::Move);
        Job::new(self.shared.clone(), id, ActionKind::Move, control)
    }
    /// Runs on this thread and is cancelled when so many items are done.
    #[cfg(test)]
    pub(crate) fn run_until(&self, request: Request, items: u64) -> ActionId {
        let (kind, deed) = match &request {
            Request::RenameMany { .. } => (ActionKind::Rename, Deed::RenameMany),
            Request::Pack { .. } => (ActionKind::Copy, Deed::Pack),
            _ => (ActionKind::Copy, Deed::Unpack),
        };
        let id = ActionId(NEXT.fetch_add(1, Ordering::Relaxed));
        let mut job = Job::new(self.shared.clone(), id, kind, Arc::default());
        job.deed = deed;
        job.cancel_after = Some(items);
        operations::execute(&mut job, request);
        job.finish(false);
        id
    }
    fn enter(&self, id: ActionId, control: Arc<Control>, deed: Deed) {
        lock(&self.shared.active).insert(id, Active { control, deed });
    }
    pub fn run(&self, request: Request) -> ActionId {
        self.launch(Some(request))
    }
    #[cfg(test)]
    pub(crate) fn undo_latest(&self) -> Option<ActionId> {
        let (id, _) = lock(&self.shared.history).available()?;
        self.undo(id)
    }
    /// Reserve only the newest record, and only if it still belongs to this action.
    pub fn undo(&self, id: ActionId) -> Option<ActionId> {
        if !lock(&self.shared.history).reserve(id) {
            return None;
        }
        Some(self.launch(None))
    }
    /// Undoes one action and leaves the newer ones as they are. When a newer one touched the same entries,
    /// or folders around or inside them, nothing happens and the answer names it.
    pub fn undo_record(&self, id: ActionId) -> Result<ActionId, Hindrance> {
        lock(&self.shared.history).reserve_alone(id)?;
        Ok(self.launch(None))
    }
    /// What can still be undone, the newest first. [`ActionEvent::UndoAvailable`] says when to ask again.
    pub fn history(&self) -> Vec<Past> {
        lock(&self.shared.history).list()
    }
    /// What a running action does, or what one of the history did.
    pub fn deed(&self, id: ActionId) -> Option<Deed> {
        let running = lock(&self.shared.active).get(&id).map(|a| a.deed);
        running.or_else(|| lock(&self.shared.history).deed(id))
    }
    fn launch(&self, request: Option<Request>) -> ActionId {
        let id = ActionId(NEXT.fetch_add(1, Ordering::Relaxed));
        let control = Arc::new(Control::default());
        let (kind, deed) = match &request {
            Some(Request::Copy { .. }) => (ActionKind::Copy, Deed::Copy),
            Some(Request::Attributes { .. }) => (ActionKind::Attributes, Deed::Attributes),
            Some(Request::Move { .. }) => (ActionKind::Move, Deed::Move),
            Some(Request::Rename { .. }) => (ActionKind::Rename, Deed::Rename),
            Some(Request::RenameMany { .. }) => (ActionKind::Rename, Deed::RenameMany),
            Some(Request::NewFolder { .. }) => (ActionKind::NewFolder, Deed::NewFolder),
            Some(Request::DeleteForever { .. }) => (ActionKind::DeleteForever, Deed::DeleteForever),
            Some(Request::Recycle { .. }) => (ActionKind::Recycle, Deed::Recycle),
            Some(Request::Pack { .. }) => (ActionKind::Copy, Deed::Pack),
            Some(Request::Unpack { .. }) => (ActionKind::Copy, Deed::Unpack),
            None => (ActionKind::Undo, Deed::Undo),
        };
        self.enter(id, control.clone(), deed);
        let shared = self.shared.clone();
        if thread::Builder::new()
            .name(format!("trellis-action-{}", id.0))
            .spawn(move || {
                let mut job = Job::new(shared, id, kind, control);
                job.deed = deed;
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    job.publish();
                    match request {
                        Some(request) => operations::execute(&mut job, request),
                        None => job.undo(),
                    }
                }));
                job.finish(outcome.is_err());
            })
            .is_err()
        {
            let mut job = Job::new(self.shared.clone(), id, kind, Arc::default());
            job.finish(true);
        }
        id
    }
    fn signal(&self, id: ActionId, f: impl FnOnce(&mut Input)) {
        let control = lock(&self.shared.active)
            .get(&id)
            .map(|a| a.control.clone());
        if let Some(control) = control {
            f(&mut lock(&control.input));
            control.changed.notify_one();
        }
    }
    pub fn pause(&self, id: ActionId) {
        self.signal(id, |state| state.paused = true)
    }
    pub fn resume(&self, id: ActionId) {
        self.signal(id, |state| state.paused = false)
    }
    pub fn cancel(&self, id: ActionId) {
        self.signal(id, |state| state.cancelled = true)
    }
    pub fn answer(&self, id: ActionId, answer: Answer) {
        self.signal(id, |state| {
            if state.asking && state.answer.is_none() {
                state.answer = Some(answer)
            }
        })
    }
    pub fn open(&self, path: &Path) {
        self.launch_shell(vec![path.to_owned()], false)
    }
    pub fn show_properties(&self, paths: Vec<PathBuf>) {
        self.launch_shell(paths, true)
    }
    fn launch_shell(&self, paths: Vec<PathBuf>, properties: bool) {
        let Some(path) = paths.first().cloned() else {
            return;
        };
        let shared = self.shared.clone();
        let error = ActionEvent::OpenFailed {
            path,
            message: if properties {
                words().properties_failed
            } else {
                words().open_failed
            }
            .into(),
        };
        let guard = if properties {
            None
        } else {
            let Some(open) = recycle::External::begin() else {
                return;
            };
            let Some(worker) = self.shared.shell.track() else {
                return;
            };
            Some((open, worker))
        };
        let report = error.clone();
        if thread::Builder::new()
            .name("trellis-shell".to_owned())
            .spawn(move || {
                let result = catch_unwind(|| shell::open(&paths, properties));
                drop(guard);
                if !matches!(result, Ok(Ok(()))) {
                    shared.emit(report);
                }
            })
            .is_err()
        {
            self.shared.emit(error);
        }
    }
}

pub(crate) struct Job {
    shared: Arc<Shared>,
    control: Arc<Control>,
    pub status: ActionStatus,
    arrivals: Vec<Arrival>,
    pub stayed: Vec<PathBuf>,
    removed: Vec<PathBuf>,
    pub steps: Vec<Step>,
    /// Entries this action ended for good, so that older actions on them are not undone.
    pub gone: Vec<PathBuf>,
    /// How many entries the action was about, where the results do not tell.
    pub about: Option<u64>,
    /// Where they came from, where the arrivals do not tell.
    pub from: Option<PathBuf>,
    deed: Deed,
    /// The action being undone, while its steps are in `steps`.
    undoing: Option<Record>,
    pub cancelled: bool,
    #[cfg(test)]
    pub cancel_after: Option<u64>,
    choice: Option<Choice>,
    last: Instant,
    sample: (Instant, u64),
}
impl Job {
    fn new(shared: Arc<Shared>, id: ActionId, kind: ActionKind, control: Arc<Control>) -> Self {
        let status = ActionStatus {
            id,
            undoes: if kind == ActionKind::Undo {
                lock(&shared.history).reserved_id()
            } else {
                None
            },
            kind,
            state: ActionState::Preparing,
            items_done: 0,
            items_total: 0,
            bytes_done: 0,
            bytes_total: 0,
            bytes_per_second: 0,
            remaining: None,
            current: None,
            into: None,
            results: Vec::new(),
            arrivals: Vec::new(),
            stayed: Vec::new(),
            removed: Vec::new(),
            failures: Vec::new(),
        };
        Self {
            shared,
            control,
            status,
            steps: Vec::new(),
            gone: Vec::new(),
            about: None,
            from: None,
            deed: match kind {
                ActionKind::Copy => Deed::Copy,
                ActionKind::Attributes => Deed::Attributes,
                ActionKind::Move => Deed::Move,
                ActionKind::Recycle => Deed::Recycle,
                ActionKind::DeleteForever => Deed::DeleteForever,
                ActionKind::Rename => Deed::Rename,
                ActionKind::NewFolder => Deed::NewFolder,
                ActionKind::Undo => Deed::Undo,
            },
            undoing: None,
            arrivals: Vec::new(),
            stayed: Vec::new(),
            removed: Vec::new(),
            cancelled: false,
            #[cfg(test)]
            cancel_after: None,
            choice: None,
            last: Instant::now(),
            sample: (Instant::now(), 0),
        }
    }
    pub fn shell_batch(&mut self, tasks: &[Task]) -> Option<Vec<recycle::Outcome>> {
        let results = self
            .shared
            .shell
            .clone()
            .run(tasks, || self.checkpoint().is_ok());
        self.cancelled |= results.is_none();
        results
    }
    pub fn guard_replacement(&mut self, path: &Path) -> native::Result<recycle::Worker> {
        self.shared.shell.track().ok_or_else(|| {
            self.cancelled = true;
            fail(path, Reason::Other, 1223)
        })
    }
    pub fn journal(&self) -> Option<Arc<Journal>> {
        self.shared.journal.clone()
    }
    pub fn make_way(&self, path: &Path) {
        (self.shared.make_way)(path)
    }
    pub fn arrived(&mut self, from: &Path, to: &Path) {
        self.arrivals.push(Arrival {
            from: from.to_owned(),
            to: to.to_owned(),
            whole: true,
        });
    }
    pub fn arrive(&mut self, arrivals: Vec<Arrival>) {
        self.arrivals = arrivals;
    }
    /// Older actions learn the versions of entries that returned unchanged.
    pub fn refresh(&self, versions: &crate::undo::Versions) {
        lock(&self.shared.history).refresh(versions);
    }
    fn publish(&mut self) {
        self.last = Instant::now();
        let mut status = self.status.clone();
        if matches!(status.state, ActionState::Finished | ActionState::Cancelled) {
            status.arrivals = std::mem::take(&mut self.arrivals);
            status.stayed = std::mem::take(&mut self.stayed);
            status.removed = std::mem::take(&mut self.removed);
        }
        if !self.shared.emit(ActionEvent::Status(status)) {
            // A panicking screen cannot answer a conflict or resume a pause.
            lock(&self.control.input).cancelled = true;
            self.control.changed.notify_one();
        }
    }
    fn progress(&mut self) {
        if self.last.elapsed() < Duration::from_millis(50) {
            return;
        }
        let s = &mut self.status;
        let elapsed = self.sample.0.elapsed().as_secs_f64();
        if elapsed >= 0.2 {
            let rate = (s.bytes_done.saturating_sub(self.sample.1) as f64 / elapsed) as u64;
            s.bytes_per_second = if s.bytes_per_second == 0 {
                rate
            } else {
                ((s.bytes_per_second as u128 * 3 + rate as u128) / 4) as u64
            };
            s.remaining = (s.bytes_per_second > 0).then(|| {
                Duration::from_secs(s.bytes_total.saturating_sub(s.bytes_done) / s.bytes_per_second)
            });
            self.sample = (Instant::now(), s.bytes_done);
        }
        self.publish()
    }
    pub fn checkpoint(&mut self) -> native::Result<()> {
        let control = self.control.clone();
        let mut state = lock(&control.input);
        #[cfg(test)]
        if self
            .cancel_after
            .is_some_and(|n| self.status.items_done >= n)
        {
            state.cancelled = true;
        }
        if state.paused && !state.cancelled {
            drop(state);
            let previous = std::mem::replace(&mut self.status.state, ActionState::Paused);
            self.publish();
            state = control
                .changed
                .wait_while(lock(&control.input), |s| s.paused && !s.cancelled)
                .unwrap_or_else(|e| e.into_inner());
            self.status.state = previous;
            self.sample = (Instant::now(), self.status.bytes_done);
        }
        self.cancelled = state.cancelled;
        drop(state);
        if self.cancelled {
            return Err(fail(Path::new(""), Reason::Other, 1223));
        }
        self.progress();
        Ok(())
    }
    pub fn ask(&mut self, conflict: Conflict) -> native::Result<Choice> {
        if let Some(choice) = self.choice {
            return Ok(choice);
        }
        let control = self.control.clone();
        lock(&control.input).asking = true;
        self.status.state = ActionState::Asking(conflict);
        self.publish();
        let mut state = control
            .changed
            .wait_while(lock(&control.input), |s| s.answer.is_none() && !s.cancelled)
            .unwrap_or_else(|e| e.into_inner());
        state.asking = false;
        let answer = state.answer.take();
        drop(state);
        self.status.state = ActionState::Running;
        self.checkpoint()?;
        let answer = answer.expect("answer or cancellation");
        if answer.for_all {
            self.choice = Some(answer.choice)
        }
        Ok(answer.choice)
    }
    pub fn error(&mut self, e: Failure) {
        if !self.cancelled {
            self.status.failures.push(e)
        }
    }
    fn undo_batch(
        &mut self,
        copy: bool,
        roots: &std::collections::HashSet<PathBuf>,
        released: &mut std::collections::HashSet<PathBuf>,
        versions: &mut crate::undo::Versions,
    ) -> bool {
        let mut tasks = Vec::new();
        for index in (0..self.steps.len()).rev().take(recycle::CHUNK) {
            let task = match &self.steps[index] {
                Step::Copy(path, stamp) if copy => Task::UndoCopy(path.clone(), *stamp),
                Step::Restore(path, ticket) if !copy => Task::Restore(path.clone(), ticket.clone()),
                _ => break,
            };
            self.status.current = Some(task.path().to_owned());
            if copy
                && let Some(root) = task
                    .path()
                    .ancestors()
                    .filter(|p| roots.contains(*p))
                    .last()
                && released.insert(root.to_owned())
            {
                self.make_way(root);
            }
            if self.checkpoint().is_err() {
                return false;
            }
            tasks.push(task);
        }
        let Some(results) = self.shell_batch(&tasks) else {
            return false;
        };
        let steps = self.steps.split_off(self.steps.len() - tasks.len());
        let mut failed = Vec::new();
        for ((step, result), task) in steps.into_iter().rev().zip(results).zip(tasks) {
            match result {
                Ok(outcome) => {
                    if let Step::Copy(path, _) = step {
                        self.removed.push(path);
                    } else {
                        self.status.results.push(task.path().to_owned());
                    }
                    if let recycle::Completed::Restored(Some(version)) = &outcome {
                        versions.insert(task.path().to_owned(), *version);
                    }
                    #[cfg(test)]
                    if let recycle::Completed::Recycled(ticket) = &outcome {
                        crate::tests::observe_undo(task.path(), ticket);
                    }
                    self.status.items_done += 1;
                }
                Err(e) => {
                    self.error(e);
                    failed.push(step);
                }
            }
        }
        let complete = failed.is_empty();
        self.steps.extend(failed.into_iter().rev());
        if !copy && !versions.is_empty() {
            crate::undo::refresh_steps(&mut self.steps, versions);
        }
        complete
    }
    fn undo(&mut self) {
        let Some(mut record) = lock(&self.shared.history).take_reserved() else {
            return;
        };
        let many = record.facts.deed == Deed::RenameMany;
        let steps = std::mem::take(&mut record.steps);
        self.undoing = Some(record);
        self.status.items_total = steps.len() as u64;
        self.status.state = ActionState::Running;
        let roots = steps
            .iter()
            .filter(|step| step.mutates_existing())
            .map(|step| step.path().to_owned())
            .collect::<std::collections::HashSet<_>>();
        let mut released = std::collections::HashSet::new();
        self.steps = steps;
        let mut versions = HashMap::new();
        while let Some(step) = self.steps.last() {
            self.status.current = Some(step.path().to_owned());
            if self.checkpoint().is_err() {
                break;
            }
            let step = self.steps.last().unwrap();
            if matches!(step, Step::Copy(..) | Step::Restore(..)) {
                if !self.undo_batch(
                    matches!(step, Step::Copy(..)),
                    &roots,
                    &mut released,
                    &mut versions,
                ) {
                    break;
                }
                continue;
            }
            if step.mutates_existing()
                && let Some(root) = step
                    .path()
                    .ancestors()
                    .filter(|path| roots.contains(*path))
                    .last()
                && released.insert(root.to_owned())
            {
                self.make_way(root);
                if self.checkpoint().is_err() {
                    break;
                }
            }
            let step = self.steps.last().unwrap();
            match step.apply(self.journal(), &mut versions) {
                Ok(result) => {
                    if let Some(arrival) = step.arrival() {
                        self.arrivals.push(arrival);
                    } else if let Step::Empty(path, _) | Step::Copy(path, _) = step {
                        self.removed.push(path.clone());
                    }
                    if let Some(path) = result {
                        self.status.results.push(path)
                    }
                    self.steps.pop();
                    self.status.items_done += 1;
                }
                Err(e) => {
                    self.error(e);
                    break;
                }
            }
        }
        self.refresh(&versions);
        if many {
            // Exchanged names passed through a temporary one that nobody saw.
            self.arrivals = rename::settle(std::mem::take(&mut self.arrivals));
            self.status.results = self.arrivals.iter().map(|a| a.to.clone()).collect();
        }
    }
    fn facts(&mut self) -> Facts {
        let mut facts = Facts::new(self.deed, &self.steps, &self.gone);
        let recycled = self.steps.iter().filter_map(|step| match step {
            Step::Restore(path, _) if self.deed == Deed::Recycle => Some(path),
            _ => None,
        });
        let all = || self.status.results.iter().chain(recycled.clone());
        facts.items = self.about.unwrap_or_else(|| all().count() as u64);
        facts.names = all().take(3).cloned().collect();
        facts.into = self.status.into.clone();
        let first = self.arrivals.first().map(|a| &a.from);
        facts.from = self.from.take().or_else(|| {
            let first = first.or_else(|| recycled.clone().next())?;
            first.parent().map(Path::to_owned)
        });
        facts
    }
    fn finish(&mut self, panicked: bool) {
        if panicked {
            let path = self.status.current.clone().unwrap_or_default();
            self.status.failures.push(fail(&path, Reason::Other, 0))
        }
        let undo = self.status.kind == ActionKind::Undo;
        let lasting = !undo && !(self.steps.is_empty() && self.gone.is_empty());
        let facts = lasting.then(|| self.facts());
        let available = {
            let mut history = lock(&self.shared.history);
            if undo {
                history.release()
            }
            let steps = std::mem::take(&mut self.steps);
            if let Some(facts) = facts {
                history.push(self.status.id, self.status.kind, steps, facts);
            } else if let Some(mut record) = self.undoing.take()
                && !steps.is_empty()
            {
                record.steps = steps;
                record.facts.partly = true;
                history.put_back(record);
            }
            history.available()
        };
        lock(&self.shared.active).remove(&self.status.id);
        self.shared.emit(ActionEvent::UndoAvailable(available));
        self.status.state = if self.cancelled {
            ActionState::Cancelled
        } else {
            ActionState::Finished
        };
        self.status.remaining = None;
        self.publish();
    }
}

#[test]
fn cancelled_tree_reports_the_unpublished_files_in_each_transfer_path() {
    use crate::tests::Temp;
    use std::{fs, sync::mpsc};
    // Single-file visits, a partial move batch, and a copy batch where files already in work are completed.
    for (kind, count, done) in [
        (ActionKind::Copy, 5, 3),
        (ActionKind::Move, 18, 7),
        (ActionKind::Copy, 62, 49),
    ] {
        let tmp = Temp::new();
        let src = tmp.0.join("source");
        let into = tmp.0.join("into");
        fs::create_dir(&src).unwrap();
        fs::create_dir(&into).unwrap();
        let files = (0..count)
            .map(|i| {
                let path = src.join(format!("{i}.txt"));
                fs::write(&path, b"source").unwrap();
                path
            })
            .collect::<Vec<_>>();
        let (tx, rx) = mpsc::channel();
        let engine = Actions::start(
            move |event| {
                if let ActionEvent::Status(status) = event
                    && status.state == ActionState::Cancelled
                {
                    tx.send(status).unwrap();
                }
            },
            |_| {},
            None,
        );
        let mut job = Job::new(engine.shared.clone(), ActionId(1), kind, Arc::default());
        job.cancel_after = Some(done);
        let sources = vec![src.clone()];
        let target = into.join("source");
        let request = if kind == ActionKind::Move {
            native::CROSS_VOLUME.set(true);
            Request::Move { sources, into }
        } else {
            Request::Copy { sources, into }
        };
        operations::execute(&mut job, request);
        native::CROSS_VOLUME.set(false);
        job.finish(false);
        let result = rx.try_recv().unwrap();
        if count == 62 {
            assert!((done..done + 2 * crate::transfer::LANES as u64).contains(&result.items_done));
        } else {
            assert_eq!(result.items_done, done);
        }
        assert!(result.failures.is_empty());
        assert_eq!(
            result.arrivals,
            [Arrival {
                from: src,
                to: target.clone(),
                whole: true
            }]
        );
        assert_eq!(
            result.stayed.len(),
            files.len() + 1 - result.items_done as usize
        );
        for file in files {
            let stayed = result.stayed.contains(&file);
            assert_eq!(target.join(file.file_name().unwrap()).exists(), !stayed);
            assert_eq!(file.exists(), kind == ActionKind::Copy || stayed);
        }
    }
}

#[test]
fn cancellation_in_copy_callback_discards_staged_contents() {
    use crate::{copy::Stage, tests::Temp};
    use std::fs;
    let root = Temp::new();
    let source = root.0.join("source");
    let target = root.0.join("target");
    fs::write(&source, vec![1u8; 2 * 1024 * 1024]).unwrap();
    fs::write(&target, b"prior contents").unwrap();
    let engine = Actions::start(|_| {}, |_| {}, None);
    let control = Arc::new(Control::default());
    let mut job = Job::new(
        engine.shared.clone(),
        ActionId(1),
        ActionKind::Copy,
        control.clone(),
    );
    lock(&control.input).cancelled = true;
    let result = Stage::receive(
        &source,
        &target,
        &fs::metadata(&source).unwrap(),
        false,
        Some(&mut job),
        None,
    );
    assert!(result.is_err());
    assert!(job.cancelled);
    assert_eq!(fs::read(&target).unwrap(), b"prior contents");
    assert_eq!(fs::metadata(&source).unwrap().len(), 2 * 1024 * 1024);
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 2);
}

#[test]
fn abrupt_exit_recovers_large_copy_without_interfering_with_live_owner() {
    use crate::{copy::Stage, journal::THRESHOLD, tests::Temp};
    use std::{
        fs,
        process::{Command, Stdio},
    };
    const CHILD: &str = "TRELLIS_TEST_CRASH_COPY_DIR";
    // The parent kills this child inside CopyFileEx's first callback. This
    // exercises the real staging path without a timing race against the disk.
    if let Some(raw) = std::env::var_os(CHILD) {
        let root = PathBuf::from(raw).canonicalize().unwrap();
        assert_eq!(
            root.parent().unwrap(),
            std::env::temp_dir().canonicalize().unwrap()
        );
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("trellis-actions-test-")
        );
        let source = root.join("source");
        let target = root.join("destination");
        let marker = root.join("started");
        let actions = Actions::start(
            move |_| {
                fs::File::create_new(&marker).unwrap();
                thread::sleep(Duration::from_secs(20));
                std::process::exit(29);
            },
            |_| {},
            Some(root.join("config").join("unfinished.txt")),
        );
        let mut job = Job::new(
            actions.shared.clone(),
            ActionId(1),
            ActionKind::Copy,
            Arc::default(),
        );
        job.last = Instant::now() - Duration::from_secs(1);
        let journal = job.journal();
        let _stage = Stage::receive(
            &source,
            &target,
            &fs::metadata(&source).unwrap(),
            false,
            Some(&mut job),
            journal,
        )
        .unwrap();
        panic!("child missed the Win32 callback");
    }
    let root = Temp::new();
    let source = root.0.join("source");
    let journal = root.0.join("config").join("unfinished.txt");
    fs::write(&source, vec![3; THRESHOLD as usize]).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "engine::abrupt_exit_recovers_large_copy_without_interfering_with_live_owner",
            "--nocapture",
        ])
        .env(CHILD, &root.0)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let marker = root.0.join("started");
    let start = Instant::now();
    while !marker.exists() && start.elapsed() < Duration::from_secs(60) {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("child exited early: {status}")
        }
        thread::sleep(Duration::from_millis(10));
    }
    if !marker.exists() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("child failed to reach copy callback")
    }
    let snapshot = fs::read_to_string(&journal).unwrap();
    let path = PathBuf::from(snapshot.trim_end());
    assert!(path.starts_with(root.0.canonicalize().unwrap()));
    assert!(path.is_file());
    let other = Actions::start(|_| {}, |_| {}, Some(journal.clone()));
    let concurrent = Stage::receive(
        &source,
        &root.0.join("other"),
        &fs::metadata(&source).unwrap(),
        false,
        None,
        other.shared.journal.clone(),
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&journal).unwrap(), snapshot);
    assert!(path.exists());
    concurrent.publish(&root.0.join("other"), false).unwrap();
    drop(other);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(path.exists());
    let _restart = Actions::start(|_| {}, |_| {}, Some(journal.clone()));
    let restart = Instant::now();
    while !fs::read(&journal).is_ok_and(|bytes| bytes.is_empty())
        && restart.elapsed() < Duration::from_secs(5)
    {
        thread::sleep(Duration::from_millis(10))
    }
    assert!(!path.exists());
    assert_eq!(fs::read(journal).unwrap(), b"");
    assert_eq!(fs::metadata(source).unwrap().len(), THRESHOLD);
}

#[test]
fn shutdown_releases_the_journal_while_the_shell_is_still_busy() {
    use crate::tests::Temp;
    use std::{fs, process::Command};

    const ROOT: &str = "TRELLIS_TEST_HANDOVER";
    const FIRST: &str = ".trellis-00000000-0000-0000-0000-000000000001.tmp";
    const SECOND: &str = ".trellis-00000000-0000-0000-0000-000000000002.tmp";
    if let Some(root) = std::env::var_os(ROOT) {
        let dir = PathBuf::from(root).canonicalize().unwrap();
        assert_eq!(
            dir.parent().unwrap(),
            std::env::temp_dir().canonicalize().unwrap()
        );
        assert!(
            dir.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("trellis-actions-test-")
        );
        let new = Journal::start(dir.join("unfinished.txt"));
        new.record(&dir.join(SECOND));
        let start = Instant::now();
        while Arc::strong_count(&new) > 1 {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        }
        return;
    }

    let temp = Temp::new();
    let path = temp.0.join("unfinished.txt");
    let lease = temp.0.join("unfinished.txt.lock");
    let original = temp.0.join(FIRST);
    let actions = Actions::start(|_| {}, |_| {}, Some(path.clone()));
    let old = actions.shared.journal.clone().unwrap();
    old.record(&original);
    assert_eq!(
        fs::read_to_string(&path).unwrap().trim(),
        original.to_str().unwrap()
    );
    let shell = actions.shared.shell.clone();
    let worker = shell.track().unwrap();
    let closing = thread::spawn(move || drop(actions));
    let start = Instant::now();
    while fs::File::open(&lease).is_err() {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    }
    assert!(shell.track().is_none());
    assert!(
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "engine::shutdown_releases_the_journal_while_the_shell_is_still_busy"
            ])
            .env(ROOT, &temp.0)
            .status()
            .unwrap()
            .success()
    );
    old.forget(&original);
    old.record(&original);
    assert_eq!(
        fs::read_to_string(&path).unwrap().trim(),
        temp.0
            .canonicalize()
            .unwrap()
            .join(SECOND)
            .to_str()
            .unwrap()
    );
    assert!(!closing.is_finished());
    drop(worker);
    closing.join().unwrap();
}

#[test]
fn cancelled_selection_keeps_every_published_file_in_order_for_undo() {
    use crate::tests::{Temp, restore_test_copies};
    use std::{fs, sync::mpsc};
    let temp = Temp::new();
    let into = temp.0.join("into");
    fs::create_dir(&into).unwrap();
    let files = (0..30)
        .map(|i| {
            let path = temp.0.join(format!("{i}.dat"));
            fs::write(&path, [i as u8; 3]).unwrap();
            path
        })
        .collect::<Vec<_>>();
    let (tx, rx) = mpsc::channel();
    let engine = Actions::start(
        move |event| {
            if let ActionEvent::Status(status) = event
                && matches!(status.state, ActionState::Cancelled | ActionState::Finished)
            {
                tx.send(status).unwrap();
            }
        },
        |_| {},
        None,
    );
    let id = ActionId(u64::MAX);
    let mut job = Job::new(engine.shared.clone(), id, ActionKind::Copy, Arc::default());
    job.cancel_after = Some(1);
    crate::transfer::execute(&mut job, files.clone(), into.clone());
    job.finish(false);
    let result = rx.try_recv().unwrap();
    let done = result.items_done as usize;
    let present = fs::read_dir(&into).unwrap().count();
    let undo = engine.undo(id).unwrap();
    let back = rx.recv_timeout(Duration::from_secs(90)).unwrap();
    restore_test_copies(&temp);
    assert_eq!(result.state, ActionState::Cancelled);
    assert!((1..files.len()).contains(&done));
    assert_eq!(result.bytes_done, 3 * result.items_done);
    assert_eq!(present, done);
    assert_eq!(result.results.len(), done);
    assert_eq!(result.arrivals.len(), done);
    for (i, source) in files.iter().enumerate() {
        if i < done {
            assert_eq!(result.results[i], into.join(source.file_name().unwrap()));
            assert_eq!(result.arrivals[i].from, *source);
            assert_eq!(result.arrivals[i].to, result.results[i]);
        }
        assert_eq!(fs::read(source).unwrap(), [i as u8; 3]);
    }
    assert_eq!(back.id, undo);
    assert_eq!(back.undoes, Some(id));
    assert!(back.failures.is_empty());
    assert_eq!(back.items_done, result.items_done);
    assert_eq!(fs::read_dir(&into).unwrap().count(), 0);
}
