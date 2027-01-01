//! Controls are also the tab order, pointer targets and accessibility tree.
use super::*;
use tsuta_shell::system::network::{Reach, Way};

pub(super) const HEAD: f32 = 42.;
pub(super) const FOOT: f32 = 42.;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Act {
    Close,
    Settings,
    Page(Page),
    Hotspot,
    Password,
    Airplane,
    Profiles,
    List(bool),
    Vpn(VpnId),
    Brightness(Option<DisplayId>),
    Monitors,
    Volume,
    Outputs,
    Mute,
    Sounds,
    Location,
    Wifi,
    Bluetooth,
    Row(Target),
    Discover,
    Field,
    Show,
    Auto,
    Connect,
    Disconnect,
    Forget,
    Pair,
    Accept,
    Cancel,
    System,
}
pub(super) enum Face {
    Action(Icon),
    Quick(Icon, bool),
    Tab(bool),
    Brightness(Option<DisplayId>, u8),
    Monitors(bool),
    Volume(u8, bool),
    Outputs,
    Speaker(bool),
    More,
    Password,
    Vpn(bool, &'static str),
    Row(Icon, String, Option<u8>, bool, bool),
    Note(bool),
    Button(bool),
    Field,
    Eye,
    Tick(bool),
}
pub(super) struct Control {
    pub a: Option<Act>,
    pub label: String,
    pub face: Face,
    pub rect: Rect,
}
impl Control {
    pub fn name(&self, area: Rect) -> Named {
        let mut name = self.label.clone();
        let role = match &self.face {
            Face::Row(_, status, battery, _, open) => {
                name.push_str(&format!("  {status}"));
                if let Some(n) = battery {
                    name.push_str(&format!("  {n}%"));
                }
                Role::Entry(*open)
            }
            Face::Quick(Icon::Vpn, on) => {
                if *on {
                    name.push_str(either(" 연결됨", " connected"));
                }
                Role::Button
            }
            Face::Tab(chosen) => {
                if *chosen {
                    name.push_str(either(" 선택됨", " selected"));
                }
                Role::Button
            }
            Face::Quick(_, on) | Face::Tick(on) => Role::Switch(*on),
            Face::Vpn(on, status) => {
                name.push_str(&format!("  {status}"));
                Role::Switch(*on)
            }
            Face::Monitors(open) => Role::Entry(*open),
            Face::Brightness(_, value) => Role::Slider(f32::from(*value) / 100.),
            Face::Volume(value, _) => Role::Slider(f32::from(*value) / 100.),
            Face::Password => Role::Text,
            Face::Note(_) => Role::Text,
            Face::Field => Role::Field(String::new()),
            _ => Role::Button,
        };
        Named { area, name, role }
    }
}
#[derive(Default)]
pub(super) struct Layout {
    pub items: Vec<Control>,
    pub y: f32,
    pub width: f32,
}
pub(super) fn error(reason: Problem) -> String {
    match reason {
        Problem::Brightness => either("화면 밝기를 바꿀 수 없어요", "Couldn’t change brightness"),
        Problem::Hotspot => either("모바일 핫스팟을 확인해 주세요", "Check the mobile hotspot"),
        Problem::Vpn => either("VPN 연결을 확인해 주세요", "Check the VPN connection"),
        Problem::VpnSignIn => either("Windows 설정에서 로그인해 주세요", "Sign in through Windows Settings"),
        Problem::Denied => either("Windows에서 권한을 허용해 주세요", "Check permissions in Windows"),
        Problem::Password => either("암호를 확인해 주세요", "Check the password"),
        Problem::TimedOut => either("응답이 없어요. 다시 시도해 주세요", "No response. Please try again"),
        Problem::Missing => either("네트워크가 범위를 벗어났어요", "Network out of range"),
        Problem::Radio => either("Windows에서 전원을 바꿀 수 없어요", "Windows couldn’t switch the radio"),
        Problem::Audio => either("기기 전원과 연결 상태를 확인해 주세요", "Check the device and its connection"),
        Problem::Pair => either("기기의 페어링 상태를 확인해 주세요", "Check pairing mode on the device"),
        Problem::Save => either("네트워크 설정을 저장하지 못했어요", "Couldn’t save network settings"),
        Problem::Discovery => either("기기 검색을 시작하지 못했어요", "Couldn’t start discovery"),
        Problem::Unavailable => either("Windows 설정에서 확인해 주세요", "Check Windows Settings"),
        Problem::Wifi(code) => return format!("{}  ({code})", either("Wi-Fi 연결에 실패했어요", "Wi-Fi connection failed")),
        Problem::System(code) => {
            return format!("{}  ({code})", either("Windows에서 거절했어요", "Windows declined the request"));
        }
    }
    .into()
}
pub(crate) fn network_info(n: &Network) -> String {
    let mut notes = vec![];
    if n.connected {
        notes.push(either("연결됨", "Connected"))
    } else if n.saved {
        notes.push(either("저장됨", "Saved"))
    }
    if n.settings {
        notes.push(either("Windows 설정에서 연결", "Join in Windows Settings"))
    } else if !n.secure {
        notes.push(either("보안 없음", "Open"))
    } else if notes.is_empty() {
        notes.push(either("보안 설정됨", "Secured"))
    }
    if !n.band.is_empty() {
        notes.push(n.band)
    }
    notes.join("  ·  ")
}
impl Layout {
    pub(super) fn add(&mut self, a: Option<Act>, label: impl Into<String>, face: Face, rect: Rect) {
        self.items.push(Control { a, label: label.into(), face, rect });
    }
    pub(super) fn line(&mut self, a: Act, label: &str, face: Face, h: f32) {
        self.add(Some(a), label, face, Rect::new(8., self.y, self.width - 16., h));
        self.y += h;
    }
    pub(super) fn note(&mut self, text: impl Into<String>, alert: bool) {
        self.add(None, text, Face::Note(alert), Rect::new(16., self.y, self.width - 32., 26.));
        self.y += 26.;
    }
    pub(super) fn problem(&mut self, state: &Links, t: &Target) {
        if let Some((target, e)) = &state.problem
            && target == t
        {
            self.note(error(*e), true);
        }
    }
    fn buttons(&mut self, second: Option<(Act, &str)>, main: Option<(Act, &str)>) {
        let h = 29.;
        let w = if second.is_some() { (self.width - 40.) / 2. } else { self.width - 32. };
        if let Some((a, label)) = second {
            self.add(Some(a), label, Face::Button(false), Rect::new(16., self.y + 3., w, h));
        }
        if let Some((a, label)) = main {
            self.add(Some(a), label, Face::Button(true), Rect::new(self.width - w - 16., self.y + 3., w, h));
        }
        self.y += 40.;
    }
    fn field(&mut self, show: bool, pin: bool) {
        self.add(
            Some(Act::Field),
            if pin { either("PIN 입력", "Enter PIN") } else { either("암호", "Password") },
            Face::Field,
            Rect::new(16., self.y + 2., self.width - 70., 31.),
        );
        self.add(
            Some(Act::Show),
            if show { either("가리기", "Hide") } else { either("보기", "Show") },
            Face::Eye,
            Rect::new(self.width - 51., self.y + 2., 35., 31.),
        );
        self.y += 39.;
    }
    fn forget(panel: &Connections) -> (Act, &'static str) {
        (Act::Forget, if panel.confirm { either("정말 삭제할까요?", "Confirm removal") } else { either("삭제", "Forget") })
    }
    fn row(&mut self, panel: &Connections, state: &Links, target: &Target, name: &str, face: Face) -> bool {
        let expanded = panel.expanded.as_ref() == Some(target);
        let mut face = face;
        if let Face::Row(_, status, _, _, open) = &mut face {
            *open = expanded;
            if state.waiting.as_ref() == Some(target) {
                *status = either("연결을 확인하고 있어요", "Checking connection…").into();
            } else if let Some((t, e)) = &state.problem
                && t == target
                && !expanded
            {
                *status = error(*e);
            }
        }
        self.line(Act::Row(target.clone()), name, face, ROW);
        if expanded {
            self.problem(state, target);
        }
        expanded
    }
    fn network(&mut self, p: &Connections, s: &Links, n: &Network) {
        let icon = match n.strength {
            0..=40 => Icon::WifiLow,
            41..=70 => Icon::WifiMedium,
            _ => Icon::Wifi,
        };
        let target = Target::Network(n.id.clone());
        if !self.row(p, s, &target, &n.name, Face::Row(icon, network_info(n), None, n.connected, false)) || s.waiting.is_some() {
            return;
        }
        if !n.settings {
            if !n.saved && !n.connected && n.secure {
                self.field(p.show, false);
            }
            if n.saved || !n.connected {
                self.line(
                    Act::Auto,
                    either("자동으로 연결", "Connect automatically"),
                    Face::Tick(if n.connected { n.auto } else { p.auto }),
                    31.,
                );
            }
        }
        let main = if n.connected {
            (Act::Disconnect, either("끊기", "Disconnect"))
        } else if n.settings {
            (Act::System, either("Windows 설정", "Windows Settings"))
        } else {
            (Act::Connect, either("연결", "Connect"))
        };
        self.buttons(n.saved.then(|| Self::forget(p)), Some(main));
    }
    fn device(&mut self, p: &Connections, s: &Links, d: &Device, nearby: bool) {
        let icon = match d.kind {
            Kind::Audio => Icon::Headphones,
            Kind::Keyboard => Icon::Keyboard,
            Kind::Mouse => Icon::Mouse,
            Kind::Computer => Icon::Computer,
            Kind::Phone => Icon::Phone,
            Kind::Other => Icon::Bluetooth,
        };
        let info = if nearby {
            either("페어링 가능", "Ready to pair")
        } else if d.connected {
            either("연결됨", "Connected")
        } else if d.kind == Kind::Audio {
            either("페어링됨", "Paired")
        } else {
            either("켜면 저절로 연결돼요", "Connects when turned on")
        };
        let target = Target::Device(d.id.clone());
        if !self.row(p, s, &target, &d.name, Face::Row(icon, info.into(), d.battery, d.connected, false)) {
            return;
        }
        if let Some(waiting) = &s.waiting {
            if waiting == &target
                && let Some(prompt) = &s.challenge
            {
                let accept = match prompt {
                    Challenge::Enter => {
                        self.field(p.show, true);
                        Some((Act::Accept, either("확인", "OK")))
                    }
                    Challenge::Display(pin) => {
                        self.note(format!("{}  {pin}", either("기기에서 입력해 주세요", "Enter on device")), false);
                        None
                    }
                    Challenge::Compare(pin) => {
                        self.note(format!("{}  {pin}", either("기기와 코드가 같나요?", "Does this code match?")), false);
                        Some((Act::Accept, either("같아요", "Match")))
                    }
                };
                self.buttons(Some((Act::Cancel, either("취소", "Cancel"))), accept);
            }
        } else if nearby {
            self.buttons(None, Some((Act::Pair, either("페어링", "Pair"))));
        } else {
            let main = (d.kind == Kind::Audio).then(|| {
                if d.connected {
                    (Act::Disconnect, either("끊기", "Disconnect"))
                } else {
                    (Act::Connect, either("연결", "Connect"))
                }
            });
            self.buttons(Some(Self::forget(p)), main);
        }
    }
    pub fn new(panel: &Connections, state: &State, width: f32, canvas: &mut Canvas) -> Self {
        let mut l = Layout { width, ..Default::default() };
        let s = &state.links;
        let cable = state.network.way == Way::Cable && state.network.reach != Reach::Nothing;
        l.quick(panel, state, canvas);
        if cable {
            l.note(either("유선 네트워크에 연결돼 있어요", "Connected by Ethernet"), false);
        }
        l.problem(s, &Target::Wifi);
        l.problem(s, &Target::Bluetooth);
        let both = s.wifi == Some(true) && s.bluetooth == Some(true);
        if both {
            let width = (width - 28.) / 2.;
            for (bt, title) in
                [(false, either("무선 네트워크", "Wi-Fi networks")), (true, either("Bluetooth 기기", "Bluetooth devices"))]
            {
                let x = if bt { 16. + width } else { 12. };
                l.add(Some(Act::List(bt)), title, Face::Tab(panel.bluetooth == bt), Rect::new(x, l.y, width, 32.));
            }
            l.y += 39.;
        }
        if s.wifi == Some(true) && (!both || !panel.bluetooth) {
            if s.location {
                l.note(either("Wi-Fi 목록을 보려면 위치 권한이 필요해요", "Allow location access to see Wi-Fi networks"), false);
                l.buttons(None, Some((Act::Location, either("위치 설정", "Location settings"))));
            } else if s.networks.is_empty() {
                l.note(either("표시할 네트워크가 없어요", "No networks in range"), false);
            }
            for n in &s.networks {
                l.network(panel, s, n);
            }
            l.y += 6.;
        }
        if s.bluetooth == Some(true) && (!both || panel.bluetooth) {
            for d in &s.paired {
                l.device(panel, s, d, false);
            }
            let (icon, label) = if s.discovering {
                (Icon::Close, either("검색 중지", "Stop searching"))
            } else {
                (Icon::Plus, either("새 기기 찾기", "Find new devices"))
            };
            l.line(Act::Discover, label, Face::Action(icon), 38.);
            if s.discovering {
                if s.nearby.is_empty() {
                    l.note(either("페어링할 기기를 찾고 있어요", "Looking for devices to pair…"), false);
                }
                for d in &s.nearby {
                    l.device(panel, s, d, true);
                }
            }
            l.y += 4.;
        }
        if s.bluetooth.is_none() && s.wifi.is_none() && s.hotspot.is_none() && s.vpns.is_empty() && !cable {
            if s.brightness.is_empty() && s.airplane.is_none() {
                l.y = 8.;
            }
            l.note(either("사용할 수 있는 연결이 없어요", "No connections available"), false);
            l.y += 8.;
        }
        l
    }
}
