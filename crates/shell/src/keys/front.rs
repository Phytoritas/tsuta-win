//! A modifier is not yet a shortcut. Let the folder worker ask the shell about games
//! while the keyboard thread keeps passing ordinary input, including right Alt.
use super::hook::Hook;
use crate::WindowId;
use crate::pump::Pump;
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::LocalKey;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, PostMessageW};

#[derive(Clone, Copy)]
pub(super) enum Modifier {
    Win,
    Alt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    None,
    Waiting(usize),
    Allowed(WindowId),
}

thread_local! {
    static WIN: Cell<Check> = const { Cell::new(Check::None) };
    static ALT: Cell<Check> = const { Cell::new(Check::None) };
}

fn foreground() -> WindowId {
    unsafe { GetForegroundWindow() }.into()
}

impl Modifier {
    fn state(self) -> &'static LocalKey<Cell<Check>> {
        match self {
            Self::Win => &WIN,
            Self::Alt => &ALT,
        }
    }

    pub fn reset(self) {
        self.state().set(Check::None);
    }

    fn query(self) -> Check {
        let front = foreground();
        let allowed = unsafe { SHQueryUserNotificationState() }.map_or_else(
            |_| crate::desktop::active(),
            |state| state != QUNS_RUNNING_D3D_FULL_SCREEN,
        );
        if allowed && (matches!(self, Self::Alt) || !crate::tidy::is_held(front)) {
            Check::Allowed(front)
        } else {
            Check::None
        }
    }

    fn begin(self) -> usize {
        // A new hook may be installed while its predecessor's request is in flight.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.state().set(Check::Waiting(id));
        id
    }

    pub fn ask(self, keeper: WindowId) {
        let id = self.begin();
        let message = match self {
            Self::Win => super::CHECK_WIN,
            Self::Alt => super::CHECK_ALT,
        };
        let _ = unsafe { PostMessageW(Some(keeper.handle()), message, WPARAM(id), LPARAM(0)) };
    }

    /// Only the keeper runs this, not the message pump that receives each keystroke.
    pub fn answer(self, hook: &Pump<Hook>, id: usize) {
        let result = self.query();
        hook.run(move |_| self.accept(id, result));
    }

    fn accept(self, id: usize, result: Check) {
        if self.state().get() == Check::Waiting(id) {
            self.state().set(result);
        }
    }

    pub fn same_front(self) -> bool {
        self.state().get() == Check::Allowed(foreground())
    }

    /// A chord can arrive before the reply or after a change of foreground.
    /// Still apply the original safeguards, and retire any outstanding reply.
    pub fn ready(self) -> bool {
        self.same_front() || {
            let id = self.begin();
            self.accept(id, self.query());
            self.same_front()
        }
    }
}

/// Bare Print Screen and the desktop's registered fallback have no preceding Win check.
pub(crate) fn capture_allowed() -> bool {
    Modifier::Win.query() == Check::Allowed(foreground())
}

#[test]
fn late_replies_cannot_grant_another_press_or_override_a_newer_check() {
    let granted = Check::Allowed(WindowId(3));
    let stale = Modifier::Win.begin();
    let win = Modifier::Win.begin();
    let alt = Modifier::Alt.begin();
    Modifier::Win.accept(stale, granted);
    assert_eq!(WIN.get(), Check::Waiting(win));
    Modifier::Alt.accept(alt, granted);
    assert_eq!(ALT.get(), granted);
    Modifier::Win.accept(win, Check::None);
    Modifier::Win.accept(win, granted);
    assert_eq!(WIN.get(), Check::None);
    let old = Modifier::Alt.begin();
    Modifier::Alt.reset();
    Modifier::Alt.accept(old, granted);
    assert_eq!(ALT.get(), Check::None);
}
