//! Tsuta's own destinations and explicit exits. Windows links deliberately
//! bypass destination(), even when a native screen exists for the same URI.
use super::*;
use crate::deeds::windows::{ENTRIES, Entry};
use crate::session::Action;
use std::sync::LazyLock;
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
    /// The canonical key from the shared bilingual catalog, never unchecked input.
    Detail(&'static str),
    Panel(&'static str),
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
            Self::Detail(key) => group(Action::Page(key)).unwrap_or(Self::Home),
            Self::Panel(_) => Self::Control,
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
            Detail(key) => entry_info(Action::Page(key)).unwrap_or_else(|| Home.info()),
            Panel(key) => entry_info(Action::Applet(key)).unwrap_or_else(|| Control.info()),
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

fn entry_info(action: Action) -> Option<(Icon, &'static str, &'static str)> {
    let entry = ENTRIES.iter().find(|entry| entry.action == action)?;
    Some((entry.icon, entry.names[0], entry.names[1]))
}

/// Reuse a static catalog key for Run, the shell and the field in the hub.
/// Unknown keys, fragments, arguments and arbitrary protocol text cannot
/// become Windows commands through a search result.
pub(crate) fn action_for_uri(uri: &str) -> Option<Action> {
    let (scheme, key) = uri.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("ms-settings") {
        return None;
    }
    ENTRIES.iter().find_map(|entry| match entry.action {
        Action::Page(name) if name.eq_ignore_ascii_case(key) => Some(entry.action),
        _ => None,
    })
}

pub(crate) fn destination(command: &Command) -> Option<Page> {
    use links::Page as Quick;
    match command {
        Command::WindowsSettings => Some(Page::Home),
        Command::System(action) => target(*action),
        Command::AlertSettings => target(Action::Page("notifications")),
        Command::LocationSettings => target(Action::Page("privacy-location")),
        Command::Programs(crate::screens::load::Wish::Settings) => target(Action::Page("startupapps")),
        Command::NetworkSettings => Some(Page::Network),
        Command::BluetoothSettings => target(Action::Page("bluetooth")),
        Command::Drives(crate::drives::Wish::Settings) => Some(Page::Devices),
        Command::SoundSettings => Some(Page::Sound),
        Command::Link(links::Wish::Settings(page)) => match page {
            Quick::Display => Some(Page::Display),
            Quick::Energy => Some(Page::Power),
            Quick::Night => target(Action::Page("nightlight")),
        },
        _ => None,
    }
}

pub(super) fn target(action: Action) -> Option<Page> {
    if !matches!(action, Action::Page(_) | Action::Applet(_) | Action::Tool("control.exe")) {
        return None;
    }
    let entry = ENTRIES.iter().find(|entry| entry.action == action)?;
    local(entry)
}

fn local(entry: &Entry) -> Option<Page> {
    use Page::*;
    Some(match entry.action {
        Action::Tool("control.exe") => Control,
        Action::Applet("") => return None,
        Action::Applet("Microsoft.Mouse") => Mouse,
        Action::Applet("Microsoft.Keyboard") => Keyboard,
        Action::Applet("Microsoft.Sound") => Sound,
        Action::Applet("Microsoft.PowerOptions") => Power,
        Action::Applet(item) => Panel(item),
        Action::Page(name) => match name {
            "" => Home,
            "display" => Display,
            "sound" => Sound,
            "powersleep" => Power,
            "storagesense" => Storage,
            "about" => About,
            "mousetouchpad" => Mouse,
            "keyboard" => Keyboard,
            "connecteddevices" => Devices,
            "network-status" => Network,
            "personalization" => Appearance,
            "privacy" => Privacy,
            "windowsupdate" => Update,
            "appsfeatures" => Software,
            _ => Detail(name),
        },
        _ => return None,
    })
}

/// Each tagged destination belongs to exactly one native parent. The
/// corresponding Windows command is available only inside that destination.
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

// Both languages stay searchable after a language change. Normalize these
// names once on the first search, not on startup or on every key repeat.
static NAMES: LazyLock<Vec<Vec<String>>> = LazyLock::new(|| {
    ENTRIES
        .iter()
        .map(|entry| {
            let mut names: Vec<_> = entry.names.iter().map(|name| clean(name)).collect();
            if let Action::Tool(file) = entry.action {
                names.push(clean(file));
                if let Some((stem, _)) = file.rsplit_once('.') {
                    names.push(clean(stem));
                }
            }
            names
        })
        .collect()
});

fn score(term: &str, i: usize, name: &str) -> Option<(bool, bool, bool, usize)> {
    Some((name != term, name.find(term)? != 0, i >= 2, name.len()))
}

pub(super) fn search(query: &str) -> Vec<Row> {
    if let Some((scheme, _)) = query.trim().split_once(':')
        && scheme.eq_ignore_ascii_case("ms-settings")
    {
        return action_for_uri(query.trim()).and_then(target).map(|page| Row::page(page, words::hub())).into_iter().collect();
    }
    let term = clean(query);
    if term.is_empty() {
        return Vec::new();
    }
    let mut ranked = Vec::new();
    let mut add = |row: Row, names: &[&str]| {
        if let Some(rank) = names.iter().enumerate().filter_map(|(i, name)| score(&term, i, &clean(name))).min() {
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
    for (page, aliases) in [
        (Page::Tsuta, &["bar", "단축키", "shortcuts", "Alt+Tab", "분할", "snap", "Windows 대신", "shell", "바탕 화면 메뉴"][..]),
        (Page::Detail("defaultapps"), &["메모장 기본 앱", "Notepad defaults", "txt", "md", "markdown", "log"]),
        (Page::Sound, &["음소거", "mute"]),
        (Page::Detail("apps-volume"), &["앱별 볼륨", "mixer"]),
        (
            Page::Appearance,
            &["어두운 테마", "dark mode", "밝은 테마", "light mode", "다크 모드", "테마", "색상", "아이콘", "icons"],
        ),
        (Page::Display, &["화면 밝기", "monitor brightness", "화면 주사율", "해상도"]),
        (Page::Power, &["전원 관리 옵션", "power plan"]),
        (Page::Storage, &["드라이브", "drives", "남은 공간", "free space"]),
    ] {
        add(Row::page(page, words::hub()), aliases);
    }
    for (entry, names) in ENTRIES.iter().zip(NAMES.iter()) {
        let Some(rank) = names.iter().enumerate().filter_map(|(i, name)| score(&term, i, name)).min() else {
            continue;
        };
        let row = if let Some(page) = local(entry) {
            if matches!(page, Page::Detail(_) | Page::Panel(_)) {
                Row::new(entry.icon, label(entry), Act::Go(page)).note(page.parent().name())
            } else {
                let note = if label(entry) != page.name() { label(entry) } else { words::hub() };
                Row::page(page, note)
            }
        } else if matches!(entry.action, Action::NativePage("") | Action::NativeApplet("") | Action::Tool(_)) {
            external(entry)
        } else {
            continue;
        };
        ranked.push((rank, row));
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

fn external(entry: &Entry) -> Row {
    let (action, note) = match entry.action {
        Action::Page(page) => (Action::NativePage(page), either("Windows 설정에서 열기", "Open in Windows Settings")),
        Action::Applet(item) => (Action::NativeApplet(item), either("Windows 제어판에서 열기", "Open in Windows Control Panel")),
        Action::Tool(tool) => (Action::Tool(tool), either("시스템 도구", "System tool")),
        action => (action, "Windows"),
    };
    Row::send(entry.icon, label(entry), Command::System(action)).note(note)
}

pub(super) fn native_settings() -> Row {
    Row::send(Icon::Windows, either("Windows 설정 열기", "Open Windows Settings"), Command::System(Action::NativePage("")))
}

pub(super) fn links(rows: &mut Vec<Row>, page: Page) {
    if let Page::Detail(key) | Page::Panel(key) = page {
        let action = if matches!(page, Page::Detail(_)) { Action::Page(key) } else { Action::Applet(key) };
        if let Some(entry) = ENTRIES.iter().find(|entry| entry.action == action) {
            rows.push(external(entry));
        }
        return;
    }
    let mut advanced = Vec::new();
    let mut heading = false;
    for entry in ENTRIES {
        if entry.action == Action::NativeApplet("") && page == Page::Control {
            advanced.insert(0, external(entry));
            continue;
        }
        if group(entry.action) != Some(page) {
            continue;
        }
        match local(entry) {
            Some(child) if child != page => {
                if rows.iter().any(|row| matches!(row.act, Act::Go(p) if p == child)) {
                    continue;
                }
                if !heading {
                    rows.push(Row::caption(either("관련 설정", "Related settings")));
                    heading = true;
                }
                rows.push(Row::new(entry.icon, label(entry), Act::Go(child)));
            }
            _ => advanced.push(external(entry)),
        }
    }
    if !advanced.is_empty() {
        if page != Page::Control {
            rows.push(Row::caption(either("Windows에서 열기", "Open in Windows")));
        }
        rows.extend(advanced);
    }
}
