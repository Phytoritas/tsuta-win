//! The controls and names use the same places as the rectangles sent to the drag loop.
use super::*;
use crate::demo;
use crate::screens::Screen;
use crate::shown::{Pressed, Shown};
use crate::state::{Open, Part};
use tsuta_shell::snap::{plans, zones};
use tsuta_ui::graphics::Device;
use tsuta_ui::layers::Stage;

fn monitor(width: i32, height: i32, dpi: u32) -> Monitor {
    let area = Pixels::new(-width, -70, width, height);
    let work = Pixels::new(area.left, area.top + 48, width, height - 48);
    Monitor { handle: 7, name: String::new(), area, work, dpi, primary: false }
}

fn room(m: &Monitor) -> Room {
    let bar = Pixels::new(m.area.left, m.area.top, m.area.width(), m.work.top - m.area.top);
    crate::host::site(m, bar, false, false).room
}

#[test]
fn a_button_on_the_far_right_keeps_every_target_in_reach_even_on_a_rotated_screen() {
    for m in [monitor(2560, 1440, 120), monitor(1440, 2560, 120), monitor(1366, 768, 144)] {
        let button = Pixels::new(m.work.right - 48, m.work.top, 48, 40);
        let scale = m.dpi as f32 / 96.0;
        let split = Split { window: WindowId(12), monitor: m.clone(), mode: Mode::Hover(button) };
        let layout = Layout::new(&split, &room(&m), scale);
        let Command::SnapPane(Some(pane), hits) = layout.report(&m, scale) else { panic!() };
        assert!(m.work.contains(&pane) && pane.top >= button.bottom);
        assert_eq!(layout.tiles.len(), plans(&m).len());
        assert_eq!(hits.len(), layout.cells.len());
        for (index, hit) in hits.iter().enumerate() {
            assert!(pane.contains(&hit.rect));
            assert_eq!(layout.index((hit.plan, hit.zone)), Some(index));
            let at = split.units(hit.rect, scale).center();
            let origin = |v: f32| (v * scale).round() / scale;
            let local = Point { x: at.x - origin(layout.bounds.x), y: at.y - origin(layout.bounds.y) };
            assert_eq!(layout.at(local), Some(index));
        }
        assert!(if m.work.width() < m.work.height() {
            hits[0].rect.bottom == hits[1].rect.top
        } else {
            hits[0].rect.right == hits[1].rect.left
        });
    }
}

struct Walk {
    state: State,
    shown: Shown,
    canvas: Canvas,
}

impl Walk {
    fn new(screen: Screen, mode: Mode, change: impl FnOnce(&mut State)) -> Self {
        let mut state = demo::state(false);
        let monitor = monitor(1920, 1080, 96);
        let room = room(&monitor);
        state.split = Some(Split { window: WindowId(12), monitor, mode });
        change(&mut state);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let stage = Stage::without_window(&canvas.device, 1.0);
        let mut shown = Shown::new(Some(screen), screen.panel(), stage, room, 1.0, Part::Usual);
        shown.place(&state, &mut canvas);
        shown.layers(&state, &mut canvas);
        shown.ask(&state, &mut canvas, |panel, cx| panel.opened(cx));
        Self { state, shown, canvas }
    }

    fn key(&mut self, key: Key) {
        self.shown.orders.commands.clear();
        let used = self.shown.key(&self.state, &mut self.canvas, key, Mods::default());
        assert_eq!(used, if key == Key::Escape { Pressed::Leave } else { Pressed::Done });
    }

    fn names(&self) -> Vec<Named> {
        self.shown.panel.names(&self.shown.view(&self.state))
    }

    fn click(&mut self, at: Point) {
        self.shown.orders.commands.clear();
        for pointer in [Pointer::Move(at), Pointer::Down(at, Button::Left, 1), Pointer::Up(at, Button::Left)] {
            self.shown.pointer(&self.state, &mut self.canvas, pointer, Mods::default());
        }
    }
}

#[test]
fn numbers_arrows_and_clicks_choose_the_same_quarter() {
    let _turn = words::speak(trellis_words::Language::English);
    let work = monitor(1920, 1080, 96).work;
    let mut walk = Walk::new(Screen::Snap, Mode::Keys(work), |_| {});
    assert!(walk.shown.panel.manners().focus);
    walk.key(Key::Letter('5'));
    assert!(walk.shown.orders.commands.is_empty());
    walk.key(Key::Right);
    walk.key(Key::Down);
    let chosen = walk.names().into_iter().find(|entry| matches!(entry.role, Role::Entry(true))).unwrap();
    assert_eq!(chosen.name, "5 Quarters, 4 Bottom right");
    let fourth = |walk: &Walk| {
        matches!(
            walk.shown.orders.commands.as_slice(),
            [Command::SnapTo { window: WindowId(12), monitor: 7, plan: Plan::Quarters, zone: 3, fill: false }]
        )
    };
    walk.key(Key::Letter('4'));
    assert!(fourth(&walk));
    let mut walk = Walk::new(Screen::Snap, Mode::Hover(work), |_| {});
    assert!(!walk.shown.panel.manners().focus);
    walk.click(chosen.area.center());
    assert!(fourth(&walk));
}

#[test]
fn neither_pane_in_a_drag_takes_the_pointer_or_the_keys() {
    let target = zones(&monitor(1920, 1080, 96), Plan::Halves)[1];
    for screen in [Screen::Snap, Screen::SnapPlate] {
        let mode = Mode::Drag { target: Some(target), over: Some((Plan::Halves, 1)) };
        let walk = Walk::new(screen, mode, |_| {});
        let manners = walk.shown.panel.manners();
        assert!(manners.through && !manners.focus);
        assert!(walk.names().is_empty());
        assert!(!walk.shown.holds(walk.shown.area.center()));
    }
}

#[test]
fn only_free_windows_here_are_offered_and_the_wheel_and_keys_reach_the_rest() {
    let space = zones(&monitor(1920, 1080, 96), Plan::Quarters)[3];
    let mode = Mode::Fill { plan: Plan::Quarters, zone: 3, space, occupied: vec![WindowId(13)] };
    let mut walk = Walk::new(Screen::SnapPicker, mode, |state| {
        demo::run(state, &[]);
        state.switches.recent.clear();
        state.apps[0].windows = (10..=40)
            .map(|n| Open {
                id: WindowId(n),
                here: n != 10,
                monitor: if n == 11 { 8 } else { 7 },
                minimized: n == 14 || n == 15,
                held: n == 14,
                title: format!("Window {n}"),
                ..Open::default()
            })
            .collect();
    });
    let pane = parts::inner(walk.shown.area);
    assert_eq!(pane, walk.state.split.as_ref().unwrap().units(space, 1.0));
    let selected = |walk: &Walk| walk.names().into_iter().find(|entry| matches!(entry.role, Role::Entry(true))).unwrap();
    let first = selected(&walk);
    assert!(first.name.ends_with("Window 15"));
    let wheel = Pointer::Wheel(first.area.center(), -1.0);
    walk.shown.pointer(&walk.state, &mut walk.canvas, wheel, Mods::default());
    assert_ne!(selected(&walk).name, first.name);
    walk.key(Key::Home);
    assert_eq!(selected(&walk).name, first.name);
    walk.key(Key::Tab);
    walk.key(Key::Enter);
    assert!(matches!(
        walk.shown.orders.commands.as_slice(),
        [Command::SnapTo { window: WindowId(16), monitor: 7, plan: Plan::Quarters, zone: 3, fill: true }]
    ));
    walk.key(Key::Escape);
    assert!(walk.shown.orders.commands.is_empty());
}
