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

pub(crate) struct Entry {
    pub action: Action,
    pub icon: Icon,
    pub names: &'static [&'static str],
}

macro_rules! windows {
    ($($action:expr, $icon:ident, $ko:literal, $en:literal $(,$alias:literal)*;)+) => {
        &[$(Entry { action: $action, icon: Icon::$icon, names: &[$ko, $en, $($alias),*] }),+]
    };
}

pub(crate) const ENTRIES: &[Entry] = windows! {
    Page(""), Gear, "츠타 설정", "Tsuta Settings", "설정", "설정 열기", "settings", "츠타설정", "Win+I", "ms-settings:";
    NativePage(""), Windows, "Windows 설정 열기", "Open Windows Settings", "Windows 설정", "Windows Settings";
    Page("display"), Monitor, "디스플레이", "Display", "디스플레이 설정", "화면 설정", "화면 해상도", "배율", "모니터", "display settings", "resolution", "scaling", "brightness", "밝기", "control display", "control.exe display", "desk.cpl";
    Page("nightlight"), Moon, "야간 모드", "Night light", "야간 조명", "블루라이트", "blue light";
    Page("display-advancedgraphics"), Monitor, "그래픽 설정", "Graphics settings", "GPU";
    Page("sound"), Speaker, "소리 설정", "Sound settings", "소리", "사운드", "sound", "audio", "스피커", "소리 설정 열기", "Open the sound settings", "소리 제어판", "Sound control panel", "control sound", "control.exe sound";
    Page("apps-volume"), Speaker, "볼륨 믹서", "Volume mixer", "음량", "볼륨", "volume";
    Page("sound-devices"), Headphones, "모든 사운드 장치", "Sound devices", "오디오 장치", "audio devices";
    Page("bluetooth"), Bluetooth, "Bluetooth", "Bluetooth", "블루투스", "블루투스 설정", "bluetooth settings", "bt";
    Page("connecteddevices"), Computer, "장치", "Devices", "연결된 장치", "connected devices";
    Page("connectabledevices"), Monitor, "무선 디스플레이 연결", "Connect a wireless display", "화면 전송", "Win+K", "cast";
    Page("printers"), Page, "프린터 및 스캐너", "Printers and scanners", "프린터", "스캐너", "인쇄", "printer", "scanner";
    Page("mousetouchpad"), Mouse, "마우스", "Mouse", "마우스 설정", "포인터", "mouse settings", "pointer", "마우스 속성", "Mouse Properties", "control mouse", "control.exe mouse";
    Page("devices-touchpad"), Mouse, "터치패드", "Touchpad", "트랙패드", "trackpad";
    Page("keyboard"), Keyboard, "키보드", "Keyboard", "키보드 설정", "자판", "keyboard settings", "키보드 속성", "Keyboard Properties", "control keyboard", "control.exe keyboard";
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
    Page("appsfeatures"), App, "설치된 앱", "Installed apps", "앱 제거", "앱 및 기능", "앱 삭제", "앱 관리", "설치된 데스크톱 앱", "Installed desktop apps", "appsfeatures", "apps and features", "apps & features", "manage apps", "uninstall apps";
    Page("startupapps"), Play, "시작 앱", "Startup apps", "시작 프로그램", "startup", "startup programs";
    Page("optionalfeatures"), Plus, "선택적 기능", "Optional features", "Windows 기능 켜기/끄기", "Windows 기능 켜기 끄기", "Turn Windows features on or off", "Windows 기능", "Windows features", "optionalfeatures.exe";
    Page("storagesense"), Disk, "저장소", "Storage", "저장 공간", "디스크 공간", "disk space";
    Page("storagepolicies"), Disk, "저장소 센스", "Storage Sense", "임시 파일", "temporary files";
    Page("disksandvolumes"), Disk, "디스크 및 볼륨", "Disks and volumes";
    Page("powersleep"), Battery, "전원 및 배터리", "Power and battery", "전원 설정", "절전 설정", "배터리", "전원", "power", "power settings", "battery", "power and sleep", "전원 옵션", "Power Options", "control power", "control.exe power", "control power options", "control.exe power options";
    Page("notifications"), Bell, "알림 설정", "Notifications", "방해 금지", "do not disturb";
    Page("multitasking"), Desktops, "멀티태스킹", "Multitasking", "창 맞춤", "가상 데스크톱", "virtual desktops", "snap windows";
    Page("clipboard"), Clipboard, "클립보드 설정", "Clipboard settings", "클립보드 기록", "clipboard history";
    Page("windowsupdate"), Refresh, "Windows 업데이트", "Windows Update", "업데이트", "업데이트 확인", "update", "updates", "check for updates";
    Page("windowsupdate-history"), Clock, "업데이트 기록", "Update history", "설치된 업데이트 보기", "View installed updates", "설치된 업데이트", "Installed updates";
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
    Page("easeofaccess-display"), Letter, "텍스트 크기", "Text size", "글자 크기";
    Page("easeofaccess-keyboard"), Keyboard, "키보드 접근성", "Keyboard accessibility", "고정 키", "sticky keys";
    Page("easeofaccess-magnifier"), Search, "돋보기", "Magnifier";
    Page("easeofaccess-narrator"), ReadText, "내레이터", "Narrator", "화면 읽기", "screen reader";
    Page("about"), Info, "시스템 정보 설정", "About this PC", "내 PC 정보", "장치 사양", "정보", "about", "specifications", "내 컴퓨터";
    Page("display-advanced"), Monitor, "고급 디스플레이", "Advanced display", "새로 고침 빈도", "refresh rate", "Hz";
    Page("display-advancedgraphics-default"), Monitor, "기본 그래픽 설정", "Default graphics settings", "GPU scheduling";
    Page("project"), Computer, "이 PC에 화면 표시", "Projecting to this PC", "무선 디스플레이", "wireless display";
    Page("sound-defaultinputproperties"), Headphones, "기본 입력 장치", "Default input device", "녹음", "microphone settings";
    Page("sound-defaultoutputproperties"), Speaker, "기본 출력 장치", "Default output device";
    Page("batterysaver-usagedetails"), Battery, "배터리 사용량", "Battery usage";
    Page("batterysaver"), Battery, "배터리 절약 모드", "Battery saver";
    Page("energyrecommendations"), LeafLine, "에너지 권장 사항", "Energy recommendations";
    Page("storagerecommendations"), Trash, "정리 권장 사항", "Cleanup recommendations";
    Page("savelocations"), FolderLine, "새 콘텐츠 저장 위치", "Where new content is saved";
    Page("crossdevice"), Sharing, "근거리 공유", "Nearby sharing";
    Page("developers"), Code, "개발자용", "For developers";
    Page("quiethours"), Bell, "집중 지원", "Focus assist";
    Page("quietmomentsscheduled"), Clock, "알림을 끌 시간 예약", "Schedule quiet hours";
    Page("quietmomentspresentation"), Monitor, "화면 복제 중 알림", "Notifications while sharing a screen";
    Page("camera"), Capture, "카메라 장치", "Cameras";
    Page("pen"), Pencil, "펜 및 Windows Ink", "Pen and Windows Ink";
    Page("autoplay"), Play, "자동 실행", "AutoPlay";
    Page("usb"), UsbRemove, "USB 장치", "USB devices";
    Page("devices-touch"), Mouse, "터치", "Touch";
    Page("mobile-devices"), Phone, "모바일 장치", "Mobile devices", "휴대폰과 연결", "phone link";
    Page("network-wifisettings"), Wifi, "알려진 네트워크 관리", "Manage known networks", "저장된 Wi-Fi", "saved Wi-Fi";
    Page("network-airplanemode"), Airplane, "비행기 모드", "Airplane mode";
    Page("network-cellular"), Phone, "셀룰러", "Cellular";
    Page("network-dialup"), Cable, "전화 접속", "Dial-up";
    Page("network-advancedsettings"), Cable, "고급 네트워크 설정", "Advanced network settings", "어댑터", "adapter";
    Page("personalization"), Theme, "Windows 개인 설정", "Windows personalization";
    Page("personalization-start-places"), FolderLine, "시작 메뉴에 표시할 폴더", "Folders on Start";
    Page("personalization-touchkeyboard"), Keyboard, "터치 키보드", "Touch keyboard";
    Page("personalization-textinput"), Keyboard, "텍스트 입력 테마", "Text input theme";
    Page("personalization-lighting"), Sun, "동적 조명", "Dynamic lighting", "RGB";
    Page("appsforwebsites"), Link, "웹 사이트용 앱", "Apps for websites";
    Page("videoplayback"), Movie, "비디오 재생", "Video playback";
    Page("emailandaccounts"), Letter, "전자 메일 및 계정", "Email and accounts";
    Page("otherusers"), Group, "다른 사용자", "Other users";
    Page("family-group"), Group, "가족", "Family";
    Page("workplace"), Computer, "회사 또는 학교 액세스", "Access work or school";
    Page("backup"), CloudDrive, "Windows 백업", "Windows Backup";
    Page("signinoptions-dynamiclock"), Lock, "동적 잠금", "Dynamic lock";
    Page("assignedaccess"), Computer, "키오스크 설정", "Set up a kiosk";
    Page("sync"), Refresh, "설정 동기화", "Sync your settings";
    Page("regionformatting"), Calendar, "사용 지역 형식", "Regional format";
    Page("speech"), ReadText, "음성", "Speech";
    Page("keyboard-advanced"), Keyboard, "고급 키보드 설정", "Advanced keyboard settings";
    Page("devicestyping-hwkbtextsuggestions"), Keyboard, "하드웨어 키보드 텍스트 제안", "Hardware keyboard text suggestions";
    Page("regionlanguage-korime"), Hangul, "Microsoft 한글 입력기", "Microsoft Korean IME", "한영 전환", "한글 키보드";
    Page("gaming-gamebar"), Play, "게임 바", "Game Bar", "Xbox";
    Page("gaming-gamedvr"), Capture, "게임 캡처", "Game captures", "녹화", "recording";
    Page("gaming-gamemode"), Play, "게임 모드", "Game Mode";
    Page("quietmomentsgame"), Bell, "게임 중 알림", "Notifications while gaming";
    Page("easeofaccess-visualeffects"), Eye, "시각 효과", "Visual effects", "투명 효과", "animation", "애니메이션 효과", "접근성", "accessibility";
    Page("easeofaccess-mousepointer"), Mouse, "마우스 포인터 및 터치", "Mouse pointer and touch";
    Page("easeofaccess-cursor"), Letter, "텍스트 커서", "Text cursor", "텍스트 커서 두께", "Text cursor thickness";
    Page("easeofaccess-colorfilter"), Theme, "색상 필터", "Color filters";
    Page("easeofaccess-highcontrast"), Theme, "대비 테마", "Contrast themes", "고대비", "high contrast";
    Page("easeofaccess-audio"), Speaker, "오디오 접근성", "Audio accessibility", "모노 오디오", "mono";
    Page("easeofaccess-hearingaids"), Headphones, "보청기", "Hearing devices";
    Page("easeofaccess-closedcaptioning"), Letter, "자막", "Captions", "실시간 자막", "live captions";
    Page("easeofaccess-speechrecognition"), ReadText, "음성 인식", "Speech recognition", "음성 액세스", "voice access";
    Page("easeofaccess-mouse"), Mouse, "마우스 키", "Mouse keys";
    Page("easeofaccess-eyecontrol"), Eye, "안구 컨트롤", "Eye control";
    Page("findmydevice"), Map, "내 장치 찾기", "Find my device";
    Page("deviceencryption"), Lock, "장치 암호화", "Device encryption";
    Page("search-permissions"), Search, "검색 권한", "Search permissions";
    Page("search"), Search, "Windows 검색", "Searching Windows";
    Page("privacy-general"), Eye, "일반 개인 정보", "General privacy";
    Page("privacy-speech"), ReadText, "온라인 음성 인식", "Online speech recognition";
    Page("privacy-speechtyping"), Keyboard, "수동 입력 및 타이핑 개인 설정", "Inking and typing personalization";
    Page("privacy-activityhistory"), Clock, "활동 기록", "Activity history";
    Page("privacy-voiceactivation"), Speaker, "음성 활성화", "Voice activation";
    Page("privacy-notifications"), Bell, "알림 권한", "Notification access";
    Page("privacy-accountinfo"), Info, "계정 정보 권한", "Account info access";
    Page("privacy-email"), Letter, "전자 메일 권한", "Email access";
    Page("privacy-tasks"), Check, "작업 권한", "Task access";
    Page("privacy-phonecalls"), Phone, "전화 통화 권한", "Phone call access";
    Page("privacy-callhistory"), Phone, "통화 기록 권한", "Call history access";
    Page("privacy-messaging"), Note, "메시지 권한", "Messaging access";
    Page("privacy-radios"), Wifi, "무선 통신 권한", "Radio access";
    Page("privacy-customdevices"), Computer, "다른 장치 권한", "Other device access";
    Page("privacy-appdiagnostics"), App, "앱 진단 권한", "App diagnostics access";
    Page("privacy-automaticfiledownloads"), Download, "자동 파일 다운로드", "Automatic file downloads";
    Page("privacy-graphicscaptureprogrammatic"), Capture, "화면 캡처 권한", "Screen capture permissions";
    Page("privacy-graphicscapturewithoutborder"), Capture, "캡처 테두리 권한", "Screenshot border permissions";
    Page("privacy-documents"), Document, "문서 권한", "Documents access";
    Page("privacy-downloadsfolder"), Download, "다운로드 폴더 권한", "Downloads folder access";
    Page("privacy-musiclibrary"), Music, "음악 라이브러리 권한", "Music library access";
    Page("privacy-pictures"), Picture, "사진 권한", "Pictures access";
    Page("privacy-videos"), Movie, "동영상 권한", "Videos access";
    Page("windowsupdate-activehours"), Clock, "사용 시간", "Active hours";
    Page("windowsupdate-restartoptions"), Refresh, "다시 시작 옵션", "Restart options";
    Page("windowsupdate-optionalupdates"), Download, "선택적 업데이트", "Optional updates";
    Page("windowsupdate-options"), Gear, "업데이트 고급 옵션", "Advanced update options";
    Page("delivery-optimization"), Download, "배달 최적화", "Delivery Optimization";
    Page("delivery-optimization-activity"), Download, "배달 최적화 활동 모니터", "Delivery Optimization activity monitor";
    Page("delivery-optimization-advanced"), Download, "배달 최적화 고급 옵션", "Delivery Optimization advanced options";
    Page("windowsinsider"), Windows, "Windows 참가자 프로그램", "Windows Insider Program";
    Tool("Taskmgr.exe"), Computer, "작업 관리자", "Task Manager", "작업관리자", "taskmgr";
    Tool("devmgmt.msc"), Computer, "장치 관리자", "Device Manager", "장치관리자", "devmgmt", "드라이버", "drivers";
    Tool("diskmgmt.msc"), Disk, "디스크 관리", "Disk Management", "diskmgmt", "파티션", "partitions";
    Tool("eventvwr.msc"), TextLines, "이벤트 뷰어", "Event Viewer", "eventvwr", "이벤트 로그", "event log";
    Tool("services.msc"), Gear, "서비스", "Services", "services.msc";
    Tool("regedit.exe"), Group, "레지스트리 편집기", "Registry Editor", "레지스트리", "regedit", "registry";
    Tool("control.exe"), Gear, "제어판", "Control Panel", "control", "control.exe", "모든 제어판 항목", "All Control Panel Items", "shell:ControlPanelFolder", "Microsoft.Windows.ControlPanel", "shell:AppsFolder\\Microsoft.Windows.ControlPanel", "shell:::{26EE0668-A00A-44D7-9371-BEB064C98683}", "shell:::{21EC2020-3AEA-1069-A2DD-08002B30309D}", "shell:::{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}";
    NativeApplet(""), Windows, "기존 Windows 제어판 열기", "Open the Windows Control Panel", "Windows 제어판", "Windows Control Panel";
    Tool("UserAccountControlSettings.exe"), Lock, "사용자 계정 컨트롤 설정", "User Account Control settings", "UAC", "UserAccountControlSettings", "관리자 승인 설정";
    Applet("Microsoft.PowerOptions"), Battery, "전원 옵션", "Power options", "powercfg.cpl", "Windows 전원 옵션 열기", "Open Windows Power Options";
    Applet("Microsoft.Sound"), Speaker, "소리 제어판", "Sound control panel", "소리 장치", "mmsys.cpl", "Windows 소리 제어판 열기", "Open Windows Sound control panel";
    Applet("Microsoft.Mouse"), Mouse, "마우스 속성", "Mouse properties", "main.cpl", "Windows 마우스 속성 열기", "Open Windows Mouse Properties";
    Applet("Microsoft.Keyboard"), Keyboard, "키보드 속성", "Keyboard properties", "Windows 키보드 속성 열기", "Open Windows Keyboard Properties";
    Applet("Microsoft.DevicesAndPrinters"), Computer, "장치 및 프린터", "Devices and Printers", "control printers", "control.exe printers";
    Applet("Microsoft.AutoPlay"), Play, "자동 실행 제어판", "AutoPlay Control Panel";
    Applet("Microsoft.PhoneAndModem"), Phone, "전화 및 모뎀", "Phone and Modem";
    Applet("Microsoft.ColorManagement"), Theme, "색 관리", "Color Management", "ICC";
    Applet("Microsoft.NetworkAndSharingCenter"), Wifi, "네트워크 및 공유 센터", "Network and Sharing Center";
    Applet("ncpa.cpl"), Cable, "네트워크 연결", "Network Connections", "ncpa.cpl", "control netconnections", "control.exe netconnections";
    Applet("Microsoft.InternetOptions"), Link, "인터넷 속성", "Internet Options", "inetcpl.cpl";
    Applet("Microsoft.ProgramsAndFeatures"), App, "프로그램 및 기능", "Programs and Features", "appwiz.cpl", "appwiz", "프로그램 제거 또는 변경", "프로그램 변경 또는 제거", "프로그램 추가/제거", "프로그램 추가 또는 제거", "프로그램 제거", "프로그램 변경", "프로그램 삭제", "설치된 프로그램", "Uninstall or change a program", "Change or remove a program", "Uninstall a program", "Add or remove programs", "Add/Remove Programs", "Programs & Features", "Installed programs", "Uninstall", "control appwiz", "control.exe appwiz", "shell:::{7B81BE6A-CE2B-4676-A29E-EB907A5126C5}";
    Applet("Microsoft.FolderOptions"), FolderLine, "파일 탐색기 옵션", "File Explorer Options", "폴더 옵션", "folder options", "control folders", "control.exe folders";
    Applet("Microsoft.IndexingOptions"), Search, "인덱싱 옵션", "Indexing Options", "색인 옵션";
    Applet("Microsoft.FileHistory"), Clock, "파일 히스토리", "File History";
    Applet("Microsoft.StorageSpaces"), Disk, "저장소 공간", "Storage Spaces";
    Applet("Microsoft.DateAndTime"), Clock, "날짜 및 시간 속성", "Date and Time Properties", "timedate.cpl", "control date/time", "control.exe date/time";
    Applet("Microsoft.RegionAndLanguage"), Map, "국가 또는 지역 속성", "Region Properties", "intl.cpl", "control international", "control.exe international";
    Applet("Microsoft.Fonts"), Letter, "설치된 글꼴", "Installed Fonts", "control fonts", "control.exe fonts";
    Applet("Microsoft.EaseOfAccessCenter"), Eye, "접근성 센터", "Ease of Access Center";
    Applet("Microsoft.UserAccounts"), Group, "사용자 계정", "User Accounts", "control userpasswords", "control.exe userpasswords";
    Applet("Microsoft.CredentialManager"), Lock, "자격 증명 관리자", "Credential Manager";
    Applet("Microsoft.BitLockerDriveEncryption"), Lock, "BitLocker 드라이브 암호화", "BitLocker Drive Encryption";
    Applet("Microsoft.WindowsFirewall"), Lock, "Windows Defender 방화벽", "Windows Defender Firewall", "firewall.cpl";
    Applet("Microsoft.Recovery"), Undo, "복구 도구", "Recovery tools";
    Applet("Microsoft.SyncCenter"), Refresh, "동기화 센터", "Sync Center";
    Applet("Microsoft.WorkFolders"), FolderLine, "작업 폴더", "Work Folders";
    Applet("Microsoft.RemoteAppAndDesktopConnections"), Computer, "RemoteApp 및 데스크톱 연결", "RemoteApp and Desktop Connections";
    Applet("Microsoft.AdministrativeTools"), Gear, "Windows 도구", "Windows Tools", "관리 도구", "Administrative Tools", "control admintools", "control.exe admintools";
    Applet("sysdm.cpl"), Computer, "시스템 속성", "System Properties", "sysdm.cpl", "환경 변수", "environment variables";
    Applet("joy.cpl"), Play, "게임 컨트롤러", "Game Controllers", "joy.cpl";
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

/// A classic item can share a native page without changing the Windows
/// destination of either of the two explicit exits on that page.
pub(crate) fn shared_page(action: Action) -> Action {
    match action {
        Applet("Microsoft.Mouse") => Page("mousetouchpad"),
        Applet("Microsoft.Keyboard") => Page("keyboard"),
        Applet("Microsoft.Sound") => Page("sound"),
        Applet("Microsoft.PowerOptions") => Page("powersleep"),
        Applet("Microsoft.ProgramsAndFeatures") => Page("appsfeatures"),
        other => other,
    }
}

fn cpl(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cpl"))
}

/// Only catalog identifiers and fixed .cpl filenames, never a path or
/// a filename followed by a page number, can stand for an applet.
pub(crate) fn applet(name: &str) -> Option<&'static Entry> {
    let file = cpl(name);
    if !file && !name.split_once('.').is_some_and(|(prefix, _)| prefix.eq_ignore_ascii_case("Microsoft")) {
        return None;
    }
    ENTRIES.iter().find(|entry| {
        matches!(entry.action, Applet(id) if id.eq_ignore_ascii_case(name))
            || file
                && matches!(entry.action, Applet(_) | Page(_))
                && entry.names.iter().any(|alias| alias.eq_ignore_ascii_case(name))
    })
}

fn unquote(token: &str) -> Option<&str> {
    let value = if let Some(value) = token.strip_prefix('"') { value.strip_suffix('"')? } else { token };
    (!value.is_empty() && !value.contains('"')).then_some(value)
}

fn named_setting(name: &str) -> Option<Action> {
    // Do not intercept an unqualified uninstall command or arbitrary
    // application names. A desktop parsing name is the shell: alias minus
    // that prefix, not a request for any of that folder's children.
    if name.eq_ignore_ascii_case("uninstall") {
        return None;
    }
    ENTRIES.iter().find_map(|entry| {
        if !matches!(entry.action, Tool("control.exe") | Applet("Microsoft.ProgramsAndFeatures") | Page("appsfeatures")) {
            return None;
        }
        entry
            .names
            .iter()
            .any(|alias| {
                alias.eq_ignore_ascii_case(name)
                    || name.starts_with("::{") && alias.strip_prefix("shell:").is_some_and(|id| id.eq_ignore_ascii_case(name))
            })
            .then_some(entry.action)
    })
}

/// Match complete fixed requests before Run submits them to Windows. The
/// caller still owns elevation, separately supplied arguments and file paths.
pub(crate) fn settings_command(line: &str) -> Option<Action> {
    if line.chars().any(|ch| ch.is_control() && ch != '\t') {
        return None;
    }
    let line = line.trim();
    let (program, tail) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let program = unquote(program)?;
    let tail = tail.trim();
    if tail.is_empty() {
        if let Some(uri) = tsuta_takeover::settings::page(program) {
            return crate::screens::settings::action_for_uri(uri);
        }
        if ["uac", "UserAccountControlSettings", "UserAccountControlSettings.exe"]
            .iter()
            .any(|name| name.eq_ignore_ascii_case(program))
        {
            return Some(Tool("UserAccountControlSettings.exe"));
        }
        if let Some(entry) = applet(program) {
            return Some(entry.action);
        }
        if program.eq_ignore_ascii_case("optionalfeatures.exe") || program.eq_ignore_ascii_case("optionalfeatures") {
            return Some(Page("optionalfeatures"));
        }
        return named_setting(program);
    }
    if !program.eq_ignore_ascii_case("control") && !program.eq_ignore_ascii_case("control.exe") {
        return named_setting(&line.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    if let Some((flag, value)) = tail.split_once(char::is_whitespace)
        && flag.eq_ignore_ascii_case("/name")
    {
        return applet(unquote(value.trim())?).map(|entry| entry.action);
    }
    let item = unquote(tail)?.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(entry) = applet(&item) {
        return Some(entry.action);
    }
    let full = format!("{program} {item}");
    ENTRIES.iter().find_map(|entry| {
        let alias = entry.names.iter().any(|name| name.eq_ignore_ascii_case(&full));
        let title = matches!(entry.action, Applet(_)) && entry.names[..2].iter().any(|name| name.eq_ignore_ascii_case(&item));
        (matches!(entry.action, Page(_) | Applet(_) | Tool("control.exe")) && (alias || title)).then_some(entry.action)
    })
}

pub(super) fn add(commands: &mut Commands) {
    for (i, entry) in ENTRIES.iter().enumerate() {
        let id = FIRST + i as CommandId;
        commands.suggest(id, entry.names);
        if matches!(entry.action, Page(_) | Applet(_)) {
            for file in entry.names.iter().filter(|name| cpl(name)) {
                commands.suggest(id, &[&format!("control {file}"), &format!("control.exe {file}")]);
            }
        }
        match entry.action {
            Page(key) if !key.is_empty() => commands.suggest(id, &[&format!("ms-settings:{key}")]),
            Applet(key) if key.starts_with("Microsoft.") => {
                commands.suggest(id, &[key, &format!("control /name {key}"), &format!("control.exe /name {key}")]);
            }
            _ => {}
        }
        if let Tool(file) = entry.action {
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            for alias in [file, stem] {
                if !entry.names.iter().any(|name| name.eq_ignore_ascii_case(alias)) {
                    commands.suggest(id, &[alias]);
                }
            }
        }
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
    deed(id_for_action(action)?)
}

pub(crate) fn id_for_action(action: Action) -> Option<CommandId> {
    ENTRIES.iter().position(|entry| entry.action == action).map(|index| FIRST + index as CommandId)
}

pub(crate) fn settings_name(page: &str) -> Option<&'static str> {
    if page.is_empty() {
        return Some(crate::words::either("Windows 설정", "Windows Settings"));
    }
    let entry = ENTRIES.iter().find(|entry| matches!(entry.action, Page(name) if name.eq_ignore_ascii_case(page)))?;
    Some(crate::words::either(entry.names[0], entry.names[1]))
}
