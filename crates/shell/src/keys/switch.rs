//! One Alt press, including its matching key releases. The hook never waits for a panel.
use crate::WindowId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switch {
    pub session: u32,
    pub action: SwitchAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchAction {
    Begin {
        windows: bool,
        back: bool,
        stay: bool,
    },
    Show,
    App(bool),
    Window(bool),
    Number(usize),
    Close,
    Scope,
    Choose {
        bring_here: bool,
    },
    Cancel,
    /// Physical screen coordinates. A click outside also ends a held switch.
    Click(i32, i32),
    /// The target of a pointer action stays the same if a neighbour disappears.
    Point(WindowId),
}

impl SwitchAction {
    pub fn begins(self) -> bool {
        matches!(self, Self::Begin { .. })
    }

    pub(super) fn ends(self) -> bool {
        matches!(self, Self::Choose { .. } | Self::Cancel)
    }
}

#[derive(Default)]
pub(super) struct Press {
    pub active: u32,
    pub stay: bool,
    pub windows: bool,
    taken: [u64; 4],
}

#[derive(Default, Clone, Copy)]
pub(super) struct Modifiers {
    pub alt: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub win: bool,
}

impl Modifiers {
    pub fn starts_switch(self, key: VIRTUAL_KEY) -> bool {
        !self.win && self.alt && (key == VK_TAB || (key == VK_OEM_3 && !self.ctrl))
    }
}

impl Press {
    /// After a switch ends we still own the matching key releases.
    pub fn watches(&self, key: VIRTUAL_KEY) -> bool {
        self.active != 0
            || self
                .taken
                .get(usize::from(key.0 / 64))
                .is_some_and(|bits| bits & (1 << (key.0 % 64)) != 0)
    }

    pub fn pass(&mut self, key: VIRTUAL_KEY) -> u32 {
        if let Some(bits) = self.taken.get_mut(usize::from(key.0 / 64)) {
            *bits &= !(1 << (key.0 % 64));
        }
        std::mem::take(&mut self.active)
    }

    pub fn end(&mut self, session: u32) {
        if session == self.active {
            self.active = 0;
        }
    }

    /// Post first. A missing recipient must leave the original key with Windows.
    pub fn key(
        &mut self,
        key: VIRTUAL_KEY,
        down: bool,
        held: Modifiers,
        next: impl FnOnce() -> u32,
        mut post: impl FnMut(Switch) -> bool,
    ) -> bool {
        use SwitchAction::*;
        let Some(bits) = self.taken.get_mut(usize::from(key.0 / 64)) else {
            return false;
        };
        let bit = 1 << (key.0 % 64);
        let was_taken = *bits & bit != 0;
        *bits &= !bit;
        let active = self.active != 0;
        let alt_key = matches!(key, VK_MENU | VK_LMENU | VK_RMENU);
        if !down {
            if active && !self.stay && alt_key {
                let session = std::mem::take(&mut self.active);
                post(Switch {
                    session,
                    action: Choose { bring_here: false },
                });
            }
            return was_taken;
        }
        // A new plain keydown after a missed release owns its own keyup.
        if active && !self.stay && !held.alt && !alt_key {
            let session = std::mem::take(&mut self.active);
            post(Switch {
                session,
                action: Cancel,
            });
        }
        let back = held.shift;
        let action = if held.win || matches!(key, VK_LWIN | VK_RWIN) {
            if self.active != 0 {
                let session = std::mem::take(&mut self.active);
                post(Switch {
                    session,
                    action: Cancel,
                });
            }
            return false;
        } else if self.active == 0 {
            if !held.starts_switch(key) {
                return false;
            }
            self.active = next();
            if self.active == 0 {
                return false;
            }
            self.stay = held.ctrl;
            self.windows = key == VK_OEM_3;
            Begin {
                windows: self.windows,
                back,
                stay: self.stay,
            }
        } else if held.ctrl && !(held.alt && key == VK_TAB) {
            // In particular, Ctrl+Tab and Ctrl+Delete still belong to the program in front.
            return false;
        } else {
            match key {
                VK_TAB => App(back),
                VK_OEM_3 if !held.ctrl => Window(back),
                VK_LEFT | VK_RIGHT => App(key == VK_LEFT),
                VK_UP | VK_DOWN => Window(key == VK_UP),
                VK_ESCAPE => Cancel,
                VK_RETURN => Choose {
                    bring_here: held.shift,
                },
                VK_SPACE | VK_DELETE if was_taken => {
                    *bits |= bit;
                    return true;
                }
                VK_SPACE => Scope,
                VK_DELETE => Close,
                k if (VK_1.0..=VK_9.0).contains(&k.0) => Number((k.0 - VK_1.0) as usize),
                _ => return false,
            }
        };
        let session = self.active;
        if !post(Switch { session, action }) {
            self.active = 0;
            return false;
        }
        if action.ends() {
            self.active = 0;
        }
        *bits |= bit;
        true
    }
}

#[cfg(test)]
mod tests;
