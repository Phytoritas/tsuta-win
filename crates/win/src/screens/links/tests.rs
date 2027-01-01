use super::*;
use crate::{
    demo::{self, Demo},
    engine::Engine,
    screens::Screen,
    shown::{Pressed, Shown},
};
use trellis_words::Language;
use tsuta_ui::{desk::BAR_HEIGHT, graphics::Device as Graphics, layers::Stage};

struct Walk {
    state: State,
    canvas: Canvas,
    pane: Shown,
}
impl Walk {
    fn new(part: Part, height: f32) -> Self {
        let state = demo::state_of(Some(Screen::Connections), part, false);
        let mut canvas = Canvas::new(Graphics::quick().unwrap()).unwrap();
        let screen = Rect::new(0., 0., 920., height);
        let room = Room {
            screen,
            work: screen,
            bar: Rect::new(0., 0., 920., BAR_HEIGHT),
            anchor: Some(Rect::new(717., 0., 23., BAR_HEIGHT)),
            ..Default::default()
        };
        let mut pane = Shown::new(
            Some(Screen::Connections),
            Box::<Connections>::default(),
            Stage::without_window(&canvas.device, 1.),
            room,
            1.,
            part,
        );
        pane.place(&state, &mut canvas);
        pane.ask(&state, &mut canvas, |p, cx| p.opened(cx));
        pane.place(&state, &mut canvas);
        assert!(matches!(pane.orders.commands.pop(), Some(Command::Link(Wish::Open(true)))));
        Self { state, canvas, pane }
    }
    fn names(&self) -> Vec<Named> {
        self.pane.panel.names(&self.pane.view(&self.state))
    }
    fn point(&self, label: &str) -> Point {
        self.names().into_iter().find(|n| n.name.starts_with(label)).unwrap().area.center()
    }
    fn pointer(&mut self, p: Pointer) {
        self.pane.pointer(&self.state, &mut self.canvas, p, Mods::default());
    }
    fn click(&mut self, label: &str) {
        let p = self.point(label);
        self.pointer(Pointer::Down(p, Button::Left, 1));
        self.pointer(Pointer::Up(p, Button::Left));
        self.pane.place(&self.state, &mut self.canvas);
    }
    fn refresh(&mut self) {
        self.pane.ask(&self.state, &mut self.canvas, |p, cx| p.changed(What::Network, cx));
        self.pane.place(&self.state, &mut self.canvas);
    }
    fn apply(&mut self) {
        let command = self.pane.orders.commands.pop().unwrap();
        let mut demo = Demo::new(None);
        demo.carry_out(&mut self.state, command);
        self.refresh();
    }
    fn key(&mut self, k: Key) -> Pressed {
        self.pane.key(&self.state, &mut self.canvas, k, Mods::default())
    }
}
#[test]
fn from_settings_expands_only_the_requested_connection_without_acting() {
    let _turn = crate::words::speak(Language::Korean);
    let mut state = demo::state_of(Some(Screen::Connections), Part::Usual, false);
    let device = device_part("sora");
    let sunroom = state.links.networks.iter().find(|n| n.name == "Sunroom").unwrap().id.clone();
    let network = network_part(&sunroom);
    state.links.paired.reverse();
    state.links.networks.reverse();
    assert!(initial_target(device, &state.links) == Some(Target::Device("sora".into())));
    assert!(initial_target(network, &state.links) == Some(Target::Network(sunroom.clone())));
    state.links.paired.retain(|d| d.id != "sora");
    state.links.networks.retain(|n| n.id != sunroom);
    assert!(initial_target(device, &state.links).is_none());
    assert!(initial_target(network, &state.links).is_none());
    let audio = Walk::new(device, 820.);
    assert!(audio.names().iter().any(|n| n.name == "끊기"));
    assert!(audio.pane.orders.commands.is_empty());
    let wifi = Walk::new(network, 820.);
    assert!(wifi.names().iter().any(|n| matches!(n.role, Role::Field(_))));
    assert!(wifi.pane.orders.commands.is_empty());
}
#[test]
fn new_password_is_private_and_enter_targets_only_the_selected_network() {
    let _turn = crate::words::speak(Language::Korean);
    let mut w = Walk::new(Part::Usual, 820.);
    w.click("Sunroom");
    assert!(w.pane.letters(&w.state, &mut w.canvas, "a1 &<테스트>"));
    assert!(w.names().iter().any(|n| n.role == Role::Field(String::new())));
    assert!(!w.names().iter().any(|n| n.name.contains("a1")));
    w.click("보기");
    w.click("자동으로 연결");
    w.click("암호");
    assert!(matches!(w.key(Key::Enter), Pressed::Done));
    assert!(
        matches!(w.pane.orders.commands.last(),Some(Command::Link(Wish::Connect(id,true,password))) if id.ssid==b"Sunroom" && password=="a1 &<테스트>")
    );
    assert!(!format!("{:?}", w.pane.orders.commands).contains("a1"));
    w.apply();
    assert_eq!(w.state.links.networks[0].name, "Sunroom");
    assert!(w.state.links.networks[0].connected);
    assert!(matches!(w.key(Key::Escape), Pressed::Leave));
}
#[test]
fn monitor_anchor_and_keyboard_navigation_survive_a_short_monitor() {
    let _turn = crate::words::speak(Language::Korean);
    let mut w = Walk::new(Part::Bluetooth, 380.);
    let pane = parts::inner(w.pane.area);
    assert_eq!(pane.right(), 740.);
    assert_eq!(pane.y, BAR_HEIGHT + tsuta_ui::desk::BELOW_BAR);
    assert!(pane.bottom() <= 372.);
    assert!(w.names().iter().any(|n| n.name == "Bluetooth"));
    assert!(matches!(w.key(Key::Home), Pressed::Done));
    assert!(w.names().iter().any(|n| n.name == "Wi-Fi"));
    w.state.links = Links::default();
    w.refresh();
    assert!(w.names().iter().all(|n| !matches!(n.role, Role::Switch(_))));
    w.state.links.wifi = Some(true);
    w.state.links.networks.clear();
    w.state.links.location = true;
    w.refresh();
    w.click("위치 설정");
    assert!(matches!(w.pane.orders.commands.pop(), Some(Command::LocationSettings)));
}
#[test]
fn reorder_between_press_and_release_never_opens_another_row_and_forget_requires_two_presses() {
    let _turn = crate::words::speak(Language::Korean);
    let mut w = Walk::new(Part::Usual, 820.);
    let p = w.point("Studio 02");
    w.pointer(Pointer::Down(p, Button::Left, 1));
    w.state.links.networks.swap(1, 2);
    w.refresh();
    w.pointer(Pointer::Up(p, Button::Left));
    w.refresh();
    assert!(!w.names().iter().any(|n| n.role == Role::Entry(true)));
    w.click("Studio 02");
    w.click("삭제");
    assert!(w.pane.orders.commands.is_empty());
    w.click("정말 삭제");
    assert!(matches!(w.pane.orders.commands.last(),Some(Command::Link(Wish::Forget(id))) if id.ssid==b"Studio 02"));
}
#[test]
fn discovery_pairing_challenge_and_close_are_scoped_to_the_open_pane() {
    let _turn = crate::words::speak(Language::Korean);
    let mut w = Walk::new(Part::Bluetooth, 800.);
    w.state.links.wifi = None;
    w.refresh();
    w.click("새 기기 찾기");
    w.apply();
    w.click("Cloud 86");
    w.click("페어링");
    w.apply();
    assert!(w.names().iter().any(|n| n.name.contains("381 724")));
    w.click("같아요");
    w.apply();
    assert!(w.state.links.paired.iter().any(|d| d.id == "cloud"));
    w.pane.ask(&w.state, &mut w.canvas, |p, cx| p.closing(cx));
    assert!(matches!(w.pane.orders.commands.last(), Some(Command::Link(Wish::Open(false)))));
    w.apply();
    assert!(!w.state.links.discovering);
}

#[test]
fn brightness_has_one_master_and_stable_per_screen_keyboard_targets() {
    let _turn = crate::words::speak(Language::Korean);
    let mut w = Walk::new(Part::Usual, 850.);
    let level = |n: &Named| matches!(n.role, Role::Slider(_)) && n.name != "음량";
    let sliders = |w: &Walk| w.names().into_iter().filter(level).count();
    assert_eq!(sliders(&w), 1);
    w.click("화면별 밝기");
    assert_eq!(sliders(&w), 4);
    w.click("화면 2");
    w.apply();
    assert!(matches!(w.key(Key::End), Pressed::Done));
    w.apply();
    assert_eq!(w.state.links.brightness.iter().map(|l| l.percent).collect::<Vec<_>>(), [54, 100, 56]);
    w.click("화면 밝기");
    w.apply();
    w.key(Key::Home);
    w.apply();
    assert!(w.state.links.brightness.iter().all(|l| l.percent == 0));
    w.state.links.brightness.clear();
    w.refresh();
    assert_eq!(sliders(&w), 0);
}

#[test]
fn the_volume_moves_with_the_pointer_and_the_keys_and_ends_the_silence() {
    let _turn = crate::words::speak(Language::Korean);
    let mut w = Walk::new(Part::Usual, 850.);
    w.state.sounds.muted = true;
    w.refresh();
    let slider = w.names().into_iter().find(|n| n.name == "음량").unwrap().area;
    let end = Point { x: quick::track(slider, None).right(), y: slider.center().y };
    w.pointer(Pointer::Down(end, Button::Left, 1));
    w.pointer(Pointer::Up(end, Button::Left));
    assert!(matches!(&w.pane.orders.commands[..], [Command::Mute(false), Command::Volume(1.0)]));
    w.pane.orders.commands.clear();
    (w.state.sounds.muted, w.state.sounds.volume) = (false, 0.42);
    w.refresh();
    w.key(Key::Left);
    assert!(matches!(w.pane.orders.commands.pop(), Some(Command::Volume(v)) if (v - 0.41).abs() < 0.001));
    w.click("소리 끄기");
    assert!(matches!(w.pane.orders.commands.pop(), Some(Command::Mute(true))));
    w.click("소리 창 열기");
    assert!(matches!(w.pane.orders.commands.pop(), Some(Command::Toggle(Screen::Sound, Part::Usual))));
    w.state.sounds.output = None;
    w.refresh();
    assert!(w.names().iter().all(|n| n.name != "음량"));
}

#[test]
fn output_selection_follows_the_device_id_and_remains_available_without_a_default() {
    let _turn = crate::words::speak(Language::Korean);
    let mut w = Walk::new(Part::Bluetooth, 850.);
    w.state.sounds.outputs.push(tsuta_shell::system::sound::Output { id: "usb".into(), name: "헤드폰".into() });
    w.refresh();
    w.click("출력 장치  ·  스피커");
    let Some(Command::Menu(menu)) = w.pane.orders.commands.pop() else { panic!() };
    assert!(menu.items[0].ticked && !menu.items[1].ticked);
    assert!(matches!(&menu.items[1].command, Some(Command::Output(id)) if id == "usb"));
    w.state.sounds.output = Some("usb".into());
    w.state.sounds.outputs.reverse();
    w.refresh();
    assert!(w.names().iter().any(|n| n.name == "출력 장치  ·  헤드폰"));
    w.state.sounds.output = None;
    w.refresh();
    w.key(Key::Enter);
    let Some(Command::Menu(menu)) = w.pane.orders.commands.pop() else { panic!() };
    assert!(menu.items.iter().all(|i| !i.ticked));
    assert!(matches!(&menu.items[0].command, Some(Command::Output(id)) if id == "usb"));
    w.state.sounds.outputs.clear();
    w.refresh();
    w.click("출력 장치  ·  없음");
    let Some(Command::Menu(menu)) = w.pane.orders.commands.pop() else { panic!() };
    assert!(menu.items[0].command.is_none());
    assert!(matches!(menu.items[1].command, Some(Command::SoundSettings)));
}

#[test]
fn vpn_and_hotspot_follow_the_profile_and_password_visibility() {
    let _turn = crate::words::speak(Language::Korean);
    let mut w = Walk::new(Part::Usual, 850.);
    w.click("VPN");
    w.click("연구실");
    w.apply();
    assert!(w.state.links.vpns[0].state == VpnState::Connected);
    w.click("연구실");
    w.apply();
    assert!(w.state.links.vpns[0].state == VpnState::Disconnected);
    let mut shared = w.state.links.vpns[0].clone();
    shared.id.all_users = true;
    w.state.links.vpns.push(shared);
    w.refresh();
    w.click("연구실 · 모든 사용자");
    w.apply();
    assert!(w.state.links.vpns[0].state == VpnState::Disconnected);
    assert!(w.state.links.vpns[2].state == VpnState::Connected);
    w.state.links.vpns.clear();
    w.refresh();
    assert!(!w.names().iter().any(|n| n.name.contains("VPN")));
    w.click("핫스팟");
    w.apply();
    assert!(w.state.links.hotspot.as_ref().unwrap().password.is_none());
    w.click("암호 보기");
    w.apply();
    let key = w.state.links.hotspot.as_ref().unwrap().password.as_ref().unwrap();
    assert!(!w.names().iter().any(|n| n.name.contains(key)));
    assert!(!format!("{:?}", w.state.links).contains(key));
    w.click("암호 가리기");
    w.apply();
    assert!(w.state.links.hotspot.as_ref().unwrap().password.is_none());
    w.click("야간 모드");
    assert!(matches!(w.pane.orders.commands.pop(), Some(Command::Link(Wish::Settings(Page::Night)))));
}
