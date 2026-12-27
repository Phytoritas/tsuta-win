//! Tsuta's own destinations and explicit exits. Windows links deliberately
//! bypass destination(), even when a native screen exists for the same URI.
use super::*;
use crate::deeds::windows::{ENTRIES, Entry};
use crate::session::Action;
use tsuta_shell::system::links;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    #[default]
    Home,
    System,
    Devices,
    Network,
    Appearance,
    Apps,
    Software,
    Accounts,
    Time,
    Gaming,
    Access,
    Privacy,
    Update,
    Control,
    Tsuta,
    Display,
    Sound,
    Power,
    Storage,
    About,
    Mouse,
    Keyboard,
    Choose(Preference),
    Modes(usize),
}

impl Page {
    pub(super) const NAV: [Self; 14] = [
        Self::Home,
        Self::System,
        Self::Devices,
        Self::Network,
        Self::Appearance,
        Self::Apps,
        Self::Accounts,
        Self::Time,
        Self::Gaming,
        Self::Access,
        Self::Privacy,
        Self::Update,
        Self::Control,
        Self::Tsuta,
    ];
    pub(super) const SYSTEM: [Self; 5] = [Self::Display, Self::Sound, Self::Power, Self::Storage, Self::About];
    pub(super) fn parent(self) -> Self {
        match self {
            Self::Modes(_) => Self::Display,
            Self::Software => Self::Apps,
            Self::Mouse | Self::Keyboard => Self::Devices,
            Self::Choose(item) => item.details().0,
            page if Self::SYSTEM.contains(&page) => Self::System,
            _ => Self::Home,
        }
    }
    pub(super) fn category(self) -> Self {
        if Self::NAV.contains(&self) { self } else { self.parent().category() }
    }
    pub(super) fn info(self) -> (Icon, &'static str, &'static str) {
        use Page::*;
        match self {
            Home => (Icon::Home, "홈", "Home"),
            System => (Icon::Computer, "시스템", "System"),
            Devices => (Icon::Bluetooth, "Bluetooth 및 장치", "Bluetooth & devices"),
            Network => (Icon::Wifi, "네트워크 및 인터넷", "Network & internet"),
            Appearance => (Icon::Theme, "개인 설정", "Personalization"),
            Apps => (Icon::App, "앱", "Apps"),
            Software => (Icon::App, "설치된 데스크톱 앱", "Installed desktop apps"),
            Accounts => (Icon::Group, "계정", "Accounts"),
            Time => (Icon::Clock, "시간 및 언어", "Time & language"),
            Gaming => (Icon::Play, "게임", "Gaming"),
            Access => (Icon::Eye, "접근성", "Accessibility"),
            Privacy => (Icon::Lock, "개인 정보 및 보안", "Privacy & security"),
            Update => (Icon::Refresh, "Windows 업데이트", "Windows Update"),
            Control => (Icon::Gear, "제어판", "Control Panel"),
            Tsuta => (Icon::LeafLine, "츠타 윈", "Tsuta Win"),
            Display => (Icon::Monitor, "디스플레이", "Display"),
            Sound => (Icon::Speaker, "소리", "Sound"),
            Power => (Icon::Battery, "전원 및 배터리", "Power & battery"),
            Storage => (Icon::Disk, "저장소", "Storage"),
            About => (Icon::Info, "이 PC 정보", "About this PC"),
            Mouse => (Icon::Mouse, "마우스", "Mouse"),
            Keyboard => (Icon::Keyboard, "키보드", "Keyboard"),
            Choose(setting) => {
                let (page, ko, en) = setting.details();
                (page.info().0, ko, en)
            }
            Modes(_) => (Icon::Monitor, "해상도 및 새로 고침 빈도", "Resolution & refresh rate"),
        }
    }
    pub(super) fn name(self) -> &'static str {
        let (_, ko, en) = self.info();
        either(ko, en)
    }
}

pub(crate) fn destination(command: &Command) -> Option<Page> {
    use links::Page as Quick;
    match command {
        Command::WindowsSettings => Some(Page::Home),
        Command::System(action) => target(*action),
        Command::NetworkSettings => Some(Page::Network),
        Command::BluetoothSettings | Command::Drives(crate::drives::Wish::Settings) => Some(Page::Devices),
        Command::SoundSettings => Some(Page::Sound),
        Command::Link(links::Wish::Settings(page)) => match page {
            Quick::Display => Some(Page::Display),
            Quick::Energy => Some(Page::Power),
            Quick::Night => None,
        },
        _ => None,
    }
}

pub(super) fn target(action: Action) -> Option<Page> {
    use Page::*;
    Some(match action {
        Action::Tool("control.exe") => Control,
        Action::Page(name) => match name {
            "" => Home,
            "display" | "display-advanced" => Display,
            "sound" | "sound-devices" | "apps-volume" | "sound-defaultoutputproperties" => Sound,
            "powersleep" => Power,
            "storagesense" | "disksandvolumes" => Storage,
            "about" => About,
            "mousetouchpad" => Mouse,
            "keyboard" => Keyboard,
            "easeofaccess-cursor" | "easeofaccess-visualeffects" => Access,
            "connecteddevices" | "bluetooth" => Devices,
            "network-status" | "network-wifi" | "network-airplanemode" | "network-mobilehotspot" | "network-vpn" => Network,
            "personalization" | "personalization-background" | "personalization-colors" | "themes" => Appearance,
            "taskbar" | "multitasking" => Tsuta,
            "appsfeatures" => Software,
            "startupapps" | "defaultapps" => Apps,
            _ => return None,
        },
        _ => return None,
    })
}

/// Each entry belongs to exactly one group of Windows links. Entries with
/// corresponding controls stay available there under their original names.
pub(super) fn group(action: Action) -> Option<Page> {
    use Page::*;
    match action {
        Action::Applet("") => None,
        Action::Applet("Microsoft.Mouse") => Some(Mouse),
        Action::Applet("Microsoft.Keyboard") => Some(Keyboard),
        Action::Applet("Microsoft.Sound") => Some(Sound),
        Action::Applet("Microsoft.PowerOptions") => Some(Power),
        Action::Applet(_) => Some(Control),
        Action::Tool("control.exe") => None,
        Action::Tool(_) => Some(Control),
        Action::Page("") => None,
        Action::Page(page) => Some(match page {
            "display"
            | "display-advanced"
            | "nightlight"
            | "display-advancedgraphics"
            | "display-advancedgraphics-default"
            | "project" => Display,
            "sound" | "apps-volume" | "sound-devices" | "sound-defaultinputproperties" | "sound-defaultoutputproperties" => Sound,
            "powersleep" | "energyrecommendations" | "batterysaver" | "batterysaver-usagedetails" => Power,
            "storagesense" | "storagepolicies" | "disksandvolumes" | "storagerecommendations" | "savelocations" => Storage,
            "about" | "activation" => About,
            "mousetouchpad" => Mouse,
            "keyboard" | "keyboard-advanced" | "devicestyping-hwkbtextsuggestions" => Keyboard,
            "bluetooth" | "connecteddevices" | "printers" | "devices-touchpad" | "pen" | "usb" | "devices-touch" | "camera"
            | "mobile-devices" | "autoplay" => Devices,
            "themes" | "taskbar" | "lockscreen" | "fonts" => Appearance,
            "appsfeatures" => Software,
            "defaultapps" | "startupapps" | "optionalfeatures" | "appsforwebsites" | "videoplayback" => Apps,
            "emailandaccounts"
            | "yourinfo"
            | "signinoptions"
            | "signinoptions-dynamiclock"
            | "assignedaccess"
            | "sync"
            | "otherusers"
            | "family-group"
            | "workplace"
            | "backup" => Accounts,
            "typing" | "dateandtime" | "regionlanguage" | "regionformatting" | "speech" | "regionlanguage-korime" => Time,
            "windowsdefender" | "findmydevice" | "deviceencryption" | "search-permissions" | "search" => Privacy,
            "quietmomentsgame" => Gaming,
            "windowsinsider" => Update,
            _ if page.starts_with("delivery-optimization") => Update,
            _ if page.starts_with("privacy") => Privacy,
            _ if page.starts_with("gaming-") => Gaming,
            _ if page.starts_with("easeofaccess-") => Access,
            _ if page.starts_with("network-") => Network,
            _ if page.starts_with("personalization") => Appearance,
            _ if page.starts_with("windowsupdate") => Update,
            _ => System,
        }),
        _ => None,
    }
}

pub(crate) fn open_applet(item: &str) -> bool {
    if !item.is_empty() && !ENTRIES.iter().any(|entry| matches!(entry.action,Action::Applet(id) if item == id)) {
        return false;
    }
    let Some(control) = crate::session::tool_path("control.exe") else { return false };
    let mut command = std::process::Command::new(control);
    if item.starts_with("Microsoft.") {
        command.args(["/name", item]);
    } else if !item.is_empty() {
        let Some(path) = crate::session::tool_path(item) else { return false };
        command.arg(path);
    }
    command.spawn().is_ok()
}

fn clean(text: &str) -> String {
    text.chars().filter(|ch| ch.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

pub(super) fn search(query: &str) -> Vec<Row> {
    // An explicit URI means Windows. The input is never forwarded, only
    // mapped to a known entry, just like the links under each category.
    if let Some((scheme, id)) = query.trim().split_once(':')
        && scheme.eq_ignore_ascii_case("ms-settings")
    {
        if id.is_empty() {
            return vec![native_settings()];
        }
        return ENTRIES
            .iter()
            .filter(|entry| matches!(entry.action,Action::Page(known) if known.eq_ignore_ascii_case(id)))
            .map(link)
            .collect();
    }
    let term = clean(query);
    if term.is_empty() {
        return Vec::new();
    }
    let mut ranked = Vec::new();
    let mut add = |row: Row, names: &[&str]| {
        let score = names
            .iter()
            .enumerate()
            .filter_map(|(i, name)| {
                let name = clean(name);
                let at = name.find(&term)?;
                Some((name != term, at != 0, i >= 2, name.len()))
            })
            .min();
        if let Some(rank) = score {
            ranked.push((rank, row));
        }
    };
    for page in Page::NAV.into_iter().chain(Page::SYSTEM).chain([Page::Software]) {
        let (_, ko, en) = page.info();
        add(Row::page(page, words::hub()), &[ko, en]);
    }
    for (page, names) in preferences::search_names() {
        add(Row::page(page, either(names[0], names[1])), &names);
    }
    for entry in ENTRIES {
        if let Some(page) = target(entry.action) {
            let note = if label(entry) == page.name() { words::hub() } else { label(entry) };
            add(Row::page(page, note), entry.names);
        } else if matches!(entry.action, Action::NativePage("") | Action::Applet("")) {
            add(link(entry), entry.names);
        } else if let Some(section) = group(entry.action) {
            let mut row = link(entry);
            row.note = section.name().to_string();
            add(row, entry.names);
        }
    }
    for (page, aliases) in [
        (
            Page::Tsuta,
            &[
                "츠타 설정",
                "Tsuta settings",
                "작업표시줄",
                "bar",
                "단축키",
                "shortcuts",
                "Alt+Tab",
                "분할",
                "snap",
                "Windows 대신",
                "shell",
                "바탕 화면 메뉴",
            ][..],
        ),
        (Page::Apps, &["메모장 기본 앱", "Notepad defaults", "txt", "md", "markdown", "log"]),
        (Page::Sound, &["음소거", "mute", "앱별 볼륨", "mixer"]),
        (
            Page::Appearance,
            &["어두운 테마", "dark mode", "밝은 테마", "light mode", "다크 모드", "테마", "색상", "아이콘", "icons"],
        ),
        (Page::Display, &["화면 밝기", "monitor brightness", "화면 주사율", "해상도", "refresh rate"]),
        (Page::Power, &["전원 관리 옵션", "power plan"]),
        (Page::Storage, &["드라이브", "drives", "남은 공간", "free space"]),
    ] {
        add(Row::page(page, words::hub()), aliases);
    }
    ranked.sort_by_key(|(score, _)| *score);
    let mut shown = std::collections::HashSet::new();
    ranked
        .into_iter()
        .map(|(_, row)| row)
        .filter(|row| match row.act {
            Act::Go(page) => shown.insert(page),
            _ => true,
        })
        .collect()
}

pub(super) fn label(entry: &Entry) -> &'static str {
    either(entry.names[0], entry.names[1])
}

pub(super) fn link(entry: &Entry) -> Row {
    let action = match entry.action {
        Action::Page(page) => Action::NativePage(page),
        other => other,
    };
    Row::send(entry.icon, label(entry), Command::System(action))
}

pub(super) fn native_settings() -> Row {
    Row::send(Icon::Windows, either("Windows 설정 열기", "Open Windows Settings"), Command::System(Action::NativePage("")))
}

fn native_control() -> Row {
    Row::send(
        Icon::Windows,
        either("기존 Windows 제어판 열기", "Open the Windows Control Panel"),
        Command::System(Action::Applet("")),
    )
}

pub(super) fn links(rows: &mut Vec<Row>, page: Page) {
    if page == Page::Control {
        rows.push(native_control());
        rows.push(Row::caption(either("Windows 제어판에서 열기", "Open in Windows Control Panel")));
        rows.extend(
            ENTRIES
                .iter()
                .filter(|entry| matches!(entry.action, Action::Applet(_)) && group(entry.action) == Some(page))
                .map(link),
        );
        rows.push(Row::caption(either("시스템 도구", "System tools")));
        rows.extend(
            ENTRIES.iter().filter(|entry| matches!(entry.action, Action::Tool(_)) && group(entry.action) == Some(page)).map(link),
        );
    } else {
        let mut list = ENTRIES.iter().filter(|entry| group(entry.action) == Some(page)).peekable();
        if list.peek().is_some() {
            rows.push(Row::caption(either("Windows에서 열기", "Open in Windows")));
            rows.extend(list.map(link));
        }
    }
}
