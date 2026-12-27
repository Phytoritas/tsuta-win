//! Choices shared by the bar, desktop, Trellis and tools. Switches name Tsuta's part in each change.
//! In particular, WindowsSearch means that Tsuta has been asked to stop Windows indexing.

mod local;
mod machine;
mod reader;
mod registry;
mod routes;
mod search;
pub mod settings;
mod windows;

pub use routes::{original, redirect, redirect_command, tool_enabled};
use std::io;
use std::process::ExitCode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Shell,
    WindowsSearch,
    FileTables,
    Tool(Tool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Notepad,
    Registry,
    Tasks,
    Calculator,
    Events,
    Devices,
    Disks,
    Player,
}

pub const PARTS: [Part; 11] = [
    Part::Shell,
    Part::WindowsSearch,
    Part::FileTables,
    Part::Tool(Tool::Notepad),
    Part::Tool(Tool::Registry),
    Part::Tool(Tool::Tasks),
    Part::Tool(Tool::Calculator),
    Part::Tool(Tool::Events),
    Part::Tool(Tool::Devices),
    Part::Tool(Tool::Disks),
    Part::Tool(Tool::Player),
];

impl Tool {
    pub const fn app_id(self) -> &'static str {
        match self {
            Self::Notepad => "Phytoritas.TsutaWin.notepad",
            Self::Registry => "Phytoritas.TsutaWin.registry",
            Self::Tasks => "Phytoritas.TsutaWin.tasks",
            Self::Calculator => "Phytoritas.TsutaWin.calculator",
            Self::Events => "Phytoritas.TsutaWin.events",
            Self::Devices => "Phytoritas.TsutaWin.devices",
            Self::Disks => "Phytoritas.TsutaWin.disks",
            Self::Player => "Phytoritas.TsutaWin.player",
        }
    }

    pub fn from_app_id(id: &str) -> Option<Self> {
        PARTS.into_iter().find_map(|part| match part {
            Part::Tool(tool) if tool.app_id().eq_ignore_ascii_case(id) => Some(tool),
            _ => None,
        })
    }

    /// Group icon resource in tsuta-tools.exe. Shortcuts and DefaultIcon use its negative.
    pub const fn icon_id(self) -> u16 {
        match self {
            Self::Notepad => 101,
            Self::Registry => 102,
            Self::Tasks => 103,
            Self::Calculator => 104,
            Self::Events => 105,
            Self::Devices => 106,
            Self::Disks => 107,
            Self::Player => 108,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Notepad => "notepad",
            Self::Registry => "registry",
            Self::Tasks => "tasks",
            Self::Calculator => "calculator",
            Self::Events => "events",
            Self::Devices => "devices",
            Self::Disks => "disks",
            Self::Player => "player",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        PARTS.into_iter().find_map(|part| match part {
            Part::Tool(tool) if tool.name() == name => Some(tool),
            _ => None,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct State {
    bits: u16,
    repair: bool,
    shared_search: bool,
}

impl State {
    const MACHINE: u16 = (1 << PARTS.len()) - 2;

    /// A previous request was interrupted or needs the protected files reinstalled.
    pub fn needs_repair(&self) -> bool {
        self.repair
    }

    /// Another account still wants Windows Search off on this computer.
    pub fn shared_search(&self) -> bool {
        self.shared_search
    }

    fn set(&mut self, part: Part, enabled: bool) {
        if enabled {
            self.bits |= part.bit();
        } else {
            self.bits &= !part.bit();
        }
    }

    pub fn enabled(&self, part: Part) -> bool {
        self.bits & part.bit() != 0
    }
}

impl Part {
    fn bit(self) -> u16 {
        1 << PARTS.iter().position(|&part| self == part).unwrap()
    }
}

pub fn state() -> io::Result<State> {
    let (mut current, installed) = machine::inspect()?;
    let (shell, repair) = local::inspect(installed.as_ref())?;
    current.set(Part::Shell, shell);
    current.repair |= repair || (installed.is_none() && machine::remnants()?);
    Ok(current)
}

/// A set of switches, applied off the UI thread. Unmentioned choices survive.
pub fn change(wishes: &[(Part, bool)]) -> io::Result<()> {
    apply(wishes, Operation::Apply)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Apply,
    Refresh,
    Forget,
}

fn apply(wishes: &[(Part, bool)], operation: Operation) -> io::Result<()> {
    let _lock = machine::Lock::acquire(&windows::user()?)?;
    let shell = wishes.iter().rev().find(|(part, _)| *part == Part::Shell).map(|(_, on)| *on);
    if shell.is_some() && wishes.iter().all(|(part, _)| *part == Part::Shell) {
        return local::update(shell, None, operation);
    }
    let (before, mut install) = machine::inspect()?;
    let mut wanted = before;
    for &(part, on) in wishes {
        wanted.set(part, on);
    }
    let bits = wanted.bits & State::MACHINE;
    // A failed upgrade can leave a healthy but *older* protected tool behind.
    // An Apply with no changes repairs registration against the current bundle,
    // rather than pointing new icon IDs at that old program.
    let refresh_bundle =
        install.is_some() && (operation == Operation::Refresh || (wishes.is_empty() && local::inspect(install.as_ref())?.1));
    if before.bits != bits || before.repair || refresh_bundle || (bits == 0 && machine::remnants()?) {
        install = machine::setup(bits)?;
    }
    let handlers = local::update(None, install.as_ref(), operation);
    if before.bits != bits || before.repair {
        local::changed();
    }
    handlers?;
    // The host switches desktops only on success. Never change sign-in before the other work is done.
    if shell.is_some() {
        local::update(shell, None, operation)?;
    }
    Ok(())
}

/// Only accept complete commands. Unknown flags belong to the host program.
pub fn serve() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next()?;
    let result = match command.to_str()? {
        "--apply-components" => {
            let sid = args.next();
            let bits = args.next().and_then(|arg| arg.to_str()?.parse::<u16>().ok());
            match (sid.as_ref().and_then(|s| s.to_str()), bits, args.next()) {
                (Some(owner), Some(bits), None) => machine::apply(owner, bits),
                _ => Err(io::ErrorKind::InvalidInput.into()),
            }
        }
        "--refresh-components" if args.next().is_none() => apply(&[], Operation::Refresh),
        "--offer-notepad" if args.next().is_none() => {
            let offer =
                local::current_setup() && settings::notepad_registered() && settings::needs_choice(settings::notepad_defaults());
            return Some(if offer { ExitCode::SUCCESS } else { ExitCode::FAILURE });
        }
        "--choose-notepad" if args.next().is_none() => {
            if !local::current_setup() {
                return Some(ExitCode::FAILURE);
            }
            settings::choose_notepad()
        }
        _ => return None,
    };
    Some(match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Windows components: {error}");
            ExitCode::FAILURE
        }
    })
}

pub fn forget() -> io::Result<()> {
    apply(&PARTS.map(|part| (part, false)), Operation::Forget)
}

pub fn reader_allowed(owner: &str) -> bool {
    machine::reader_allowed(owner).unwrap_or(false)
}

#[test]
fn every_switch_and_command_has_one_identity() {
    let mut state = State::default();
    for (index, part) in PARTS.into_iter().enumerate() {
        assert!(!state.enabled(part));
        state.set(part, true);
        assert_eq!(state.bits.count_ones() as usize, index + 1);
        assert_eq!(part.bit() & State::MACHINE != 0, part != Part::Shell);
        if let Part::Tool(tool) = part {
            assert_eq!(Tool::parse(tool.name()), Some(tool));
            assert_eq!(Tool::from_app_id(tool.app_id()), Some(tool));
            assert_eq!(tool.icon_id(), 98 + index as u16);
        }
    }
}
