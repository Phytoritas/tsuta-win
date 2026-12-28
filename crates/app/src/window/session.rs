use super::win::{Destination, cascade, destination};
use super::*;
use crate::companion::{restore, snapshot};
use crate::goal::{Goal, LookedUp};
use crate::settings::{Favorite, OpenPane, OpenTab};
use crate::store::Store;

const HOME: &str = r"C:\Trellis session fixture";

fn previous() -> Settings {
    let tab = |name: &str| {
        let upper = OpenPane { root: HOME.into(), folder: format!(r"{HOME}\{name}"), ..Default::default() };
        OpenTab { upper, ..Default::default() }
    };
    Settings {
        language: Some(trellis_words::Language::current()),
        favorites: vec![Favorite { path: HOME.into(), ..Default::default() }],
        tabs: vec![tab("one"), tab("two")],
        tab: 1,
        ..Default::default()
    }
}

fn launch(wish: Wish, settings: Settings, resident: bool) -> (App, Option<Wish>) {
    let mut engine = Engine::for_a_question();
    // Do not read the user's tags or write anything to their home.
    engine.store = Store::open(None, |_| {});
    engine.store.troubles.clear();
    wish.start(engine, settings, resident)
}

fn start(wish: Wish, settings: Settings, resident: bool) -> App {
    let (app, separate) = launch(wish, settings, resident);
    assert!(separate.is_none());
    app
}

#[test]
fn a_pipe_and_a_launcher_can_share_one_pending_target_but_not_two_home_or_tab_requests() {
    let place = format!(r"{HOME}\열기");
    let folder = Wish { place: Some(place.clone()), ..Wish::default() };
    assert_eq!(win::show(vec![place.into()]), folder);
    let home = win::show(vec![]);
    let tab = Wish { new_tab: true, ..folder.clone() };
    let pending = [win::Open::External(folder.clone()), win::Open::External(home.clone()), win::Open::External(tab.clone())];
    assert!(win::queued(&pending, &folder));
    assert!(!win::queued(&pending, &home));
    assert!(!win::queued(&pending, &tab));
    assert!(!win::queued(&pending, &Wish { line: Some(32), ..folder.clone() }));
    assert!(!win::queued(&[], &folder));
}

#[test]
fn ordinary_open_requests_share_only_an_unused_login_window() {
    let home = Wish::default();
    let folder = Wish { place: Some(format!(r"{HOME}\folder")), ..Wish::default() };
    let selected = Wish { selected: vec![format!(r"{HOME}\file").into()], ..Wish::default() };
    let tab = Wish { new_tab: true, ..Wish::default() };
    let mut app = start(Wish { hidden: true, ..Wish::default() }, previous(), true);
    app.hidden = true;
    for wish in [&home, &folder, &selected, &tab] {
        assert_eq!(destination(wish, &app, &app), Destination::Primary);
    }
    app.hidden = false;
    for wish in [&home, &folder, &selected] {
        assert_eq!(destination(wish, &app, &app), Destination::Window);
    }
    assert_eq!(destination(&tab, &app, &app), Destination::Tab);
    app.hide();
    assert_eq!(destination(&home, &app, &app), Destination::Primary);
    assert_eq!(destination(&selected, &app, &app), Destination::Window);
    assert_eq!(destination(&folder, &app, &app), Destination::Window);
    app.appear();
    app.run(Command::ExternalTabs);
    for wish in [&home, &folder, &selected] {
        assert_eq!(destination(wish, &app, &app), Destination::Tab);
    }
    app.dialogs.push_back(crate::app::Dialog::Leave);
    assert_eq!(destination(&folder, &app, &app), Destination::Window);
}

#[test]
fn a_folder_or_download_before_login_leaves_the_saved_session_in_its_own_window() {
    let folder = Wish { place: Some(format!(r"{HOME}\folder")), ..Wish::default() };
    let selected = Wish { selected: vec![format!(r"{HOME}\downloads\paper.pdf").into()], ..Wish::default() };
    for mut wish in [folder, selected] {
        for requested in [false, true] {
            wish.last_tabs = requested;
            let settings = Settings { resume_tabs: !requested, ..previous() };
            let (mut primary, separate) = launch(wish.clone(), settings, true);
            assert_eq!(separate.as_ref(), Some(&wish));
            assert!(primary.looking.is_none());
            assert_eq!((primary.tabs.len(), primary.tab, primary.settings.beginning), (2, 1, Beginning::First));
            primary.hide();
            assert_eq!(destination(&wish, &primary, &primary), Destination::Window);
            assert_eq!(destination(&Wish::default(), &primary, &primary), Destination::Primary);
            primary.appear();
            assert_eq!(destination(&Wish::default(), &primary, &primary), Destination::Window);
            assert_eq!(destination(&Wish { last_tabs: true, ..Wish::default() }, &primary, &primary), Destination::Primary);
        }
    }
}

#[test]
fn a_selection_uses_one_tab_per_parent_with_no_extra_home_tab() {
    let folder = Path::new(HOME).join("downloads");
    let paper = folder.join("paper.pdf");
    let child = folder.join("pictures");
    let wish = Wish { selected: vec![paper.clone(), child.clone(), paper.clone()], ..Wish::default() };
    let mut app = start(wish, previous(), true);
    assert_eq!((app.tabs.len(), app.tab), (1, 0));
    let here = snapshot(app.tab());
    assert_eq!(here.folder, folder);
    assert_eq!(here.selected, [paper.clone(), child]);
    let second = Path::new(HOME).join("elsewhere").join("two.png");
    let wish = Wish { selected: vec![paper.clone(), second], ..Wish::default() };
    wish.apply(&mut app, true);
    assert_eq!(app.tabs.len(), 3);
    assert_eq!(snapshot(&app.tabs[0]), here);
    assert_eq!(snapshot(app.tab()).selected, [paper]);
}

#[test]
fn a_new_window_copies_only_the_active_tab_and_ctrl_t_remains_local() {
    let ctrl = Mods { ctrl: true, ..Mods::default() };
    let mut primary = start(Wish { last_tabs: true, ..Wish::default() }, previous(), true);
    primary.run(Command::SplitView);
    let original = snapshot(primary.tab());
    assert!(primary.key(VK_N, ctrl, false));
    assert!(primary.key(VK_N, ctrl, true));
    assert_eq!(primary.requests.iter().filter(|r| **r == Request::NewWindow).count(), 1);
    let mut other = start(Wish::default(), previous(), false);
    restore(&mut other, vec![original.clone()], 0);
    assert!(other.tab().split);
    assert_eq!(snapshot(other.tab()), original);
    assert_eq!(other.tabs.len(), 1);
    assert!(other.key(VK_T, ctrl, false));
    assert!(other.key(VK_T, ctrl, true));
    assert_eq!((other.tabs.len(), other.tab), (2, 1));
    assert_eq!((primary.tabs.len(), primary.tab), (2, 1));
    assert_eq!(snapshot(primary.tab()), original);
    other.siblings = true;
    other.run(Command::Quit);
    assert!(other.requests.contains(&Request::QuitAll));
    assert!(!other.requests.contains(&Request::Close));
}

#[test]
fn changing_the_policy_in_an_extra_window_does_not_replace_the_primary_checkpoint() {
    let mut primary = start(Wish { last_tabs: true, ..Wish::default() }, previous(), true);
    primary.settings.window = Some(Placement { left: -800, top: 20, right: -20, bottom: 620, maximized: false });
    primary.keep();
    let before = primary.settings.clone();
    assert!(!before.external_tabs && before.resume_tabs);
    let mut other = start(Wish::default(), previous(), false);
    other.run(Command::ExternalTabs);
    primary.accept_preferences(&other);
    primary.keep();
    assert_eq!(primary.settings, Settings { external_tabs: true, ..before });
    assert_eq!(primary.preferences, other.preferences);
    let bytes = serde_json::to_vec(&primary.settings).unwrap();
    let saved: Settings = serde_json::from_slice(&bytes).unwrap();
    assert!(saved.external_tabs);
    assert_eq!(saved.tabs.len(), 2);
}

#[test]
fn new_windows_stagger_and_wrap_inside_a_monitor_left_of_primary() {
    let work = RECT { left: -1920, top: -100, right: 0, bottom: 900 };
    let area = RECT { left: -1260, top: 100, right: -20, bottom: 880 };
    let second = cascade(area, work, 28, &[area]);
    assert_eq!((second.left, second.top), (work.left, work.top));
    let third = cascade(area, work, 28, &[area, second]);
    assert_eq!((third.left, third.top), (work.left + 28, work.top + 28));
    assert_eq!((third.right - third.left, third.bottom - third.top), (1240, 780));
    assert_eq!(cascade(area, work, 28, &[]), area);
}

#[test]
fn clean_starts_follow_the_preference_and_last_tabs_only_overrides_it_once() {
    let mut settings = previous();
    for hidden in [true, false] {
        let app = start(Wish { hidden, ..Default::default() }, settings.clone(), true);
        assert_eq!((app.tabs.len(), app.pane().folder()), (1, Some(Path::new(HOME))));
        assert!(app.save_due.is_none());
    }
    let wish = Wish { hidden: true, last_tabs: true, ..Default::default() };
    let app = start(wish, settings.clone(), true);
    assert_eq!((app.tabs.len(), app.tab, app.settings.beginning), (2, 1, Beginning::First));
    assert!(app.save_due.is_some());
    settings.beginning = Beginning::Last;
    let app = start(Wish::default(), settings, true);
    assert_eq!((app.tabs.len(), app.tab, app.settings.beginning), (2, 1, Beginning::Last));
}

#[test]
fn tab_preference_can_accept_a_folder_before_the_tray_without_replacing_a_resumed_tab() {
    let settings = Settings { resume_tabs: true, external_tabs: true, ..previous() };
    let incoming = Path::new(HOME).join("third");
    for hidden in [true, false] {
        let place = (!hidden).then(|| incoming.to_str().unwrap().to_owned());
        let mut app = start(Wish { hidden, place, ..Default::default() }, settings.clone(), true);
        assert_eq!((app.tabs.len(), app.tab, app.fresh), (2, 1, false));
        if hidden {
            app.hide();
            app.open_outside(incoming.to_str().unwrap());
        }
        assert_eq!(app.looking.as_ref().map(|pending| &pending.path), Some(&incoming));
        // Supply the result directly, without relying on real files or thread timing.
        app.looked_up(LookedUp { path: incoming.clone(), goal: Goal::Folder(incoming.clone()), visit: None });
        assert_eq!((app.tabs.len(), app.pane().folder()), (3, Some(incoming.as_path())));
        let one = Path::new(HOME).join("one");
        app.looked_up(LookedUp { path: one.clone(), goal: Goal::Folder(one), visit: None });
        assert_eq!((app.tabs.len(), app.tab, app.settings.beginning), (3, 0, Beginning::First));
    }
}

#[test]
fn an_explicit_tab_opens_in_a_resumed_primary_session() {
    let wish = Wish { new_tab: true, ..Default::default() };
    let mut settings = Settings { resume_tabs: true, ..previous() };
    let app = start(wish.clone(), settings.clone(), true);
    assert_eq!((app.tabs.len(), app.tab), (3, 2));
    assert_eq!(start(wish.clone(), settings.clone(), false).tabs.len(), 1);
    settings.tray = false;
    assert_eq!(start(wish, settings, true).tabs.len(), 1);
}

#[test]
fn a_checkpoint_survives_interrupted_logoff_but_quit_clears_the_marker() {
    let folder = std::env::temp_dir().join(format!("trellis-session-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let read = |app: &mut App| {
        assert!(app.engine.store.flush(Duration::from_secs(10)));
        app.engine.store.read::<Settings>(settings::FILE).unwrap()
    };
    let mut app = start(Wish { last_tabs: true, ..Default::default() }, previous(), true);
    app.engine.store = Store::open(Some(folder.clone()), |_| panic!("unexpected write failure"));
    let due = app.save_due.unwrap();
    app.now += Duration::from_millis(100);
    app.run(Command::SplitView);
    app.show_tab(0);
    assert_eq!(app.save_due, Some(due));
    app.tick(due);
    let saved = read(&mut app);
    assert!(saved.resume_tabs && saved.tabs[1].split);
    assert_eq!((saved.tabs.len(), saved.tab, saved.beginning), (2, 0, Beginning::First));
    assert!(app.save_due.is_none());
    app.close_tab(1);
    assert!(app.save_due.is_some());
    app.keep_window(false);
    let noted = read(&mut app);
    assert!(noted.resume_tabs);
    assert_eq!(noted.tabs.len(), 1);
    // The logoff was cancelled and the user later explicitly chose Quit.
    app.keep_window(true);
    let clean = read(&mut app);
    assert!(!clean.resume_tabs);
    assert_eq!(clean.tabs, noted.tabs);
    assert_eq!(start(Wish::default(), clean, true).pane().folder(), Some(Path::new(HOME)));
    std::fs::remove_dir_all(folder).unwrap();
}
