//! The programs of the Start menu, registered applications and portable apps.

mod catalog;
mod discovery;
mod registered;

use crate::{
    folders::known_folder,
    index::Wide,
    keys,
    source::{App, Delivery, Desk, Root, Source},
    watch::{FIRST_KEY, Port, Reach, Wake, Watch},
};
use catalog::Found;
use discovery::{Entry, Place};
use std::{
    ffi::OsString,
    hash::{Hash, Hasher},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Globalization::GetUserDefaultUILanguage,
        Storage::EnhancedStorage::{
            PKEY_AppUserModel_ID, PKEY_Link_Arguments, PKEY_Link_TargetParsingPath,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
            StructuredStorage::PropVariantToStringAlloc,
        },
        UI::Shell::{PropertiesSystem::IPropertyStore, *},
    },
    core::{HSTRING, Interface, PWSTR},
};

const APPS: &str = "shell:AppsFolder";
/// An installer is given time to finish.
const SETTLE: Duration = Duration::from_secs(3);
/// A packaged app can join the Start menu a little later than its folder appears.
const LATER: Duration = Duration::from_secs(60);

pub struct Apps;

impl Source for Apps {
    fn run(self: Box<Self>, desk: Desk) {
        crate::scan::background();
        let Ok(port) = Port::new() else { return };
        let bell = port.clone();
        desk.on_ring(move || bell.ring());
        let root = Root {
            path: PathBuf::from(APPS),
            names: Vec::new(),
            distance: 0,
        };
        if !desk.deliver(Delivery::Roots(vec![root])) {
            return;
        }
        let places = discovery::places();
        let mut watches = Vec::new();
        for (index, (path, place)) in places.iter().enumerate() {
            let path: Wide = path.as_os_str().encode_wide().collect();
            watches.push(Watch::new(&port, FIRST_KEY + index, &path, place.reach()).ok());
        }
        let mut _registrations = registered::Changes::listen(&port);
        let mut known = desk.bookmark().map(<[u8]>::to_vec);
        let mut due = Some(if desk.is_fresh() && known.is_none() {
            Instant::now()
        } else {
            Instant::now() + SETTLE
        });
        let mut again = false;
        if known.is_some() {
            // The saved entries answer immediately. Defer even the fingerprint
            // until the startup burst settles, then read details only on change.
            complete(&desk);
        }
        while !desk.closed() {
            // Unrelated writes on the desktop must not keep restarting the
            // timer, or a newly installed app might never appear.
            let wait = due.map(|at| at.saturating_duration_since(Instant::now()));
            let wake = if wait == Some(Duration::ZERO) {
                Wake::Nothing
            } else {
                port.wait(wait)
            };
            match wake {
                Wake::Folder(key, bytes, fine) => {
                    let index = key - FIRST_KEY;
                    let watch = &mut watches[index];
                    if let Some(open) = watch {
                        let changes = open.take(bytes);
                        if !fine || open.listen().is_err() {
                            *watch = None;
                        } else if changes.is_some_and(|changes| {
                            !changes
                                .iter()
                                .any(|c| places[index].1.notices(&c.path[open.path.len()..]))
                        }) {
                            continue;
                        }
                    }
                    due = Some(Instant::now() + SETTLE);
                    again = true;
                }
                Wake::Done => {
                    _registrations = registered::Changes::listen(&port);
                    due = Some(Instant::now() + SETTLE);
                    again = true;
                }
                Wake::Bell => due = Some(Instant::now() + SETTLE),
                Wake::Nothing if due.is_some() => {
                    due = again.then(|| Instant::now() + LATER);
                    again = false;
                    // Taken first, so that a change during the scan stays pending.
                    let Some(entries) = discovery::snapshot(&places, &desk) else {
                        return;
                    };
                    let print = fingerprint(&places, &entries);
                    if known.as_ref() != Some(&print)
                        && let Some((apps, whole)) = read(&desk, entries)
                    {
                        if whole || known.is_none() {
                            desk.deliver(Delivery::Apps(PathBuf::from(APPS), apps));
                        }
                        if whole {
                            desk.deliver(Delivery::Bookmark(print.clone()));
                            known = Some(print);
                        }
                    }
                    if desk.closed() {
                        return;
                    }
                    complete(&desk);
                }
                _ => {}
            }
        }
    }
}

/// Tells that there is nothing left to read.
fn complete(desk: &Desk) {
    desk.deliver(Delivery::Begin(Vec::new()));
    desk.deliver(Delivery::End);
}

/// Raised when names or nicknames are made in another way.
const MAKING: u32 = 3;

fn fingerprint(places: &[(PathBuf, Place)], entries: &[Entry]) -> Vec<u8> {
    let mut packages: Vec<OsString> = places
        .iter()
        .filter(|(_, place)| *place == Place::Packages)
        .filter_map(|(path, _)| std::fs::read_dir(path).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    packages.sort();
    let language = unsafe { GetUserDefaultUILanguage() };
    let mut hasher = std::hash::DefaultHasher::new();
    (MAKING, entries, packages, language, identifiers()).hash(&mut hasher);
    hasher.finish().to_le_bytes().to_vec()
}

/// What the folder of apps holds, without the slow questions about each app.
fn identifiers() -> Vec<OsString> {
    let Ok(()) = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok() else {
        return Vec::new();
    };
    let _apartment = Apartment;
    let mut all = Vec::new();
    let add = |item: &IShellItem| {
        if let Ok(id) = unsafe { item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING) } {
            all.push(taken(id));
        }
        true
    };
    // An error leaves the list short, and then a later look finds a difference.
    let _ = each_app(add);
    all.sort();
    all
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn read(desk: &Desk, entries: Vec<Entry>) -> Option<(Vec<App>, bool)> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .ok()?;
    let _apartment = Apartment;
    let mut apps = Found::default();
    let complete = shell_apps(&mut apps, desk).is_ok();
    let korean = trellis_words::Language::windows() == trellis_words::Language::Korean;
    for entry in entries {
        if !desk.can_scan() {
            return None;
        }
        apps.include(entry, korean);
    }
    (complete || !apps.list.is_empty()).then_some((apps.list, complete))
}

fn is_uninstaller(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    name == "readme"
        || name == "uninst"
        || name.starts_with("unins0")
        || name.starts_with("uninst.")
        || ["uninstall", "uninstaller", "제거"]
            .iter()
            .any(|word| name.starts_with(word) || name.ends_with(word))
}

fn taken(text: PWSTR) -> OsString {
    if text.as_ptr().is_null() {
        return OsString::new();
    }
    unsafe {
        let copy = OsString::from_wide(text.as_wide());
        CoTaskMemFree(Some(text.as_ptr().cast()));
        copy
    }
}

/// Shows every item of the folder of apps until the look says no. An error means that some may be missing.
fn each_app(mut look: impl FnMut(&IShellItem) -> bool) -> windows::core::Result<()> {
    unsafe {
        let folder: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DONT_VERIFY, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            // The end of the list is a success that brings nothing.
            items.Next(&mut next, None)?;
            let [Some(item)] = next else { return Ok(()) };
            if !look(&item) {
                return Err(windows::core::Error::empty());
            }
        }
    }
}

fn shell_apps(apps: &mut Found, desk: &Desk) -> windows::core::Result<()> {
    each_app(|item| {
        let part = |kind| unsafe { item.GetDisplayName(kind) }.ok().map(taken);
        if let (Some(name), Some(id)) =
            (part(SIGDN_NORMALDISPLAY), part(SIGDN_PARENTRELATIVEPARSING))
        {
            let mut opens = OsString::from(APPS);
            opens.push("\\");
            opens.push(&id);
            let details = item.cast::<IShellItem2>().ok();
            let get = |key| details.as_ref().and_then(|i| property(i, key));
            let target = get(&PKEY_Link_TargetParsingPath).map(PathBuf::from);
            let args = get(&PKEY_Link_Arguments).unwrap_or_default();
            if let Some(index) = apps.add(
                name.to_string_lossy().into_owned(),
                opens,
                target.as_deref(),
                args,
                Some(&id),
            ) && let Some(item) = details.as_ref()
            {
                catalog::metadata(&mut apps.list[index], item);
            }
        }
        desk.can_scan()
    })
}

fn property(item: &IShellItem2, key: &PROPERTYKEY) -> Option<OsString> {
    let value = taken(unsafe { item.GetString(key) }.ok()?);
    (!value.is_empty()).then_some(value)
}

/// The name Explorer shows, which can differ from the file name in other languages.
fn shown_name(link: &Path) -> Option<String> {
    let mut info = SHFILEINFOW::default();
    let done = unsafe {
        SHGetFileInfoW(
            &HSTRING::from(link),
            Default::default(),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_DISPLAYNAME,
        )
    };
    let length = info
        .szDisplayName
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(0);
    if done == 0 || length == 0 {
        return Some(link.file_stem()?.to_string_lossy().into_owned());
    }
    Some(String::from_utf16_lossy(&info.szDisplayName[..length]))
}

struct Linked {
    path: Option<PathBuf>,
    arguments: OsString,
    app_id: Option<OsString>,
}

/// Read the system shortcut class in place. Never resolve, repair, launch
/// or reconstruct its command line. Use the link itself to open the app.
fn link_target(link: &Path) -> Option<Linked> {
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = shell.cast().ok()?;
        file.Load(&HSTRING::from(link), STGM_READ).ok()?;
        let store: IPropertyStore = shell.cast().ok()?;
        let property = |key: &PROPERTYKEY| {
            let value = store.GetValue(key).ok()?;
            let text = taken(PropVariantToStringAlloc(&value).ok()?);
            (!text.is_empty()).then_some(text)
        };
        let app_id = property(&PKEY_AppUserModel_ID);
        let arguments = property(&PKEY_Link_Arguments).unwrap_or_default();
        let mut buffer = vec![0u16; 32768];
        let path = shell
            .GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()
            .and_then(|()| {
                let used = buffer.iter().position(|&unit| unit == 0)?;
                if buffer[..used].contains(&u16::from(b'%')) {
                    DoEnvironmentSubstW(&mut buffer);
                }
                let end = buffer.iter().position(|&unit| unit == 0)?;
                (end > 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..end])))
            });
        (path.is_some() || app_id.is_some()).then_some(Linked {
            path,
            app_id,
            arguments,
        })
    }
}

/// What people call well-known programs in the other language.
fn nickname(name: &str, program: Option<&str>) -> Option<&'static str> {
    const BY_PROGRAM: [(&str, &str); 44] = [
        ("winword", "워드"),
        ("excel", "엑셀"),
        ("powerpnt", "파워포인트"),
        ("outlook", "아웃룩"),
        ("onenote", "원노트"),
        ("chrome", "크롬"),
        ("msedge", "엣지"),
        ("firefox", "파이어폭스"),
        ("hwp", "한글"),
        ("code", "비주얼 스튜디오 코드"),
        ("photoshop", "포토샵"),
        ("illustrator", "일러스트레이터"),
        ("kakaotalk", "카톡"),
        ("discord", "디스코드"),
        ("slack", "슬랙"),
        ("zoom", "줌"),
        ("notion", "노션"),
        ("zotero", "조테로"),
        ("obsidian", "옵시디언"),
        ("steam", "스팀"),
        ("telegram", "텔레그램"),
        ("blender", "블렌더"),
        ("explorer", "탐색기"),
        ("acrobat", "아크로뱃"),
        ("claude", "클로드"),
        ("chatgpt", "챗지피티"),
        ("gemini", "제미나이"),
        ("cursor", "커서"),
        ("figma", "피그마"),
        ("spotify", "스포티파이"),
        ("docker desktop", "도커"),
        ("unity hub", "유니티"),
        ("epicgameslauncher", "에픽게임즈"),
        ("riotclientservices", "라이엇"),
        ("afterfx", "애프터이펙트"),
        ("premiere pro", "프리미어"),
        ("sketchup", "스케치업"),
        ("rstudio", "알스튜디오"),
        ("matlab", "매트랩"),
        ("obs64", "오비에스"),
        ("vlc", "브이엘씨"),
        ("anydesk", "애니데스크"),
        ("whale", "웨일"),
        ("powershell", "파워셸 파워쉘"),
    ];
    const BY_NAME: [(&str, &str); 37] = [
        ("word", "워드"),
        ("excel", "엑셀"),
        ("powerpoint", "파워포인트"),
        ("outlook", "아웃룩"),
        ("slack", "슬랙"),
        ("계산기", "calculator"),
        ("calculator", "계산기"),
        ("메모장", "notepad"),
        ("notepad", "메모장"),
        ("그림판", "paint"),
        ("paint", "그림판"),
        ("설정", "settings"),
        ("settings", "설정"),
        ("터미널", "terminal"),
        ("terminal", "터미널"),
        ("사진", "photos"),
        ("photos", "사진"),
        ("캡처 도구", "snipping tool"),
        ("snipping tool", "캡처 도구"),
        ("작업 관리자", "task manager"),
        ("task manager", "작업 관리자"),
        ("claude", "클로드"),
        ("chatgpt", "챗지피티"),
        ("gemini", "제미나이"),
        ("명령 프롬프트", "command prompt"),
        ("제어판", "control panel"),
        ("파일 탐색기", "file explorer"),
        ("카메라", "camera"),
        ("camera", "카메라"),
        ("시계", "clock 알람"),
        ("날씨", "weather"),
        ("녹음기", "sound recorder"),
        ("스티커 메모", "sticky notes"),
        ("미디어 플레이어", "media player"),
        ("원격 데스크톱 연결", "remote desktop"),
        ("epic games launcher", "에픽게임즈"),
        ("docker desktop", "도커"),
    ];
    let find = |list: &[(&str, &'static str)], text: &str| {
        list.iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(text))
            .map(|&(_, other)| other)
    };
    program
        .and_then(|program| find(&BY_PROGRAM, program))
        .or_else(|| find(&BY_NAME, name))
}

#[cfg(test)]
mod tests;
