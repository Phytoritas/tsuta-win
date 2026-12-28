//! A Win press belongs to Start until another key or button joins it.
use windows::Win32::UI::Input::KeyboardAndMouse::*;

const BUTTONS: [VIRTUAL_KEY; 5] = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2];
const LETTERS: [VIRTUAL_KEY; 18] = [
    VK_E, VK_N, VK_A, VK_R, VK_S, VK_Q, VK_V, VK_I, VK_1, VK_2, VK_3, VK_4, VK_5, VK_6, VK_7, VK_8,
    VK_9, VK_0,
];
const SNAP: [VIRTUAL_KEY; 5] = [VK_Z, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN];
const PRINT_SCREEN: usize = LETTERS.len() + SNAP.len();
// Even the slowest key repeat starts within a second.
const REPEAT_GAP_MS: u32 = 1500;

fn slot(key: VIRTUAL_KEY) -> Option<usize> {
    if key == VK_SNAPSHOT {
        return Some(PRINT_SCREEN);
    }
    LETTERS.iter().chain(&SNAP).position(|other| key == *other)
}

/// Program positions start at zero, desktop numbers at one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinKey {
    Run,
    Search,
    Clipboard,
    Settings,
    Program(usize),
    NewWindow(usize),
    Menu(usize),
    Desktop(u8),
}

/// Keep the original key (including the distinction between S and Q) for a failed opening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub action: WinKey,
    pub(super) key: VIRTUAL_KEY,
    pub(super) time: u32,
}

impl Shortcut {
    // Only one modifier can belong to a bar shortcut. Preserve it across WM_HOTKEY,
    // even when the user has already let go before Windows grants foreground access.
    pub(super) fn code(self) -> usize {
        let modifier = match self.action {
            WinKey::NewWindow(_) => VK_SHIFT,
            WinKey::Menu(_) => VK_MENU,
            WinKey::Desktop(_) => VK_CONTROL,
            _ => VIRTUAL_KEY(0),
        };
        usize::from(self.key.0) | (usize::from(modifier.0) << 16)
    }

    pub(super) fn from_code(code: usize, time: u32) -> Option<Self> {
        let key = VIRTUAL_KEY(code as u16);
        let action = shortcut(key, |other| usize::from(other.0) == code >> 16)?;
        Some(Self { action, key, time })
    }
}

fn shortcut(key: VIRTUAL_KEY, held: impl Fn(VIRTUAL_KEY) -> bool) -> Option<WinKey> {
    use WinKey::*;
    let modifiers = (held(VK_CONTROL), held(VK_SHIFT), held(VK_MENU));
    if (VK_0.0..=VK_9.0).contains(&key.0) {
        let digit = (key.0 - VK_0.0) as u8;
        let index = usize::from((digit + 9) % 10);
        return match modifiers {
            (false, false, false) => Some(Program(index)),
            (false, true, false) => Some(NewWindow(index)),
            (false, false, true) => Some(Menu(index)),
            (true, false, false) if digit != 0 => Some(Desktop(digit)),
            _ => None,
        };
    }
    match (key, modifiers) {
        (VK_R, (false, false, false)) => Some(Run),
        (VK_S | VK_Q, (false, false, false)) => Some(Search),
        (VK_V, (false, false, false)) => Some(Clipboard),
        (VK_I, (false, false, false)) => Some(Settings),
        _ => None,
    }
}

/// Win down already read all five buttons. A short click may have ended before the hook was ready.
pub(super) fn clicked_since_down(read: impl Fn(VIRTUAL_KEY) -> i16) -> bool {
    BUTTONS.into_iter().any(|button| {
        let state = read(button);
        state < 0 || state & 1 != 0
    })
}

#[derive(Clone, Copy, Default)]
pub(super) struct Take {
    pub start: bool,
    pub snap: bool,
    pub panels: bool,
    pub trellis: bool,
    pub folders: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Pass,
    Mask,
    Start,
    Notifications,
    QuickSettings,
    Shortcut(WinKey),
    Capture,
    Snap,
    Trellis,
    Explorer,
    /// Win comes up and Windows saw no other key, so its own Start menu would open.
    Cover,
    Eat,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Press {
    win: Option<VIRTUAL_KEY>,
    win_missing_since: Option<u32>,
    last_task_escape: Option<u32>,
    alone: bool,
    /// Another key went down during this press.
    chord: bool,
    /// Releases and repeats can interleave, even after Win comes up.
    swallowed: [Option<Taken>; PRINT_SCREEN + 1],
}

#[derive(Clone, Copy)]
struct Taken {
    first: u32,
    last: u32,
    action: Act,
}

impl Press {
    /// A swallowed letter can repeat or come up after Win is already up.
    pub fn idle(&self) -> bool {
        self.win.is_none() && self.swallowed.iter().all(Option::is_none)
    }

    /// Give Ctrl+Shift+Esc the first chance at Escape, before a menu or snap can cancel.
    /// Once accepted, keep the repeats and release even if the user lets go of Ctrl first.
    pub fn task_escape(
        &mut self,
        enabled: bool,
        down: bool,
        time: u32,
        held: impl Fn(VIRTUAL_KEY) -> bool,
        post: impl FnOnce() -> bool,
    ) -> bool {
        if let Some(last) = self.last_task_escape.take()
            && (!down || time.wrapping_sub(last) <= REPEAT_GAP_MS)
        {
            self.last_task_escape = down.then_some(time);
            return true;
        }
        if down
            && enabled
            && held(VK_CONTROL)
            && held(VK_SHIFT)
            && ![VK_ESCAPE, VK_MENU, VK_LWIN, VK_RWIN].into_iter().any(held)
            && post()
        {
            self.last_task_escape = Some(time);
            return true;
        }
        false
    }

    pub fn alone(&self) -> Option<VIRTUAL_KEY> {
        self.win.filter(|_| self.alone)
    }

    pub fn interrupt(&mut self) {
        self.alone = false;
    }

    pub fn pass(&mut self, key: VIRTUAL_KEY) {
        if let Some(i) = slot(key) {
            self.swallowed[i] = None;
        }
    }

    pub fn still_held(
        &self,
        key: VIRTUAL_KEY,
        time: u32,
        held: impl Fn(VIRTUAL_KEY) -> bool,
    ) -> bool {
        let taken = LETTERS
            .iter()
            .position(|&letter| letter == key)
            .and_then(|i| self.swallowed[i]);
        self.win.is_some_and(&held)
            && !(held(VK_LWIN) && held(VK_RWIN))
            && taken.is_some_and(|press| {
                press.first == time && shortcut(key, held).map(Act::Shortcut) == Some(press.action)
            })
    }

    pub fn key(
        &mut self,
        take: Take,
        key: VIRTUAL_KEY,
        down: bool,
        time: u32,
        held: impl Fn(VIRTUAL_KEY) -> bool,
    ) -> Act {
        use Act::*;
        // A missed release must not eat the next word.
        if down {
            for previous in &mut self.swallowed {
                if previous.is_some_and(|press| time.wrapping_sub(press.last) > REPEAT_GAP_MS) {
                    *previous = None;
                }
            }
        }
        let modified = || held(VK_CONTROL) || held(VK_SHIFT) || held(VK_MENU);
        if matches!(key, VK_LWIN | VK_RWIN) {
            self.win_missing_since = None;
            if down {
                // The asynchronous state still describes the previous event.
                if held(key) {
                    return Pass;
                }
                let other = if key == VK_LWIN { VK_RWIN } else { VK_LWIN };
                self.win = Some(key);
                self.chord = false;
                self.alone = take.start
                    && !held(other)
                    && !modified()
                    && self.swallowed.iter().all(Option::is_none)
                    && !held(VK_E)
                    && !held(VK_SNAPSHOT)
                    && !(take.panels && LETTERS[1..].iter().copied().any(&held))
                    && !(take.snap && SNAP.iter().copied().any(&held))
                    && !BUTTONS.into_iter().any(&held);
                return if self.alone { Mask } else { Pass };
            }
            let start = self.win == Some(key) && self.alone && !modified();
            let chord = std::mem::take(&mut self.chord);
            self.win = None;
            self.interrupt();
            return match (take.start, start, chord) {
                (true, true, _) => Start,
                (true, false, false) => Cover,
                _ => Pass,
            };
        }
        self.interrupt();
        self.chord |= down;
        let Some(i) = slot(key) else {
            return Pass;
        };
        if let Some(press) = self.swallowed[i].take() {
            if down {
                self.swallowed[i] = Some(Taken {
                    last: time,
                    ..press
                });
            }
            return Eat;
        }
        if !down {
            return Pass;
        }
        // Capture belongs to the replacement shell, independently of the bar's panel keys.
        let action = if key == VK_SNAPSHOT {
            if !take.start || held(key) || modified() || held(VK_LWIN) || held(VK_RWIN) {
                return Pass;
            }
            Capture
        } else {
            let Some(win) = self.win else { return Pass };
            if !held(win) {
                // A release on another desktop may never reach us. A single
                // asynchronous read can be transient, so require a second one
                // beyond the repeat interval. Neither needs an extra key poll.
                let since = *self.win_missing_since.get_or_insert(time);
                if time.wrapping_sub(since) > REPEAT_GAP_MS {
                    self.win = None;
                }
                return Pass;
            }
            self.win_missing_since = None;
            if held(key) || (held(VK_LWIN) && held(VK_RWIN)) {
                return Pass;
            }
            match key {
                VK_S if take.start && held(VK_SHIFT) && !held(VK_CONTROL) && !held(VK_MENU) => {
                    Capture
                }
                VK_E if take.trellis && !modified() => Trellis,
                VK_E if take.folders && !modified() => return Explorer,
                VK_N if take.panels && !modified() => Notifications,
                VK_A if take.panels && !modified() => QuickSettings,
                _ if take.snap && i >= LETTERS.len() && !modified() => Snap,
                _ if take.panels => match shortcut(key, held) {
                    Some(action) => Shortcut(action),
                    None => return Pass,
                },
                _ => return Pass,
            }
        };
        self.swallowed[i] = Some(Taken {
            first: time,
            last: time,
            action,
        });
        action
    }
}

#[cfg(test)]
mod shortcuts;

#[cfg(test)]
mod tests {
    use super::*;
    use Act::*;

    const BOTH: Take = Take {
        start: true,
        snap: false,
        panels: true,
        trellis: true,
        folders: true,
    };

    #[test]
    fn snap_leaves_modified_arrows_alone_and_keeps_releases_paired() {
        let on = Take { snap: true, ..BOTH };
        for key in SNAP {
            let mut press = Press::default();
            assert_eq!(press.key(on, VK_LWIN, true, 0, |_| false), Mask);
            for modifier in [VK_SHIFT, VK_CONTROL, VK_MENU] {
                assert_eq!(
                    press.key(on, key, true, 1, |k| k == VK_LWIN || k == modifier),
                    Pass
                );
            }
            assert_eq!(press.key(on, key, true, 2, |k| k == VK_LWIN), Snap);
            assert_eq!(press.key(BOTH, key, false, 3, |_| false), Eat);
            assert_eq!(press.key(BOTH, VK_LWIN, false, 4, |_| false), Pass);
        }
    }

    #[test]
    fn the_mouse_is_needed_only_during_a_lone_press() {
        for win in [VK_LWIN, VK_RWIN] {
            let mut press = Press::default();
            let held = |key| key == win;
            for key in [win, VK_D, VK_SHIFT, VK_E] {
                assert_eq!(press.key(BOTH, win, true, 0, |_| false), Mask);
                assert_eq!(press.key(BOTH, win, true, 1, held), Pass);
                assert_eq!(press.alone(), Some(win));
                press.key(BOTH, key, key != win, 2, held);
                assert_eq!(press.alone(), None);
                if key != win {
                    press.key(BOTH, key, false, 3, held);
                    assert_eq!(press.key(BOTH, win, false, 4, held), Pass);
                }
            }
            press.key(BOTH, win, true, 5, |_| false);
            press.interrupt();
            assert_eq!(press.alone(), None);
            assert_eq!(press.key(BOTH, win, false, 6, held), Cover);
            let take = Take {
                start: false,
                ..BOTH
            };
            assert_eq!(press.key(take, win, true, 7, |_| false), Pass);
            assert_eq!(press.alone(), None);
        }
    }

    #[test]
    fn a_button_can_go_down_and_up_before_the_mouse_hook_is_installed() {
        assert!(!clicked_since_down(|_| 0));
        assert!(!clicked_since_down(|_| 2));
        for button in BUTTONS {
            for state in [i16::MIN, 1, i16::MIN | 1] {
                assert!(clicked_since_down(|key| if key == button {
                    state
                } else {
                    0
                }));
            }
        }
    }

    #[test]
    fn only_a_lone_press_opens_start() {
        for win in [VK_LWIN, VK_RWIN] {
            let mut press = Press::default();
            assert_eq!(press.key(BOTH, win, true, 0, |_| false), Mask);
            assert_eq!(press.key(BOTH, win, true, 1, |k| k == win), Pass);
            assert_eq!(press.key(BOTH, win, false, 2, |k| k == win), Start);
            // A press this hook never heard would open the Start menu of Windows.
            assert_eq!(press.key(BOTH, win, false, 3, |_| false), Cover);
            for modifier in [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LBUTTON, VK_RBUTTON, VK_E] {
                assert_eq!(press.key(BOTH, win, true, 4, |k| k == modifier), Pass);
                assert_eq!(press.key(BOTH, win, false, 5, |k| k == win), Cover);
            }
            for key in [VK_L, VK_D, VK_LEFT, VK_I, VK_P, VK_TAB, VK_X, VK_SHIFT] {
                press.key(BOTH, win, true, 0, |_| false);
                for down in [true, false] {
                    let expected = match (key, down) {
                        (VK_I, true) => Shortcut(WinKey::Settings),
                        (VK_I, false) => Eat,
                        _ => Pass,
                    };
                    assert_eq!(press.key(BOTH, key, down, 1, |k| k == win), expected);
                }
                assert_eq!(press.key(BOTH, win, false, 2, |k| k == win), Pass);
            }
            press.key(BOTH, win, true, 0, |_| false);
            press.interrupt();
            assert_eq!(press.key(BOTH, win, false, 2, |k| k == win), Cover);
        }
    }

    #[test]
    fn only_the_first_e_down_opens_trellis_and_its_up_follows_it() {
        let mut press = Press::default();
        let take = Take {
            start: false,
            snap: false,
            panels: false,
            trellis: true,
            folders: false,
        };
        assert_eq!(press.key(take, VK_RWIN, true, 0, |_| false), Pass);
        let win = |k| k == VK_RWIN;
        assert_eq!(press.key(take, VK_E, true, 1, win), Trellis);
        assert_eq!(press.key(take, VK_E, true, 2, win), Eat);
        assert_eq!(press.key(take, VK_E, false, 3, win), Eat);
        assert_eq!(press.key(take, VK_E, true, 4, win), Trellis);
        assert_eq!(press.key(take, VK_RWIN, false, 5, win), Pass);
        assert_eq!(press.key(take, VK_E, true, 6, |_| false), Eat);
        assert_eq!(press.key(take, VK_E, false, 7, |_| false), Eat);
        assert_eq!(press.key(take, VK_E, true, 8, |_| false), Pass);
        assert_eq!(press.key(take, VK_RWIN, true, 9, |_| false), Pass);
        assert_eq!(press.key(take, VK_E, true, 10, win), Trellis);
        assert_eq!(press.key(take, VK_E, false, 3010, win), Eat);
    }

    #[test]
    fn lost_releases_and_other_shortcuts() {
        let mut press = Press::default();
        press.key(BOTH, VK_LWIN, true, 0, |_| false);
        for also in [VK_SHIFT, VK_MENU, VK_CONTROL, VK_RWIN, VK_E] {
            assert_eq!(
                press.key(BOTH, VK_E, true, 1, |k| k == VK_LWIN || k == also),
                Pass
            );
        }
        assert_eq!(
            press.key(
                Take {
                    start: true,
                    snap: false,
                    panels: false,
                    trellis: false,
                    folders: false,
                },
                VK_E,
                true,
                1,
                |k| k == VK_LWIN
            ),
            Pass
        );
        assert_eq!(press.key(BOTH, VK_E, true, 2, |_| false), Pass);
        assert_eq!(press.key(BOTH, VK_E, true, 3, |k| k == VK_LWIN), Trellis);
        assert_eq!(press.key(BOTH, VK_E, true, 3000, |_| false), Pass);
        assert_eq!(press.key(BOTH, VK_LWIN, true, 3010, |_| false), Mask);
        assert_eq!(
            press.key(BOTH, VK_LWIN, false, 3011, |k| k == VK_LWIN),
            Start
        );
    }

    #[test]
    fn panel_shortcuts_take_only_unmodified_chords_and_match_each_release() {
        for win in [VK_LWIN, VK_RWIN] {
            let mut press = Press::default();
            let held = |key| key == win;
            let off = Take {
                panels: false,
                ..BOTH
            };
            assert_eq!(press.key(BOTH, win, true, 0, |_| false), Mask);
            for (letter, action, time) in [(VK_A, QuickSettings, 1), (VK_N, Notifications, 5)] {
                assert_eq!(press.key(off, letter, true, time, held), Pass);
                for other in [VK_CONTROL, VK_MENU, VK_SHIFT, letter, VK_LWIN, VK_RWIN] {
                    if other != win {
                        assert_eq!(
                            press.key(BOTH, letter, true, time + 1, |k| held(k) || k == other),
                            Pass
                        );
                    }
                }
                assert_eq!(press.key(BOTH, letter, true, time + 2, held), action);
                assert_eq!(press.key(BOTH, letter, true, time + 3, held), Eat);
            }
            assert_eq!(press.key(BOTH, VK_E, true, 9, held), Trellis);
            assert_eq!(press.key(BOTH, win, false, 10, held), Pass);
            for (time, letter) in [(11, VK_N), (14, VK_E), (17, VK_A)] {
                assert_eq!(press.key(off, letter, true, time, |_| false), Eat);
                assert_eq!(press.key(off, letter, false, time + 1, |_| false), Eat);
                assert_eq!(press.key(off, letter, true, time + 2, |_| false), Pass);
            }
        }
    }

    #[test]
    fn switching_only_win_e_off_leaves_its_window_in_explorer() {
        let take = Take {
            trellis: false,
            ..BOTH
        };
        let mut press = Press::default();
        assert_eq!(press.key(take, VK_LWIN, true, 0, |_| false), Mask);
        let win = |k| k == VK_LWIN;
        assert_eq!(press.key(take, VK_E, true, 1, win), Explorer);
        assert_eq!(press.key(take, VK_E, false, 2, win), Pass);
        assert_eq!(press.key(take, VK_LWIN, false, 3, win), Pass);
    }
}
