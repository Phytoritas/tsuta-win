#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::ffi::OsString;
use std::process::ExitCode;
use tsuta_takeover::Tool;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
use windows::core::{HSTRING, w};

mod admin;
pub mod frame;

type Opening = Result<Option<Box<dyn frame::Tool>>, String>;

macro_rules! tools {
    ($($tool:ident => $module:ident),+ $(,)?) => {
        $(mod $module;)+
        fn open(tool: Tool, args: &[OsString]) -> Opening {
            match tool {
                $(Tool::$tool => $module::open(args),)+
            }
        }
    }
}

tools! {
    Notepad => notepad,
    Registry => registry,
    Tasks => tasks,
    Calculator => calculator,
    Events => events,
    Devices => devices,
    Disks => disks,
    Player => player,
}

#[derive(Debug, PartialEq)]
struct Start<'a> {
    tool: Tool,
    args: &'a [OsString],
    original: bool,
}

fn parse(args: &[OsString]) -> Option<Start<'_>> {
    let (first, rest) = args.split_first()?;
    let (name, rest, original) = if first == "--instead" {
        let [name, _, tail @ ..] = rest else {
            return None;
        };
        (name, tail, false)
    } else if first == "--original" {
        let (name, tail) = rest.split_first()?;
        (name, tail, true)
    } else {
        (first, rest, false)
    };
    Some(Start { tool: Tool::parse(&name.to_str()?.to_ascii_lowercase())?, args: rest, original })
}

fn launch(start: Start<'_>) -> Result<(), String> {
    if start.original {
        return tsuta_takeover::original(start.tool, start.args).map_err(|e| e.to_string());
    }
    let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(start.tool.app_id())) };
    // Printing, importing or exporting may finish without a window.
    let Some(startup) = frame::prepare(start.tool, start.args) else {
        return Ok(());
    };
    unsafe { OleInitialize(None) }.map_err(|e| e.to_string())?;
    let result = open(start.tool, start.args).and_then(|tool| match tool {
        Some(tool) => frame::run(tool, startup, start.tool).map_err(|e| e.to_string()),
        None => Ok(()),
    });
    unsafe {
        OleUninitialize();
    }
    result
}

fn main() -> ExitCode {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let Some(start) = parse(&args) else {
        return ExitCode::from(2);
    };
    let silent = start.tool == Tool::Registry
        && start.args.iter().any(|arg| arg.eq_ignore_ascii_case("/s") || arg.eq_ignore_ascii_case("/e"));
    match launch(start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            if !silent {
                unsafe {
                    MessageBoxW(None, &HSTRING::from(message), w!("Tsuta Tools"), MB_ICONERROR);
                }
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirected_unicode_arguments_exclude_only_the_original_program() {
        let args = ["--instead", "notepad", r"C:\Windows\notepad.exe", r"C:\한 글\a.txt"].map(OsString::from);
        assert_eq!(parse(&args), Some(Start { tool: Tool::Notepad, args: &args[3..], original: false }));
        assert!(parse(&args[..2]).is_none());
        let args = ["--original", "registry", "/e", "backup.reg"].map(OsString::from);
        assert_eq!(parse(&args), Some(Start { tool: Tool::Registry, args: &args[2..], original: true }));
    }
}
