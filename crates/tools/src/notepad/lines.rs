//! A distant jump must not wait for a scan from the start of a multi-GB
//! file. Show the text immediately and supply line numbers when available.
use super::document::Document;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};

#[derive(Default)]
pub(super) struct Lines {
    at: usize,
    line: usize,
    pending: Option<Pending>,
}

struct Pending {
    cancel: Arc<AtomicBool>,
    result: Receiver<(usize, usize)>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Lines {
    pub fn edited(&mut self, top: usize) {
        self.pending = None;
        if self.at > top {
            (self.at, self.line) = (0, 0);
        }
    }

    pub fn number(&mut self, doc: &Document, hwnd: isize) -> Option<usize> {
        const BLOCK: usize = 1024 * 1024;
        let target = doc.top;
        if let Some(job) = &self.pending {
            match job.result.try_recv() {
                Ok((at, line)) => {
                    self.at = at;
                    self.line = line;
                }
                Err(mpsc::TryRecvError::Empty) if self.at.abs_diff(target) > BLOCK => return None,
                _ => {}
            }
            self.pending = None;
        }
        if self.at == target {
            return Some(self.line);
        }
        let (at, line) = if target < self.at.abs_diff(target) { (0, 0) } else { (self.at, self.line) };
        let begin = at.min(target);
        let end = at.max(target);
        let combine = move |n| if target >= at { line + n } else { line.saturating_sub(n) };
        if end - begin <= BLOCK {
            self.line = combine(doc.count_lines(begin..end));
            self.at = target;
            return Some(self.line);
        }
        let doc = doc.snapshot();
        let (send, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let task = std::thread::Builder::new().name("lines".into()).spawn(move || {
            let mut count = 0;
            for start in (begin..end).step_by(BLOCK) {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                count += doc.count_lines(start..(start + BLOCK).min(end));
            }
            if send.send((target, combine(count))).is_ok() {
                crate::frame::wake(hwnd);
            }
        });
        if task.is_ok() {
            self.pending = Some(Pending { cancel, result });
        }
        None
    }
}
