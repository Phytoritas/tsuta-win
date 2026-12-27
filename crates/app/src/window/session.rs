use super::*;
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

fn start(wish: Wish, settings: Settings, resident: bool) -> App {
    let mut engine = Engine::for_a_question();
    // Do not read the user's tags or write anything to their home.
    engine.store = Store::open(None, |_| {});
    engine.store.troubles.clear();
    wish.start(engine, settings, resident)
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
fn the_first_folder_can_beat_the_tray_without_replacing_a_resumed_tab() {
    let settings = Settings { resume_tabs: true, ..previous() };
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
fn a_resumed_win_e_gets_a_new_tab_only_in_the_primary_tray_session() {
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
