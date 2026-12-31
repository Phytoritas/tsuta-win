use super::*;
use crate::screens::moments::ago;
use crate::updates::{self, Version};
use crate::{session::Action, settings::ThemeChoice};
use trellis_words::Language;
use tsuta_shell::system::links::VpnState;

impl Row {
    pub(super) fn new(icon: Icon, name: impl Into<String>, act: Act) -> Self {
        Self { icon, name: name.into(), note: String::new(), act, face: Face::Line, area: Rect::default() }
    }
    pub(super) fn page(page: Page, note: impl Into<String>) -> Self {
        Self::new(page.info().0, page.name(), Act::Go(page)).note(note)
    }
    pub(super) fn send(icon: Icon, name: impl Into<String>, command: Command) -> Self {
        Self::new(icon, name, Act::Send(Box::new(command)))
    }
    pub(super) fn caption(name: impl Into<String>) -> Self {
        Self::new(Icon::Info, name, Act::None).face(Face::Caption)
    }
    pub(super) fn face(mut self, face: Face) -> Self {
        self.face = face;
        self
    }
    pub(super) fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }
    pub(super) fn level(icon: Icon, name: impl Into<String>, slider: Slider, value: u8) -> Self {
        Self::new(icon, name, Act::Slide(slider)).face(Face::Level(value.min(100)))
    }
    pub(super) fn toggle(icon: Icon, name: &str, on: bool, send: impl FnOnce(bool) -> Command) -> Self {
        Self::send(icon, name, send(!on)).face(Face::Switch(on))
    }
    pub(super) fn open(icon: Icon, name: &str, screen: Screen, part: Part) -> Self {
        Self::send(icon, name, Command::Open(screen, part))
    }
    pub(super) fn slider(&self) -> Option<&Slider> {
        match &self.act {
            Act::Slide(slider) => Some(slider),
            _ => None,
        }
    }
    pub(super) fn external(&self) -> bool {
        matches!(&self.act,Act::Send(command) if matches!(**command,Command::System(_)))
    }
    pub(super) fn connection(&self) -> Option<Part> {
        if let Act::Send(command) = &self.act
            && let Command::Open(Screen::Connections, part) = **command
        {
            Some(part)
        } else {
            None
        }
    }
    pub(super) fn radio(&self) -> bool {
        matches!(&self.act, Act::Send(cmd) if matches!(**cmd,
            Command::Link(Wish::Wifi(_) | Wish::Bluetooth(_) | Wish::Hotspot(_) | Wish::Airplane(_))))
    }
    pub(super) fn app(&self) -> Option<&pc::Software> {
        match &self.act {
            Act::App(app) => Some(app),
            _ => None,
        }
    }
    pub(super) fn enabled(&self) -> bool {
        !matches!(self.act, Act::None)
    }
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1_073_741_824.)
}

pub(super) fn master(rows: &mut Vec<Row>, s: &State) {
    if s.sounds.output.is_some() {
        rows.push(Row::level(Icon::Speaker, either("음량", "Volume"), Slider::Master, words::percent(s.sounds.volume) as u8));
        rows.push(Row::toggle(Icon::SpeakerOff, either("음소거", "Mute"), s.sounds.muted, Command::Mute));
    }
}

pub(super) fn lights(rows: &mut Vec<Row>, s: &State, individual: bool) {
    let levels = &s.links.brightness;
    if !levels.is_empty() {
        let sum: usize = levels.iter().map(|level| usize::from(level.percent)).sum();
        let mean = ((sum + levels.len() / 2) / levels.len()) as u8;
        rows.push(Row::level(Icon::Sun, either("화면 밝기", "Brightness"), Slider::Light(None), mean));
        if individual && levels.len() > 1 {
            for (i, level) in levels.iter().enumerate() {
                let name = format!("{} {}", either("화면", "Display"), i + 1);
                rows.push(Row::level(Icon::Sun, name, Slider::Light(Some(level.id)), level.percent));
            }
        }
    }
}

fn tiles(rows: &mut Vec<Row>, s: &State, pages: &[Page]) {
    for &page in pages {
        let detail = match page {
            Page::Sound => s
                .sounds
                .outputs
                .iter()
                .find(|output| Some(&output.id) == s.sounds.output.as_ref())
                .map(|output| output.name.as_str())
                .unwrap_or(either("출력 · 볼륨 믹서", "Output & mixer")),
            Page::Power => either("배터리 · 전원 관리 옵션", "Battery & power plans"),
            Page::Storage => either("드라이브 · 저장 공간", "Drives & free space"),
            Page::About => either("장치 · Windows 사양", "Device & Windows"),
            Page::Display => either("해상도 · 주사율", "Resolution & refresh"),
            Page::Network => either("Wi-Fi · VPN · 이더넷", "Wi-Fi, VPN & Ethernet"),
            Page::Appearance => either("테마 · 배경 · 색", "Themes & wallpaper"),
            Page::Apps => either("기본 앱 · 시작 앱", "Defaults & startup"),
            Page::Control => either("설정 항목 · 시스템 도구", "Applets & tools"),
            Page::Tsuta => either("셸 · 작업 표시줄 · 단축키", "Shell, bar & shortcuts"),
            Page::Mouse => either("포인터 · 스크롤 · 클릭 잠금", "Pointer, scrolling & ClickLock"),
            Page::Keyboard => either("키 반복 속도 · 대기 시간", "Repeat rate & delay"),
            Page::Time => either("시간대 · 동기화", "Time zone & sync"),
            Page::Update => either("업데이트 및 기록", "Updates & history"),
            _ => "",
        };
        rows.push(Row::page(page, detail).face(Face::Tile));
    }
}

/// Tsuta Win itself, a newer one if there is any, and the question for it.
fn versions(rows: &mut Vec<Row>, s: &State) {
    let updates = &s.updates;
    rows.push(Row::new(Icon::LeafLine, "Tsuta Win", Act::None).note(Version::own().to_string()));
    if let Some(newer) = updates.newer() {
        rows.push(
            Row::send(Icon::Download, words::version_out(newer), Command::Updates(updates::Wish::Open))
                .note(words::update_page()),
        );
    }
    let last = match updates.asked {
        _ if updates.asking.is_some() => words::update_checking().to_owned(),
        Some(_) if !updates.answered => words::update_failed().to_owned(),
        Some(asked) => format!("{} {}", either("마지막 확인", "Checked"), ago(asked, s)),
        None => String::new(),
    };
    rows.push(Row::send(Icon::Refresh, words::update_check(), Command::Updates(updates::Wish::Check)).note(last));
}

pub(super) fn quick_connections(rows: &mut Vec<Row>, s: &State, page: Page) {
    use crate::screens::links;
    use tsuta_shell::system::links::Kind;
    let devices = matches!(page, Page::Devices | Page::Detail("bluetooth"));
    if devices {
        if s.links.bluetooth == Some(true) && !s.links.paired.is_empty() {
            for connected in [true, false] {
                let label = if connected {
                    either("연결된 장치", "Connected devices")
                } else {
                    either("저장된 장치", "Saved devices")
                };
                rows.push(Row::caption(label).face(Face::Group));
                for device in s.links.paired.iter().filter(|d| d.connected == connected) {
                    let icon = match device.kind {
                        Kind::Audio => Icon::Headphones,
                        Kind::Mouse => Icon::Mouse,
                        Kind::Keyboard => Icon::Keyboard,
                        Kind::Phone => Icon::Phone,
                        Kind::Computer => Icon::Computer,
                        Kind::Other => Icon::Bluetooth,
                    };
                    let status = match (connected, device.battery) {
                        (true, Some(level)) => format!("{level}%"),
                        (true, None) => either("연결됨", "Connected").into(),
                        _ => either("페어링됨", "Paired").into(),
                    };
                    rows.push(
                        Row::open(icon, &device.name, Screen::Connections, links::device_part(&device.id))
                            .note(status)
                            .face(Face::Item),
                    );
                }
                if rows.last().is_some_and(|r| r.face == Face::Group) {
                    rows.push(Row::new(Icon::Bluetooth, either("장치 없음", "No devices"), Act::None).face(Face::Item));
                }
            }
        }
        rows.push(Row::open(
            Icon::Plus,
            either("Bluetooth 장치 추가 및 관리", "Add or manage Bluetooth devices"),
            Screen::Connections,
            Part::Bluetooth,
        ));
        if page != Page::Devices {
            return;
        }
        rows.push(Row::caption(either("장치 설정", "Device settings")));
        tiles(rows, s, &[Page::Mouse, Page::Keyboard]);
    } else {
        let saved = page == Page::Detail("network-wifisettings");
        if s.links.wifi == Some(true) && s.links.networks.iter().any(|n| !saved || n.saved) {
            let title = if saved {
                either("근처의 저장된 네트워크", "Saved networks nearby")
            } else {
                either("사용 가능한 Wi-Fi", "Available Wi-Fi")
            };
            rows.push(Row::caption(title).face(Face::Group));
            // Keep nearby networks bounded, with the current connection first.
            let networks = &s.links.networks;
            let limit = if page == Page::Network { 5 } else { networks.len() };
            for n in networks
                .iter()
                .filter(|n| n.connected)
                .chain(networks.iter().filter(|n| !n.connected))
                .filter(|n| !saved || n.saved)
                .take(limit)
            {
                let icon = match n.strength {
                    0..=40 => Icon::WifiLow,
                    41..=70 => Icon::WifiMedium,
                    _ => Icon::Wifi,
                };
                rows.push(
                    Row::open(icon, &n.name, Screen::Connections, links::network_part(&n.id))
                        .note(links::network_info(n))
                        .face(Face::Item),
                );
            }
        }
        rows.push(Row::open(
            Icon::Wifi,
            either("모든 Wi-Fi 네트워크 보기", "Show all Wi-Fi networks"),
            Screen::Connections,
            Part::Usual,
        ));
        if page != Page::Network {
            return;
        }
        rows.push(Row::caption(either("다른 연결", "Other connections")));
    }
    // Promote native destinations, moving them rather than duplicating them.
    let featured: &[&str] = if devices {
        &["printers", "devices-touchpad", "camera", "usb"]
    } else {
        &[
            "network-ethernet",
            "network-vpn",
            "network-mobilehotspot",
            "network-proxy",
            "network-dialup",
            "network-advancedsettings",
        ]
    };
    let mut other = Vec::new();
    catalog::links(&mut other, page);
    for &name in featured {
        if let Some(index) = other.iter().position(|r| matches!(r.act, Act::Go(Page::Detail(p)) if p == name)) {
            rows.push(other.remove(index).face(Face::Tile));
        }
    }
    rows.extend(other);
}

pub(super) fn radios(rows: &mut Vec<Row>, s: &State, page: Page) {
    let links = &s.links;
    if matches!(
        page,
        Page::Home
            | Page::Network
            | Page::Detail("network-wifi" | "network-wifisettings" | "network-airplanemode" | "privacy-radios")
    ) && let Some(on) = links.wifi
    {
        let mut row = Row::toggle(Icon::Wifi, "Wi-Fi", on, |next| Command::Link(Wish::Wifi(next)));
        if let Some(network) = links.networks.iter().find(|network| network.connected) {
            row.note = network.name.clone();
        }
        rows.push(row);
    }
    if matches!(page, Page::Home | Page::Devices | Page::Detail("bluetooth" | "network-airplanemode" | "privacy-radios"))
        && let Some(on) = links.bluetooth
    {
        let mut row = Row::toggle(Icon::Bluetooth, "Bluetooth", on, |next| Command::Link(Wish::Bluetooth(next)));
        let n = links.paired.iter().filter(|d| d.connected).count();
        if on && n > 0 {
            row.note = if words::is_korean() { format!("장치 {n}개 연결됨") } else { format!("{n} connected") };
        }
        rows.push(row);
    }
    if matches!(page, Page::Home | Page::Network | Page::Detail("network-mobilehotspot"))
        && let Some(hotspot) = &links.hotspot
    {
        rows.push(
            Row::toggle(Icon::Hotspot, either("모바일 핫스팟", "Mobile hotspot"), hotspot.on, |next| {
                Command::Link(Wish::Hotspot(next))
            })
            .note(&hotspot.name),
        );
    }
    if matches!(page, Page::Home | Page::Network | Page::Detail("network-airplanemode"))
        && let Some(on) = links.airplane
    {
        rows.push(Row::toggle(Icon::Airplane, either("비행기 모드", "Airplane mode"), on, |next| {
            Command::Link(Wish::Airplane(next))
        }));
    }
    if matches!(page, Page::Network | Page::Detail("network-vpn")) {
        for vpn in &links.vpns {
            let on = vpn.state == VpnState::Connected;
            let name = format!("VPN   {}", vpn.id.name);
            if vpn.state == VpnState::Changing {
                rows.push(Row::new(Icon::Vpn, name, Act::None).note(either("연결 변경 중", "Changing connection…")));
            } else {
                rows.push(Row::toggle(Icon::Vpn, &name, on, |next| Command::Link(Wish::Vpn(vpn.id.clone(), next))));
            }
        }
    }
    if page != Page::Home && links.problem.is_some() {
        rows.push(Row::caption(either(
            "연결을 확인하려면 빠른 설정을 열어 주세요.",
            "Open Quick settings to check the connection.",
        )));
    }
}

pub(super) fn themes(rows: &mut Vec<Row>, s: &State) {
    rows.push(Row::caption(either("테마", "Theme")));
    for (mode, icon, text) in [
        (ThemeChoice::Follow, Icon::Theme, words::follow()),
        (ThemeChoice::Light, Icon::Sunny, words::light()),
        (ThemeChoice::Dark, Icon::Moon, words::dark()),
    ] {
        rows.push(Row::send(icon, text, Command::Theme(mode)).face(Face::Choice(s.settings.theme == mode)));
    }
}

impl Pane {
    pub(super) fn contents(&self, s: &State) -> Vec<Row> {
        use Page::*;
        if let Some(preview) = &self.preview {
            let seconds = preview.remaining().as_secs_f32().ceil() as u64;
            let text = if words::is_korean() {
                format!("{seconds}초 후 원래 화면으로 돌아가요.")
            } else {
                format!("The previous mode returns in {seconds} seconds.")
            };
            return vec![
                Row::caption(text),
                Row::new(Icon::Undo, either("원래대로", "Revert"), Act::Confirm(false)),
                Row::new(Icon::Check, either("이번 로그인 동안 유지", "Keep until sign-out"), Act::Confirm(true)),
            ];
        }
        if self.busy {
            return vec![Row::caption(either("변경 중이에요", "Applying changes…"))];
        }
        if let Some(rows) = self.software.question() {
            return rows;
        }
        if self.page != Software && !self.field.text().trim().is_empty() {
            return catalog::search(self.field.text());
        }
        let mut rows = Vec::new();
        let r = &mut rows;
        let p = self.page;
        if self.error {
            r.push(Row::caption(either(
                "변경할 수 없어요. 현재 설정을 다시 확인해 주세요.",
                "Could not apply the change. Check the current setting.",
            )));
        }
        if self.loading
            && matches!(
                p,
                Display | Modes(_) | About | Power | Storage | Mouse | Keyboard | Access | Choose(_) | Detail(_) | Panel(_)
            )
        {
            r.push(Row::caption(either("장치 정보를 읽고 있어요", "Reading device information…")));
        }
        self.inspection.append(r);
        self.section(r, s, p);
        if !matches!(p, Home | Network | Devices | Control | Software | Choose(_) | Modes(_) | Tsuta) {
            catalog::links(r, p);
        }
        rows
    }

    /// Reuse the same real controls on a related page without recursively
    /// appending its navigation or Windows links.
    pub(super) fn section(&self, r: &mut Vec<Row>, s: &State, p: Page) {
        use Page::*;
        let settings = &s.settings;
        let hardware = &self.snapshot;
        match p {
            Detail(key) => self.detail(r, s, key),
            Panel(item) => self.applet(r, s, item),
            Home => {
                radios(r, s, Home);
                r.push(Row::caption(either("자주 쓰는 설정", "Frequent settings")));
                tiles(r, s, &[Display, Sound, Power, Mouse, Apps, Time]);
                r.push(Row::caption(either("PC 상태", "PC status")));
                tiles(r, s, &[Update, Storage]);
                r.push(Row::caption(either("빠른 설정", "Quick settings")));
                master(r, s);
                lights(r, s, false);
                r.push(Row::open(
                    Icon::Wifi,
                    either("네트워크 및 장치 연결", "Connect networks & devices"),
                    Screen::Connections,
                    Part::Usual,
                ));
                r.push(Row::caption(either("관리", "Manage")));
                tiles(r, s, &[Control, Tsuta]);
                r.push(catalog::native_settings());
            }
            System => {
                tiles(r, s, &Page::SYSTEM);
                r.push(
                    Row::open(Icon::Monitor, either("실행 중인 프로그램", "Running programs"), Screen::Load, Part::Processor)
                        .note("CPU · RAM · GPU")
                        .face(Face::Tile),
                );
                r.push(Row::open(Icon::Desktops, words::tidy(), Screen::Tidy, Part::Usual));
                r.push(Row::open(Icon::Bell, either("알림 센터", "Notifications"), Screen::Alerts, Part::Usual));
                r.push(Row::open(Icon::Clipboard, words::clipboard(), Screen::Sheet, Part::Clips));
            }
            Display => {
                lights(r, s, true);
                for (i, display) in hardware.displays.iter().enumerate() {
                    let go = if display.modes.len() > 1 { Act::Go(Modes(i)) } else { Act::None };
                    r.push(Row::new(Icon::Monitor, &display.name, go).note(display.current.label()));
                }
                r.push(Row::open(Icon::Desktops, words::tidy(), Screen::Tidy, Part::Usual));
            }
            Modes(i) => {
                if let Some(display) = hardware.displays.get(i) {
                    r.push(Row::caption(&display.name));
                    r.push(Row::caption(either(
                        "새 화면을 15초간 시험해요. 확인하면 로그아웃할 때까지 유지해요.",
                        "Try a mode for 15 seconds. Confirm to keep it until sign-out.",
                    )));
                    for (n, mode) in display.modes.iter().enumerate() {
                        let active = *mode == display.current;
                        r.push(
                            Row::new(Icon::Monitor, mode.label(), if active { Act::None } else { Act::TryMode(n) })
                                .face(Face::Choice(active)),
                        );
                    }
                } else {
                    r.push(Row::page(Display, ""));
                }
            }
            Sound => {
                master(r, s);
                if self.page != Detail("apps-volume") && !s.sounds.outputs.is_empty() {
                    r.push(Row::caption(either("출력 장치", "Output devices")));
                    for output in &s.sounds.outputs {
                        r.push(
                            Row::send(Icon::Headphones, &output.name, Command::Output(output.id.clone()))
                                .face(Face::Choice(Some(&output.id) == s.sounds.output.as_ref())),
                        );
                    }
                }
                if matches!(self.page, Sound | Detail("apps-volume")) && !s.sounds.voices.is_empty() {
                    r.push(Row::caption(either("앱별 볼륨", "Volume by app")));
                    for voice in &s.sounds.voices {
                        r.push(Row::level(
                            Icon::App,
                            &voice.name,
                            Slider::Voice(voice.id.clone()),
                            words::percent(voice.volume) as u8,
                        ));
                        let label = format!("{}   {}", voice.name, either("음소거", "Mute"));
                        r.push(Row::toggle(Icon::SpeakerOff, &label, voice.muted, |muted| Command::VoiceMute {
                            id: voice.id.clone(),
                            muted,
                        }));
                    }
                }
                r.push(Row::open(Icon::Waves, words::sound(), Screen::Sound, Part::Usual));
            }
            Power => {
                if let Some(power) = s.power
                    && let Some(battery) = power.battery
                {
                    let label = if battery.charging {
                        either("충전 중", "Charging")
                    } else if power.plugged {
                        either("전원 연결됨", "Plugged in")
                    } else {
                        either("배터리 사용 중", "On battery")
                    };
                    r.push(
                        Row::new(Icon::Battery, label, Act::None)
                            .note(format!("{}%", battery.percent))
                            .face(Face::Gauge(f32::from(battery.percent) / 100.)),
                    );
                }
                if !hardware.plans.is_empty() {
                    r.push(Row::caption(either("전원 관리 옵션", "Power plan")));
                    for (i, plan) in hardware.plans.iter().enumerate() {
                        r.push(
                            Row::new(Icon::LeafLine, &plan.name, if plan.active { Act::None } else { Act::Plan(i) })
                                .face(Face::Choice(plan.active)),
                        );
                    }
                }
            }
            Storage => {
                for drive in &hardware.drives {
                    let free = gib(drive.free);
                    let total = gib(drive.total);
                    let detail = if words::is_korean() {
                        format!("{total} 중 {free} 사용 가능")
                    } else {
                        format!("{free} free of {total}")
                    };
                    let used = 1. - (drive.free as f32 / drive.total.max(1) as f32).clamp(0., 1.);
                    r.push(Row::new(Icon::Disk, &drive.name, Act::None).note(detail).face(Face::Gauge(used)));
                }
                if s.trellis.is_some() {
                    r.push(Row::send(Icon::FolderLine, words::open_trellis(), Command::OpenTrellis));
                }
                for tool in ["diskmgmt.msc", "cleanmgr.exe"] {
                    if let Some(deed) = crate::deeds::windows::for_action(Action::Tool(tool)) {
                        r.push(Row::send(deed.icon, deed.name(), deed.command).note(either("시스템 도구", "System tool")));
                    }
                }
            }
            About => {
                for (name, value) in &hardware.about {
                    r.push(Row::new(Icon::Info, name, Act::None).note(value));
                }
                versions(r, s);
            }
            Network | Devices => {
                radios(r, s, p);
                quick_connections(r, s, p);
            }
            Appearance => {
                themes(r, s);
                if s.starts.is_some() {
                    r.push(Row::toggle(Icon::Theme, words::windows_colours(), settings.windows_colours, Command::WindowsColours));
                    r.push(Row::toggle(Icon::Picture, words::wallpaper(), settings.wallpaper, Command::Wallpaper));
                    r.push(Row::open(Icon::Picture, words::change_wallpaper(), Screen::Walls, Part::Usual));
                }
                r.push(Row::page(Tsuta, either("작업 표시줄과 창", "Taskbar & windows")));
            }
            Apps => {
                r.push(Row::page(Software, either("앱 이름 · 게시자 · 버전", "App name, publisher & version")));
                r.push(Row::page(Detail("defaultapps"), self.defaults.as_deref().unwrap_or_default()));
                r.push(Row::page(Detail("startupapps"), either("시작 프로그램 관리", "Manage startup programs")));
                r.push(Row::open(Icon::App, either("실행 중인 프로그램", "Running programs"), Screen::Load, Part::Processor));
                if s.starts.is_some() {
                    r.push(Row::open(Icon::Windows, words::takeover(), Screen::Takeover, Part::Usual));
                }
            }
            Time => {
                r.push(Row::page(Keyboard, either("키 반복 속도 및 대기 시간", "Repeat rate & delay")));
                r.push(Row::caption(either("츠타 윈 표시 언어", "Tsuta Win language")));
                r.push(
                    Row::send(Icon::Letter, words::follow_language(), Command::Speak(None))
                        .face(Face::Choice(settings.language.is_none())),
                );
                for language in Language::ALL {
                    let code = language.code();
                    r.push(
                        Row::send(Icon::Letter, language.display_name(), Command::Speak(Some(code.to_owned())))
                            .face(Face::Choice(settings.language.as_deref() == Some(code))),
                    );
                }
                r.push(Row::open(Icon::Calendar, words::calendars(), Screen::Calendars, Part::Usual));
            }
            Tsuta => {
                if let Some(starts) = s.starts {
                    r.push(
                        Row::open(Icon::Windows, words::takeover(), Screen::Takeover, Part::Usual)
                            .note(either("바탕 화면 셸 · 파일 검색 · 기본 도구", "Desktop shell, search & tools")),
                    );
                    r.push(Row::toggle(Icon::Play, words::with_windows(), starts, Command::StartWithWindows));
                    if !tsuta_shell::desktop::active() {
                        r.push(Row::toggle(Icon::Desktop, words::instead(), settings.instead, Command::Instead));
                    }
                }
                if settings.instead {
                    r.push(Row::toggle(
                        Icon::Keyboard,
                        words::notification_shortcuts(),
                        settings.notification_shortcuts,
                        Command::NotificationShortcuts,
                    ));
                    r.push(Row::toggle(Icon::Tab, words::group_alt_tab(), settings.group_alt_tab, Command::GroupAltTab));
                    r.push(
                        Row::toggle(
                            Icon::Monitor,
                            words::switch_here(),
                            settings.switch_this_monitor,
                            Command::SwitchThisMonitor,
                        )
                        .note("Alt+Tab"),
                    );
                    r.push(Row::toggle(Icon::Split, words::snap(), settings.snap, Command::Snap));
                    r.push(Row::toggle(Icon::Desktop, words::desktop_menu(), settings.desktop_menu, Command::UseDesktopMenu));
                }
                r.push(Row::toggle(Icon::Flow, words::gauges(), settings.gauges, Command::Gauges));
                r.push(Row::toggle(Icon::Sharing, words::share(), s.tidying.sharing, Command::Share));
                // The same section stands on a page about the taskbar, where this has no place.
                if self.page == Tsuta {
                    r.push(
                        Row::toggle(Icon::Bell, words::update_news(), settings.update_news, Command::UpdateNews)
                            .note(words::update_source()),
                    );
                    versions(r, s);
                }
                r.push(Row::page(Appearance, ""));
                r.push(Row::page(Time, words::language()));
            }
            Control => {
                control::append(r);
            }
            Mouse | Keyboard | Access | Choose(_) => {
                self.preferences.append(r, p);
                if p == Access {
                    r.push(Row::page(Keyboard, either("메뉴 바로 가기 키", "Menu access keys")));
                    r.push(Row::page(Mouse, either("포인터 및 클릭 잠금", "Pointer & ClickLock")));
                } else if let Choose(setting) = p
                    && r.is_empty()
                {
                    r.push(Row::page(setting.details().0, ""));
                }
            }
            Accounts => {
                if let Some(account) = &hardware.account {
                    r.push(Row::new(Icon::Group, either("현재 사용자", "Current user"), Act::None).note(account));
                }
                details::uac(r);
                r.push(Row::page(Panel("Microsoft.UserAccounts"), ""));
                r.push(Row::page(Panel("Microsoft.CredentialManager"), ""));
            }
            Gaming => {
                r.push(
                    Row::open(Icon::Monitor, either("성능 모니터", "Performance monitor"), Screen::Load, Part::Processor)
                        .note("CPU · RAM · GPU"),
                );
                tiles(r, s, &[Display, Sound, Power]);
            }
            Privacy => {
                r.push(Row::toggle(Icon::Sharing, words::share(), s.tidying.sharing, Command::Share));
                r.push(Row::open(Icon::Clipboard, words::clipboard(), Screen::Sheet, Part::Clips));
                let recording = if s.day.recording {
                    either("활동 기록 켜짐", "Activity history on")
                } else {
                    either("활동 기록 꺼짐", "Activity history off")
                };
                r.push(
                    Row::open(Icon::Clock, either("작업 이어하기", "Resume your work"), Screen::Resume, Part::Day)
                        .note(recording),
                );
            }
            Update => {
                for (name, value) in &hardware.about {
                    if matches!(name.as_str(), "Windows 버전" | "Windows version" | "OS 빌드" | "OS build") {
                        r.push(Row::new(Icon::Windows, name, Act::None).note(value));
                    }
                }
                r.push(Row::page(About, either("장치 사양", "Device specifications")));
            }
            Software => {
                let query = self.field.text().trim().to_lowercase();
                self.software.append(r, &query, s.session.real);
                if query.is_empty() {
                    // An app that only Windows can change offers the same way out beside its name.
                    let settings = |row: &Row| {
                        matches!(&row.act, Act::Send(command)
                            if matches!(**command, Command::System(Action::NativePage("appsfeatures"))))
                    };
                    let offered = r.iter().any(settings);
                    let mut exits = Vec::new();
                    catalog::links(&mut exits, Software);
                    exits.retain(|row| !(offered && settings(row)));
                    r.append(&mut exits);
                }
            }
        }
    }
}
