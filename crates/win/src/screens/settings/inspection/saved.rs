//! Read-only settings. These are saved preferences, not claims about
//! effective policy, current permissions or service availability.
use super::{Page, text};
use windows::{
    Win32::{
        System::{
            Com::CoTaskMemFree,
            Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW},
        },
        UI::{
            Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
            Shell::*,
            WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW},
        },
    },
    core::{GUID, HSTRING, PWSTR},
};

type Rows = Vec<(String, String)>;

#[derive(Clone, Copy)]
pub(super) enum Saved {
    Associations(bool),
    Folders,
    ActiveHours,
    Contrast,
    Values(&'static [Setting]),
}

#[derive(Clone, Copy)]
pub(super) struct Setting {
    machine: bool,
    path: &'static str,
    key: &'static str,
    labels: (&'static str, &'static str),
    on: u32,
    off: u32,
}

const fn account(path: &'static str, key: &'static str, ko: &'static str, en: &'static str) -> Setting {
    Setting { machine: false, path, key, labels: (ko, en), on: 1, off: 0 }
}

const fn machine(path: &'static str, key: &'static str, ko: &'static str, en: &'static str) -> Setting {
    Setting { machine: true, ..account(path, key, ko, en) }
}

const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const UPDATE: &str = r"SOFTWARE\Microsoft\WindowsUpdate\UX\Settings";
const THEME: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const GAME: &str = r"Software\Microsoft\GameBar";
const SEARCH: &str = r"Software\Microsoft\Windows\CurrentVersion\SearchSettings";
const AUTOPLAY: &[Setting] = &[Setting {
    on: 0,
    off: 1,
    ..account(r"Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers", "DisableAutoplay", "자동 실행", "AutoPlay")
}];

impl Saved {
    pub(super) fn for_page(page: Page) -> Option<Self> {
        use Page::*;
        Some(match page {
            Detail("defaultapps") => Self::Associations(false),
            Detail("appsforwebsites") => Self::Associations(true),
            Detail("savelocations") => Self::Folders,
            Detail("windowsupdate-activehours" | "windowsupdate-restartoptions") => Self::ActiveHours,
            Detail("easeofaccess-highcontrast") => Self::Contrast,
            Detail("search-permissions") => Self::Values(
                const {
                    &[
                        account(SEARCH, "IsDeviceSearchHistoryEnabled", "이 장치의 검색 기록", "Search history on this device"),
                        account(
                            SEARCH,
                            "IsMSACloudSearchEnabled",
                            "Microsoft 계정 클라우드 검색",
                            "Microsoft account cloud search",
                        ),
                        account(
                            SEARCH,
                            "IsAADCloudSearchEnabled",
                            "회사 또는 학교 계정 클라우드 검색",
                            "Work or school cloud search",
                        ),
                    ]
                },
            ),
            Detail("autoplay") | Panel("Microsoft.AutoPlay") => Self::Values(AUTOPLAY),
            Detail("network-proxy") | Panel("Microsoft.InternetOptions") => Self::Values(
                const {
                    &[account(
                        r"Software\Microsoft\Windows\CurrentVersion\Internet Settings",
                        "ProxyEnable",
                        "수동 프록시",
                        "Manual proxy",
                    )]
                },
            ),
            Panel("Microsoft.FolderOptions") => Self::Values(
                const {
                    &[
                        Setting { off: 2, ..account(EXPLORER, "Hidden", "숨김 항목 표시", "Show hidden items") },
                        Setting {
                            on: 0,
                            off: 1,
                            ..account(EXPLORER, "HideFileExt", "알려진 파일 확장명 표시", "Show known file extensions")
                        },
                        account(EXPLORER, "ShowStatusBar", "상태 표시줄", "Status bar"),
                    ]
                },
            ),
            Detail("personalization-colors" | "themes") => Self::Values(
                const {
                    &[
                        account(THEME, "AppsUseLightTheme", "앱 밝은 모드", "Light app mode"),
                        account(THEME, "SystemUsesLightTheme", "시스템 밝은 모드", "Light system mode"),
                        account(THEME, "EnableTransparency", "투명 효과", "Transparency effects"),
                    ]
                },
            ),
            Detail("personalization-start" | "personalization-start-places") => Self::Values(
                const {
                    &[
                        account(EXPLORER, "Start_TrackDocs", "최근에 연 항목 표시", "Show recently opened items"),
                        account(EXPLORER, "Start_TrackProgs", "앱 실행 기록", "Track app launches"),
                    ]
                },
            ),
            Detail("developers") => Self::Values(
                const {
                    &[machine(
                        r"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock",
                        "AllowDevelopmentWithoutDevLicense",
                        "개발자 모드",
                        "Developer mode",
                    )]
                },
            ),
            Detail("signinoptions-dynamiclock") => Self::Values(
                const {
                    &[account(
                        r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon",
                        "EnableGoodbye",
                        "동적 잠금",
                        "Dynamic lock",
                    )]
                },
            ),
            Detail("clipboard") => Self::Values(
                const {
                    &[account(
                        r"Software\Microsoft\Clipboard",
                        "EnableClipboardHistory",
                        "Windows 클립보드 기록",
                        "Windows clipboard history",
                    )]
                },
            ),
            Detail("gaming-gamemode") => {
                Self::Values(const { &[account(GAME, "AutoGameModeEnabled", "게임 모드", "Game Mode")] })
            }
            Detail("gaming-gamebar") => Self::Values(
                const {
                    &[account(GAME, "UseNexusForGameBarEnabled", "컨트롤러로 Game Bar 열기", "Open Game Bar with a controller")]
                },
            ),
            Detail("gaming-gamedvr") => Self::Values(
                const {
                    &[account(
                        r"Software\Microsoft\Windows\CurrentVersion\GameDVR",
                        "AppCaptureEnabled",
                        "게임 캡처",
                        "Game capture",
                    )]
                },
            ),
            Detail("easeofaccess-colorfilter") => {
                Self::Values(const { &[account(r"Software\Microsoft\ColorFiltering", "Active", "색 필터", "Color filters")] })
            }
            Detail("easeofaccess-audio" | "easeofaccess-hearingaids") => Self::Values(
                const {
                    &[account(r"Software\Microsoft\Multimedia\Audio", "AccessibilityMonoMixState", "모노 오디오", "Mono audio")]
                },
            ),
            Detail("privacy-speech" | "speech") => Self::Values(
                const {
                    &[account(
                        r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy",
                        "HasAccepted",
                        "온라인 음성 인식 동의",
                        "Online speech recognition consent",
                    )]
                },
            ),
            Detail("privacy-general") => Self::Values(
                const {
                    &[
                        account(
                            r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo",
                            "Enabled",
                            "광고 ID",
                            "Advertising ID",
                        ),
                        account(EXPLORER, "Start_TrackProgs", "앱 실행 기록", "Track app launches"),
                    ]
                },
            ),
            Detail("privacy-speechtyping") => Self::Values(
                const {
                    &[
                        account(
                            r"Software\Microsoft\InputPersonalization",
                            "RestrictImplicitTextCollection",
                            "텍스트 수집 제한",
                            "Restrict text collection",
                        ),
                        account(
                            r"Software\Microsoft\InputPersonalization",
                            "RestrictImplicitInkCollection",
                            "필기 수집 제한",
                            "Restrict handwriting collection",
                        ),
                    ]
                },
            ),
            Detail("devicestyping-hwkbtextsuggestions") => Self::Values(
                const {
                    &[account(
                        r"Software\Microsoft\Input\Settings",
                        "EnableHwkbTextPrediction",
                        "하드웨어 키보드 텍스트 제안",
                        "Hardware keyboard suggestions",
                    )]
                },
            ),
            Detail("storagepolicies") => Self::Values(
                const {
                    &[account(
                        r"Software\Microsoft\Windows\CurrentVersion\StorageSense\Parameters\StoragePolicy",
                        "01",
                        "저장소 센스",
                        "Storage Sense",
                    )]
                },
            ),
            _ => return None,
        })
    }

    pub(super) fn read(self, ko: bool) -> Rows {
        let mut rows = Vec::new();
        let word = |a, b| if ko { a } else { b };
        let state = |value| match value {
            Some(true) => word("켜짐", "On"),
            Some(false) => word("꺼짐", "Off"),
            None => word("확인할 수 없음", "Unavailable"),
        };
        match self {
            Self::Values(settings) => {
                for setting in settings {
                    let root = if setting.machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
                    let saved = setting.decode(number(root, setting.path, setting.key));
                    let (a, b) = setting.labels;
                    let note = if saved.is_none() {
                        state(None).into()
                    } else if ko {
                        format!("저장된 설정 · {}", state(saved))
                    } else {
                        format!("Saved setting · {}", state(saved))
                    };
                    rows.push((word(a, b).into(), note));
                }
            }
            Self::ActiveHours => {
                let hour = |key| number(HKEY_LOCAL_MACHINE, UPDATE, key).filter(|h| *h < 24);
                if let (Some(start), Some(end)) = (hour("ActiveHoursStart"), hour("ActiveHoursEnd")) {
                    rows.push((word("저장된 사용 시간", "Saved active hours").into(), format!("{start:02}:00 – {end:02}:00")));
                }
            }
            Self::Associations(web) => {
                for key in ["http", "https", ".htm", ".html", "mailto", ".pdf", ".txt", ".jpg", ".png", ".mp3", ".mp4"]
                    .into_iter()
                    .take(if web { 4 } else { 11 })
                {
                    if let Some(app) = association(key) {
                        rows.push((key.to_owned(), app));
                    }
                }
            }
            Self::Folders => {
                for &(id, a, b) in FOLDERS {
                    if let Some(path) = folder(&id) {
                        rows.push((word(a, b).into(), path));
                    }
                }
            }
            Self::Contrast => {
                let mut data = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
                let on = unsafe {
                    SystemParametersInfoW(SPI_GETHIGHCONTRAST, data.cbSize, Some((&raw mut data).cast()), Default::default())
                }
                .ok()
                .map(|()| data.dwFlags.contains(HCF_HIGHCONTRASTON));
                rows.push((word("고대비", "High contrast").into(), state(on).into()));
            }
        }
        rows
    }
}

impl Setting {
    fn decode(self, value: Option<u32>) -> Option<bool> {
        match value? {
            n if n == self.on => Some(true),
            n if n == self.off => Some(false),
            _ => None,
        }
    }
}

fn number(root: HKEY, path: &str, key: &str) -> Option<u32> {
    let mut value = 0u32;
    let mut bytes = size_of_val(&value) as u32;
    unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(path),
            &HSTRING::from(key),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut bytes),
        )
    }
    .ok()
    .ok()?;
    (bytes == 4).then_some(value)
}

fn association(key: &str) -> Option<String> {
    let flags = if key.starts_with('.') { ASSOCF_NOTRUNCATE } else { ASSOCF_NOTRUNCATE | ASSOCF_IS_PROTOCOL };
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    let result = unsafe {
        AssocQueryStringW(flags, ASSOCSTR_FRIENDLYAPPNAME, &HSTRING::from(key), None, Some(PWSTR(buffer.as_mut_ptr())), &mut size)
    };
    (result.0 == 0).then(|| text(&buffer)).filter(|s| !s.trim().is_empty())
}

const FOLDERS: &[(GUID, &str, &str)] = &[
    (FOLDERID_Documents, "문서", "Documents"),
    (FOLDERID_Downloads, "다운로드", "Downloads"),
    (FOLDERID_Music, "음악", "Music"),
    (FOLDERID_Pictures, "사진", "Pictures"),
    (FOLDERID_Videos, "동영상", "Videos"),
];

fn folder(id: &GUID) -> Option<String> {
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let value = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        value.ok().filter(|s| !s.trim().is_empty())
    }
}

pub(super) fn library(key: &str) -> Option<String> {
    let index = match key {
        "documentsLibrary" => 0,
        "downloadsFolder" => 1,
        "musicLibrary" => 2,
        "picturesLibrary" => 3,
        "videosLibrary" => 4,
        _ => return None,
    };
    folder(&FOLDERS[index].0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_values_are_not_assumed_off_when_absent_unrecognized_or_inverted() {
        let setting = AUTOPLAY[0];
        assert_eq!(setting.decode(Some(0)), Some(true));
        assert_eq!(setting.decode(Some(1)), Some(false));
        assert_eq!(setting.decode(None), None);
        assert_eq!(setting.decode(Some(2)), None);
        assert!(Saved::for_page(Page::Home).is_none());
        assert!(Saved::for_page(Page::Detail("privacy-unknown")).is_none());
    }
}
