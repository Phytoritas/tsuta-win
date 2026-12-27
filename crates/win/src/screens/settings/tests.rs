use super::*;
use crate::deeds::windows::ENTRIES;
use crate::session::Action;
use crate::shown::{Pressed, Shown};
use trellis_words::Language;
use tsuta_ui::{desk::BAR_HEIGHT, graphics::Device, layers::Stage};

#[test]
fn native_exits_cannot_route_back_to_the_hub() {
    for (command, page) in [
        (Command::WindowsSettings, Page::Home),
        (Command::System(Action::Page("")), Page::Home),
        (Command::System(Action::Tool("control.exe")), Page::Control),
        (Command::System(Action::Page("display")), Page::Display),
        (Command::System(Action::Page("sound")), Page::Sound),
        (Command::Link(Wish::Settings(tsuta_shell::system::links::Page::Energy)), Page::Power),
    ] {
        assert_eq!(destination(&command), Some(page));
    }
    for entry in ENTRIES {
        if let Action::Page(page) = entry.action {
            if page.is_empty() {
                continue;
            }
            assert!(catalog::group(entry.action).is_some());
            assert!(destination(&Command::System(Action::NativePage(page))).is_none());
        }
    }
    assert!(destination(&Command::System(Action::Applet(""))).is_none());
    assert!(destination(&Command::System(Action::NativePage(""))).is_none());
}

#[test]
fn search_finds_native_controls_and_system_pages_in_either_language() {
    for query in ["밝기", "refresh rate", "display settings", "화면 해상도"] {
        assert!(matches!(catalog::search(query)[0].act, Act::Go(Page::Display)), "{query}");
    }
    for query in ["마이크 권한", "microphone privacy", "Windows Defender Firewall", "제어판", "ncpa.cpl"] {
        assert!(!catalog::search(query).is_empty(), "{query}");
    }
    assert!(catalog::search("모르는설정abcxyz").is_empty());
    assert!(
        matches!(&catalog::search("ms-settings:DISPLAY")[0].act,Act::Send(command) if matches!(**command,Command::System(Action::NativePage("display"))))
    );
    assert!(catalog::search("ms-settings:display?not-allowlisted").is_empty());
}

#[test]
fn names_in_start_and_settings_agree_and_original_applets_stay_available() {
    use tsuta_index::{Date, Moment, Reader};
    let _turn = words::speak(Language::Korean);
    let now = Moment { date: Date { year: 2026, month: 12, day: 27 }, minute: 100 };
    let commands = crate::deeds::commands();
    let reader = Reader { now, folder: &|_| None, commands: &commands };
    let start =
        |query: &str| reader.read(query).commands.first().and_then(|found| crate::deeds::deed(found.id)).map(|deed| deed.command);
    for (query, page) in [
        ("설정", Page::Home),
        ("제어판", Page::Control),
        ("control.exe", Page::Control),
        ("마우스 속성", Page::Mouse),
        ("Mouse Properties", Page::Mouse),
        ("control mouse", Page::Mouse),
        ("키보드 속성", Page::Keyboard),
        ("Keyboard Properties", Page::Keyboard),
        ("소리 제어판", Page::Sound),
        ("Sound control panel", Page::Sound),
        ("전원 옵션", Page::Power),
        ("Power Options", Page::Power),
        ("기본 출력 장치", Page::Sound),
        ("Text cursor", Page::Access),
        ("시각 효과", Page::Access),
        ("설치된 앱", Page::Software),
        ("Installed desktop apps", Page::Software),
    ] {
        let command = start(query);
        assert_eq!(command.as_ref().and_then(destination), Some(page), "{query}: {command:?}");
        assert!(matches!(catalog::search(query)[0].act, Act::Go(target) if target==page), "{query}");
    }
    for (query, start_action) in [
        ("Windows 설정 열기", Action::NativePage("")),
        ("Windows 제어판", Action::Applet("")),
        ("main.cpl", Action::Applet("Microsoft.Mouse")),
        ("Windows 키보드 속성 열기", Action::Applet("Microsoft.Keyboard")),
        ("mmsys.cpl", Action::Applet("Microsoft.Sound")),
        ("powercfg.cpl", Action::Applet("Microsoft.PowerOptions")),
        ("기본 입력 장치", Action::Page("sound-defaultinputproperties")),
        ("텍스트 크기", Action::Page("easeofaccess-display")),
    ] {
        let command = start(query);
        assert!(matches!(command, Some(Command::System(action)) if action==start_action), "{query}: {command:?}");
        assert!(destination(command.as_ref().unwrap()).is_none());
        // Start routes a settings URI normally. A link inside the panel must
        // explicitly bypass routing, even if a native control is added later.
        let original = match start_action {
            Action::Page(name) => Action::NativePage(name),
            other => other,
        };
        assert!(
            matches!(&catalog::search(query)[0].act, Act::Send(c) if matches!(**c, Command::System(action) if action==original)),
            "{query}"
        );
    }
}

#[test]
fn the_system_menu_offers_both_hubs() {
    let _turn = words::speak(Language::Korean);
    let state = crate::demo::state(false);
    let menu = crate::session::system_menu(&state);
    let pages = menu.items.iter().filter_map(|item| item.command.as_ref().and_then(destination)).collect::<Vec<_>>();
    assert!(pages.contains(&Page::Home));
    assert!(pages.contains(&Page::Control));
}

struct Walk {
    state: State,
    shown: Shown,
    canvas: Canvas,
}

impl Walk {
    fn new(page: Page, w: f32, h: f32) -> Self {
        let part = Part::Settings(page);
        let state = crate::demo::state_of(Some(Screen::Settings), part, false);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let screen = Rect::new(0., 0., w, h);
        let room = Room { screen, work: screen, bar: Rect::new(0., 0., w, BAR_HEIGHT), ..Room::default() };
        let mut shown = Shown::new(
            Some(Screen::Settings),
            Screen::Settings.panel(),
            Stage::without_window(&canvas.device, 1.),
            room,
            1.,
            part,
        );
        shown.place(&state, &mut canvas);
        shown.ask(&state, &mut canvas, |p, cx| p.opened(cx));
        assert!(matches!(shown.orders.commands.pop(), Some(Command::Link(Wish::Open(true)))));
        assert!(shown.orders.jobs.is_empty());
        Self { state, shown, canvas }
    }
    fn key(&mut self, key: Key) {
        assert_eq!(self.shown.key(&self.state, &mut self.canvas, key, Mods::default()), Pressed::Done);
    }
    fn named(&self) -> Vec<Named> {
        self.shown.panel.names(&self.shown.view(&self.state))
    }
    fn click(&mut self, label: &str) {
        let at = self
            .named()
            .into_iter()
            .find(|n| n.name.starts_with(label))
            .unwrap_or_else(|| panic!("No control {label}"))
            .area
            .center();
        for pointer in [Pointer::Down(at, Button::Left, 1), Pointer::Up(at, Button::Left)] {
            self.shown.pointer(&self.state, &mut self.canvas, pointer, Mods::default());
        }
    }
    fn search(&mut self, query: &str) {
        assert!(self.shown.letters(&self.state, &mut self.canvas, query));
        self.key(Key::Enter);
    }
}

#[test]
fn typed_results_reach_native_pages_or_explicit_windows_destinations() {
    let _turn = words::speak(Language::Korean);
    let mut walk = Walk::new(Page::Home, 1080., 800.);
    walk.search("refresh rate");
    assert!(walk.named().iter().any(|n| n.name.contains("2560 × 1440")));
    walk.click("디스플레이 1");
    assert!(walk.named().iter().any(|n| n.role == Role::Entry(true) && n.name.contains("120 Hz")));
    walk.key(Key::Escape);
    walk.key(Key::Escape);
    assert!(!walk.shown.orders.close);
    walk.search("microphone privacy");
    assert!(matches!(walk.shown.orders.commands.pop(), Some(Command::System(Action::NativePage("privacy-microphone")))));
    assert!(walk.shown.orders.close);
}

#[test]
fn compact_rail_keyboard_page_scroll_and_close_do_not_need_a_mouse() {
    let _turn = words::speak(Language::English);
    let mut walk = Walk::new(Page::Home, 490., 380.);
    walk.key(Key::Function(6));
    walk.key(Key::End);
    walk.key(Key::Up);
    walk.key(Key::Enter);
    assert!(walk.named().iter().any(|n| n.name == "Control Panel" && n.role == Role::Entry(true)));
    walk.key(Key::Down);
    walk.key(Key::End);
    assert!(walk.named().iter().any(|n| n.role == Role::Button && n.name != "Back" && n.name != "Close" && n.name != "Refresh"));
    walk.key(Key::PageUp);
    walk.key(Key::Escape);
    walk.key(Key::Escape);
    assert!(walk.shown.orders.close);
    walk.shown.ask(&walk.state, &mut walk.canvas, |panel, cx| panel.closing(cx));
    assert!(matches!(walk.shown.orders.commands.pop(), Some(Command::Link(Wish::Open(false)))));
}

#[test]
fn installed_desktop_apps_filter_locally_by_name_and_publisher_and_keep_the_windows_exit() {
    let _turn = words::speak(Language::English);
    let mut walk = Walk::new(Page::Apps, 1100., 800.);
    walk.click("Installed desktop apps");
    assert_eq!(Page::Software.parent(), Page::Apps);
    let listed = |walk: &Walk, app: &str| walk.named().iter().any(|n| n.role == Role::Text && n.name.starts_with(app));
    let field =
        |walk: &Walk| walk.named().iter().any(|n| n.name == "Search by app or publisher" && matches!(n.role, Role::Field(_)));
    assert!(field(&walk));
    for (query, found, absent) in
        [("Tsuta Win", "Tsuta Win", "Paint"), ("phytoritas", "Tsuta Win", "Paint"), ("Microsoft", "Paint", "Tsuta Win")]
    {
        assert!(listed(&walk, found) && listed(&walk, absent));
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        assert_eq!(walk.shown.key(&walk.state, &mut walk.canvas, Key::Letter('F'), ctrl), Pressed::Done);
        assert!(walk.shown.letters(&walk.state, &mut walk.canvas, query));
        assert!(field(&walk) && listed(&walk, found) && !listed(&walk, absent), "{query}");
        assert!(!walk.named().iter().any(|n| n.name.starts_with("Installed apps")));
        walk.key(Key::Escape);
        assert!(!walk.shown.orders.close && walk.shown.orders.commands.is_empty());
    }
    assert!(listed(&walk, "Tsuta Win") && listed(&walk, "Paint"));
    assert!(walk.shown.orders.jobs.is_empty());
    walk.click("Installed apps");
    assert!(matches!(walk.shown.orders.commands.pop(), Some(Command::System(Action::NativePage("appsfeatures")))));
    assert!(walk.shown.orders.close);
}

#[test]
fn parent_of_a_shared_device_page_respects_the_path_into_it() {
    let _turn = words::speak(Language::English);
    for origin in [Page::Control, Page::Devices] {
        let mut walk = Walk::new(origin, 1100., 800.);
        for (name, setting) in [("Mouse", "Hide the pointer"), ("Keyboard", "Underline access")] {
            for keyboard in [false, true] {
                walk.click(name);
                assert!(walk.named().iter().any(|n| n.name.starts_with(setting)));
                if keyboard {
                    let alt = Mods { alt: true, ..Mods::default() };
                    assert_eq!(walk.shown.key(&walk.state, &mut walk.canvas, Key::Up, alt), Pressed::Done);
                } else {
                    walk.click("Parent settings");
                }
                // The rail alone can still show the same selected category on a child page.
                let controls = walk.named();
                assert!(controls.iter().any(|n| n.name == origin.name() && n.role == Role::Entry(true)), "{origin:?} → {name}");
                assert!(controls.iter().any(|n| n.name.starts_with(name) && n.role == Role::Button));
                assert!(!controls.iter().any(|n| n.name.starts_with(setting)));
                assert!(walk.shown.orders.commands.is_empty());
            }
        }
    }
}

#[test]
fn mixed_keyboard_and_pointer_controls_use_the_existing_sound_engine() {
    let _turn = words::speak(Language::English);
    let mut walk = Walk::new(Page::Home, 1100., 800.);
    walk.click("Sound");
    walk.key(Key::Down);
    walk.key(Key::End);
    assert!(matches!(walk.shown.orders.commands.pop(),Some(Command::Volume(v)) if v==1.));
    walk.click("Mute");
    assert!(matches!(walk.shown.orders.commands.pop(),Some(Command::Mute(on)) if on!=walk.state.sounds.muted));
    walk.click("Close");
    assert!(walk.shown.orders.close);
}

#[test]
fn an_offscreen_example_never_runs_a_preferences_power_or_mode_writer() {
    let _turn = words::speak(Language::English);
    for page in [Page::Mouse, Page::Keyboard, Page::Power, Page::Modes(0), Page::Access] {
        let mut walk = Walk::new(page, 1100., 800.);
        match page {
            Page::Mouse => walk.click("Hide the pointer"),
            Page::Keyboard => walk.click("Underline access"),
            Page::Power => walk.click("Power saver"),
            Page::Access => walk.click("Animation effects"),
            _ => {
                walk.key(Key::Down);
                walk.key(Key::Enter);
            }
        }
        assert!(walk.shown.orders.jobs.is_empty());
        assert!(matches!(walk.shown.orders.commands.as_slice(), [Command::Say(_)]), "{page:?}");
    }
}

#[test]
fn cancelling_a_syllable_does_not_close_the_hub_and_notepad_keeps_the_registered_app_query() {
    let _turn = words::speak(Language::Korean);
    let mut walk = Walk::new(Page::Home, 1080., 800.);
    assert!(walk.shown.compose(&walk.state, &mut walk.canvas, "시"));
    walk.key(Key::Escape);
    assert!(!walk.shown.orders.close);
    walk.search("markdown");
    walk.click("츠타 메모장 기본 앱");
    assert!(matches!(
        walk.shown.orders.commands.pop(),
        Some(Command::System(Action::NativePage(tsuta_takeover::settings::NOTEPAD_PAGE)))
    ));
    assert!(walk.shown.orders.close);
}

#[test]
fn every_registered_system_destination_is_explicitly_available_in_the_hub() {
    let _turn = words::speak(Language::English);
    let state = crate::demo::state(false);
    for entry in ENTRIES {
        let Some(page) = catalog::group(entry.action) else { continue };
        let pane = Pane { page, ..Pane::default() };
        let action = match entry.action {
            Action::Page(id) => Action::NativePage(id),
            other => other,
        };
        assert!(
            pane.contents(&state)
                .iter()
                .any(|r| matches!(&r.act,Act::Send(c) if matches!(**c,Command::System(target) if target==action))),
            "{action:?}"
        );
    }
    assert!(!open_applet("../unknown.cpl"));
    assert!(!open_applet("Microsoft.Invalid"));
}
