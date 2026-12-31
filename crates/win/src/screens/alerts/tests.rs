use super::*;
use crate::{demo, screens::Screen, shown::Shown, state::Part};
use trellis_words::Language;
use tsuta_ui::{desk::BAR_HEIGHT, graphics::Device, layers::Stage};

fn panel() -> (Shown, Canvas, State) {
    let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
    let state = demo::state_of(Some(Screen::Alerts), Part::Usual, false);
    let screen = Rect::new(0., 0., 1280., 720.);
    let room = Room {
        screen,
        work: screen,
        bar: Rect::new(0., 0., 1280., BAR_HEIGHT),
        anchor: Some(Rect::new(973., 0., 28., BAR_HEIGHT)),
        ..Default::default()
    };
    let stage = Stage::without_window(&canvas.device, 1.);
    let mut shown = Shown::new(Some(Screen::Alerts), Screen::Alerts.panel(), stage, room, 1., Part::Usual);
    shown.place(&state, &mut canvas);
    shown.layers(&state, &mut canvas);
    shown.ask(&state, &mut canvas, |p, cx| p.opened(cx));
    assert!(matches!(shown.orders.commands.as_slice(), [Command::VisitAlerts(true)]));
    shown.orders.commands.clear();
    (shown, canvas, state)
}

#[test]
fn names_and_actions_disappear_during_screen_sharing() {
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, mut state) = panel();
    let pane = parts::inner(shown.area);
    assert_eq!((pane.right(), pane.y), (1001., BAR_HEIGHT + BELOW_BAR));
    let first = &state.alerts.rows[0];
    let names = shown.panel.names(&shown.view(&state));
    let remove = names.iter().find(|a| a.name.contains(&first.title) && a.name.contains("지우기")).unwrap().area.center();
    shown.pointer(&state, &mut canvas, Pointer::Down(remove, Button::Left, 1), Mods::default());
    state.tidying.sharing = true;
    shown.ask(&state, &mut canvas, |p, cx| p.changed(What::Tidying, cx));
    shown.pointer(&state, &mut canvas, Pointer::Up(remove, Button::Left), Mods::default());
    shown.key(&state, &mut canvas, Key::Enter, Mods::default());
    assert!(matches!(shown.orders.commands.as_slice(), [Command::VisitAlerts(false)]));
    let names = shown.panel.names(&shown.view(&state));
    assert_eq!(names.len(), 2);
    assert!(
        names.iter().all(|n| !n.name.contains(&first.title) && !n.name.contains(&first.body) && !n.name.contains(&first.name))
    );
    assert!(names.iter().any(|n| n.name.contains("공유")));
}

#[test]
fn the_calendar_below_turns_and_shows_the_chosen_day() {
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, mut state) = panel();
    let today = state.now.date;
    let day = today.first_of_month().plus_months(1).plus(8);
    state.notes.add_plan(day, Some(600), 60, "모종 심기");
    let mut press = |shown: &mut Shown, state: &State, name: &str| {
        let at = area(shown, state, name).unwrap().center();
        shown.pointer(state, &mut canvas, Pointer::Down(at, Button::Left, 1), Mods::default());
        shown.pointer(state, &mut canvas, Pointer::Up(at, Button::Left), Mods::default());
        shown.place(state, &mut canvas);
        std::mem::take(&mut shown.orders.commands)
    };
    assert!(area(&shown, &state, "모종 심기").is_none());
    let sent = press(&mut shown, &state, "다음 달");
    assert!(matches!(&sent[..], [Command::Calendar(crate::calendars::Action::Month(month))] if *month == day.first_of_month()));
    assert!(press(&mut shown, &state, &words::day_long(day)).is_empty());
    let sent = press(&mut shown, &state, "모종 심기");
    assert!(matches!(&sent[..], [Command::Open(Screen::Sheet, Part::Calendar)]));
    press(&mut shown, &state, words::today());
    assert!(area(&shown, &state, &words::day_long(today)).is_some());
    assert!(shown.panel.names(&shown.view(&state)).iter().all(|n| n.name != words::today()));
}

#[test]
fn a_long_list_scrolls_by_key_and_actions_keep_their_identity() {
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, mut state) = panel();
    for id in 10..70 {
        let mut row = state.alerts.rows.last().unwrap().clone();
        row.key.id = id;
        row.title = format!("알림 {id}");
        row.body = "가나다라 ".repeat(50);
        state.alerts.rows.push(row);
    }
    shown.place(&state, &mut canvas);
    let names = shown.panel.names(&shown.view(&state));
    assert!(!names.iter().any(|n| n.name.contains("알림 69")));
    shown.key(&state, &mut canvas, Key::End, Mods::default());
    let names = shown.panel.names(&shown.view(&state));
    assert!(names.iter().any(|n| n.name.contains("알림 69")));
    shown.key(&state, &mut canvas, Key::Tab, Mods::default());
    shown.key(&state, &mut canvas, Key::Enter, Mods::default());
    assert!(matches!(shown.orders.commands.pop(),Some(Command::DismissAlerts(ids)) if ids.len()==1&&ids[0].id==69));
    shown.key(&state, &mut canvas, Key::Home, Mods::default());
    shown.key(&state, &mut canvas, Key::Enter, Mods::default());
    assert!(matches!(shown.orders.commands.pop(),Some(Command::Alert(Wish::Open(id,None))) if id.id==1));
}

#[test]
fn only_a_matched_press_and_release_can_clear_or_dismiss() {
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, state) = panel();
    let names = shown.panel.names(&shown.view(&state));
    let clear = names.iter().find(|n| n.name == "모두 지우기").unwrap().area.center();
    let remove = names.iter().find(|n| n.name.contains("알림 지우기")).unwrap().area.center();
    for (a, b) in [(clear, remove), (remove, remove), (clear, clear)] {
        shown.pointer(&state, &mut canvas, Pointer::Down(a, Button::Left, 1), Mods::default());
        shown.pointer(&state, &mut canvas, Pointer::Up(b, Button::Left), Mods::default());
    }
    let all = state.alerts.rows.len();
    assert!(matches!(shown.orders.commands.as_slice(), [Command::DismissAlerts(one), Command::DismissAlerts(every)]
        if one.len() == 1 && every.len() == all));
}

/// Carries out what was asked for, as the engine does.
fn settle(shown: &mut Shown, canvas: &mut Canvas, state: &mut State) {
    for command in std::mem::take(&mut shown.orders.commands) {
        let changed = match command {
            Command::DismissAlerts(keys) => state.alerts.dismiss(&keys),
            Command::RestoreAlerts => state.alerts.restore(),
            Command::ForgetAlerts => !state.alerts.settle().is_empty(),
            other => panic!("{other:?}"),
        };
        assert!(changed);
        shown.ask(state, canvas, |p, cx| p.changed(What::Alerts, cx));
        shown.place(state, canvas);
    }
}

fn area(shown: &Shown, state: &State, name: &str) -> Option<Rect> {
    shown.panel.names(&shown.view(state)).into_iter().find(|n| n.name.contains(name)).map(|n| n.area)
}

fn click(shown: &mut Shown, canvas: &mut Canvas, state: &mut State, at: Point, button: Button) {
    shown.pointer(state, canvas, Pointer::Down(at, button, 1), Mods::default());
    shown.pointer(state, canvas, Pointer::Up(at, button), Mods::default());
    settle(shown, canvas, state);
}

#[test]
fn each_step_that_clears_can_be_taken_back_in_turn() {
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, mut state) = panel();
    let before: Vec<_> = state.alerts.rows.iter().map(|a| a.key).collect();
    let first = state.alerts.rows[0].clone();
    let of_first = state.alerts.rows.iter().filter(|a| a.app == first.app).count();
    assert!(of_first > 1 && before.len() > of_first + 1);
    let group = area(&shown, &state, &format!("{} · 이 앱 알림 모두 지우기", first.name)).unwrap().center();
    click(&mut shown, &mut canvas, &mut state, group, Button::Left);
    assert!(state.alerts.rows.iter().all(|a| a.app != first.app));
    assert!(area(&shown, &state, &format!("{} 알림 {of_first}개를 지웠어요", first.name)).is_some());
    // The middle button clears one of them, and Ctrl+Z takes back the last step only.
    let next = state.alerts.rows[0].clone();
    let row = area(&shown, &state, &next.title).unwrap();
    click(&mut shown, &mut canvas, &mut state, Point { x: row.x + 60., y: row.center().y }, Button::Middle);
    assert!(state.alerts.rows.iter().all(|a| a.key != next.key));
    assert!(area(&shown, &state, "알림을 지웠어요").is_some());
    shown.key(&state, &mut canvas, Key::Letter('Z'), Mods { ctrl: true, ..Mods::default() });
    settle(&mut shown, &mut canvas, &mut state);
    assert_eq!(state.alerts.rows.len(), before.len() - of_first);
    let undo = area(&shown, &state, "되돌리기").unwrap().center();
    click(&mut shown, &mut canvas, &mut state, undo, Button::Left);
    assert_eq!(state.alerts.rows.iter().map(|a| a.key).collect::<Vec<_>>(), before);
    assert!(area(&shown, &state, "되돌리기").is_none());
}

#[test]
fn clicks_in_one_place_clear_one_after_another_and_never_an_app_or_the_undo() {
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, mut state) = panel();
    let count = state.alerts.rows.len();
    let names = shown.panel.names(&shown.view(&state));
    let at = names.iter().find(|n| n.name.starts_with("알림 지우기")).unwrap().area.center();
    for _ in 0..count * 2 {
        let before = state.alerts.rows.len();
        click(&mut shown, &mut canvas, &mut state, at, Button::Left);
        assert!(before - state.alerts.rows.len() <= 1, "{before}");
    }
    assert!(state.alerts.rows.len() < count);
}

#[test]
fn the_undo_waits_for_the_pointer_and_then_goes() {
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, mut state) = panel();
    let clear = area(&shown, &state, "모두 지우기").unwrap().center();
    click(&mut shown, &mut canvas, &mut state, clear, Button::Left);
    assert!(state.alerts.rows.is_empty() && area(&shown, &state, "알림을 모두 지웠어요.").is_some());
    let undo = area(&shown, &state, "되돌리기").unwrap().center();
    shown.pointer(&state, &mut canvas, Pointer::Move(undo), Mods::default());
    for (seconds, over) in [(3, true), (4, true), (3, false)] {
        tsuta_ui::layers::pass(Duration::from_secs(seconds));
        if !over {
            shown.pointer(&state, &mut canvas, Pointer::Leave, Mods::default());
        }
        shown.ask(&state, &mut canvas, |p, cx| p.woke(cx));
        assert_eq!(shown.orders.commands.is_empty(), over, "{seconds}");
    }
    settle(&mut shown, &mut canvas, &mut state);
    assert!(area(&shown, &state, "되돌리기").is_none() && area(&shown, &state, "알림을 모두 지웠어요.").is_some());
}

#[test]
fn missing_access_offers_settings_and_never_a_destructive_action() {
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, mut state) = panel();
    state.alerts.rows.clear();
    state.alerts.problem = Some(Problem::Access);
    shown.place(&state, &mut canvas);
    let names = shown.panel.names(&shown.view(&state));
    assert!(names.iter().all(|n| !n.name.contains("지우기")));
    let access = names.iter().find(|n| n.name == "권한 설정").unwrap().area.center();
    shown.pointer(&state, &mut canvas, Pointer::Down(access, Button::Left, 1), Mods::default());
    shown.pointer(&state, &mut canvas, Pointer::Up(access, Button::Left), Mods::default());
    assert!(matches!(shown.orders.commands.as_slice(), [Command::AlertAccess]));
}

#[test]
fn a_first_visit_offers_to_request_permission() {
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, mut state) = panel();
    state.alerts.rows.clear();
    state.alerts.problem = Some(Problem::Unspecified);
    shown.place(&state, &mut canvas);
    let names = shown.panel.names(&shown.view(&state));
    let request = names.iter().find(|n| n.name == "권한 요청").unwrap().area.center();
    shown.pointer(&state, &mut canvas, Pointer::Down(request, Button::Left, 1), Mods::default());
    shown.pointer(&state, &mut canvas, Pointer::Up(request, Button::Left), Mods::default());
    assert!(matches!(shown.orders.commands.as_slice(), [Command::AlertAccess]));
}

#[test]
fn the_bell_keeps_its_monitor_anchor_and_right_click_opens_settings() {
    let _turn = crate::words::speak(Language::Korean);
    let (test, mut canvas, mut state) = panel();
    state.alerts.unread = true;
    let stage = Stage::without_window(&canvas.device, 1.);
    let mut bar = Shown::new(None, Box::new(crate::bar::Bar::new(false)), stage, test.room, 1., Part::Usual);
    bar.place(&state, &mut canvas);
    bar.layers(&state, &mut canvas);
    let names = bar.panel.names(&bar.view(&state));
    let area = names.iter().find(|n| n.name == "새 알림").unwrap().area;
    for button in [Button::Left, Button::Right] {
        bar.pointer(&state, &mut canvas, Pointer::Down(area.center(), button, 1), Mods::default());
        bar.pointer(&state, &mut canvas, Pointer::Up(area.center(), button), Mods::default());
        assert_eq!(bar.orders.anchor, Some(area));
        let command = bar.orders.commands.pop().unwrap();
        assert!(matches!((button, command), (Button::Left, Command::Alerts) | (Button::Right, Command::AlertSettings)));
    }
    state.tidying.sharing = true;
    assert!(bar.panel.names(&bar.view(&state)).iter().all(|n| n.name != "새 알림"));
}

#[test]
fn a_new_version_stands_above_the_notifications_until_it_is_skipped() {
    use crate::updates::Wish as About;
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, mut state) = panel();
    let first = area(&shown, &state, &state.alerts.rows[0].title).unwrap();
    demo::new_version(&mut state);
    let version = state.new_version().unwrap();
    shown.ask(&state, &mut canvas, |p, cx| p.changed(What::Updates, cx));
    shown.place(&state, &mut canvas);
    let title = area(&shown, &state, &words::version_out(version)).unwrap();
    let moved = area(&shown, &state, &state.alerts.rows[0].title).unwrap();
    assert!(title.bottom() < moved.y && moved.y == first.y + NEWS);
    let press = |shown: &mut Shown, canvas: &mut Canvas, state: &State, at: Point| {
        shown.pointer(state, canvas, Pointer::Down(at, Button::Left, 1), Mods::default());
        shown.pointer(state, canvas, Pointer::Up(at, Button::Left), Mods::default());
        std::mem::take(&mut shown.orders.commands)
    };
    let page = area(&shown, &state, words::update_page()).unwrap().center();
    assert!(matches!(press(&mut shown, &mut canvas, &state, page)[..], [Command::Updates(About::Open)]));
    // The keys reach both buttons before the first notification.
    for wanted in [About::Open, About::Skip] {
        for _ in 0..if wanted == About::Open { 3 } else { 1 } {
            shown.key(&state, &mut canvas, Key::Tab, Mods::default());
        }
        shown.key(&state, &mut canvas, Key::Enter, Mods::default());
        assert!(matches!(shown.orders.commands.pop(), Some(Command::Updates(wish)) if wish == wanted));
    }
    // A double click on the button does not reach a notification that has moved up.
    let skip = area(&shown, &state, words::update_skip()).unwrap().center();
    for again in [false, true] {
        let commands = press(&mut shown, &mut canvas, &state, skip);
        assert_eq!(commands.is_empty(), again);
        for command in commands {
            assert_eq!(state.apply(&command), Some(What::Updates));
            shown.ask(&state, &mut canvas, |p, cx| p.changed(What::Updates, cx));
            shown.place(&state, &mut canvas);
        }
        assert!(area(&shown, &state, &words::version_skipped(version)).is_some());
    }
    state.apply(&Command::VisitAlerts(false));
    shown.place(&state, &mut canvas);
    assert_eq!(area(&shown, &state, &state.alerts.rows[0].title), Some(first));
}

#[test]
fn a_new_version_leaves_room_for_what_the_empty_list_says() {
    let _turn = crate::words::speak(Language::Korean);
    let (mut shown, mut canvas, mut state) = panel();
    demo::new_version(&mut state);
    let title = words::version_out(state.new_version().unwrap());
    state.alerts.rows.clear();
    state.alerts.problem = Some(Problem::Access);
    shown.place(&state, &mut canvas);
    let named = |name: &str| area(&shown, &state, name).unwrap();
    let skip = named(words::update_skip());
    for below in [named("권한 설정"), named("Windows에서 알림을 읽을 권한이 필요해요.")] {
        assert!(skip.bottom() < below.y && below.bottom() < named(&words::day_long(state.now.date)).y);
    }
    // Shared screens show nothing about this PC.
    state.tidying.sharing = true;
    shown.place(&state, &mut canvas);
    assert!(area(&shown, &state, &title).is_none() && area(&shown, &state, words::update_skip()).is_none());
}

#[test]
fn the_bell_names_a_new_version_until_somebody_has_looked() {
    let _turn = crate::words::speak(Language::Korean);
    let (test, mut canvas, mut state) = panel();
    demo::new_version(&mut state);
    let mark = words::version_new(state.new_version().unwrap());
    let stage = Stage::without_window(&canvas.device, 1.);
    let mut bar = Shown::new(None, Box::new(crate::bar::Bar::new(false)), stage, test.room, 1., Part::Usual);
    bar.place(&state, &mut canvas);
    bar.layers(&state, &mut canvas);
    assert!(area(&bar, &state, &format!("알림 · {mark}")).is_some());
    state.alerts.unread = true;
    assert!(area(&bar, &state, &format!("새 알림 · {mark}")).is_some());
    assert_eq!(state.apply(&Command::VisitAlerts(true)), Some(What::Updates));
    assert!(area(&bar, &state, &mark).is_none());
    assert_eq!(state.apply(&Command::VisitAlerts(true)), None);
}
