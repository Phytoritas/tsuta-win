use super::*;
use crate::state::{App, Open};
use crate::words;
use trellis_words::Language;

fn app(name: &str, ids: &[isize]) -> App {
    App {
        key: name.into(),
        name: name.into(),
        windows: ids.iter().map(|&id| Open { id: WindowId(id), here: true, monitor: 1 + id % 2, ..Open::default() }).collect(),
        ..App::default()
    }
}

fn chosen(visit: &Visit) -> isize {
    visit.selected().unwrap().id.0
}

#[test]
fn z_order_not_pin_order_and_only_windows_on_this_desktop() {
    let mut apps = vec![app("pinned", &[]), app("notes", &[1, 2, 3]), app("browser", &[4, 5]), app("mail", &[6])];
    apps[1].windows[1].here = false;
    apps[2].windows[1].minimized = true;
    let order = [6, 2, 5, 1, 4, 3].map(WindowId);
    let mut visit = Visit::new(7, 1, false, Some(WindowId(6)), &order, &apps);
    assert_eq!(visit.groups.len(), 3);
    visit.start(false, false);
    assert_eq!(chosen(&visit), 5);
    visit.window(true);
    assert_eq!(chosen(&visit), 4);
    visit.program(false);
    assert_eq!(chosen(&visit), 1);
    visit.window(false);
    assert_eq!(chosen(&visit), 3);
    visit.program(true);
    assert_eq!(chosen(&visit), 4);
    assert!(!visit.number(2));
    assert!(visit.number(0));
    assert_eq!(chosen(&visit), 5);
    visit.local = true;
    visit.update(&apps);
    assert_eq!(visit.groups.len(), 2);
    assert_eq!(chosen(&visit), 4);
    assert!(visit.groups.iter().flat_map(|group| &group.windows).all(|open| open.monitor == 1));
}

#[test]
fn without_explorer_ungrouped_alt_tab_keeps_each_window_in_front_to_back_order() {
    let mut apps = vec![app("notes", &[1, 2, 3]), app("browser", &[4])];
    let order = [2, 1, 4, 3].map(WindowId);
    let mut visit = Visit::new(7, 1, false, Some(WindowId(2)), &order, &apps);
    visit.ungroup(&apps);
    assert_eq!(visit.groups.len(), 4);
    visit.start(false, false);
    assert_eq!(chosen(&visit), 1);
    assert!(!visit.update(&apps));
    assert_eq!(chosen(&visit), 1);
    apps[0].windows.remove(0);
    visit.update(&apps);
    assert_eq!(chosen(&visit), 4);
    visit.program(true);
    assert_eq!(chosen(&visit), 2);
}

#[test]
fn short_grave_and_shift_tab_start_from_the_front_not_the_first_pin() {
    let apps = vec![app("a", &[1, 2, 3]), app("b", &[4, 5]), app("c", &[6])];
    let order = [6, 1, 3, 5, 4, 2].map(WindowId);
    for (windows, back, expected) in [(true, false, 1), (true, true, 2), (false, false, 6), (false, true, 5)] {
        let mut visit = Visit::new(1, 1, false, Some(WindowId(3)), &order, &apps);
        visit.start(windows, back);
        assert_eq!(chosen(&visit), expected);
    }
}

#[test]
fn a_question_keeps_the_target_and_only_a_confirmed_close_moves_the_choice() {
    let mut apps = vec![app("a", &[1, 2, 3]), app("b", &[4])];
    let mut visit = Visit::new(11, 1, false, Some(WindowId(1)), &[], &apps);
    visit.point(WindowId(2));
    assert!(!visit.update(&apps));
    apps[0].windows[0].active = true;
    assert!(!visit.update(&apps));
    assert_eq!(chosen(&visit), 2);
    apps[0].windows.remove(1);
    assert!(visit.update(&apps));
    assert_eq!(chosen(&visit), 3);
    apps[0].windows.pop();
    visit.update(&apps);
    assert_eq!(chosen(&visit), 1);
    apps[0].windows.clear();
    visit.update(&apps);
    assert_eq!(chosen(&visit), 4);
    apps.clear();
    visit.update(&apps);
    assert!(visit.selected().is_none());
}

#[test]
fn delayed_activation_and_stale_sessions() {
    let now = std::time::Instant::now();
    let mut state = Switches::default();
    state.recent = vec![WindowId(1), WindowId(2)];
    assert!(state.accept(u32::MAX));
    assert!(state.accept(1));
    assert!(!state.accept(u32::MAX));
    state.visit = Some(Visit::new(1, 1, false, None, &[], &[]));
    state.finish(u32::MAX);
    assert!(state.visit.is_some());
    state.requested(Some(WindowId(1)), WindowId(2), now);
    assert_eq!(state.origin(Some(WindowId(1)), now), Some(WindowId(2)));
    state.requested(Some(WindowId(1)), WindowId(2), now);
    assert_eq!(state.origin(Some(WindowId(3)), now), Some(WindowId(3)));
    state.requested(Some(WindowId(1)), WindowId(2), now);
    assert_eq!(state.origin(Some(WindowId(1)), now + Duration::from_secs(1)), Some(WindowId(1)));
}

#[test]
fn both_pages_follow_the_selection_and_stay_inside_the_screen() {
    let _turn = words::speak(Language::Korean);
    for (w, h) in [(1920.0, 1080.0), (1280.0, 720.0), (640.0, 480.0), (360.0, 360.0)] {
        let screen = Rect::new(0.0, 0.0, w, h);
        let room = Room { screen, work: screen, bar: Rect::new(0.0, 0.0, w, 40.0), monitor: 1, ..Room::default() };
        let mut apps = (1..48).map(|id| app(&id.to_string(), &[id])).collect::<Vec<_>>();
        apps.push(app("last", &(101..155).collect::<Vec<_>>()));
        let mut visit = Visit::new(1, 1, false, None, &[], &apps);
        visit.point(WindowId(154));
        let layout = Layout::new(&room, &visit);
        assert!(layout.apps.iter().any(|(i, _)| *i == 47));
        assert!(layout.cards.iter().any(|card| card.index == 53));
        let pane = parts::inner(layout.bounds);
        assert!(pane.x >= 0.0 && pane.right() <= w && pane.y >= 40.0 && pane.bottom() <= h);
        for card in &layout.cards {
            assert!(card.area.y >= layout.pane.y && card.area.bottom() < layout.foot.y);
            assert!(card.area.x >= layout.pane.x && card.area.right() <= layout.pane.right());
            assert!(card.picture.w > 0.0 && card.picture.h > 0.0);
        }
    }
}
