use super::*;
use crate::demo;
use crate::screens::Screen;
use crate::shown::{Pressed, Shown};
use crate::state::Part;
use crate::words;
use trellis_actions::desktop::Entry;
use trellis_words::Language;
use tsuta_ui::graphics::Device;
use tsuta_ui::layers::Stage;

fn menu(which: &str) -> (State, Arc<Menu>) {
    let mut state = demo::state(false);
    let Command::DesktopMenu(boxed) = demo::desktop(&mut state, which, (960, 540)) else { unreachable!() };
    let menu: Arc<Menu> = Arc::from(boxed);
    state.desktop = Some(menu.clone());
    (state, menu)
}

fn room(width: f32, height: f32, x: f32, y: f32) -> Room {
    let screen = Rect::new(0.0, 0.0, width, height);
    let bar = Rect { h: 38.0, ..screen };
    let anchor = Some(Rect::new(x, y, 0.0, 0.0));
    Room { bar, work: screen, screen, anchor, ..Room::default() }
}

struct Walk {
    state: State,
    panel: Shown,
    canvas: Canvas,
}

impl Walk {
    fn new(which: &str) -> Self {
        let (state, _) = menu(which);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let stage = Stage::without_window(&canvas.device, 1.0);
        let screen = Screen::Desktop;
        let room = room(960., 540., 954., 534.);
        let mut panel = Shown::new(Some(screen), screen.panel(), stage, room, 1.0, Part::Usual);
        panel.place(&state, &mut canvas);
        panel.layers(&state, &mut canvas);
        panel.ask(&state, &mut canvas, |p, cx| p.opened(cx));
        assert!(panel.orders.jobs.is_empty());
        Self { state, panel, canvas }
    }

    fn press(&mut self, key: Key) {
        assert_eq!(self.panel.key(&self.state, &mut self.canvas, key, Mods::default()), Pressed::Done);
        self.panel.place(&self.state, &mut self.canvas);
    }

    fn names(&self) -> Vec<Named> {
        self.panel.panel.names(&self.panel.view(&self.state))
    }

    fn at(&self, name: &str) -> Point {
        self.names().into_iter().find(|row| row.name == name).unwrap_or_else(|| panic!("missing {name}")).area.center()
    }

    fn pointer(&mut self, event: Pointer) {
        self.panel.pointer(&self.state, &mut self.canvas, event, Mods::default());
    }

    fn wait(&mut self) {
        self.panel.ask(&self.state, &mut self.canvas, |panel, cx| {
            cx.view.now += Duration::from_secs(1);
            panel.woke(cx);
        });
        self.panel.place(&self.state, &mut self.canvas);
    }

    fn shows(&self, name: &str) -> bool {
        self.names().iter().any(|row| row.name == name)
    }
}

#[test]
fn the_menu_key_selects_view_and_escape_goes_up_one_level() {
    let _turn = words::speak(Language::English);
    let mut walk = Walk::new("keyboard");
    assert_eq!(walk.names()[0].name, "View");
    walk.press(Key::Right);
    assert!(walk.at("Large icons").x < walk.at("View").x);
    assert!(walk.names().iter().any(|row| row.name == "Medium icons" && row.role == Role::Entry(true)));
    walk.press(Key::Escape);
    assert!(!walk.names().iter().any(|row| row.name == "Medium icons"));
    walk.press(Key::Letter('O'));
    walk.press(Key::Enter);
    walk.press(Key::End);
    walk.press(Key::Enter);
    assert!(matches!(walk.panel.orders.commands.as_slice(), [Command::DesktopAction(Action::Sort(_, true))]));
    assert!(walk.panel.orders.close);
}

#[test]
fn desktop_settings_stay_in_one_tsuta_pane_even_after_shell_verbs_arrive() {
    use crate::screens::settings::Page;
    let _turn = words::speak(Language::English);
    let (state, menu) = menu("");
    let verbs = ["display", "displaysettings", "personalize", "personalization"].map(|verb| Entry {
        verb: verb.into(),
        enabled: true,
        ..Entry::default()
    });
    for extra in [&[][..], &verbs[..]] {
        let entries = rows(&menu, extra, state.dark, false);
        for (name, page) in [("Display settings", Page::Display), ("Personalize", Page::Appearance)] {
            let mut matches = entries.iter().filter(|r| r.text == name);
            let Choice::Run(command) = &matches.next().unwrap().choice else { panic!("not an internal command") };
            assert!(matches!(**command, Command::Open(Screen::Settings, Part::Settings(p)) if p == page));
            assert!(matches.next().is_none());
            let mut walk = Walk::new("");
            let at = walk.at(name);
            walk.pointer(Pointer::Down(at, Button::Left, 1));
            walk.pointer(Pointer::Up(at, Button::Left));
            assert!(
                matches!(walk.panel.orders.commands.as_slice(), [Command::Open(Screen::Settings, Part::Settings(p))] if *p == page)
            );
            assert!(walk.panel.orders.close);
        }
        assert!(
            !entries.iter().any(
                |e| matches!(&e.choice, Choice::More(menu) if menu.iter().any(|row| matches!(row.choice, Choice::Other(_))))
            )
        );
    }
}

#[test]
fn pointing_opens_a_list_only_after_the_short_wait() {
    let _turn = words::speak(Language::English);
    let mut walk = Walk::new("");
    let view = walk.at("View");
    walk.pointer(Pointer::Move(view));
    let due = walk.panel.orders.wake.unwrap();
    assert!(!walk.names().iter().any(|row| row.name == "Small icons"));
    walk.panel.ask(&walk.state, &mut walk.canvas, |panel, cx| {
        cx.view.now = due;
        panel.woke(cx);
    });
    walk.panel.place(&walk.state, &mut walk.canvas);
    let small = walk.at("Small icons");
    walk.pointer(Pointer::Down(small, Button::Left, 1));
    walk.pointer(Pointer::Up(small, Button::Left));
    assert!(matches!(
        walk.panel.orders.commands.as_slice(),
        [Command::DesktopAction(Action::Size(tsuta_shell::desk_menu::Size::Small))]
    ));
}

// Near this corner the lists open to the left, so the corner of the window moves with them.
#[test]
fn a_resting_pointer_never_opens_a_closed_list_again() {
    let _turn = words::speak(Language::English);
    let mut walk = Walk::new("");
    let view = walk.at("View");
    walk.pointer(Pointer::Move(view));
    walk.wait();
    assert!(walk.shows("Small icons"));
    walk.press(Key::Escape);
    let view = walk.at("View");
    walk.pointer(Pointer::Move(view));
    walk.wait();
    assert!(!walk.shows("Small icons"));
    walk.press(Key::Down);
    walk.press(Key::Right);
    let view = walk.at("View");
    walk.pointer(Pointer::Move(view));
    walk.wait();
    assert!(walk.shows("Date modified"));
    walk.pointer(Pointer::Move(Point { x: view.x + 4.0, ..view }));
    walk.wait();
    assert!(walk.shows("Small icons") && !walk.shows("Date modified"));
}

#[test]
fn the_folder_buttons_are_separate_click_targets_and_delete_requires_a_deliberate_press() {
    let _turn = words::speak(Language::Korean);
    let mut walk = Walk::new("folder");
    let rename = walk.at("이름 바꾸기");
    let delete = walk.at("삭제");
    assert_eq!(rename.y, delete.y);
    assert!(rename.x < delete.x);
    walk.pointer(Pointer::Down(rename, Button::Left, 1));
    walk.pointer(Pointer::Up(delete, Button::Left));
    assert!(walk.panel.orders.commands.is_empty());
    walk.pointer(Pointer::Down(rename, Button::Left, 1));
    walk.pointer(Pointer::Up(rename, Button::Left));
    assert!(
        matches!(walk.panel.orders.commands.as_slice(), [Command::DesktopAction(Action::Rename(path))] if path.ends_with("Photos"))
    );
}

#[test]
fn the_windows_menu_uses_the_original_pixel_position() {
    let _turn = words::speak(Language::English);
    let mut walk = Walk::new("bin");
    assert!(walk.names().iter().any(|row| row.name == "Empty Recycle Bin"));
    walk.press(Key::End);
    walk.press(Key::Enter);
    assert!(matches!(walk.panel.orders.commands.as_slice(), [Command::DesktopAction(Action::Windows((320, 108)))]));
}

#[test]
fn folder_creation_returns_the_path_even_after_the_registered_types_arrive() {
    let _turn = words::speak(Language::English);
    let (state, menu) = menu("");
    let folder = Entry { verb: "newfolder".into(), enabled: true, id: 12, ..Entry::default() };
    let text = Entry { text: "Text document".into(), enabled: true, id: 27, ..Entry::default() };
    let items = [Entry { verb: "new".into(), enabled: true, children: vec![folder, text], ..Entry::default() }];
    for extra in [&[][..], &items[..]] {
        let rows = rows(&menu, extra, state.dark, false);
        let new = rows.iter().find(|row| row.text == "New").unwrap();
        let Choice::More(children) = &new.choice else { unreachable!() };
        assert!(matches!(children[0].choice, Choice::Verb("newfolder")));
        if !extra.is_empty() {
            assert!(matches!(children[2].choice, Choice::Other(27)));
        }
    }
}

#[test]
fn documents_arriving_at_a_lower_corner_leave_folder_and_shortcut_in_place() {
    let _turn = words::speak(Language::English);
    let (state, menu) = menu("corner");
    let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
    let children = (1..=80).map(|id| Entry { id, text: format!("Document {id}"), enabled: true, ..Entry::default() }).collect();
    let extra = [Entry { verb: "new".into(), enabled: true, children, ..Entry::default() }];
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        canvas.begin(scale);
        let (width, height) = (1600. / scale, 900. / scale);
        for x in [2., width - 3.] {
            let room = room(width, height, x, height - 1.);
            let mut pane = Pane::default();
            pane.place(&room, &state, &mut canvas);
            let root = &mut pane.lists[0];
            let at = root.rows.iter().position(|row| row.text == "New").unwrap();
            root.at = Some(at);
            let Choice::More(children) = &root.rows[at].choice else { unreachable!() };
            let new = List::new(children.clone(), true);
            pane.lists.push(new);
            let locations = |pane: &mut Pane, canvas: &mut Canvas| {
                let window = pane.place(&room, &state, canvas);
                pane.lists
                    .iter()
                    .flat_map(List::names)
                    .map(|row| {
                        let at = row.area.moved(window.x, window.y).center();
                        assert!(room.free().contains(at));
                        (row.name, at)
                    })
                    .collect::<Vec<_>>()
            };
            let before = locations(&mut pane, &mut canvas);
            assert_eq!(before.last().unwrap().0, "Shortcut");
            pane.replace(rows(&menu, &extra, false, false));
            let after = locations(&mut pane, &mut canvas);
            assert!(after.starts_with(&before));
            let child = &mut pane.lists[1];
            child.at = Some(child.rows.len() - 1);
            child.reveal();
            assert_eq!(locations(&mut pane, &mut canvas).last().unwrap().0, "Document 80");
        }
    }
}

#[test]
fn files_can_be_pasted_on_the_desktop_and_into_a_folder_even_if_the_shell_disables_paste() {
    let _turn = words::speak(Language::English);
    let choices = [
        Entry { id: 1, verb: "copy".into(), enabled: true, ..Entry::default() },
        Entry { id: 2, verb: "cut".into(), enabled: true, ..Entry::default() },
        Entry { id: 3, verb: "paste".into(), enabled: false, ..Entry::default() },
    ];
    for which in ["", "folder"] {
        let (_, menu) = menu(which);
        let with_files = rows(&menu, &choices, false, true);
        let without_files = rows(&menu, &choices, false, false);
        let paste = |rows: &[rows::Row]| rows.iter().position(|row| row.key == 'P').unwrap();
        assert_eq!(paste(&with_files), paste(&without_files));
        assert!(matches!(with_files[paste(&with_files)].choice, Choice::Verb("paste")));
        assert!(!without_files[paste(&without_files)].enabled());
        if which == "folder" {
            assert!(matches!(with_files[0].choice, Choice::Verb("cut")));
            assert!(matches!(with_files[1].choice, Choice::Verb("copy")));
        }
    }
}
