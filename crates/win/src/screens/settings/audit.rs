//! Walk both languages without starting a Windows tool, reading personal
//! data or posting a setting. A working Windows exit alone is not a screen.
use super::*;
use crate::deeds::windows::{ENTRIES, settings_command};
use crate::session::Action;
use trellis_words::Language;

#[test]
fn every_settings_route_has_a_named_screen_and_no_implicit_windows_exit() {
    for language in [Language::Korean, Language::English] {
        let _turn = words::speak(language);
        let state = crate::demo::state(false);
        let mut visited = Vec::new();
        let mut routes = 0;
        let mut readers = 0;
        for entry in ENTRIES {
            let action = entry.action;
            let command = match action {
                Action::Page(id) => format!("ms-settings:{id}"),
                Action::Applet(id) if id.starts_with("Microsoft.") => format!("control /name {id}"),
                Action::Applet(id) => id.to_owned(),
                Action::Tool("control.exe") => "control".to_owned(),
                _ => continue,
            };
            let page = catalog::target(action).expect(&command);
            let resolved = settings_command(&command).expect(&command);
            assert_eq!(catalog::target(resolved), Some(page), "{command}");
            assert!(!page.name().trim().is_empty(), "{command}");
            routes += 1;
            if visited.contains(&page) {
                continue;
            }
            visited.push(page);
            let mut pane = Pane {
                page,
                snapshot: pc::Snapshot::sample(false),
                preferences: preferences::Values::sample(),
                ..Pane::default()
            };
            if page == Page::Software {
                pane.software.accept(software::samples());
            }
            let rows = pane.contents(&state);
            let reads = inspection::reads_status(page);
            readers += usize::from(reads);
            let mut local = 0;
            let mut exits = 0;
            let mut linked = 0;
            for row in rows.iter().filter(|r| r.enabled()) {
                assert!(!row.name.trim().is_empty(), "{command} has an unlabeled action");
                if row.external() {
                    let Act::Send(request) = &row.act else { unreachable!() };
                    assert!(destination(request).is_none(), "{command} leads back into Settings");
                    exits += 1;
                } else if let Act::Go(next) = row.act {
                    assert_ne!(next, page, "{command}");
                    assert!(!next.name().trim().is_empty(), "{command}");
                    linked += 1;
                } else {
                    local += 1;
                }
            }
            assert!(reads || linked + local > 0, "{command} has only a Windows exit");
            if language == Language::Korean {
                println!("CATALOG|{command}|{}|{page:?}|{local}|{linked}|{exits}|{reads}", page.name());
            }
        }
        println!("ROUTES {routes}, SCREENS {}, STATUS {readers}", visited.len());
    }
}
