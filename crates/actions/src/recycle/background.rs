//! Only plain results cross the apartment boundary. The worker owns the shell
//! operation until Windows has finished updating its recent destinations.
use super::*;
use std::{
    sync::{
        Condvar,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Sender},
    },
    time::Duration,
};

type Queue = Vec<(usize, Slot, Option<Receipt>)>;
enum Reply {
    Answered(Queue),
    Finished(Vec<Outcome>),
}

pub(super) struct Signal {
    pending: AtomicUsize,
    queue: Mutex<Option<Queue>>,
    reply: Sender<Reply>,
}

impl Signal {
    pub(super) fn arm(&self, queued: &mut Queue) {
        if queued.len() == self.pending.load(Ordering::Relaxed) {
            *lock(&self.queue) = Some(std::mem::take(queued));
        }
    }
    pub(super) fn answered(&self) {
        if self.pending.fetch_sub(1, Ordering::AcqRel) == 1
            && let Some(queue) = lock(&self.queue).take()
        {
            let _ = self.reply.send(Reply::Answered(queue));
        }
    }
    pub(super) fn reclaim(&self, queued: &mut Queue) -> bool {
        if !queued.is_empty() {
            return true;
        }
        if let Some(queue) = lock(&self.queue).take() {
            *queued = queue;
            return true;
        }
        false
    }
}

struct Process {
    active: usize,
    external: usize,
    closing: bool,
}
static WORKERS: Mutex<Process> = Mutex::new(Process {
    active: 0,
    external: 0,
    closing: false,
});
static VACANCY: Condvar = Condvar::new();

pub(crate) fn wait_for_shell() {
    let mut workers = lock(&WORKERS);
    workers.closing = true;
    VACANCY.notify_all();
    while workers.external != 0 {
        // A shell extension can marshal calls back to its host apartment.
        drop(workers);
        let result = unsafe {
            CoWaitForMultipleHandles(
                COWAIT_DISPATCH_CALLS.0 as u32,
                25,
                &[windows::Win32::System::Threading::GetCurrentProcess()],
            )
        };
        workers = lock(&WORKERS);
        if !matches!(result, Err(e) if e.code() == RPC_S_CALLPENDING) {
            workers = VACANCY
                .wait_while(workers, |state| state.external != 0)
                .unwrap_or_else(|e| e.into_inner());
        }
    }
    drop(VACANCY.wait_while(workers, |state| state.active != 0));
}

#[cfg(test)]
pub(crate) fn wait_on_failure() {
    drop(VACANCY.wait_while(lock(&WORKERS), |state| state.active != 0));
}

// Opening files and hosting commands must not queue behind recycle batches.
pub(crate) struct External;
impl External {
    pub fn begin() -> Option<Self> {
        let mut workers = lock(&WORKERS);
        if workers.closing {
            return None;
        }
        workers.external += 1;
        Some(Self)
    }
}
impl Drop for External {
    fn drop(&mut self) {
        lock(&WORKERS).external -= 1;
        VACANCY.notify_all();
    }
}

pub(super) struct Permit;
impl Permit {
    pub(super) fn acquire(mut ready: impl FnMut() -> bool) -> Option<Self> {
        while ready() {
            let mut workers = lock(&WORKERS);
            if workers.closing {
                return None;
            }
            if workers.active < 4 {
                workers.active += 1;
                return Some(Self);
            }
            // Pause and cancellation are handled outside the lock.
            drop(VACANCY.wait_timeout(workers, Duration::from_millis(50)));
        }
        None
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        lock(&WORKERS).active -= 1;
        VACANCY.notify_all();
    }
}

#[derive(Default)]
struct Workers {
    active: usize,
    closing: bool,
}
#[derive(Default)]
pub(crate) struct Shell {
    workers: Mutex<Workers>,
    idle: Condvar,
}

pub(crate) struct Shutdown {
    pub shell: Arc<Shell>,
    pub journal: Option<Arc<crate::journal::Journal>>,
}
impl Drop for Shutdown {
    fn drop(&mut self) {
        lock(&self.shell.workers).closing = true;
        if let Some(log) = &self.journal {
            log.close();
        }
        drop(
            self.shell
                .idle
                .wait_while(lock(&self.shell.workers), |workers| workers.active != 0),
        );
    }
}

pub(crate) struct Worker(Arc<Shell>);
impl Drop for Worker {
    fn drop(&mut self) {
        lock(&self.0.workers).active -= 1;
        self.0.idle.notify_all();
    }
}

impl Shell {
    pub(crate) fn track(self: &Arc<Self>) -> Option<Worker> {
        let mut workers = lock(&self.workers);
        if workers.closing {
            return None;
        }
        workers.active += 1;
        Some(Worker(self.clone()))
    }
    pub(crate) fn run(
        self: &Arc<Self>,
        tasks: &[Task],
        ready: impl FnMut() -> bool,
    ) -> Option<Vec<Outcome>> {
        if tasks.is_empty() {
            return Some(Vec::new());
        }
        let permit = Permit::acquire(ready)?;
        let worker = self.track()?;
        let (tx, rx) = mpsc::channel();
        let owned = tasks.to_vec();
        let started = std::thread::Builder::new()
            .name("trellis-recycle".into())
            .spawn(move || {
                let _worker = worker;
                let _permit = permit;
                // PostMoveItem can precede the shell's final change to the
                // restored file. Do not issue an undo receipt until the whole
                // move has returned. Plain deletes can still reply early.
                let signal = owned
                    .iter()
                    .all(|task| !matches!(task, Task::Restore(..)))
                    .then(|| {
                        Arc::new(Signal {
                            pending: AtomicUsize::new(owned.len()),
                            queue: Mutex::default(),
                            reply: tx.clone(),
                        })
                    });
                let results = process(&owned, signal, |batch, _| batch.run());
                if !results.is_empty() {
                    let _ = tx.send(Reply::Finished(results));
                }
            });
        if started.is_err() {
            let _fallback = self.track()?;
            return Some(perform(tasks));
        }
        Some(match rx.recv() {
            Ok(Reply::Finished(results)) => results,
            Ok(Reply::Answered(queue)) => queue
                .into_iter()
                .map(|(index, slot, receipt)| {
                    let task = &tasks[index];
                    let result = lock(&slot).clone();
                    reconcile(task, result, receipt, E_ABORT)
                        .unwrap_or_else(|| Err(task.error(E_ABORT)))
                })
                .collect(),
            Err(_) => tasks.iter().map(|t| Err(t.error(E_FAIL))).collect(),
        })
    }
}

#[test]
fn process_exit_closes_admission_and_drains_all_four_slots() {
    use std::{process::Command, thread, time::Instant};
    const NAME: &str = "TRELLIS_TEST_SHELL_DRAIN";
    if std::env::var_os(NAME).is_none() {
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "recycle::background::process_exit_closes_admission_and_drains_all_four_slots"
                ])
                .env(NAME, "child")
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let mut slots = (0..4)
        .map(|_| Permit::acquire(|| true).unwrap())
        .collect::<Vec<_>>();
    let mut polls = 0;
    assert!(
        Permit::acquire(|| {
            polls += 1;
            polls == 1
        })
        .is_none()
    );
    assert_eq!(polls, 2);
    let open = External::begin().unwrap();
    let exit = thread::spawn(crate::wait_for_shell);
    let start = Instant::now();
    while !lock(&WORKERS).closing {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    }
    slots.truncate(1);
    assert!(Permit::acquire(|| true).is_none());
    assert!(!exit.is_finished());
    drop(slots);
    assert!(External::begin().is_none());
    assert!(!exit.is_finished());
    drop(open);
    exit.join().unwrap();
    crate::wait_for_shell();
}
