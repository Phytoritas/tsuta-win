//! Tagged destinations have their own title, history and real, shared controls.
//! The exact system editor is appended separately by catalog::links.
use super::*;
use crate::session::Action;
use tsuta_shell::system::{
    network::{Reach, Way},
    quiet::Quiet,
};
use tsuta_ui::emblems::Tone;

use Page::*;
use Preference::*;

fn pages(rows: &mut Vec<Row>, pages: &[Page]) {
    for &page in pages {
        if !rows.iter().any(|row| matches!(row.act, Act::Go(target) if target == page)) {
            rows.push(Row::page(page, ""));
        }
    }
}

fn status(rows: &mut Vec<Row>, icon: Icon, label: &str, value: impl Into<String>) {
    rows.push(Row::new(icon, label, Act::None).note(value));
}

fn sharing(rows: &mut Vec<Row>, s: &State) {
    rows.push(
        Row::toggle(Icon::Sharing, words::share(), s.tidying.sharing, Command::Share)
            .note(either("화면을 공유할 때 츠타 윈 창 숨기기", "Hide Tsuta Win windows while sharing")),
    );
}

fn search(rows: &mut Vec<Row>, s: &State) {
    let progress = if s.find.reading { either("색인 중", "Indexing") } else { either("색인된 항목", "Indexed items") };
    status(rows, Icon::Search, either("츠타 윈 검색", "Tsuta Win search"), format!("{progress} · {}", s.find.known));
    rows.push(Row::open(Icon::Search, words::find_line(), Screen::Sheet, Part::Search));
}

fn tray(rows: &mut Vec<Row>, s: &State) {
    let shown = s.tray_pins().len();
    let count = s.tray.len();
    let summary = if words::is_korean() {
        format!("전체 아이콘 {count}개 · 고정 및 기본 표시 {shown}개")
    } else {
        format!("{count} icons · {shown} pinned or shown by default")
    };
    rows.push(
        Row::open(Icon::App, either("시스템 트레이 아이콘 관리", "Manage system tray icons"), Screen::Tray, Part::Usual)
            .note(summary),
    );
}

fn files(rows: &mut Vec<Row>, s: &State) {
    if s.trellis.is_some() {
        rows.push(Row::send(Icon::FolderLine, words::open_trellis(), Command::OpenTrellis));
    }
}

fn system_tool(rows: &mut Vec<Row>, tool: &'static str) {
    if let Some(deed) = crate::deeds::windows::for_action(Action::Tool(tool)) {
        rows.push(Row::send(deed.icon, deed.name(), deed.command).note(either("Windows에서 열기", "Open in Windows")));
    }
}

fn performance(rows: &mut Vec<Row>, s: &State) {
    rows.push(Row::toggle(Icon::Flow, words::gauges(), s.settings.gauges, Command::Gauges));
    rows.push(
        Row::open(Icon::Monitor, either("성능 및 앱별 사용량", "Performance and app usage"), Screen::Load, Part::Graphics)
            .note("CPU · RAM · GPU"),
    );
}

fn connections(rows: &mut Vec<Row>, s: &State) {
    let net = &s.network;
    let reach = match net.reach {
        Reach::Nothing => either("연결 안 됨", "Not connected"),
        Reach::Local => either("로컬 네트워크", "Local network"),
        Reach::SignIn => either("로그인 필요", "Sign-in needed"),
        Reach::Internet => either("인터넷에 연결됨", "Connected to the internet"),
    };
    let network = match net.way {
        _ if net.reach == Reach::Nothing => words::network(),
        Way::Cable => either("이더넷", "Ethernet"),
        Way::Wifi => "Wi-Fi",
        Way::Mobile => either("셀룰러", "Cellular"),
    };
    let label =
        if net.name.is_empty() || net.reach == Reach::Nothing { network.into() } else { format!("{network} · {}", net.name) };
    status(rows, Icon::Cable, &label, reach);
    if net.metered && net.reach != Reach::Nothing {
        rows.push(Row::caption(either("데이터 통신 연결", "Metered connection")));
    }
}

fn colours(rows: &mut Vec<Row>, s: &State) {
    rows::themes(rows, s);
    if s.starts.is_some() {
        rows.push(Row::toggle(Icon::Theme, words::windows_colours(), s.settings.windows_colours, Command::WindowsColours));
    }
}

fn folders(rows: &mut Vec<Row>, s: &State) {
    if s.starts.is_some() {
        rows.push(Row::caption(words::folder_icons()));
        for tone in Tone::ALL.into_iter().map(Some).chain([None]) {
            let active = s.settings.folder_icons == tone;
            let name = tone.map_or_else(words::windows_folders, words::tone);
            let act = if active { Act::None } else { Act::Send(Box::new(Command::FolderIcons(tone))) };
            rows.push(Row::new(Icon::FolderLine, name, act).face(Face::Choice(active)));
        }
    } else {
        pages(rows, &[Appearance]);
    }
}

fn input(rows: &mut Vec<Row>, s: &State) {
    if let Some(input) = &s.input {
        let mut name = input.language.clone();
        if let Some(ko) = input.hangul {
            name.push_str(if ko { " · 한" } else { " · A" });
        }
        status(rows, Icon::Keyboard, words::typing(), name);
    }
}

fn notifications(rows: &mut Vec<Row>, s: &State) {
    let quiet = match s.quiet {
        Quiet::Off => either("꺼짐", "Off"),
        Quiet::Priority => either("우선 순위만", "Priority only"),
        Quiet::Alarms => either("알람만", "Alarms only"),
    };
    status(rows, Icon::Bell, either("방해 금지", "Do not disturb"), quiet);
    rows.push(Row::open(Icon::Bell, either("알림 센터", "Notification center"), Screen::Alerts, Part::Usual));
    sharing(rows, s);
}

impl Pane {
    fn account(&self, rows: &mut Vec<Row>) {
        if let Some(account) = &self.snapshot.account {
            status(rows, Icon::Group, either("현재 사용자", "Current user"), account);
        }
    }

    fn windows_version(&self, rows: &mut Vec<Row>) {
        let start = rows.len();
        for (name, value) in &self.snapshot.about {
            if matches!(name.as_str(), "Windows 버전" | "Windows version" | "OS 빌드" | "OS build") {
                status(rows, Icon::Windows, name, value);
            }
        }
        if rows.len() == start && !self.loading {
            status(rows, Icon::Windows, either("Windows 버전", "Windows version"), either("확인할 수 없음", "Unavailable"));
        }
    }

    fn free_space(&self, rows: &mut Vec<Row>) {
        for drive in &self.snapshot.drives {
            let free = drive.free as f64 / 1_073_741_824.;
            let label = format!("{} · {}", drive.name, either("사용 가능한 공간", "Free space"));
            let used = 1. - (drive.free as f32 / drive.total.max(1) as f32).clamp(0., 1.);
            rows.push(Row::new(Icon::Disk, label, Act::None).note(format!("{free:.1} GiB")).face(Face::Gauge(used)));
        }
    }

    fn network(&self, rows: &mut Vec<Row>, s: &State, id: &'static str) {
        let page = Detail(id);
        connections(rows, s);
        rows::radios(rows, s, if id == "network-advancedsettings" { Network } else { page });
        match id {
            "network-wifi" | "network-wifisettings" => {
                rows::quick_connections(rows, s, page);
                if id == "network-wifi" {
                    pages(rows, &[Detail("network-wifisettings")]);
                }
            }
            "network-vpn" => {
                if s.links.vpns.is_empty() {
                    rows.push(Row::caption(either("사용 가능한 VPN 프로필이 없어요", "No VPN profiles available")));
                }
                pages(rows, &[Detail("network-proxy")]);
            }
            "network-mobilehotspot" => {
                if let Some(h) = &s.links.hotspot
                    && h.on
                {
                    status(rows, Icon::Hotspot, either("연결된 장치 수", "Connected devices"), h.clients.to_string());
                }
                pages(rows, &[Detail("network-wifi")]);
            }
            "network-airplanemode" => pages(rows, &[Detail("network-wifi"), Detail("bluetooth")]),
            "network-proxy" => pages(rows, &[Detail("network-vpn"), Panel("Microsoft.InternetOptions")]),
            "network-dialup" | "network-cellular" => pages(rows, &[Panel("Microsoft.PhoneAndModem"), Detail("network-vpn")]),
            "network-ethernet" => pages(rows, &[Panel("ncpa.cpl"), Detail("network-advancedsettings")]),
            "network-advancedsettings" => {
                pages(rows, &[Panel("ncpa.cpl"), Detail("network-ethernet"), Detail("network-wifi"), Detail("network-proxy")]);
                system_tool(rows, "devmgmt.msc");
            }
            _ => pages(rows, &[Network]),
        }
    }

    fn privacy(&self, rows: &mut Vec<Row>, s: &State, id: &str) {
        match id {
            "privacy-notifications" => notifications(rows, s),
            "privacy-radios" => rows::radios(rows, s, Detail("privacy-radios")),
            "privacy-activityhistory" => {
                status(rows, Icon::Clock, either("기록이 있는 날짜 수", "Days with activity"), s.day.days.len().to_string());
                rows.push(
                    Row::toggle(
                        Icon::Clock,
                        either("츠타 윈 활동 기록", "Tsuta Win activity history"),
                        s.day.recording,
                        Command::Record,
                    )
                    .note(either("이 PC에만 30일간 보관", "Stored only on this PC for 30 days")),
                );
                rows.push(Row::open(Icon::Clock, words::resume(), Screen::Resume, Part::Day));
            }
            "privacy-webcam" => pages(rows, &[Detail("camera"), Detail("privacy-microphone")]),
            "privacy-microphone" => pages(rows, &[Detail("sound-defaultinputproperties"), Detail("privacy-webcam")]),
            "privacy-location" => {
                rows.push(Row::open(Icon::Map, words::weather(), Screen::Sheet, Part::Weather));
                pages(rows, &[Detail("network-wifi")]);
            }
            "privacy-graphicscaptureprogrammatic" | "privacy-graphicscapturewithoutborder" => {
                sharing(rows, s);
                pages(rows, &[Detail("gaming-gamedvr")]);
            }
            "privacy-speech" | "privacy-voiceactivation" => {
                input(rows, s);
                pages(rows, &[Detail("speech"), Detail("privacy-microphone"), Detail("sound-defaultinputproperties")]);
            }
            "privacy-speechtyping" => {
                input(rows, s);
                pages(rows, &[Detail("typing"), Detail("devicestyping-hwkbtextsuggestions"), Detail("privacy-speech")]);
            }
            "privacy-contacts" | "privacy-email" | "privacy-accountinfo" => {
                self.account(rows);
                pages(rows, &[Detail("emailandaccounts"), Detail("yourinfo")])
            }
            "privacy-calendar" | "privacy-tasks" => {
                rows.push(Row::open(Icon::Calendar, words::calendars(), Screen::Calendars, Part::Usual));
                rows.push(Row::open(Icon::Calendar, words::calendar(), Screen::Sheet, Part::Calendar));
            }
            "privacy-messaging" | "privacy-callhistory" | "privacy-phonecalls" => {
                pages(rows, &[Detail("mobile-devices"), Detail("privacy-contacts")])
            }
            "privacy-appdiagnostics" | "privacy-feedback" => performance(rows, s),
            "privacy-customdevices" => {
                rows::radios(rows, s, Detail("bluetooth"));
                pages(rows, &[Devices, Detail("usb"), Detail("bluetooth")]);
            }
            "privacy-broadfilesystemaccess" => {
                files(rows, s);
                pages(rows, &[Detail("privacy-documents"), Detail("privacy-downloadsfolder"), Storage])
            }
            "privacy-automaticfiledownloads" => {
                connections(rows, s);
                self.free_space(rows);
                pages(rows, &[Detail("privacy-downloadsfolder"), Detail("sync"), Detail("network-advancedsettings")]);
            }
            "privacy-documents" | "privacy-downloadsfolder" | "privacy-musiclibrary" | "privacy-pictures" | "privacy-videos" => {
                files(rows, s);
                let related = match id {
                    "privacy-downloadsfolder" => Detail("privacy-automaticfiledownloads"),
                    "privacy-musiclibrary" => Sound,
                    "privacy-pictures" => Detail("camera"),
                    "privacy-videos" => Detail("videoplayback"),
                    _ => Detail("backup"),
                };
                pages(rows, &[related, Detail("privacy-broadfilesystemaccess"), Detail("savelocations")]);
            }
            "privacy-general" => {
                sharing(rows, s);
                pages(rows, &[Detail("privacy-activityhistory"), Detail("search-permissions")]);
            }
            _ => pages(rows, &[Privacy]),
        }
        if !rows.iter().any(|r| matches!(r.act, Act::Go(Software))) {
            rows.push(Row::page(Software, either("설치된 앱 확인 및 관리", "Review and manage installed apps")));
        }
    }

    pub(super) fn detail(&self, r: &mut Vec<Row>, s: &State, id: &'static str) {
        let settings = &s.settings;
        let prefs = |rows: &mut Vec<Row>, items: &[Preference]| self.preferences.controls(rows, items);
        match id {
            "display-advanced" => self.section(r, s, Display),
            "nightlight" => {
                rows::lights(r, s, true);
                rows::themes(r, s);
                pages(r, &[Display]);
            }
            "display-advancedgraphics" | "display-advancedgraphics-default" | "videoplayback" => {
                performance(r, s);
                pages(r, &[Detail("display-advanced")]);
                if id == "display-advancedgraphics" {
                    pages(r, &[Detail("display-advancedgraphics-default")]);
                }
            }
            "project" | "connectabledevices" => {
                if id == "connectabledevices" {
                    rows::radios(r, s, Detail("network-wifi"));
                    pages(r, &[Detail("project"), Detail("network-wifi")]);
                } else {
                    pages(r, &[Detail("connectabledevices")]);
                }
                sharing(r, s);
                self.section(r, s, Display);
            }
            "sound-devices" | "sound-defaultoutputproperties" | "apps-volume" => {
                self.section(r, s, Sound);
                if id == "sound-devices" {
                    pages(r, &[Detail("sound-defaultinputproperties")]);
                }
                pages(r, &[Sound]);
            }
            "sound-defaultinputproperties" => {
                pages(r, &[Detail("privacy-microphone"), Detail("sound-devices"), Detail("speech")])
            }
            "batterysaver" | "batterysaver-usagedetails" | "energyrecommendations" => {
                if let Some(power) = s.power {
                    let value = if power.saving { either("켜짐", "On") } else { either("꺼짐", "Off") };
                    status(r, Icon::Battery, either("절전 모드", "Energy saver"), value);
                    if let Some(time) = power.battery.and_then(|b| b.left) {
                        status(
                            r,
                            Icon::Clock,
                            either("예상 남은 시간", "Estimated time left"),
                            words::length((time.as_secs() / 60) as u32),
                        );
                    }
                }
                rows::lights(r, s, false);
                self.section(r, s, Power);
                pages(r, &[Detail("startupapps")]);
            }
            "storagepolicies" | "disksandvolumes" | "storagerecommendations" | "savelocations" => {
                self.section(r, s, Storage);
                pages(r, &[Software]);
            }
            "activation" | "developers" | "remotedesktop" | "troubleshoot" | "recovery" => {
                self.section(r, s, About);
                match id {
                    "recovery" => pages(r, &[Detail("backup"), Panel("Microsoft.Recovery")]),
                    "remotedesktop" => pages(r, &[Panel("sysdm.cpl"), Detail("network-vpn")]),
                    "developers" => pages(r, &[Detail("optionalfeatures"), Panel("sysdm.cpl")]),
                    "activation" => pages(r, &[Detail("yourinfo"), Update]),
                    _ => pages(r, &[Network, Update, Detail("recovery")]),
                }
            }
            "notifications" | "quiethours" | "quietmomentsscheduled" | "quietmomentspresentation" | "quietmomentsgame" => {
                notifications(r, s);
                prefs(r, &[Notification]);
                if settings.instead {
                    r.push(Row::toggle(
                        Icon::Keyboard,
                        words::notification_shortcuts(),
                        settings.notification_shortcuts,
                        Command::NotificationShortcuts,
                    ));
                }
                if id == "notifications" {
                    pages(r, &[Detail("quiethours"), Detail("privacy-notifications")]);
                }
            }
            "clipboard" => {
                status(r, Icon::Clipboard, either("보관 중인 항목", "Saved items"), s.clips.len().to_string());
                r.push(Row::open(Icon::Clipboard, words::clipboard(), Screen::Sheet, Part::Clips));
                sharing(r, s);
            }
            "multitasking" | "taskbar" | "personalization-start" | "personalization-start-places" => {
                if id == "multitasking" {
                    r.push(Row::open(Icon::Desktops, words::tidy(), Screen::Tidy, Part::Usual));
                    prefs(r, &[FullWindows, Animations]);
                } else if id == "taskbar" {
                    tray(r, s);
                    pages(r, &[Detail("notifications"), Detail("startupapps")]);
                } else {
                    search(r, s);
                    prefs(r, &[MenuDelay, MenuAnimation]);
                }
                self.section(r, s, Tsuta);
            }
            "bluetooth" => {
                rows::radios(r, s, Detail(id));
                rows::quick_connections(r, s, Detail(id));
            }
            "printers" | "autoplay" | "usb" => {
                pages(r, &[Panel("Microsoft.DevicesAndPrinters")]);
                if id == "autoplay" {
                    files(r, s);
                    pages(r, &[Panel("Microsoft.AutoPlay"), Detail("usb"), Detail("defaultapps")]);
                } else if id == "usb" {
                    files(r, s);
                    pages(r, &[Storage, Detail("autoplay")]);
                } else {
                    pages(r, &[Detail("bluetooth")]);
                }
                system_tool(r, "devmgmt.msc");
            }
            "devices-touchpad" | "pen" | "devices-touch" => {
                prefs(r, &[Pointer, PointerShadow, HideTyping, Locate, Lines, Horizontal]);
                pages(r, &[Mouse, Detail("easeofaccess-mousepointer")]);
            }
            "camera" => pages(r, &[Detail("privacy-webcam"), Detail("privacy-microphone"), Devices]),
            "mobile-devices" | "crossdevice" | "signinoptions-dynamiclock" => {
                rows::radios(r, s, Detail("bluetooth"));
                rows::quick_connections(r, s, Detail("bluetooth"));
                pages(r, &[Detail("signinoptions")]);
            }
            name if name.starts_with("network-") => self.network(r, s, id),
            "themes" | "personalization-colors" | "personalization-lighting" | "personalization-textinput" => {
                colours(r, s);
                folders(r, s);
            }
            "personalization-background" | "lockscreen" => {
                if s.starts.is_some() {
                    r.push(Row::toggle(Icon::Picture, words::wallpaper(), settings.wallpaper, Command::Wallpaper));
                    r.push(Row::open(Icon::Picture, words::change_wallpaper(), Screen::Walls, Part::Usual));
                }
                if id == "lockscreen" {
                    pages(r, &[Detail("signinoptions")]);
                }
                pages(r, &[Detail("themes")]);
            }
            "fonts" | "easeofaccess-display" | "easeofaccess-magnifier" => {
                prefs(r, &[SmoothText, Caret]);
                pages(r, &[Display, Detail("easeofaccess-visualeffects")]);
            }
            "defaultapps" | "appsforwebsites" => {
                if let Some(page) = self.whale {
                    r.push(
                        Row::send(
                            Icon::App,
                            either("네이버 웨일 기본 브라우저 설정", "Naver Whale default browser settings"),
                            Command::System(Action::NativePage(page)),
                        )
                        .note(either("Windows 설정에서 열기", "Open in Windows Settings")),
                    );
                }
                if let Some(status) = &self.defaults {
                    r.push(
                        Row::send(
                            Icon::Edit,
                            either("츠타 메모장 기본 앱 · Windows에서 열기", "Tsuta Notepad defaults · Open in Windows"),
                            Command::System(Action::NativePage(tsuta_takeover::settings::NOTEPAD_PAGE)),
                        )
                        .note(status),
                    );
                }
                if s.starts.is_some() {
                    r.push(Row::open(Icon::Windows, words::takeover(), Screen::Takeover, Part::Usual));
                }
                pages(r, &[Software]);
            }
            "startupapps" => {
                if let Some(on) = s.starts {
                    r.push(Row::toggle(Icon::Play, words::with_windows(), on, Command::StartWithWindows).note("Tsuta Win"));
                }
                r.push(Row::open(
                    Icon::Play,
                    either("시작 프로그램 관리", "Manage startup programs"),
                    Screen::Load,
                    Part::Startup,
                ));
                pages(r, &[Software]);
            }
            "optionalfeatures" => {
                self.free_space(r);
                r.push(Row::page(Software, either("프로그램 제거 또는 변경", "Uninstall or change a program")));
                pages(r, &[Detail("windowsupdate-optionalupdates"), Storage]);
            }
            _ => self.more(r, s, id),
        }
        self.inspection.append_list(r, self.page);
    }

    fn more(&self, r: &mut Vec<Row>, s: &State, id: &str) {
        match id {
            "yourinfo" | "emailandaccounts" | "otherusers" | "family-group" | "workplace" | "assignedaccess"
            | "signinoptions" | "sync" | "backup" => {
                self.account(r);
                match id {
                    "backup" | "sync" => {
                        self.free_space(r);
                        pages(r, &[Panel("Microsoft.FileHistory"), Panel("Microsoft.SyncCenter"), Storage]);
                    }
                    "workplace" => {
                        connections(r, s);
                        pages(r, &[Panel("Microsoft.WorkFolders"), Detail("network-vpn"), Detail("emailandaccounts")]);
                    }
                    "emailandaccounts" => {
                        r.push(Row::open(Icon::Calendar, words::calendars(), Screen::Calendars, Part::Usual));
                        pages(r, &[Detail("yourinfo"), Detail("privacy-email"), Detail("privacy-calendar")]);
                    }
                    "signinoptions" => pages(r, &[Detail("signinoptions-dynamiclock"), Panel("Microsoft.CredentialManager")]),
                    "otherusers" | "family-group" | "assignedaccess" => {
                        pages(r, &[Panel("Microsoft.UserAccounts"), Detail("signinoptions")])
                    }
                    _ => pages(
                        r,
                        &[Detail("signinoptions"), Panel("Microsoft.UserAccounts"), Panel("Microsoft.CredentialManager")],
                    ),
                }
                uac(r);
            }
            "regionlanguage" | "regionformatting" | "dateandtime" => {
                status(r, Icon::Clock, either("현지 시각", "Local time"), words::moment(s.now));
                input(r, s);
                if id == "dateandtime" {
                    r.push(Row::open(Icon::Calendar, words::calendars(), Screen::Calendars, Part::Usual));
                    pages(r, &[Detail("regionformatting")]);
                } else {
                    self.section(r, s, Time);
                }
            }
            "personalization-touchkeyboard"
            | "typing"
            | "regionlanguage-korime"
            | "keyboard-advanced"
            | "devicestyping-hwkbtextsuggestions"
            | "easeofaccess-keyboard" => {
                input(r, s);
                self.section(r, s, Keyboard);
                pages(r, &[Detail("regionlanguage")]);
            }
            "speech" | "easeofaccess-speechrecognition" => {
                input(r, s);
                pages(r, &[Detail("sound-defaultinputproperties"), Detail("privacy-speech"), Detail("regionlanguage")]);
            }
            "gaming-gamedvr" => {
                r.push(Row::send(Icon::Monitor, words::capture(), Command::Capture).note("Win+Shift+S"));
                pages(r, &[Detail("privacy-graphicscaptureprogrammatic"), Detail("privacy-graphicscapturewithoutborder")]);
            }
            "gaming-gamebar" | "gaming-gamemode" => {
                performance(r, s);
                pages(r, &[Detail("gaming-gamedvr"), Detail("quietmomentsgame"), Panel("joy.cpl")]);
            }
            "easeofaccess-visualeffects" => {
                self.preferences.controls(
                    r,
                    &[
                        Animations,
                        FullWindows,
                        SmoothText,
                        Notification,
                        MenuAnimation,
                        MenuDelay,
                        TooltipAnimation,
                        DropShadow,
                        SmoothLists,
                    ],
                );
                pages(r, &[Detail("easeofaccess-highcontrast")]);
            }
            "easeofaccess-cursor" => {
                self.preferences.controls(r, &[Caret, HideTyping, KeyCues]);
                pages(r, &[Detail("easeofaccess-mousepointer")]);
            }
            "easeofaccess-mousepointer" | "easeofaccess-mouse" | "easeofaccess-eyecontrol" => {
                self.preferences.controls(r, &[Pointer, PointerShadow, Trails, Locate, ClickLock]);
                pages(r, &[Mouse, Detail("easeofaccess-keyboard")]);
            }
            "easeofaccess-colorfilter" | "easeofaccess-highcontrast" => {
                colours(r, s);
                self.preferences.controls(r, &[SmoothText]);
                pages(r, &[Display]);
            }
            "easeofaccess-audio" | "easeofaccess-hearingaids" | "easeofaccess-closedcaptioning" | "easeofaccess-narrator" => {
                if id == "easeofaccess-hearingaids" {
                    rows::radios(r, s, Detail("bluetooth"));
                }
                if id == "easeofaccess-narrator" {
                    r.push(Row::send(Icon::ReadText, words::read_screen(), Command::ReadScreen));
                }
                rows::master(r, s);
                self.preferences.controls(r, &[ShowSounds, Beep, Notification]);
                pages(r, &[Detail("sound-devices"), Detail("bluetooth")]);
            }
            "windowsdefender" | "findmydevice" | "deviceencryption" => {
                self.windows_version(r);
                match id {
                    "deviceencryption" => pages(r, &[Panel("Microsoft.BitLockerDriveEncryption"), Storage]),
                    "findmydevice" => {
                        self.account(r);
                        connections(r, s);
                        pages(r, &[Detail("privacy-location"), Detail("yourinfo")]);
                    }
                    _ => {
                        uac(r);
                        pages(r, &[Panel("Microsoft.WindowsFirewall"), Detail("deviceencryption"), Update]);
                    }
                }
            }
            "search" | "search-permissions" => {
                search(r, s);
                if id == "search-permissions" {
                    pages(r, &[Detail("privacy-activityhistory"), Detail("privacy-accountinfo")]);
                }
                pages(r, &[Panel("Microsoft.IndexingOptions"), Detail("privacy-broadfilesystemaccess")]);
            }
            key if key.starts_with("privacy-") => self.privacy(r, s, id),
            key if key.starts_with("delivery-optimization") => {
                connections(r, s);
                performance(r, s);
                pages(r, &[Network, Update]);
            }
            key if key.starts_with("windowsupdate-") || key == "windowsinsider" => {
                self.windows_version(r);
                if matches!(id, "windowsupdate-activehours" | "windowsupdate-restartoptions") {
                    status(r, Icon::Clock, either("현지 시각", "Local time"), words::moment(s.now));
                    pages(r, &[Detail("dateandtime")]);
                }
                if id != "windowsupdate-history" {
                    pages(r, &[Detail("windowsupdate-history")]);
                }
                if matches!(id, "windowsupdate-options" | "windowsupdate-optionalupdates" | "windowsinsider") {
                    connections(r, s);
                    self.free_space(r);
                    pages(r, &[Detail("delivery-optimization"), Detail("optionalfeatures")]);
                }
                pages(r, &[Update, Detail("recovery")]);
            }
            _ => pages(r, &[self.page.parent()]),
        }
    }

    pub(super) fn applet(&self, r: &mut Vec<Row>, s: &State, item: &str) {
        match item {
            "Microsoft.DevicesAndPrinters" => {
                rows::radios(r, s, Detail("bluetooth"));
                rows::quick_connections(r, s, Detail("bluetooth"));
                pages(r, &[Detail("printers"), Detail("bluetooth"), Devices]);
                system_tool(r, "devmgmt.msc");
            }
            "Microsoft.AutoPlay" => {
                files(r, s);
                pages(r, &[Detail("autoplay"), Detail("defaultapps"), Detail("usb"), Storage]);
            }
            "Microsoft.ColorManagement" => {
                colours(r, s);
                pages(r, &[Display, Detail("nightlight")]);
            }
            "Microsoft.PhoneAndModem"
            | "Microsoft.NetworkAndSharingCenter"
            | "ncpa.cpl"
            | "Microsoft.InternetOptions"
            | "Microsoft.RemoteAppAndDesktopConnections"
            | "Microsoft.WindowsFirewall" => {
                connections(r, s);
                match item {
                    "Microsoft.PhoneAndModem" => pages(r, &[Detail("network-dialup"), Detail("network-cellular")]),
                    "Microsoft.InternetOptions" => pages(r, &[Detail("network-proxy"), Detail("network-vpn")]),
                    "Microsoft.RemoteAppAndDesktopConnections" => pages(r, &[Detail("remotedesktop"), Detail("network-vpn")]),
                    "Microsoft.WindowsFirewall" => pages(r, &[Detail("windowsdefender"), Network]),
                    _ => {
                        rows::radios(r, s, Network);
                        pages(r, &[Detail("network-wifi"), Detail("network-ethernet"), Network]);
                    }
                }
            }
            "Microsoft.FolderOptions" => {
                files(r, s);
                folders(r, s);
                pages(r, &[Detail("savelocations"), Panel("Microsoft.IndexingOptions")]);
            }
            "Microsoft.IndexingOptions" => {
                search(r, s);
                pages(r, &[Detail("search"), Detail("search-permissions")]);
            }
            "Microsoft.FileHistory" | "Microsoft.StorageSpaces" | "Microsoft.BitLockerDriveEncryption" | "Microsoft.Recovery" => {
                self.section(r, s, Storage);
                match item {
                    "Microsoft.BitLockerDriveEncryption" => pages(r, &[Detail("deviceencryption")]),
                    "Microsoft.Recovery" => pages(r, &[Detail("recovery")]),
                    _ => pages(r, &[Detail("backup")]),
                }
            }
            "Microsoft.DateAndTime" | "Microsoft.RegionAndLanguage" => {
                status(r, Icon::Clock, either("현지 시각", "Local time"), words::moment(s.now));
                input(r, s);
                pages(r, &[Detail("dateandtime"), Detail("regionlanguage"), Detail("regionformatting")]);
            }
            "Microsoft.Fonts" => {
                self.preferences.controls(r, &[SmoothText, Caret]);
                pages(r, &[Detail("fonts"), Detail("easeofaccess-display")]);
                system_tool(r, "charmap.exe");
            }
            "Microsoft.EaseOfAccessCenter" => self.section(r, s, Access),
            "Microsoft.UserAccounts" | "Microsoft.CredentialManager" | "Microsoft.WorkFolders" | "Microsoft.SyncCenter" => {
                self.account(r);
                if matches!(item, "Microsoft.WorkFolders" | "Microsoft.SyncCenter") {
                    connections(r, s);
                    pages(r, &[Detail("workplace"), Detail("sync"), Detail("backup")]);
                } else {
                    uac(r);
                    pages(r, &[Detail("yourinfo"), Detail("signinoptions"), Detail("otherusers")]);
                }
            }
            "Microsoft.AdministrativeTools" => {
                performance(r, s);
                for tool in ["compmgmt.msc", "eventvwr.msc", "services.msc", "taskschd.msc"] {
                    system_tool(r, tool);
                }
            }
            "sysdm.cpl" => {
                self.section(r, s, About);
                pages(r, &[Detail("remotedesktop"), Detail("recovery")]);
            }
            "joy.cpl" => {
                rows::radios(r, s, Detail("bluetooth"));
                rows::quick_connections(r, s, Detail("bluetooth"));
                pages(r, &[Detail("bluetooth"), Detail("usb"), Gaming]);
            }
            _ => pages(r, &[Control]),
        }
        self.inspection.append_list(r, self.page);
    }
}

pub(super) fn uac(rows: &mut Vec<Row>) {
    if let Some(deed) = crate::deeds::windows::for_action(Action::Tool("UserAccountControlSettings.exe")) {
        rows.push(
            Row::send(deed.icon, deed.name(), deed.command).note(either("UAC · Windows에서 열기", "UAC · Open in Windows")),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trellis_words::Language;

    #[test]
    fn optional_features_uses_one_program_manager_and_keeps_its_own_windows_exit() {
        for language in [Language::Korean, Language::English] {
            let _language = words::speak(language);
            let state = crate::demo::state(false);
            let pane = Pane { page: Detail("optionalfeatures"), ..Pane::default() };
            let rows = pane.contents(&state);
            assert_eq!(rows.iter().filter(|r| matches!(r.act, Act::Go(Software))).count(), 1);
            assert!(!rows.iter().any(|r| matches!(r.act, Act::Go(Panel("Microsoft.ProgramsAndFeatures")))));
            assert_eq!(
                rows.iter()
                    .filter(|r| matches!(&r.act, Act::Send(c)
                if matches!(**c, Command::System(Action::NativePage("optionalfeatures")))))
                    .count(),
                1
            );
            assert!(!rows.iter().any(|r| matches!(r.act, Act::App(_) | Act::Ask(_))));
        }
    }

    #[test]
    fn device_and_accessibility_commands_are_real_and_do_not_open_settings_again() {
        let _language = words::speak(Language::English);
        let state = crate::demo::state(false);
        let contents = |page| {
            Pane { page, preferences: preferences::Values::sample(), snapshot: pc::Snapshot::sample(false), ..Pane::default() }
                .contents(&state)
        };
        let display = contents(Detail("connectabledevices"));
        assert!(display.iter().any(|r| matches!(r.act, Act::Go(Modes(0)))));
        assert!(display.iter().any(|r| matches!(&r.act, Act::Send(c) if matches!(**c,Command::Link(Wish::Wifi(_))))));
        let taskbar = contents(Detail("taskbar"));
        assert_eq!(
            taskbar
                .iter()
                .filter(|r| matches!(&r.act, Act::Send(c)
            if matches!(**c,Command::Open(Screen::Tray, Part::Usual))))
                .count(),
            1
        );
        let captions = contents(Detail("easeofaccess-closedcaptioning"));
        assert!(captions.iter().any(|r| matches!(r.act, Act::Set(ShowSounds, 0, 1))));
        let visual = contents(Detail("easeofaccess-visualeffects"));
        assert!(visual.iter().any(|r| matches!(r.act, Act::Go(Choose(MenuDelay)))));
        assert!(visual.iter().any(|r| matches!(r.act, Act::Set(DropShadow, 1, 0))));
    }
}
