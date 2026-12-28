#![windows_subsystem = "windows"]

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use tsuta_trellis::choosing::{Question, browser};
use tsuta_trellis::system::{self, Setting};
use tsuta_trellis::window::{self, Wish};

/// What a start is for.
enum Asked {
    Window(Wish),
    /// Another program needs a folder.
    Folder(Question),
    /// The Trellis that runs should end.
    End,
}

fn main() -> ExitCode {
    if std::env::args_os().nth(1).as_deref() == Some(OsStr::new("--browser-picker")) {
        let Some(request) = browser::BrowserRequest::parse(std::env::args_os().skip(2)) else {
            return ExitCode::from(2);
        };
        let answer = window::browser_picker(request);
        return ExitCode::from(browser::reply(answer, std::io::stdout().lock()));
    }
    if std::env::args_os().nth(1).as_deref() == Some(OsStr::new("--properties")) {
        let given: Vec<_> = std::env::args_os().skip(2).map(PathBuf::from).collect();
        let paths = if given.is_empty() { trellis_actions::desktop::property_paths() } else { Ok(given) };
        return match paths {
            Ok(paths) if paths.iter().all(|p| p.is_absolute()) => ExitCode::from(u8::from(window::properties(paths).is_err())),
            _ => ExitCode::FAILURE,
        };
    }
    // Installer requests never open a window or go through the running instance.
    if std::env::args_os().len() == 2 {
        let result = match std::env::args_os().nth(1).as_deref().and_then(OsStr::to_str) {
            Some("--take-folders") => Some(system::set(Setting::Folders, true)),
            Some("--take-win-e") => Some(system::set(Setting::WinE, true)),
            Some("--forget") => Some(system::forget()),
            _ => None,
        };
        if let Some(result) = result {
            return ExitCode::from(u8::from(result.is_err()));
        }
    }
    // Foreign documents are read in a process of their own.
    if trellis_files::serve_pages() {
        return ExitCode::SUCCESS;
    }
    window::report_crashes();
    match asked() {
        Asked::Window(wish) => match window::run(wish) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => panic!("{error}"),
        },
        Asked::Folder(question) => answer(window::choose(question)),
        Asked::End => match window::end_the_other() {
            Ok(true) => ExitCode::SUCCESS,
            _ => ExitCode::from(1),
        },
    }
}

/// Writes the path to the pipe of the program that asked, and nothing when the user called it off. With any other
/// code than these two it helps itself.
fn answer(chosen: windows::core::Result<Option<PathBuf>>) -> ExitCode {
    let write = |folder: &Path| {
        let mut pipe = std::io::stdout();
        folder.to_str().is_some_and(|text| pipe.write_all(text.as_bytes()).and_then(|()| pipe.flush()).is_ok())
    };
    match chosen {
        Ok(Some(folder)) if write(&folder) => ExitCode::SUCCESS,
        Ok(None) => ExitCode::from(1),
        _ => ExitCode::from(2),
    }
}

/// tsuta-trellis.exe [--tray] [--last-tabs] [--new-window | --new-tab] [--line N] [folder or file | --select paths...]
/// tsuta-trellis.exe --choose-folder [--owner window] [--start folder] [--recent folder]... [--title text] [--button text]
/// tsuta-trellis.exe --quit
fn asked() -> Asked {
    parse(std::env::args_os().skip(1))
}

fn parse(mut given: impl Iterator<Item = std::ffi::OsString>) -> Asked {
    let mut wish = Wish::default();
    let mut question = Question::default();
    let mut chooses = false;
    while let Some(part) = given.next() {
        let mut folder = || given.next().and_then(|folder| place(&folder)).map(PathBuf::from);
        match part.to_str() {
            Some("--new-tab") => wish.new_tab = true,
            Some("--new-window") => wish.new_tab = false,
            Some("--select") => {
                wish.selected = given.map(PathBuf::from).filter(|path| path.is_absolute()).collect();
                break;
            }
            Some("--tray") => wish.hidden = true,
            Some("--last-tabs") => wish.last_tabs = true,
            Some("--quit") => return Asked::End,
            Some("--choose-folder") => chooses = true,
            Some("--start") => question.start = folder(),
            Some("--recent") => question.recent.extend(folder()),
            Some("--owner") => question.owner = given.next().and_then(|window| window.to_str()?.parse().ok()),
            Some("--title") => question.title = given.next().and_then(|text| text.into_string().ok()),
            Some("--button") => question.button = given.next().and_then(|text| text.into_string().ok()),
            Some("--line") => wish.line = given.next().and_then(|line| line.to_str()?.parse().ok()),
            _ if wish.place.is_none() => wish.place = place(&part),
            _ => {}
        }
    }
    if chooses { Asked::Folder(question) } else { Asked::Window(wish) }
}

#[test]
fn win_e_and_ordinary_launches_have_the_same_destination_but_explicit_tabs_survive() {
    let ask = |args: &[&str]| {
        let Asked::Window(wish) = parse(args.iter().copied().map(std::ffi::OsString::from)) else { panic!() };
        wish
    };
    assert_eq!(ask(&["--new-window"]), ask(&[]));
    assert_eq!(ask(&["--new-window", r"C:\한 곳"]), ask(&[r"C:\한 곳"]));
    assert_eq!(
        ask(&["--new-tab", "--select", r"C:\Downloads\a.pdf"]),
        Wish { new_tab: true, selected: vec![r"C:\Downloads\a.pdf".into()], ..Wish::default() }
    );
}

/// As a whole path, because an open window works somewhere else.
fn place(given: &OsStr) -> Option<String> {
    let text = given.to_string_lossy();
    // Windows turns "D:\" into D:" here.
    let repaired;
    let text = if let Some(path) = text.strip_suffix('"').filter(|_| !text.starts_with('"')) {
        repaired = format!("{path}\\");
        &repaired
    } else {
        text.trim_matches('"')
    };
    if text.is_empty() || text.starts_with("shell:") || text.starts_with('%') {
        return Some(text.to_owned());
    }
    let whole = std::path::absolute(text).ok()?;
    Some(whole.to_string_lossy().into_owned())
}

#[test]
fn shell_arguments_survive_the_quoting_of_roots_and_literal_names() {
    for (given, expected) in [
        ("D:\"", "D:\\"),
        ("\\\\server\\share\"", "\\\\server\\share\\"),
        (r"C:\가 나\[draft], %TEMP%\end", r"C:\가 나\[draft], %TEMP%\end"),
        (r"\\server\share\한 글", r"\\server\share\한 글"),
    ] {
        assert_eq!(place(OsStr::new(given)).as_deref(), Some(expected));
    }
    let long = format!("C:\\{}열기", "wide\\".repeat(64));
    assert_eq!(place(OsStr::new(&long)), Some(long));
}
