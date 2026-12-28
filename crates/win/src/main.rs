#![windows_subsystem = "windows"]

use std::os::windows::io::BorrowedHandle;
use std::process::ExitCode;
use tsuta_shell::bars::{BarOptions, Mode, watch_taskbar_if_asked};
use tsuta_shell::desktop;
use tsuta_shell::startup::Startup;
use tsuta_shell::windows::serve_looks;
use tsuta_ui::desk::BAR_HEIGHT;
use tsuta_win::engines::*;
use tsuta_win::host::{Host, Only, Options, Stand, is_running};
use tsuta_win::settings;

/// tsuta-win.exe [--trial [--edge top|bottom] | --appbar | --replace-bar] [--monitor number] [--no-keys]
/// tsuta-win.exe --quit | --forget
/// tsuta-win.exe --shell | --shell-live | --leave-shell
/// tsuta-win.exe --open-settings ms-settings:display
/// tsuta-win.exe --open-settings appwiz.cpl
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
    if tsuta_win::pc::serve_preview() {
        return ExitCode::SUCCESS;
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
    if matches!(given.first().map(String::as_str), Some("--open-settings" | "--windows-settings")) {
        let [command, uri] = given.as_slice() else { return ExitCode::FAILURE };
        return ended(if command == "--open-settings" {
            tsuta_win::settings_visit::route(uri)
        } else {
            tsuta_win::settings_visit::open(uri)
        });
    }
    if let [command, pid] = given.as_slice()
        && command == "--watch-shell"
    {
        return ended(pid.parse().is_ok_and(|pid| desktop::watch(pid, &settings::home()).is_ok()));
    }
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
        if !trial && let Err(error) = tsuta_takeover::forget() {
            eprintln!("Restoring Windows components: {error}");
            return ExitCode::FAILURE;
        }
        let wall = forget_wallpaper(&home, has("--trial"));
        let colours = forget_colours(&home, has("--trial"));
        let folders = forget_folder_icons(&home, has("--trial"));
        let taskbar = has("--trial") || tsuta_shell::bars::give_back_taskbar(&home);
        let startup = Startup::of_this(PROGRAM).is_none_or(|startup| startup.forget().is_ok());
        let done = startup && wall && colours && folders && taskbar;
        if !done {
            eprintln!(
                "Restoring Windows settings: startup={startup} wallpaper={wall} colours={colours} folders={folders} taskbar={taskbar}"
            );
        }
        return ended(done);
    }
    if has("--quit") && !desktop::running() {
        return ended(Only::end_the_other(&home));
    }
    if given == ["--leave-shell"] || has("--quit") {
        let Ok(_returning) = Only::returning(&home) else { return ExitCode::FAILURE };
        if desktop::return_to_explorer(|| Only::end_the_other(&home)).is_err() {
            return ExitCode::from(1);
        }
        if has("--quit") {
            return ExitCode::SUCCESS;
        }
        return ended(match Only::claim(&home) {
            Ok(Some(only)) => {
                drop(only);
                desktop::start_bar().is_ok()
            }
            Ok(None) => true,
            Err(_) => false,
        });
    }
    let at_logon = given == ["--shell"];
    let recovery = match given.as_slice() {
        [command, pid] if command == "--shell-recover" => pid.parse::<u32>().ok(),
        _ => None,
    };
    let desktop_mode = at_logon || recovery.is_some() || given == ["--shell-live"];
    let starting = if desktop_mode {
        match Only::starting_desktop() {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => return ExitCode::SUCCESS,
            Err(_) => {
                if at_logon && desktop::unclaimed() {
                    let _ = desktop::restore();
                }
                return ExitCode::from(3);
            }
        }
    } else {
        None
    };
    let sign_in = at_logon && desktop::unclaimed();
    if desktop_mode {
        if desktop::running() {
            return ExitCode::SUCCESS;
        }
        if at_logon && Only::returning_now(&home) {
            // A new sign-in command from Windows while Settings or Setup
            // is returning to Explorer must not immediately take it back.
            return ended(desktop::restore().is_ok());
        }
        if at_logon && desktop::shift() {
            return ended(desktop::restore().is_ok());
        }
        if !Only::end_the_other(&home) {
            if sign_in {
                let _ = desktop::restore();
            }
            return ExitCode::from(2);
        }
    }
    let Ok(Some(only)) = Only::claim(&home) else {
        if sign_in {
            let _ = desktop::restore();
        }
        return ExitCode::from(2);
    };
    let mut session = if desktop_mode {
        let quit = unsafe { BorrowedHandle::borrow_raw(only.quit.0) };
        prepare_desktop(&home);
        match desktop::Session::start(&home, recovery, quit) {
            Ok(session) => Some(session),
            Err(error) => {
                eprintln!("Desktop startup failed ({:?})", error.raw_os_error());
                // Exit Explorer may have been refused. Keep the switches
                // accessible in the same bar that launched the handoff.
                if given == ["--shell-live"] && desktop::explorer_owns_desktop() {
                    drop(only);
                    let _ = desktop::start_bar();
                }
                return ExitCode::from(3);
            }
        }
    } else {
        None
    };

    // GetShellWindow now identifies this process without the transient gate.
    drop(starting);
    let real = desktop_mode || has("--appbar") || has("--replace-bar");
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
    let mode = if desktop_mode || has("--replace-bar") { Mode::Instead } else { Mode::Beside };
    let bars = BarOptions { height: BAR_HEIGHT as i32, mode };
    let shell = tsuta_shell::Options { bars, ..Default::default() };
    let started = Host::start(options, |window| {
        let (mut engines, state) = Engines::start(window, tsuta_win::glass::WM_NEWS, &home, shell, !trial)?;
        engines.keys = !has("--no-keys");
        Ok((Box::new(engines), state))
    });
    match started {
        Ok(mut host) => {
            if let Some(session) = &mut session {
                if host.run_desktop(only.quit, session, sign_in).is_err() {
                    return ExitCode::from(3);
                }
            } else {
                host.run(Some(only.quit));
            }
            drop(host);
            ended(session.is_none_or(|session| session.leave().is_ok()))
        }
        Err(_) => ExitCode::from(3),
    }
}
