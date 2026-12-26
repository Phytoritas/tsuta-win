//! On a spare desktop with Tsuta Win closed. Use the mouse, Menu key or Shift+F10.
//! Input lines include "state", "off", "on", "small", "medium", "large", "name desc",
//! "size", "type", "date", "icons on", "align off", "auto on", "refresh", "all",
//! "rename", "rename <absolute path>", "windows" and "quit". The example never writes item names.

use std::io::BufRead;
use std::sync::{Arc, Mutex};
use tsuta_shell::bars::Mode;
use tsuta_shell::desk_menu::{Action, DeskMenu, Menu, Size, Sort};
use tsuta_shell::{Event, Options, Service, Shell};

fn act(words: &[&str], last: Option<&Menu>) -> Option<Action> {
    let flag = |word: &str| match word {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    };
    match words {
        ["small"] => Some(Action::Size(Size::Small)),
        ["medium"] => Some(Action::Size(Size::Medium)),
        ["large"] => Some(Action::Size(Size::Large)),
        [key, direction @ ..]
            if matches!(direction, [] | ["desc"])
                && matches!(*key, "name" | "size" | "type" | "date") =>
        {
            let sort = match *key {
                "name" => Sort::Name,
                "size" => Sort::Size,
                "type" => Sort::Type,
                _ => Sort::Date,
            };
            Some(Action::Sort(sort, !direction.is_empty()))
        }
        ["icons", value] => Some(Action::Icons(flag(value)?)),
        ["align", value] => Some(Action::Align(flag(value)?)),
        ["auto", value] => Some(Action::AutoArrange(flag(value)?)),
        ["refresh"] => Some(Action::Refresh),
        ["all"] => Some(Action::SelectAll),
        ["rename"] => match last?.items.as_slice() {
            [item] => Some(Action::Rename(item.path.clone())),
            _ => None,
        },
        ["windows"] => Some(Action::Windows(last?.at)),
        _ => None,
    }
}

fn watching(shell: &Shell) -> bool {
    shell.desk_menu().is_some_and(DeskMenu::watching)
}

fn state(shell: &Shell) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::Input::{GetRegisteredRawInputDevices, RAWINPUTDEVICE};
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        let target = WindowFromPoint(point);
        let mut devices = [RAWINPUTDEVICE::default(); 16];
        let mut count = devices.len() as u32;
        let read = GetRegisteredRawInputDevices(
            Some(devices.as_mut_ptr()),
            &mut count,
            size_of::<RAWINPUTDEVICE>() as u32,
        );
        let mouse =
            read != u32::MAX && devices.iter().any(|d| d.usUsagePage == 1 && d.usUsage == 2);
        println!(
            "State watching={} raw={mouse} point={},{} under={} top={} front={} shell={}",
            watching(shell),
            point.x,
            point.y,
            target.0 as usize,
            GetAncestor(target, GA_ROOT).0 as usize,
            GetForegroundWindow().0 as usize,
            GetShellWindow().0 as usize
        );
    }
}

fn main() {
    let last = Arc::new(Mutex::new(None));
    let target = last.clone();
    let sink = Arc::new(move |event| match event {
        Event::DeskMenu(menu) => {
            let (at, keyboard, count, view) = (menu.at, menu.keyboard, menu.items.len(), menu.view);
            let special = menu.items.iter().filter(|item| item.virtual_item).count();
            let folders = menu.items.iter().filter(|item| item.folder).count();
            *target.lock().unwrap() = Some(menu);
            println!(
                "Menu at={at:?} keyboard={keyboard} count={count} virtual={special} folders={folders} {view:?}"
            );
        }
        Event::Refused { service, error } => println!("Refused {service:?} {:?}", error.code()),
        _ => {}
    });
    let mut options = Options::default();
    options.bars.mode = Mode::Instead;
    let folder = std::env::temp_dir().join("tsuta-shell-desktop-example");
    let mut shell = Shell::new(&folder, options, sink);
    shell.start(Service::Keys);
    shell.use_desk_menu(true);
    std::thread::sleep(std::time::Duration::from_millis(250));
    println!("Ready watching={}", watching(&shell));
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let words = line.split_whitespace().collect::<Vec<_>>();
        match words.as_slice() {
            ["quit"] => break,
            ["off"] => {
                shell.use_desk_menu(false);
                println!("Off");
            }
            ["on"] => {
                shell.use_desk_menu(true);
                println!("On");
            }
            ["state"] => state(&shell),
            words => {
                let rename = line
                    .strip_prefix("rename ")
                    .map(std::path::Path::new)
                    .filter(|path| path.is_absolute())
                    .map(|path| Action::Rename(path.to_owned()));
                if let Some(desktop) = shell.desk_menu()
                    && let Some(action) =
                        rename.or_else(|| act(words, last.lock().unwrap().as_ref()))
                {
                    desktop.act(action);
                    println!("Asked");
                } else {
                    println!("Rejected");
                }
            }
        }
    }
    shell.use_desk_menu(false);
    shell.stop(Service::Keys);
    println!("Stopped");
}
