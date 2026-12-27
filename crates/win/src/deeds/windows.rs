//! Commands of Windows. The table is also the allowlist for what the line can open.
//! https://learn.microsoft.com/windows/apps/develop/launch/launch-settings
use super::Deed;
use crate::session::Action;
use crate::session::Action::*;
use crate::state::Command;
use tsuta_index::{CommandId, Commands};
use tsuta_shell::session::Power::*;
use tsuta_ui::icons::Icon;

pub(crate) const FIRST: CommandId = 0x10000;

struct Entry {
    action: Action,
    icon: Icon,
    names: &'static [&'static str],
}

macro_rules! windows {
    ($($action:expr, $icon:ident, $ko:literal, $en:literal $(,$alias:literal)*;)+) => {
        &[$(Entry { action: $action, icon: Icon::$icon, names: &[$ko, $en, $($alias),*] }),+]
    };
}

const ENTRIES: &[Entry] = windows! {
    Page(""), Gear, "Windows 설정", "Windows Settings", "설정", "설정 열기", "settings";
    Page("display"), Monitor, "디스플레이", "Display", "디스플레이 설정", "화면 설정", "화면 해상도", "배율", "모니터", "display settings", "resolution", "scaling", "brightness", "밝기";
    Page("nightlight"), Moon, "야간 모드", "Night light", "야간 조명", "블루라이트", "blue light";
    Page("display-advancedgraphics"), Monitor, "그래픽 설정", "Graphics settings", "GPU";
    Page("sound"), Speaker, "소리 설정", "Sound settings", "소리", "사운드", "sound", "audio", "스피커", "소리 설정 열기", "Open the sound settings";
    Page("apps-volume"), Speaker, "볼륨 믹서", "Volume mixer", "음량", "볼륨", "volume";
    Page("sound-devices"), Headphones, "모든 사운드 장치", "Sound devices", "오디오 장치", "audio devices";
    Page("bluetooth"), Bluetooth, "Bluetooth", "Bluetooth", "블루투스", "블루투스 설정", "bluetooth settings", "bt";
    Page("connecteddevices"), Computer, "장치", "Devices", "연결된 장치", "connected devices";
    Page("printers"), Page, "프린터 및 스캐너", "Printers and scanners", "프린터", "스캐너", "인쇄", "printer", "scanner";
    Page("mousetouchpad"), Mouse, "마우스", "Mouse", "마우스 설정", "포인터", "mouse settings", "pointer";
    Page("devices-touchpad"), Mouse, "터치패드", "Touchpad", "트랙패드", "trackpad";
    Page("keyboard"), Keyboard, "키보드", "Keyboard", "키보드 설정", "자판", "keyboard settings";
    Page("typing"), Keyboard, "입력", "Typing", "텍스트 입력", "text suggestions";
    Page("regionlanguage"), Letter, "언어 및 지역", "Language and region", "언어", "국가", "표시 언어", "language", "region";
    Page("dateandtime"), Clock, "날짜 및 시간", "Date and time", "날짜", "시간", "시계", "표준 시간대", "date", "time", "time zone";
    Page("taskbar"), Windows, "작업 표시줄", "Taskbar", "작업표시줄", "task bar";
    Page("personalization-start"), Windows, "시작 메뉴", "Start menu", "시작 화면";
    Page("personalization-background"), Picture, "배경", "Background", "배경 화면", "바탕 화면", "wallpaper";
    Page("personalization-colors"), Theme, "색", "Colors", "색상", "강조 색", "colours", "accent color";
    Page("themes"), Theme, "테마 설정", "Themes", "Windows 테마";
    Page("lockscreen"), Desktop, "잠금 화면", "Lock screen";
    Page("fonts"), Letter, "글꼴", "Fonts", "폰트", "font";
    Page("defaultapps"), App, "기본 앱", "Default apps", "기본 프로그램", "기본 브라우저", "default browser";
    Page("appsfeatures"), App, "설치된 앱", "Installed apps", "프로그램 제거", "앱 제거", "앱 및 기능", "앱 삭제", "uninstall", "add or remove programs", "apps and features";
    Page("startupapps"), Play, "시작 앱", "Startup apps", "시작 프로그램", "startup", "startup programs";
    Page("optionalfeatures"), Plus, "선택적 기능", "Optional features";
    Page("storagesense"), Disk, "저장소", "Storage", "저장 공간", "디스크 공간", "disk space";
    Page("storagepolicies"), Disk, "저장소 센스", "Storage Sense", "임시 파일", "temporary files";
    Page("disksandvolumes"), Disk, "디스크 및 볼륨", "Disks and volumes";
    Page("powersleep"), Battery, "전원 및 배터리", "Power and battery", "전원 설정", "절전 설정", "배터리", "전원", "power", "power settings", "battery", "power and sleep";
    Page("notifications"), Bell, "알림 설정", "Notifications", "방해 금지", "do not disturb";
    Page("multitasking"), Desktops, "멀티태스킹", "Multitasking", "창 맞춤", "가상 데스크톱", "virtual desktops", "snap windows";
    Page("clipboard"), Clipboard, "클립보드 설정", "Clipboard settings", "클립보드 기록", "clipboard history";
    Page("windowsupdate"), Refresh, "Windows 업데이트", "Windows Update", "업데이트", "업데이트 확인", "update", "updates", "check for updates";
    Page("windowsupdate-history"), Clock, "업데이트 기록", "Update history";
    Page("recovery"), Undo, "복구", "Recovery", "초기화", "이 PC 초기화", "reset this PC", "reset";
    Page("troubleshoot"), Gear, "문제 해결", "Troubleshoot", "troubleshooting";
    Page("windowsdefender"), Windows, "Windows 보안", "Windows Security", "보안", "디펜더", "defender";
    Page("privacy"), Eye, "개인 정보 및 보안", "Privacy and security", "개인 정보", "개인정보", "앱 권한", "privacy", "app permissions";
    Page("privacy-location"), Map, "위치 권한", "Location privacy", "위치", "위치 정보", "location", "location access";
    Page("privacy-webcam"), Capture, "카메라 권한", "Camera privacy", "카메라", "웹캠", "camera", "webcam", "camera access";
    Page("privacy-microphone"), Speaker, "마이크 권한", "Microphone privacy", "마이크", "mic", "microphone", "microphone access";
    Page("privacy-feedback"), Info, "진단 및 피드백", "Diagnostics and feedback", "진단 데이터", "diagnostics";
    Page("privacy-broadfilesystemaccess"), FolderLine, "파일 시스템 권한", "File system privacy", "파일 접근", "file system access";
    Page("privacy-contacts"), Letter, "연락처 권한", "Contacts privacy";
    Page("privacy-calendar"), Calendar, "일정 권한", "Calendar privacy";
    Page("network-status"), Wifi, "네트워크 설정", "Network settings", "네트워크", "인터넷", "internet", "network", "네트워크 설정 열기", "Open the network settings";
    Page("network-wifi"), Wifi, "Wi-Fi", "Wi-Fi", "와이파이", "무선", "wifi", "wireless";
    Page("network-ethernet"), Cable, "이더넷", "Ethernet", "유선", "LAN";
    Page("network-vpn"), Link, "VPN", "VPN", "가상 사설망", "브이피엔";
    Page("network-proxy"), Link, "프록시", "Proxy", "프록시 서버";
    Page("network-mobilehotspot"), Wifi, "모바일 핫스팟", "Mobile hotspot", "핫스팟", "hotspot";
    Page("remotedesktop"), Computer, "원격 데스크톱", "Remote Desktop", "rdp";
    Page("yourinfo"), Info, "사용자 정보", "Your info", "계정", "accounts";
    Page("signinoptions"), Gear, "로그인 옵션", "Sign-in options", "암호", "비밀번호", "Windows Hello", "password", "PIN";
    Page("activation"), Check, "정품 인증", "Activation", "제품 키", "product key";
    Page("easeofaccess-display"), Letter, "텍스트 크기", "Text size", "글자 크기", "접근성", "accessibility";
    Page("easeofaccess-keyboard"), Keyboard, "키보드 접근성", "Keyboard accessibility", "고정 키", "sticky keys";
    Page("easeofaccess-magnifier"), Search, "돋보기", "Magnifier";
    Page("easeofaccess-narrator"), ReadText, "내레이터", "Narrator", "화면 읽기", "screen reader";
    Page("about"), Info, "시스템 정보 설정", "About this PC", "내 PC 정보", "장치 사양", "정보", "about", "specifications", "내 컴퓨터";
    Tool("Taskmgr.exe"), Computer, "작업 관리자", "Task Manager", "작업관리자", "taskmgr";
    Tool("devmgmt.msc"), Computer, "장치 관리자", "Device Manager", "장치관리자", "devmgmt", "드라이버", "drivers";
    Tool("diskmgmt.msc"), Disk, "디스크 관리", "Disk Management", "diskmgmt", "파티션", "partitions";
    Tool("eventvwr.msc"), TextLines, "이벤트 뷰어", "Event Viewer", "eventvwr", "이벤트 로그", "event log";
    Tool("services.msc"), Gear, "서비스", "Services", "services.msc";
    Tool("regedit.exe"), Group, "레지스트리 편집기", "Registry Editor", "레지스트리", "regedit", "registry";
    Tool("control.exe"), Gear, "제어판", "Control Panel", "control";
    Tool("compmgmt.msc"), Computer, "컴퓨터 관리", "Computer Management", "compmgmt";
    Tool("resmon.exe"), Flow, "리소스 모니터", "Resource Monitor", "resmon";
    Tool("charmap.exe"), Letter, "문자표", "Character Map", "charmap", "특수 문자", "symbols";
    Tool("wt.exe"), Terminal, "터미널", "Terminal", "Windows 터미널", "Windows Terminal", "wt";
    Tool("msinfo32.exe"), Info, "시스템 정보", "System Information", "msinfo32", "system info";
    Tool("taskschd.msc"), Clock, "작업 스케줄러", "Task Scheduler", "taskschd";
    Tool("perfmon.exe"), Flow, "성능 모니터", "Performance Monitor", "perfmon";
    Tool("cleanmgr.exe"), Disk, "디스크 정리", "Disk Cleanup", "cleanmgr";
    Tool("cmd.exe"), Terminal, "명령 프롬프트", "Command Prompt", "cmd";
    EmptyBin, Trash, "휴지통 비우기", "Empty Recycle Bin", "휴지통", "empty trash", "recycle bin";
    Power(Lock), Lock, "잠금", "Lock", "컴퓨터 잠금", "화면 잠금", "lock PC";
    Power(Sleep), Moon, "절전", "Sleep", "절전 모드", "sleep mode";
    Power(Hibernate), Snow, "최대 절전 모드", "Hibernate", "최대 절전", "hibernation";
    Power(SignOut), Back, "로그아웃", "Sign out", "로그오프", "log off", "logout";
    Power(Restart), Refresh, "다시 시작", "Restart", "재부팅", "재시작", "reboot";
    Power(ShutDown), Power, "시스템 종료", "Shut down", "컴퓨터 끄기", "전원 끄기", "종료", "shutdown", "power off";
};

pub(super) fn add(commands: &mut Commands) {
    for (i, entry) in ENTRIES.iter().enumerate() {
        commands.suggest(FIRST + i as CommandId, entry.names);
    }
}

pub(crate) fn deed(id: CommandId) -> Option<Deed> {
    let entry = ENTRIES.get(id.checked_sub(FIRST)? as usize)?;
    Some(Deed { korean: entry.names[0], english: entry.names[1], icon: entry.icon, command: Command::System(entry.action) })
}

pub(crate) fn power() -> impl Iterator<Item = Deed> {
    ENTRIES
        .iter()
        .enumerate()
        .filter(|(_, entry)| matches!(entry.action, Power(_)))
        .filter_map(|(i, _)| deed(FIRST + i as CommandId))
}

pub(crate) fn for_action(action: Action) -> Option<Deed> {
    let index = ENTRIES.iter().position(|entry| entry.action == action)?;
    deed(FIRST + index as CommandId)
}

pub(crate) fn settings_name(page: &str) -> Option<&'static str> {
    let entry = ENTRIES.iter().find(|entry| matches!(entry.action, Page(name) if name.eq_ignore_ascii_case(page)))?;
    Some(crate::words::either(entry.names[0], entry.names[1]))
}
