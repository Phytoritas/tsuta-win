//! Choices shared by the bar, desktop, Trellis and tools. Switches name Tsuta's part in each change.
//! In particular, WindowsSearch means that Tsuta has been asked to stop Windows indexing.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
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
}

impl State {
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
    Ok(State::default())
}

pub fn change(_wishes: &[(Part, bool)]) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn serve() -> Option<ExitCode> {
    None
}

pub fn forget() -> io::Result<()> {
    Ok(())
}

pub fn redirect(_program: &OsStr, _args: &[OsString]) -> io::Result<bool> {
    Ok(false)
}

pub fn redirect_command(_program: &OsStr, _arguments: &str, _directory: Option<&Path>, _elevated: bool) -> io::Result<bool> {
    Ok(false)
}

pub fn original(_tool: Tool, _args: &[OsString]) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
