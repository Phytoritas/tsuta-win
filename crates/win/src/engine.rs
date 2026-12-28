//! What stands behind the state. The program has real engines, the examples one that only pretends.

use crate::state::{Command, State, What};
use std::time::Instant;
use tsuta_shell::WindowId;
use tsuta_shell::bars::BarChange;

/// What came out of a command or of news.
#[derive(Default)]
pub struct Reply {
    pub changed: Vec<What>,
    /// For the host, for example a message to show.
    pub commands: Vec<Command>,
}

impl Reply {
    pub fn change(&mut self, what: What) {
        if !self.changed.contains(&what) {
            self.changed.push(what);
        }
    }

    pub fn say(&mut self, words: &str) {
        self.commands.push(Command::Say(words.to_owned()));
    }
}

/// How closely the user looks. The less, the less the engines have to follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    /// Nobody can see a bar, because a program covers all of them, or the screen is off or locked.
    Away,
    /// Only the bars are there.
    Resting,
    /// The pointer is over a bar, or a screen is open.
    Near,
}

pub trait Engine {
    /// The bars can be seen, so the services may start.
    fn begin(&mut self, _state: &State) {}

    /// Once, after the first desktop draw pass, including a covered monitor.
    fn after_desktop_frame(&mut self, _state: &State) {}

    /// Changes the state at once where that is possible, and hands the rest on. Never waits.
    fn carry_out(&mut self, state: &mut State, command: Command) -> Reply;

    /// Where the next paste from history is meant to go.
    fn destination(&mut self, _to: tsuta_shell::system::clipboard::Destination) {}

    /// Takes over what was reported since the last time.
    fn take(&mut self, state: &mut State) -> Reply;

    /// The bar has resolved its theme, including changes made in Windows itself.
    fn windows_colours(&mut self, _state: &State) {}

    /// Windows reports a change of wallpaper.
    fn desktop_changed(&mut self, _state: &State) {}

    /// Another minute began.
    fn minute(&mut self, state: &mut State) -> Reply;

    /// The next time the engine wants to do something by itself, while the bar can be seen.
    fn next_wake(&self) -> Option<Instant> {
        None
    }

    fn wake(&mut self, _state: &mut State) -> Reply {
        Reply::default()
    }

    /// The set of open panels changed, even when the bar still has the same attention.
    fn screens(&mut self, _state: &State) {}

    /// Called when the user begins or ceases to look.
    fn attend(&mut self, _attention: Attention) {}

    /// All screens are closed for a while, so everything only they needed can go.
    fn rest(&mut self, _state: &mut State) {}

    /// How large icons of programs are shown, in pixels.
    fn icon_side(&mut self, _state: &mut State, _side: u32) {}

    /// Where the bars belong, as the service that keeps room for them says.
    fn bars(&mut self) -> Vec<BarChange> {
        Vec::new()
    }

    /// A visible bar reported a display change before the hidden service window did.
    fn refresh_bars(&mut self) {}

    /// A new window of ours, which has to disappear from recordings in screen sharing mode.
    fn own_window(&mut self, _window: WindowId) {}

    /// The last moment before the end. Writes what has to be kept.
    fn finish(&mut self, _state: &State) {}
    /// The user signs out or Windows shuts down, and finish comes next.
    fn session_ends(&mut self, _state: &State) {}
}
