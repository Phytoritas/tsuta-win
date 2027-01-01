use super::*;
use crate::state::Sounds;
use layout::Face;

pub(super) fn track(row: Rect, id: Option<DisplayId>) -> Rect {
    let start = if id.is_some() { 74. } else { 48. };
    Rect::new(row.x + start, row.y, (row.w - start - 50.).max(1.), row.h)
}

impl Layout {
    pub(super) fn quick(&mut self, panel: &Connections, state: &State, canvas: &mut Canvas) {
        let s = &state.links;
        let mut switches = vec![];
        if let Some(on) = s.wifi {
            switches.push((Act::Wifi, "Wi-Fi", Icon::Wifi, on));
        }
        if let Some(on) = s.bluetooth {
            switches.push((Act::Bluetooth, "Bluetooth", Icon::Bluetooth, on));
        }
        if let Some(spot) = &s.hotspot {
            switches.push((Act::Hotspot, either("핫스팟", "Hotspot"), Icon::Hotspot, spot.on));
        }
        if !s.vpns.is_empty() {
            let connected = s.vpns.iter().any(|v| v.state == VpnState::Connected);
            switches.push((Act::Profiles, "VPN", Icon::Vpn, connected));
        }
        if let Some(on) = s.airplane {
            switches.push((Act::Airplane, either("비행기 모드", "Airplane"), Icon::Airplane, on));
        }
        self.y += 8.;
        if !switches.is_empty() {
            let width = ((self.width - 16.) / switches.len() as f32).min(92.);
            let left = (self.width - width * switches.len() as f32) / 2.;
            for (index, (act, label, icon, on)) in switches.into_iter().enumerate() {
                self.add(Some(act), label, Face::Quick(icon, on), Rect::new(left + width * index as f32, self.y, width, 66.));
            }
            self.y += 68.;
        }
        self.levels(panel, s);
        self.volume(&state.sounds);
        if let Some(spot) = s.hotspot.as_ref().filter(|s| s.on) {
            let clients = spot.clients;
            let count = if crate::words::is_korean() { format!("{clients}대 연결") } else { format!("{clients} connected") };
            self.add(None, &spot.name, Face::Note(false), Rect::new(16., self.y, self.width - 202., 32.));
            self.add(None, count, Face::Note(false), Rect::new(self.width - 180., self.y, 84., 32.));
            let show = panel.reveal_for.as_ref() == Some(&spot.name);
            let label = if show { either("암호 가리기", "Hide key") } else { either("암호 보기", "Show key") };
            self.add(Some(Act::Password), label, Face::Button(false), Rect::new(self.width - 94., self.y + 2., 78., 28.));
            self.y += 34.;
            if show && let Some(key) = &spot.password {
                let h = canvas.paragraph_height(key, self.width - 32., parts::text(13.5).fixed()) + 10.;
                self.add(
                    None,
                    either("핫스팟 암호", "Hotspot password"),
                    Face::Password,
                    Rect::new(16., self.y + 5., self.width - 32., h - 10.),
                );
                self.y += h;
            }
        }
        if panel.profiles {
            for vpn in &s.vpns {
                let target = Target::Vpn(vpn.id.clone());
                let status = if s.waiting.as_ref() == Some(&target) || vpn.state == VpnState::Changing {
                    either("확인 중", "Checking…")
                } else if vpn.state == VpnState::Connected {
                    either("연결됨", "Connected")
                } else {
                    either("연결 안 됨", "Disconnected")
                };
                let mut name = vpn.id.name.clone();
                if vpn.id.all_users && s.vpns.iter().any(|v| !v.id.all_users && v.id.name.eq_ignore_ascii_case(&name)) {
                    name.push_str(either(" · 모든 사용자", " · All users"));
                }
                self.line(Act::Vpn(vpn.id.clone()), &name, Face::Vpn(vpn.state == VpnState::Connected, status), 35.);
            }
        }
        if let Some((Target::Vpn(_) | Target::Hotspot | Target::Brightness | Target::Airplane, problem)) = s.problem {
            self.note(super::layout::error(problem), true);
        }
        self.y += 5.;
    }

    fn levels(&mut self, panel: &Connections, s: &Links) {
        let Some(average) = average(&s.brightness) else { return };
        let many = s.brightness.len() > 1;
        self.add(
            Some(Act::Brightness(None)),
            either("화면 밝기", "Brightness"),
            Face::Brightness(None, average),
            Rect::new(8., self.y, self.width - if many { 52. } else { 16. }, 38.),
        );
        if many {
            self.add(
                Some(Act::Monitors),
                either("화면별 밝기", "Individual displays"),
                Face::Monitors(panel.monitors),
                Rect::new(self.width - 42., self.y + 3., 32., 32.),
            );
        }
        self.y += 38.;
        if many && panel.monitors {
            for (index, level) in s.brightness.iter().enumerate() {
                let label = format!("{} {}", either("화면", "Display"), index + 1);
                self.line(Act::Brightness(Some(level.id)), &label, Face::Brightness(Some(level.id), level.percent), 34.);
            }
        }
    }
    fn volume(&mut self, sounds: &Sounds) {
        self.line(Act::Outputs, &sounds.output_label(), Face::Outputs, 34.);
        if sounds.output.is_none() {
            return;
        }
        let (percent, muted) = (percent(sounds), sounds.muted);
        let mute = if muted { either("소리 켜기", "Unmute") } else { either("소리 끄기", "Mute") };
        self.add(Some(Act::Mute), mute, Face::Speaker(muted), Rect::new(13., self.y + 2., 34., 34.));
        let line = Rect::new(8., self.y, self.width - 52., 38.);
        self.add(Some(Act::Volume), either("음량", "Volume"), Face::Volume(percent, muted), line);
        let more = Rect::new(self.width - 42., self.y + 3., 32., 32.);
        self.add(Some(Act::Sounds), either("소리 창 열기", "Open the sound pane"), Face::More, more);
        self.y += 38.;
    }
}

fn percent(sounds: &Sounds) -> u8 {
    crate::words::percent(sounds.volume).min(100) as u8
}

fn average(levels: &[Level]) -> Option<u8> {
    let n = levels.len();
    let sum: usize = levels.iter().map(|l| usize::from(l.percent)).sum();
    (n != 0).then(|| ((sum + n / 2) / n) as u8)
}

impl Connections {
    fn set_volume(percent: u8, cx: &mut Cx) {
        if cx.state.sounds.muted && percent > 0 {
            cx.send(Command::Mute(false));
        }
        cx.send(Command::Volume(f32::from(percent) / 100.));
    }
    pub(super) fn foot(&self) -> [(Act, Icon, &'static str, Rect); 4] {
        let y = self.pane.bottom() - FOOT + 4.;
        let left = self.pane.x + 8.;
        let width = (self.pane.w - 52.) / 3.;
        let at = |index: f32| Rect::new(left + index * width, y, width, FOOT - 8.);
        [
            (Act::Page(Page::Night), Icon::Moon, either("야간 모드", "Night light"), at(0.)),
            (Act::Page(Page::Display), Icon::Monitor, either("다른 화면", "Displays"), at(1.)),
            (Act::Page(Page::Energy), Icon::LeafLine, either("절전", "Energy"), at(2.)),
            (Act::Settings, Icon::Gear, crate::words::hub(), Rect::new(self.pane.right() - 42., y, 34., FOOT - 8.)),
        ]
    }
    pub(super) fn drag(&mut self, at: Point, cx: &mut Cx) {
        let id = match self.pressed {
            Some(Act::Brightness(id)) => id,
            Some(Act::Volume) => None,
            _ => return,
        };
        if let Some(item) = self.layout.items.iter().find(|i| i.a == self.pressed) {
            let area = track(self.at(item.rect), id);
            let value = (((at.x - area.x) / area.w).clamp(0., 1.) * 100.).round() as u8;
            if self.dragged != Some(value) {
                self.dragged = Some(value);
                match self.pressed {
                    Some(Act::Volume) => Self::set_volume(value, cx),
                    _ => cx.send(Command::Link(Wish::Brightness(id, value))),
                }
            }
        }
    }
    pub(super) fn adjust(&self, key: Key, cx: &mut Cx) -> bool {
        let levels = &cx.state.links.brightness;
        let current = match self.focus {
            Some(Act::Brightness(Some(id))) => levels.iter().find(|l| l.id == id).map(|l| l.percent),
            Some(Act::Brightness(None)) => average(levels),
            Some(Act::Volume) => Some(percent(&cx.state.sounds)),
            _ => return false,
        };
        let Some(current) = current else { return false };
        let value = match key {
            Key::Home => 0,
            Key::End => 100,
            Key::Left => current.saturating_sub(1),
            Key::Right => (current + 1).min(100),
            Key::PageDown => current.saturating_sub(10),
            Key::PageUp => (current + 10).min(100),
            _ => return false,
        };
        match self.focus {
            Some(Act::Brightness(id)) => cx.send(Command::Link(Wish::Brightness(id, value))),
            _ => Self::set_volume(value, cx),
        }
        true
    }
}
