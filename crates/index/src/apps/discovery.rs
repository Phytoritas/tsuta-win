//! Sources besides AppsFolder. Only named locations, never a recursive search
//! of a drive, Program Files, AppData or a PATH entry.

use super::{Desk, Reach, known_folder, registered};
use crate::disk;
use std::{
    collections::HashSet,
    fs::{self, Metadata},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    time::SystemTime,
};
use windows::{
    Win32::{
        Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW},
        System::WindowsProgramming::DRIVE_FIXED,
        UI::Shell::*,
    },
    core::HSTRING,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Menu,
    Desktop,
    Programs,
    Packages,
}

impl Place {
    pub(super) fn reach(self) -> Reach {
        match self {
            Self::Menu => Reach::Below,
            Self::Programs => Reach::Programs,
            Self::Desktop => Reach::Here,
            Self::Packages => Reach::Folders,
        }
    }

    /// The desktop and Programs folders also hold files unrelated to apps.
    pub(super) fn notices(self, relative: &[u16]) -> bool {
        match self {
            Self::Menu | Self::Packages => true,
            Self::Desktop | Self::Programs => {
                let relative = relative.strip_prefix(&[92]).unwrap_or(relative);
                if self == Self::Programs {
                    // An installer can move a whole directory here. Only
                    // direct children and their launchers are indexed.
                    match relative.iter().filter(|&&unit| unit == 92).count() {
                        0 => return true,
                        1 => {}
                        _ => return false,
                    }
                }
                let path = disk::path_buf(relative);
                executable(&path) || shortcut(&path)
            }
        }
    }
}

pub(super) fn places() -> Vec<(PathBuf, Place)> {
    let mut places: Vec<(PathBuf, Place)> = Vec::new();
    let mut add = |path: PathBuf, place| {
        if local(&path).is_some_and(|info| info.is_dir())
            && !places.iter().any(|(known, source)| {
                known == &path
                    || place == Place::Menu && *source == Place::Menu && path.starts_with(known)
            })
        {
            places.push((path, place));
        }
    };
    // A redirected Programs folder need not live under its Start menu.
    for id in [
        &FOLDERID_StartMenu,
        &FOLDERID_CommonStartMenu,
        &FOLDERID_Programs,
        &FOLDERID_CommonPrograms,
    ] {
        if let Some(menu) = known_folder(id) {
            add(menu, Place::Menu);
        }
    }
    for id in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop] {
        if let Some(desktop) = known_folder(id) {
            add(desktop, Place::Desktop);
        }
    }
    if let Some(folder) = known_folder(&FOLDERID_LocalAppData) {
        add(folder.join("Packages"), Place::Packages);
        add(folder.join("Programs"), Place::Programs);
    }
    if let Some(folder) = known_folder(&FOLDERID_UserProgramFiles) {
        add(folder, Place::Programs);
    }
    if let Some(home) = known_folder(&FOLDERID_Profile) {
        for name in ["Apps", "Applications", "Programs", "PortableApps"] {
            add(home.join(name), Place::Programs);
        }
    }
    if let Some(windows) = known_folder(&FOLDERID_Windows) {
        add(windows.with_file_name("PortableApps"), Place::Programs);
    }
    places
}

fn available(info: &Metadata) -> bool {
    let flags = info.file_attributes();
    flags & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 && !disk::away(flags, 0)
}

/// An absolute name on a fixed drive. Don't open a remote file or fetch a
/// placeholder just because an application registered its path.
pub(super) fn local(path: &Path) -> Option<Metadata> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return None;
    };
    if parts.next() != Some(Component::RootDir) {
        return None;
    }
    let drive = HSTRING::from(format!("{}:\\", char::from(letter)));
    if unsafe { GetDriveTypeW(&drive) } != DRIVE_FIXED {
        return None;
    }
    let info = fs::symlink_metadata(path).ok()?;
    available(&info).then_some(info)
}

pub(super) fn executable(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
}

pub(super) fn shortcut(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Origin {
    Menu,
    Tool(&'static str, &'static str),
    Desktop,
    Registered(String),
    Portable,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Entry {
    pub source: Origin,
    pub path: PathBuf,
    pub(super) changed: Option<SystemTime>,
}

impl Entry {
    fn new(source: Origin, path: PathBuf, info: &Metadata) -> Self {
        Self {
            source,
            path,
            changed: info.modified().ok(),
        }
    }
}

/// Sort before hashing so that enumeration order or a shared registry view
/// cannot cause a rebuild. Reuse this same list when gathering the names.
pub(super) fn snapshot(places: &[(PathBuf, Place)], desk: &Desk) -> Option<Vec<Entry>> {
    let mut found = Vec::new();
    for (path, place) in places {
        let depth = match place {
            Place::Packages => continue,
            Place::Desktop => 0,
            Place::Programs => 1,
            Place::Menu => 9,
        };
        walk(path, *place, depth, &mut found, desk)?;
    }
    let mut add = |source, path: PathBuf| {
        if let Some(info) = local(&path).filter(Metadata::is_file) {
            found.push(Entry::new(source, path, &info));
        }
    };
    if let Some(system) = known_folder(&FOLDERID_System) {
        for &(name, ko, en) in TOOLS {
            add(Origin::Tool(ko, en), system.join(name));
        }
    }
    if let Some(windows) = known_folder(&FOLDERID_Windows) {
        add(
            Origin::Tool("레지스트리 편집기", "Registry Editor"),
            windows.join("regedit.exe"),
        );
    }
    let mut unique = HashSet::new();
    registered::each(|path, alias| {
        if !desk.closed() && unique.insert((path.clone(), alias.clone())) {
            add(Origin::Registered(alias), path);
        }
    });
    found.sort_unstable();
    found.dedup();
    desk.can_scan().then_some(found)
}

fn walk(
    folder: &Path,
    place: Place,
    depth: usize,
    out: &mut Vec<Entry>,
    desk: &Desk,
) -> Option<()> {
    if !desk.can_scan() {
        return None;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return Some(());
    };
    for item in entries.flatten() {
        let Ok(info) = item.metadata() else { continue };
        if !available(&info) || info.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0 {
            continue;
        }
        if info.is_dir() && depth > 0 {
            walk(&item.path(), place, depth - 1, out, desk)?;
        } else if info.is_file() {
            let path = item.path();
            let source = if shortcut(&path) {
                if place == Place::Menu {
                    Origin::Menu
                } else {
                    Origin::Desktop
                }
            } else if executable(&path) && !support_file(&path) {
                Origin::Portable
            } else {
                continue;
            };
            out.push(Entry::new(source, path, &info));
        }
    }
    Some(())
}

/// Loose program folders also contain installers and background helpers.
pub(super) fn support_file(path: &Path) -> bool {
    let Some(name) = path.file_stem() else {
        return true;
    };
    let name = name.to_string_lossy().to_ascii_lowercase();
    [
        "unins",
        "setup",
        "crashpad",
        "crashreporter",
        "squirrel",
        "vc_redist",
    ]
    .iter()
    .any(|s| name.starts_with(s))
        || [
            "helper",
            "updater",
            "uninstaller",
            "installer",
            "service",
            "crashhandler",
            "reportcrash",
            "setup",
        ]
        .iter()
        .any(|s| name.ends_with(s))
        || matches!(
            name.as_str(),
            "update" | "install" | "repair" | "maintenancetool" | "msiexec" | "rundll32"
        )
}

pub(super) fn gui(path: &Path) -> bool {
    // SHGFI_EXETYPE distinguishes Windows GUI executables from console helpers
    // without loading the program. Only use it on this background source.
    let kind = unsafe {
        SHGetFileInfoW(
            &HSTRING::from(path),
            Default::default(),
            None,
            0,
            SHGFI_EXETYPE,
        )
    };
    kind as u16 == u16::from_le_bytes(*b"PE") && kind >> 16 != 0
}

/// Start omits many interactive Windows utilities. Probe only these names,
/// never every process host or service in the Windows directory.
const TOOLS: &[(&str, &str, &str)] = &[
    (
        "UserAccountControlSettings.exe",
        "사용자 계정 컨트롤 설정",
        "User Account Control settings",
    ),
    ("Taskmgr.exe", "작업 관리자", "Task Manager"),
    ("charmap.exe", "문자표", "Character Map"),
    ("cleanmgr.exe", "디스크 정리", "Disk Cleanup"),
    ("cmd.exe", "명령 프롬프트", "Command Prompt"),
    ("colorcpl.exe", "색 관리", "Color Management"),
    (
        "credwiz.exe",
        "자격 증명 백업 및 복원",
        "Backup and Restore Credentials",
    ),
    (
        "cttune.exe",
        "ClearType 텍스트 튜너",
        "ClearType Text Tuner",
    ),
    (
        "dccw.exe",
        "디스플레이 색 보정",
        "Display Color Calibration",
    ),
    (
        "dfrgui.exe",
        "드라이브 조각 모음 및 최적화",
        "Defragment and Optimize Drives",
    ),
    ("dxdiag.exe", "DirectX 진단 도구", "DirectX Diagnostic Tool"),
    (
        "eudcedit.exe",
        "사용자 정의 문자 편집기",
        "Private Character Editor",
    ),
    (
        "fsquirt.exe",
        "Bluetooth 파일 전송",
        "Bluetooth File Transfer",
    ),
    ("iscsicpl.exe", "iSCSI 초기자", "iSCSI Initiator"),
    ("Magnify.exe", "돋보기", "Magnifier"),
    (
        "mdsched.exe",
        "Windows 메모리 진단",
        "Windows Memory Diagnostic",
    ),
    (
        "mmc.exe",
        "Microsoft 관리 콘솔",
        "Microsoft Management Console",
    ),
    ("msconfig.exe", "시스템 구성", "System Configuration"),
    ("msinfo32.exe", "시스템 정보", "System Information"),
    (
        "mstsc.exe",
        "원격 데스크톱 연결",
        "Remote Desktop Connection",
    ),
    ("Narrator.exe", "내레이터", "Narrator"),
    ("netplwiz.exe", "사용자 계정", "User Accounts"),
    (
        "odbcad32.exe",
        "ODBC 데이터 원본 관리자",
        "ODBC Data Source Administrator",
    ),
    (
        "OptionalFeatures.exe",
        "Windows 기능 켜기 끄기",
        "Turn Windows features on or off",
    ),
    ("osk.exe", "화상 키보드", "On-Screen Keyboard"),
    ("perfmon.exe", "성능 모니터", "Performance Monitor"),
    ("RecoveryDrive.exe", "복구 드라이브", "Recovery Drive"),
    ("resmon.exe", "리소스 모니터", "Resource Monitor"),
    ("rstrui.exe", "시스템 복원", "System Restore"),
    ("shrpubw.exe", "공유 폴더 만들기", "Create a Shared Folder"),
    ("SndVol.exe", "볼륨 믹서", "Volume Mixer"),
    (
        "SystemPropertiesAdvanced.exe",
        "고급 시스템 설정",
        "Advanced System Settings",
    ),
    (
        "SystemPropertiesComputerName.exe",
        "컴퓨터 이름",
        "Computer Name",
    ),
    (
        "SystemPropertiesHardware.exe",
        "하드웨어 속성",
        "Hardware Properties",
    ),
    (
        "SystemPropertiesPerformance.exe",
        "성능 옵션",
        "Performance Options",
    ),
    ("SystemPropertiesRemote.exe", "원격 설정", "Remote Settings"),
    (
        "SystemPropertiesProtection.exe",
        "시스템 보호",
        "System Protection",
    ),
    (
        "verifier.exe",
        "드라이버 확인 프로그램 관리자",
        "Driver Verifier Manager",
    ),
    ("winver.exe", "Windows 정보", "About Windows"),
    ("certmgr.msc", "인증서 관리자", "Certificate Manager"),
    (
        "certlm.msc",
        "로컬 컴퓨터 인증서",
        "Local Computer Certificates",
    ),
    ("compmgmt.msc", "컴퓨터 관리", "Computer Management"),
    ("devmgmt.msc", "장치 관리자", "Device Manager"),
    ("diskmgmt.msc", "디스크 관리", "Disk Management"),
    ("eventvwr.msc", "이벤트 뷰어", "Event Viewer"),
    ("fsmgmt.msc", "공유 폴더", "Shared Folders"),
    (
        "gpedit.msc",
        "로컬 그룹 정책 편집기",
        "Local Group Policy Editor",
    ),
    (
        "lusrmgr.msc",
        "로컬 사용자 및 그룹",
        "Local Users and Groups",
    ),
    ("secpol.msc", "로컬 보안 정책", "Local Security Policy"),
    ("services.msc", "서비스", "Services"),
    ("taskschd.msc", "작업 스케줄러", "Task Scheduler"),
    (
        "wf.msc",
        "고급 보안이 포함된 Windows Defender 방화벽",
        "Windows Defender Firewall with Advanced Security",
    ),
];

#[test]
fn loose_folders_exclude_maintenance_binaries_but_not_apps() {
    for name in [
        "setup.exe",
        "Unins000.exe",
        "fooUpdater.exe",
        "Crashpad_Handler.exe",
        "Editor Helper.exe",
    ] {
        assert!(support_file(Path::new(name)));
    }
    for name in ["Editor.exe", "GreenhousePortable.exe", "setup notes.lnk"] {
        let path = Path::new(name);
        assert!(shortcut(path) || !support_file(path));
    }
}
