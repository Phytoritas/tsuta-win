#![windows_subsystem = "windows"]

use std::process::ExitCode;
use tsuta_shell::bars::{BarOptions, Mode, watch_taskbar_if_asked};
use tsuta_shell::startup::Startup;
use tsuta_shell::windows::serve_looks;
use tsuta_ui::desk::BAR_HEIGHT;
use tsuta_win::engines::*;
use tsuta_win::host::{Host, Only, Options, Stand, is_running};
use tsuta_win::settings;

/// tsuta-win.exe [--trial [--edge top|bottom] | --appbar | --replace-bar] [--monitor number] [--no-keys]
/// tsuta-win.exe --quit | --forget
///
/// A trial bar lies above the other windows and changes nothing of Windows. It is the usual way as long as
/// TaskbarGlass runs or TSUTA_HOME is set. Monitors count from 1. The program ends with 2 when another one runs
/// for the same folder, and with 3 when Windows did not let it start. With --forget it only takes back what
/// Windows knows about it, before it is removed. --folder-icons and --forget-folder-icons are the steps that need an
/// administrator, and the program calls itself with them when the user has chosen a colour for folders.
fn main() -> ExitCode {
    if let Some(result) = tsuta_takeover::serve() {
        return result;
    }
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--read-tables")) {
        let owner = args.next();
        let allowed =
            owner.as_ref().and_then(|id| id.to_str()).filter(|id| args.next().is_none() && tsuta_takeover::reader_allowed(id));
        return match allowed {
            Some(id) if tsuta_index::tables::serve(id).is_ok() => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }
    // The same program also reads foreign documents, looks up icons and brings the taskbar back, each in a process of its own.
    if trellis_actions::desktop::serve() || trellis_files::serve_pages() || serve_looks() || watch_taskbar_if_asked() {
        return ExitCode::SUCCESS;
    }
    let given: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| given.iter().any(|word| word == name);
    trellis_files::keep_shell_apart();
    let value = |name: &str| given.iter().position(|word| word == name).and_then(|place| given.get(place + 1));
    let ended = |well: bool| if well { ExitCode::SUCCESS } else { ExitCode::from(1) };
    if has(SET_UP_FOLDER_ICONS) {
        return ended(value(SET_UP_FOLDER_ICONS).is_some_and(|user| set_up_folder_icons(user)));
    }
    if has(REMOVE_FOLDER_ICONS) {
        return ended(remove_folder_icons());
    }
    let home = settings::home();
    if has("--forget") {
        let Ok(Some(_only)) = Only::claim(&home) else { return ExitCode::from(2) };
        let trial = has("--trial") || std::env::var_os("TSUTA_HOME").is_some();
        if !trial && tsuta_takeover::forget().is_err() {
            return ExitCode::FAILURE;
        }
        let wall = forget_wallpaper(&home, has("--trial"));
        let colours = forget_colours(&home, has("--trial"));
        let folders = forget_folder_icons(&home, has("--trial"));
        let taskbar = has("--trial") || tsuta_shell::bars::give_back_taskbar(&home);
        let startup = Startup::of_this(PROGRAM).is_none_or(|startup| startup.forget().is_ok());
        return ended(startup && wall && colours && folders && taskbar);
    }
    if has("--quit") {
        return ended(Only::end_the_other(&home));
    }
    let Ok(Some(only)) = Only::claim(&home) else { return ExitCode::from(2) };

    let real = has("--appbar") || has("--replace-bar");
    let trial = has("--trial") || !real && (is_running("TaskbarGlass") || std::env::var_os("TSUTA_HOME").is_some());
    if trial {
        // Trial has no Bars service to finish a previous run's recovery.
        tsuta_shell::bars::recover_taskbar(&home);
    }
    let at_bottom = value("--edge").is_some_and(|edge| edge == "bottom");
    let options = Options {
        stand: if trial { Stand::Trial { at_bottom } } else { Stand::Reserved },
        monitor: value("--monitor").and_then(|number| number.parse::<usize>().ok()).and_then(|number| number.checked_sub(1)),
        keys: !has("--no-keys"),
    };
    let mode = if has("--replace-bar") { Mode::Instead } else { Mode::Beside };
    let bars = BarOptions { height: BAR_HEIGHT as i32, mode };
    let shell = tsuta_shell::Options { bars, ..Default::default() };
    let started = Host::start(options, |window| {
        let (mut engines, state) = Engines::start(window, tsuta_win::glass::WM_NEWS, &home, shell, !trial)?;
        engines.keys = !has("--no-keys");
        Ok((Box::new(engines), state))
    });
    match started {
        Ok(mut host) => {
            host.run(Some(only.quit));
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::from(3),
    }
}
