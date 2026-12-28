//! Only new, single-tab Explorer windows of this user and session are candidates.
mod look;
mod owner;
mod trellis;
pub(super) use owner::{cabinet, explorer, taskbar, taskbars};
pub(super) use trellis::Trellis;

use crate::WindowId;
use crate::file_window::Clip;
use crate::keys::come_forward;
use crate::pump::{Watch, lock};
use crate::windows::{process_of, top_windows};
use owner::Owner;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::WindowsAndMessaging::*;

const CHECK: usize = 1;
const LIMIT: Duration = Duration::from_secs(6);
const AFTER: [u64; 6] = [15, 25, 50, 100, 150, 250];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Place {
    Home,
    Folder {
        path: PathBuf,
        selected: Vec<PathBuf>,
    },
}

static EXPECTED: Mutex<Vec<(PathBuf, Instant)>> = Mutex::new(Vec::new());

/// The user asked for Explorer explicitly, or Trellis could not be started.
pub fn leave_in_explorer(folder: &Path) {
    let mut expected = lock(&EXPECTED);
    let now = Instant::now();
    // A window that appeared in time may still be waiting for a path.
    expected.retain(|(_, until)| *until + LIMIT > now);
    expected.push((folder.to_owned(), now + LIMIT));
}

fn expected(place: &Place, began: Instant) -> bool {
    let Place::Folder { path, .. } = place else {
        return false;
    };
    let mut expected = lock(&EXPECTED);
    let now = Instant::now();
    expected.retain(|(_, until)| *until + LIMIT > now);
    if let Some(index) = expected.iter().position(|(known, until)| {
        *until > began
            && *until <= began + LIMIT
            && known.as_os_str().eq_ignore_ascii_case(path.as_os_str())
    }) {
        expected.remove(index);
        return true;
    }
    false
}

#[derive(Debug, PartialEq)]
enum Decision {
    Wait,
    Leave,
    Open(Place),
}

struct New {
    began: Instant,
    due: Instant,
    attempt: usize,
    first: Option<Place>,
}

impl New {
    fn at(now: Instant) -> Self {
        Self {
            began: now,
            due: now,
            attempt: 0,
            first: None,
        }
    }

    // Give a newly started cover one timer turn before asking Explorer for
    // all of its tabs over COM. These calls can otherwise reach Explorer's
    // UI thread before its first region change. Never wait on the worker or
    // spend a lookup retry, even if the window cannot be covered.
    fn first_lookup(&mut self, now: Instant, awaiting_cover: bool) -> bool {
        if awaiting_cover {
            self.due = (now + Duration::from_millis(AFTER[0])).min(self.began + LIMIT);
        }
        self.due <= now
    }

    fn wait(&mut self, now: Instant) -> bool {
        self.due = now + Duration::from_millis(AFTER[self.attempt]);
        self.attempt = (self.attempt + 1).min(AFTER.len() - 1);
        self.due < self.began + LIMIT
    }

    fn read(&mut self, now: Instant, seen: Option<Place>) -> Decision {
        if now >= self.began + LIMIT {
            return Decision::Leave;
        }
        let Some(place) = seen else {
            if self.first.is_some() || !self.wait(now) {
                return Decision::Leave;
            }
            return Decision::Wait;
        };
        if let Some(first) = self.first.take() {
            return match (&first, &place) {
                (Place::Home, Place::Home) => Decision::Open(place),
                (Place::Folder { path: a, .. }, Place::Folder { path: b, .. }) if a == b => {
                    Decision::Open(place)
                }
                _ => Decision::Leave,
            };
        }
        // Show in folder sets the selection just after navigation. Home may still be a temporary view.
        // A populated selection has already arrived. Verify it again on
        // the next frame instead of paying the empty-view grace interval.
        let delay = match &place {
            Place::Home => 200,
            Place::Folder { selected, .. } if !selected.is_empty() => 16,
            Place::Folder { .. } => 55,
        };
        self.due = now + Duration::from_millis(delay);
        if self.due >= self.began + LIMIT {
            return Decision::Leave;
        }
        self.first = Some(place);
        Decision::Wait
    }
}

struct Pending {
    owner: Owner,
    address: Option<PathBuf>,
    view: New,
    sent: Option<trellis::Sent>,
    closing: Option<Sender<Cover>>,
}

enum Cover {
    Shown(Instant),
    Close,
}

// A failed early worker must not suppress the ordinary SHOW path.
fn show(early: Option<Sender<Cover>>, began: Instant) -> Option<Sender<Cover>> {
    early.filter(|worker| worker.send(Cover::Shown(began + LIMIT)).is_ok())
}

// Never hold up the shell pump on another program's window procedure. Even
// if a shell extension stalls the COM lookup, give the original back. A
// dropped sender (navigation, failure, disabled integration) restores it now.
fn cover(id: WindowId, owner: Owner, began: Instant) -> Option<(Instant, Sender<Cover>)> {
    // The first Explorer view can take several seconds to initialise.
    // Never reveal it halfway through a still-valid transfer. This is the
    // same absolute deadline as the last permitted acknowledgement.
    let until = began + LIMIT;
    if Instant::now() >= until || lock(&EXPECTED).iter().any(|(_, end)| *end > began) {
        return None;
    }
    let (done, result) = channel();
    std::thread::Builder::new()
        .name("folder handoff".into())
        .spawn(move || {
            let w = id.handle();
            // Check the exact process already verified by the opener. Do not
            // repeat image, session and token queries on the first frame.
            if Instant::now() >= until || !owner.still_owns(w) {
                return;
            }
            let mut clip = Clip::new(id);
            // CREATE may precede a usable frame. Limit retries to this
            // one verified window while SHOW can still interrupt the wait.
            let mut retries = [8, 16, 32, 48].into_iter().map(Duration::from_millis);
            let mut deadline = until;
            let mut closing = false;
            while Instant::now() < deadline {
                if clip.as_ref().is_some_and(|c| !c.ensure()) {
                    return;
                }
                // A new Explorer frame can reset its region as it lays out
                // its first view. Check just this window during handoff,
                // never poll the desktop or wait on the shortcut thread.
                let step = Duration::from_millis(if began.elapsed().as_millis() < 500 {
                    4
                } else {
                    12
                });
                if closing {
                    // WM_CLOSE is asynchronous. Keep the marker through
                    // teardown, even if the visible flag changes first.
                    std::thread::sleep(step);
                    continue;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                let wait = if clip.is_some() {
                    step
                } else {
                    retries.next().unwrap_or(remaining)
                }
                .min(remaining);
                match result.recv_timeout(wait) {
                    Ok(Cover::Shown(end)) => {
                        deadline = end;
                        if clip.is_none() && owner.still_owns(w) && Instant::now() < end {
                            clip = Clip::new(id);
                        }
                    }
                    Ok(Cover::Close) => {
                        if clip.is_none() {
                            return;
                        }
                        closing = true;
                        deadline = Instant::now() + Duration::from_millis(1200);
                    }
                    Err(RecvTimeoutError::Timeout) if clip.is_none() => {
                        if Instant::now() >= deadline
                            || !owner.still_owns(w)
                            || lock(&EXPECTED).iter().any(|(_, end)| *end > began)
                        {
                            return;
                        }
                        clip = Clip::new(id);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .ok()?;
    // The owner of this sender must not give up before its worker does.
    // A cold Explorer window may still be invisible two seconds after CREATE.
    Some((until, done))
}

pub(super) struct Explorer {
    window: HWND,
    _early: Option<Watch>,
    known: HashSet<WindowId>,
    preparing: HashMap<WindowId, (Instant, Sender<Cover>)>,
    pending: HashMap<WindowId, Pending>,
    native: Vec<Instant>,
}

fn appeared(now: Instant, tick: u32, posted: u32) -> Option<Instant> {
    let age = Duration::from_millis(tick.wrapping_sub(posted).into());
    (age < LIMIT).then(|| now - age)
}

impl Explorer {
    pub fn new(window: HWND) -> Self {
        // CREATE, foreground and SHOW can arrive in any order. Restrict
        // object notifications to Explorer. Other processes still have
        // the foreground notification and the shell hook.
        let _early = taskbar()
            .map(process_of)
            .filter(|pid| *pid != 0)
            .map(|pid| {
                Watch::new(
                    window,
                    pid,
                    &[
                        (EVENT_OBJECT_CREATE, EVENT_OBJECT_CREATE),
                        (EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW),
                    ],
                )
            });
        let known = top_windows()
            .into_iter()
            .filter(|&w| cabinet(w))
            .map(WindowId::from)
            .collect();
        Self {
            window,
            _early,
            known,
            preparing: HashMap::new(),
            pending: HashMap::new(),
            native: Vec::new(),
        }
    }

    /// Win+E was left to Windows even though other new folders go to Trellis.
    pub fn leave_next(&mut self) {
        let now = Instant::now();
        self.native.retain(|until| *until > now);
        self.native.push(now + LIMIT);
    }

    /// A foreground event can arrive hundreds of milliseconds before
    /// the first visible frame. Do not query a folder, consume a native
    /// exception or remember a new window until Windows actually shows it.
    pub fn announced(&mut self, id: WindowId, posted: u32, trellis: &Trellis) {
        if unsafe { IsWindowVisible(id.handle()) }.as_bool() {
            self.opened(id, posted, trellis);
        } else if !self.known.contains(&id)
            && !self.preparing.contains_key(&id)
            && self.preparing.len() < 8
            && let Some(began) = appeared(Instant::now(), unsafe { GetTickCount() }, posted)
            && self.native.iter().all(|until| *until <= began)
            && let Some(owner) = Owner::of(id.handle())
            && let Some(cover) = cover(id, owner, began)
        {
            self.preparing.insert(id, cover);
            self.wake();
        }
    }

    pub fn opened(&mut self, id: WindowId, posted: u32, trellis: &Trellis) {
        let early = self.preparing.remove(&id);
        if self.known.contains(&id) {
            return;
        }
        // The shell also reports a hidden window as destroyed. Keep it until it is really gone.
        self.known
            .retain(|id| unsafe { IsWindow(Some(id.handle())).as_bool() });
        self.known.insert(id);
        let Some(began) = appeared(Instant::now(), unsafe { GetTickCount() }, posted) else {
            return;
        };
        let Some(owner) = Owner::of(id.handle()) else {
            return;
        };
        self.native.retain(|until| *until > began);
        if !self.native.is_empty() {
            self.native.remove(0);
            return;
        }
        let closing = show(early.map(|(_, cover)| cover), began)
            .or_else(|| cover(id, owner, began).map(|(_, worker)| worker));
        let waiting = closing.is_some() && !crate::file_window::covered(id.handle());
        let mut view = New::at(began);
        let immediate = view.first_lookup(Instant::now(), waiting);
        self.pending.insert(
            id,
            Pending {
                owner,
                address: None,
                view,
                sent: None,
                closing,
            },
        );
        if immediate {
            self.check(id, trellis);
        }
        self.wake();
    }

    pub fn timer(&mut self, which: usize, trellis: &Trellis) {
        if which != CHECK {
            return;
        }
        let now = Instant::now();
        self.preparing.retain(|_, (until, _)| *until > now);
        let due: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, new)| new.view.due <= now)
            .map(|(&id, _)| id)
            .collect();
        for id in due {
            self.check(id, trellis);
        }
        self.wake();
    }

    fn wake(&mut self) {
        let _ = unsafe { KillTimer(Some(self.window), CHECK) };
        if let Some(next) = self
            .pending
            .values()
            .map(|new| new.view.due)
            .chain(self.preparing.values().map(|(until, _)| *until))
            .min()
        {
            let ms = next
                .saturating_duration_since(Instant::now())
                .as_millis()
                .max(1);
            if unsafe { SetTimer(Some(self.window), CHECK, ms as u32, None) } == 0 {
                self.pending.clear();
                self.preparing.clear();
            }
        }
    }

    fn check(&mut self, id: WindowId, trellis: &Trellis) {
        let Some(mut new) = self.pending.remove(&id) else {
            return;
        };
        let window = id.handle();
        if new.view.began.elapsed() >= LIMIT || !new.owner.still_owns(window) {
            return;
        }
        if let Some(sent) = &mut new.sent {
            // A pending IPC response cannot justify a close. Avoid walking
            // every Explorer tab via COM on each retry. Check the actual
            // address, tab count and selection again immediately before close.
            if sent.confirmed(trellis) {
                let place = match look::place(window, &mut new.address) {
                    Ok(place) => place,
                    // A busy shell can still settle. Ask Trellis again
                    // rather than closing on a stale acknowledgement.
                    Err(_) => {
                        if new.view.wait(Instant::now()) {
                            self.pending.insert(id, new);
                        }
                        return;
                    }
                };
                if place.as_ref() == Some(&sent.place)
                    && new.owner.still_owns(window)
                    && new.view.began.elapsed() < LIMIT
                    && unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok()
                    && let Some(closing) = new.closing
                {
                    let _ = closing.send(Cover::Close);
                }
            } else if new.view.wait(Instant::now()) {
                self.pending.insert(id, new);
            }
            return;
        }
        let seen = match look::place(window, &mut new.address) {
            Ok(None) => return,
            Ok(Some(place)) => Some(place),
            Err(_) => None,
        };
        match new.view.read(Instant::now(), seen) {
            Decision::Wait => {
                self.pending.insert(id, new);
            }
            Decision::Leave => {}
            Decision::Open(place) => {
                if expected(&place, new.view.began) {
                    return;
                }
                // The user may have turned to another window while the folder was loading.
                if unsafe { GetForegroundWindow() } == window {
                    come_forward(self.window);
                }
                if let Some(sent) = trellis.send(place) {
                    new.sent = Some(sent);
                    new.view.attempt = 0;
                    if new.view.wait(Instant::now()) {
                        self.pending.insert(id, new);
                    }
                }
            }
        }
    }
}

impl Drop for Explorer {
    fn drop(&mut self) {
        let _ = unsafe { KillTimer(Some(self.window), CHECK) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_early_cover_must_take_the_show_deadline_or_be_replaced() {
        let began = Instant::now();
        let shown = began + Duration::from_millis(2700);
        assert!(shown < began + LIMIT);
        let (send, receive) = channel();
        let worker = show(Some(send), shown).unwrap();
        assert!(matches!(receive.try_recv(), Ok(Cover::Shown(end)) if end == shown + LIMIT));
        drop(receive);
        assert!(show(Some(worker), shown).is_none());
        assert!(show(None, shown).is_none());
    }

    #[test]
    fn only_an_unfinished_cover_yields_one_turn_without_extending_the_deadline() {
        let began = Instant::now();
        let now = began + Duration::from_millis(80);
        assert!(New::at(began).first_lookup(now, false));
        let mut view = New::at(began);
        assert!(!view.first_lookup(now, true));
        assert_eq!(view.due, now + Duration::from_millis(AFTER[0]));
        assert_eq!(view.attempt, 0);
        assert_eq!(view.read(view.due, None), Decision::Wait);
        assert_eq!(view.attempt, 1);

        let mut late = New::at(began);
        assert!(!late.first_lookup(began + LIMIT - Duration::from_millis(1), true));
        assert_eq!(late.due, began + LIMIT);
        assert_eq!(late.read(late.due, Some(Place::Home)), Decision::Leave);
    }

    #[test]
    fn time_in_both_message_queues_counts_even_across_tick_wrap() {
        let now = Instant::now();
        let began = appeared(now, 10, u32::MAX - 89).unwrap();
        assert_eq!(now - began, Duration::from_millis(100));
        assert_eq!(appeared(now, 7000, 1000), None);
        let mut new = New::at(began);
        assert_eq!(
            new.read(now + Duration::from_millis(5900), Some(Place::Home)),
            Decision::Leave
        );
    }

    #[test]
    fn a_populated_selection_can_settle_earlier_but_must_still_be_checked() {
        let now = Instant::now();
        for selected in [vec![], vec![PathBuf::from(r"C:\Test\download.txt")]] {
            let mut view = New::at(now);
            let expected = if selected.is_empty() { 55 } else { 16 };
            let place = Place::Folder {
                path: r"C:\Test".into(),
                selected,
            };
            assert_eq!(view.read(now, Some(place)), Decision::Wait);
            assert_eq!(view.due - now, Duration::from_millis(expected));
            assert_eq!(view.read(view.due, Some(Place::Home)), Decision::Leave);
        }
    }

    #[test]
    fn a_request_for_explorer_belongs_to_one_folder_and_one_window() {
        let place = |path: &str| Place::Folder {
            path: path.into(),
            selected: vec![],
        };
        leave_in_explorer(Path::new(r"C:\Test\open"));
        let began = Instant::now();
        assert!(!expected(
            &place(r"C:\Test\open"),
            began - Duration::from_secs(1)
        ));
        assert!(!expected(&place(r"C:\Test\open"), began + LIMIT));
        assert!(!expected(&place(r"C:\Test\different"), began));
        assert!(expected(&place(r"C:\Test\Open"), began));
        assert!(!expected(&place(r"C:\Test\open"), began));
    }

    #[test]
    fn two_new_windows_may_finish_in_either_order() {
        let now = Instant::now();
        let mut a = New::at(now);
        let mut b = New::at(now);
        let folder = |selected| Place::Folder {
            path: r"C:\Test".into(),
            selected,
        };
        assert_eq!(a.read(a.due, None), Decision::Wait);
        assert_eq!(b.read(b.due, Some(folder(vec![]))), Decision::Wait);
        assert_eq!(a.read(a.due, Some(Place::Home)), Decision::Wait);
        let with_file = folder(vec![r"C:\Test\a.txt".into()]);
        assert_eq!(
            b.read(b.due, Some(with_file.clone())),
            Decision::Open(with_file)
        );
        assert_eq!(
            a.read(a.due, Some(Place::Home)),
            Decision::Open(Place::Home)
        );
    }

    #[test]
    fn navigation_and_late_answers_stay() {
        let now = Instant::now();
        let mut new = New::at(now);
        assert_eq!(new.read(new.due, Some(Place::Home)), Decision::Wait);
        let moved = Place::Folder {
            path: r"C:\Test".into(),
            selected: vec![],
        };
        assert_eq!(new.read(new.due, Some(moved)), Decision::Leave);
        assert_eq!(new.read(now + LIMIT, Some(Place::Home)), Decision::Leave);
        let mut new = New::at(now);
        while new.due + Duration::from_millis(250) < now + LIMIT {
            assert_eq!(new.read(new.due, None), Decision::Wait);
        }
        assert_eq!(new.read(new.due, None), Decision::Leave);
    }

    #[test]
    fn a_slow_folder_can_still_open_if_it_stays_put() {
        let began = Instant::now();
        let mut new = New::at(began);
        let folder = Place::Folder {
            path: r"C:\Test".into(),
            selected: vec![],
        };
        while new.due < began + Duration::from_secs(4) {
            assert_eq!(new.read(new.due, None), Decision::Wait);
        }
        assert_eq!(new.read(new.due, Some(folder.clone())), Decision::Wait);
        assert_eq!(
            new.read(new.due, Some(folder.clone())),
            Decision::Open(folder)
        );
    }

    #[test]
    fn leaving_a_folder_while_the_selection_settles_cancels_the_open() {
        let folder = |path: &str| Place::Folder {
            path: path.into(),
            selected: vec![],
        };
        for next in [None, Some(folder(r"C:\Other"))] {
            let mut new = New::at(Instant::now());
            assert_eq!(new.read(new.due, Some(folder(r"C:\Test"))), Decision::Wait);
            assert_eq!(new.read(new.due, next), Decision::Leave);
        }
    }
}
