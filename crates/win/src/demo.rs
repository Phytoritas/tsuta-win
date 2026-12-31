//! The content of the approved pictures, for the examples and tests. Nothing here comes from this PC, and no command
//! reaches it.

mod calendars;
mod links;
mod load;
use crate::engine::{Engine, Reply};
use crate::notes::Notes;
use crate::scenery::Scene;
use crate::screens::Screen;
use crate::settings::{Settings, ThemeChoice};
use crate::state::*;
use crate::weather::{CITIES, DayFacts, Hour, Sky, Weather};
use crate::words::either;
use crate::{assets, deeds, when};
pub use calendars::calendars;
pub use links::connections;
use links::demo_link;
pub use load::programs;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use trellis_files::api::{Facts, Picture, Preview, PreviewBody, ThumbnailKey};
use tsuta_index::{Ask, Date, Delivery, Details, Event, Finder, Listing, Moment, Root, Source};
use tsuta_shell::system::input::InputState;
use tsuta_shell::system::load::LoadState;
use tsuta_shell::system::media::{Buttons, MediaWish};
use tsuta_shell::system::network::{NetworkState, Reach, Way};
use tsuta_shell::system::sound::Output;
use tsuta_shell::tidy::{Layout, Smallest, frames_with};
use tsuta_shell::workspace::desks::{Certainty, Desk, DeskWindow, Place, Stand, What as Opened};
use tsuta_shell::{Monitor, Rect as Pixels, WindowId};
use tsuta_ui::icons::Icon;

/// The day of the pictures, a Thursday.
pub const DAY: Date = Date { year: 2026, month: 12, day: 24 };
/// Folders of the pictures begin here. Nothing is ever opened below it.
pub const FOLDER: &str = r"C:\온실 일";

pub fn folder() -> &'static str {
    either(FOLDER, r"C:\Greenhouse work")
}

pub const TRELLIS: &str = "tsuta-trellis.exe";

/// The same names appear in the index, the clipboard and the little windows on a saved desk.
pub(crate) mod names {
    use crate::words::either;
    macro_rules! names {
        ($($name:ident: $ko:literal, $en:literal;)+) => {
            $(pub fn $name() -> &'static str { either($ko, $en) })+
        };
    }

    names! {
        guide: "토마토 안내서", "Tomato Guide";
        house: "온실", "Greenhouse";
        logbook: "관찰 기록", "Field notes";
        seminar: "세미나", "Seminar";
        truss: "익어 가는 화방.jpg", "ripening-truss.jpg";
        harvest: "수확한 열매.jpg", "crate.jpg";
        row: "오후의 온실.jpg", "greenhouse-row.jpg";
        leaf: "토마토 잎.jpg", "against-the-sun.jpg";
        flower: "첫 화방 개화.jpg", "first-fruit-set.jpg";
        seedlings: "어린 모종.jpg", "day-21.jpg";
        aisle: "온실 통로.jpg", "aisle.jpg";
        draft: "토마토 안내서.docx", "Tomato Guide.docx";
        records: "12월 온실 기록.xlsx", "Harvest log.xlsx";
        bills: "12월 지출.xlsx", "Expenses.xlsx";
        slides: "12월 세미나.pptx", "Pitch.pptx";
        light: "겨울 온실에 빛을 들이는 법", "Winter light in the greenhouse";
        orders: "주문 내역", "Orders";
        folder_name: "관찰 기록 폴더", "Field notes folder";
        paper: "인쇄소에 종이 두께 묻기", "Pick paper with the printer";
        figures: "3장 그림 번호 맞추기", "Check figure numbers";
        chart: "기온 그래프", "Temperature chart";
        talk: "세미나 발표", "Seminar talk";
        photos: "사진", "Photos";
        projects: "프로젝트", "Projects";
    }
}

/// The programs of the bar, in order. The key is also the name of the icon.
fn apps() -> [(&'static str, &'static str); 10] {
    [
        (TRELLIS, "Tsuta Trellis"),
        ("edge", either("Microsoft Edge", "Browser")),
        ("chrome", either("Google Chrome", "Web")),
        ("word", either("Word", "Writer")),
        ("excel", either("Excel", "Workbook")),
        ("ppt", either("PowerPoint", "Slides")),
        ("zotero", either("Zotero", "Reading")),
        ("code", either("Visual Studio Code", "Editor")),
        ("slack", either("Slack", "Chat")),
        ("powershell", either("PowerShell", "Terminal")),
    ]
}

/// Name, picture, last change with month, day, hour and minute, folder and size.
type File = (&'static str, &'static str, (u8, u8, u16, u16), &'static str, u64);
const FILE_COUNT: usize = 21;
fn files() -> [File; FILE_COUNT] {
    [
        (names::truss(), "truss", (12, 18, 14, 26), names::house(), 1_258_291),
        (names::harvest(), "harvest", (12, 19, 10, 12), names::house(), 1_677_721),
        (names::row(), "greenhouse", (12, 17, 15, 10), names::house(), 1_468_006),
        (names::leaf(), "leaf", (12, 16, 8, 55), names::house(), 1_363_148),
        (names::flower(), "flower", (12, 15, 9, 40), names::house(), 1_153_433),
        (names::seedlings(), "seedlings", (12, 14, 16, 32), names::house(), 1_003_520),
        (either("붉어진 첫 열매.jpg", "first-red.jpg"), "truss", (12, 22, 13, 15), names::house(), 1_363_148),
        (either("표지 사진.jpg", "cover.jpg"), "harvest", (12, 21, 17, 20), names::guide(), 2_516_582),
        (names::aisle(), "greenhouse", (12, 8, 11, 5), names::house(), 1_572_864),
        (either("새로 심은 모종.jpg", "cotyledons.jpg"), "seedlings", (12, 3, 14, 48), names::house(), 1_048_576),
        (either("물방울 맺힌 잎.jpg", "dew.jpg"), "leaf", (11, 27, 8, 20), names::house(), 1_258_291),
        (names::draft(), "word", (12, 23, 18, 38), names::guide(), 5_033_164),
        (either("관찰 일지.docx", "Field notes.docx"), "word", (12, 18, 17, 12), names::logbook(), 327_680),
        (either("세미나 초대장.docx", "Invitation.docx"), "word", (12, 16, 10, 30), names::seminar(), 98_304),
        (either("모종 심는 순서.docx", "Planting.docx"), "word", (12, 4, 15, 25), names::guide(), 215_040),
        (names::records(), "excel", (12, 22, 16, 12), names::logbook(), 49_152),
        (names::bills(), "excel", (12, 20, 21, 5), names::guide(), 36_864),
        (either("11월 온실 기록.xlsx", "November log.xlsx"), "excel", (11, 30, 18, 1), names::logbook(), 53_248),
        (names::slides(), "ppt", (12, 21, 11, 30), names::seminar(), 7_130_316),
        (either("토마토가 익는 차례.pptx", "Ripening.pptx"), "ppt", (12, 2, 13, 40), names::seminar(), 9_542_041),
        ("plot_day.py", "code", (12, 22, 16, 8), names::logbook(), 2_048),
    ]
}

/// Where a file of the pictures would lie.
pub fn path_of(name: &str) -> PathBuf {
    let parent = files().into_iter().find(|file| file.0 == name).map_or("", |file| file.3);
    Path::new(folder()).join(parent).join(name)
}

fn alerts(state: &mut State) {
    let now = when::seconds(state.now) as u64;
    use tsuta_shell::system::alerts::{Alert, Key};
    let mut add = |name: &str, title: &str, body: &str, age, icon| {
        let key = Key { id: state.alerts.rows.len() as u32 + 1, stamp: ((now - age) as i64 + 11_644_473_600) * 10_000_000 };
        state.alerts.symbols.insert(name.into(), icon);
        state.alerts.rows.push(Alert { key, app: name.into(), name: name.into(), title: title.into(), body: body.into() });
    };
    add(
        either("잎새 우편", "Leaf Mail"),
        either("겨울 온실 세미나", "Winter greenhouse seminar"),
        either("내일 발표 순서와 자료를 보내드려요.", "Here are the slides and the schedule for tomorrow."),
        20u64,
        Icon::LeafLine,
    );
    add(
        either("잎새 우편", "Leaf Mail"),
        either("토마토 안내서 교정본", "Tomato guide proofs"),
        either(
            "표지 사진을 바꿨어요. 인쇄 전에 한번 확인해 주세요.",
            "I changed the cover photo. Could you check it before we go to print?",
        ),
        480u64,
        Icon::LeafLine,
    );
    add(
        either("하루 달력", "Day Calendar"),
        either("온실 점검", "Greenhouse check"),
        either("오후 7시 · 실습 온실", "7 PM · Teaching greenhouse"),
        1200u64,
        Icon::Calendar,
    );
    add(
        either("구름 저장소", "Cloud Drive"),
        either("사진 12장 업로드 완료", "12 photos uploaded"),
        either("관찰 기록 폴더에 저장했어요.", "Saved to Field notes."),
        3700u64,
        Icon::CloudDrive,
    );
}

/// The state of the picture that shows this screen. The dark ones are in the evening.
pub fn state_of(screen: Option<Screen>, part: Part, dark: bool) -> State {
    let mut state = state(dark);
    if matches!(screen, Some(Screen::Connections | Screen::Alerts | Screen::Settings)) {
        connections(&mut state, "usual");
    }
    match (screen, part) {
        (Some(Screen::Takeover | Screen::Settings), _) => state.takeover = Some(tsuta_takeover::State::default()),
        (Some(Screen::Switcher), _) => switcher(&mut state, 14, 4),
        (Some(Screen::Drawer), _) => drawer(&mut state),
        (Some(Screen::Alerts), _) => alerts(&mut state),
        (Some(Screen::Load), _) => programs(&mut state, 9),
        (Some(Screen::Moments), _) => moments(&mut state),
        (Some(Screen::Resume), Part::Day) => run(&mut state, &[TRELLIS, "word", "excel", "ppt", "code"]),
        (Some(Screen::Resume), _) => {
            state.now.minute = 542;
            // Three windows are open in this picture.
            state.apps.iter_mut().filter(|app| app.key == "edge").for_each(|app| app.windows.truncate(1));
        }
        (Some(Screen::Sound), _) => {
            state.scenery.playing = true;
            state.song.iter_mut().for_each(|song| song.playing = false);
            if dark {
                state.scenery.scene = Scene::Greenhouse;
                state.weather = Some(rainy());
            } else {
                afternoon(&mut state);
            }
        }
        (Some(Screen::Sheet | Screen::Tidy | Screen::Landing), _) if dark => state.weather = Some(rainy()),
        (Some(Screen::Sheet | Screen::Tidy | Screen::Landing), _) => afternoon(&mut state),
        _ => {}
    }
    if let Some(Screen::Tidy | Screen::Landing) = screen {
        in_order(&mut state);
    }
    state
}

/// A version that is newer than this program came out in the morning. Nobody has seen the news yet.
pub fn new_version(state: &mut State) {
    let morning = Moment { minute: 540, ..state.now };
    state.updates = crate::updates::Updates::sample(when::seconds(morning) as u64);
}

/// The preview pictures and titles here are the ones used by search.
pub fn switcher(state: &mut State, programs: usize, windows: usize) {
    tidy_monitors(state, "three", (3840, 2160), 2.0);
    for (key, name) in [("studio", "Studio"), ("phyto", "Phyto"), ("termapp", "Terminal"), ("mail", "Mail")] {
        if !state.apps.iter().any(|app| app.key == key) {
            state.apps.push(App { key: key.into(), name: name.into(), ..App::default() });
        }
    }
    let photos = files();
    let mut recent = Vec::new();
    for (i, app) in state.apps.iter_mut().enumerate() {
        app.windows.clear();
        if i >= programs {
            continue;
        }
        let count = if i == 1 {
            windows
        } else if i == 4 {
            3
        } else {
            1
        };
        for j in 0..count {
            let id = WindowId((i * 100 + j + 1) as isize);
            recent.push(id);
            let title = if i == 2 {
                photos[4].0
            } else if i != 1 {
                &app.name
            } else if j == 1 {
                crate::words::switch_sample()
            } else {
                photos[j % 11].0
            };
            app.windows.push(Open {
                id,
                process: 0,
                title: title.into(),
                here: true,
                monitor: (1 + j % 3) as isize,
                active: i == 0,
                minimized: i == 1 && j % 5 == 2,
                held: false,
                attention: i == 7,
            });
        }
    }
    let mut visit = crate::screens::switcher::Visit::new(1, 1, false, recent.first().copied(), &recent, &state.apps);
    visit.start(false, false);
    state.switches.visit = Some(visit);
}

/// Additional screens in the pictures of the tidy board.
pub fn tidy_monitors(state: &mut State, which: &str, size: (u32, u32), scale: f32) {
    let (w, h) = (size.0 as i32, size.1 as i32);
    let dpi = (96.0 * scale).round() as u32;
    let screen = |handle, area: Pixels, dpi| {
        let bar = (tsuta_ui::desk::BAR_HEIGHT * dpi as f32 / 96.0).round() as i32;
        let work = Pixels { top: area.top + bar, ..area };
        Monitor { handle, name: handle.to_string(), area, work, dpi, primary: handle == 1 }
    };
    let mut monitors = vec![screen(1, Pixels::new(0, 0, w, h), dpi)];
    if which == "mixed" {
        monitors.push(screen(2, Pixels::new(-h, h - w, h, w), dpi));
        monitors.push(screen(3, Pixels::new(w, h / 4, w * 3 / 4, h * 3 / 4), 144));
    } else {
        monitors.push(screen(2, Pixels::new(w, 0, w, h), dpi));
        if which == "three" {
            monitors.push(screen(3, Pixels::new(2 * w, 0, w, h), dpi));
        }
    }
    run(state, &[TRELLIS, "word", "edge", "excel", "ppt", "code"]);
    in_order(state);
    for open in state.apps.iter_mut().flat_map(|app| &mut app.windows) {
        open.monitor = match open.id.0 {
            5 | 6 => 2,
            7 => monitors.len() as isize,
            _ => 1,
        };
    }
    state.tidying.windows.extend([WindowId(5), WindowId(6), WindowId(7)]);
    state.tidying.layouts.insert("1".into(), Layout::Middle);
    state.tidying.monitors = monitors;
}

/// The windows stand around the manuscript, and a photo stays on top of them.
fn in_order(state: &mut State) {
    (state.tidying.layout, state.tidying.main_right) = (Some(Layout::Middle), true);
    state.tidying.on_top = vec![WindowId(4)];
    for open in state.apps.iter_mut().flat_map(|app| &mut app.windows).filter(|open| open.id == WindowId(4)) {
        open.title = names::truss().to_owned();
    }
}

fn afternoon(state: &mut State) {
    state.now.minute = 864;
    state.weather = Some(sunny(9, 14));
}

/// Sample desktops for the bar and the strip. No handles or names from this PC.
pub fn virtual_desktops(state: &mut State, crowded: bool) {
    use tsuta_shell::desktops::{Desktop, Desktops};
    let names = [
        either("집필", "Writing"),
        either("온실 관찰", "Greenhouse"),
        "",
        either("다음 학기 식물생리학 수업 자료와 실습 계획", "Plant physiology lectures for next semester"),
        either("읽을 논문", "Papers"),
        either("사진 정리", "Photos"),
        "",
        either("발표", "Presentations"),
        either("여행", "Travel"),
    ];
    let count = if crowded { names.len() } else { 3 };
    let order = names[..count]
        .iter()
        .enumerate()
        .map(|(i, name)| Desktop { id: windows::core::GUID::from_u128(i as u128 + 1), name: name.to_string() })
        .collect();
    state.session.desktops = Desktops { order, current: Some(if crowded { 3 } else { 1 }) };
    state.session.sample_counts = vec![3, 5, 0, 12, 1, 3, 0, 1, 0];
}

/// The usual state, on the evening of the pictures.
pub fn state(dark: bool) -> State {
    let settings = Settings {
        theme: if dark { ThemeChoice::Dark } else { ThemeChoice::Light },
        city: Some(CITIES[0].city()),
        ..Settings::default()
    };
    let mut state = State::new(Moment { date: DAY, minute: 1104 }, settings, notes());
    state.dark = dark;
    (state.starts, state.trellis) = (Some(false), Some(TRELLIS.into()));
    state.session.sleep = true;
    state.session.hibernate = true;
    state.session.sample_bin = Some(tsuta_shell::session::Bin { items: 18, bytes: 32_512_000 });
    let app = |(place, (key, name)): (usize, (&str, &str))| App {
        key: key.to_owned(),
        name: name.to_owned(),
        pin: Some(place),
        ..App::default()
    };
    state.apps = apps().into_iter().enumerate().map(app).collect();
    run(&mut state, &[TRELLIS, "word", "edge"]);
    state.weather = Some(sunny(7, 18));
    state.song = Some(song(0));
    state.sounds = sounds();
    use tsuta_shell::system::links::{Device, Kind, Links, Network, NetworkId};
    state.links = Links {
        wifi: Some(true),
        bluetooth: Some(true),
        networks: vec![
            Network {
                id: NetworkId { ssid: b"Greenhouse".to_vec(), ..Default::default() },
                auto: true,
                name: "Greenhouse".into(),
                connected: true,
                saved: true,
                strength: 96,
                band: "5 GHz",
                secure: true,
                ..Default::default()
            },
            Network {
                id: NetworkId { ssid: b"Studio 02".to_vec(), ..Default::default() },
                name: "Studio 02".into(),
                saved: true,
                strength: 68,
                band: "2.4 GHz",
                secure: true,
                ..Default::default()
            },
            Network {
                id: NetworkId { ssid: b"Sunroom".to_vec(), ..Default::default() },
                name: "Sunroom".into(),
                strength: 60,
                secure: true,
                band: "5 GHz",
                ..Default::default()
            },
            Network {
                id: NetworkId { ssid: b"Seaside Guest".to_vec(), ..Default::default() },
                name: "Seaside Guest".into(),
                strength: 39,
                ..Default::default()
            },
        ],
        paired: vec![
            Device { id: "sora".into(), name: "Sora Mini".into(), kind: Kind::Audio, connected: true, battery: Some(82) },
            Device { id: "pebble".into(), name: "Pebble".into(), kind: Kind::Mouse, connected: true, battery: Some(65) },
            Device { id: "mori".into(), name: "Mori 75".into(), kind: Kind::Keyboard, ..Default::default() },
        ],
        ..Default::default()
    };
    state.network =
        NetworkState { reach: Reach::Internet, way: Way::Wifi, name: names::house().to_owned(), bars: Some(4), metered: false };
    state.input = Some(if crate::words::is_korean() {
        InputState { language: "ko-KR".to_owned(), hangul: Some(true) }
    } else {
        InputState { language: "en-US".to_owned(), hangul: None }
    });
    state.load = Some(LoadState {
        processor: 0.18,
        memory_used: 46,
        memory: 100,
        graphics: Some(0.09),
        graphics_present: true,
        received: 0,
        sent: 0,
    });
    (state.tray, state.hides_icons) = (tray(), true);
    state.clips = clips();
    state.desks = desks();
    state.day = Days { recording: true, date: Some(DAY), view: Arc::new(day()), days: vec![DAY.plus(-2), DAY.plus(-1), DAY] };
    state.tidying.windows = vec![WindowId(1), WindowId(2), WindowId(3)];
    state.level = Rc::new(|index| 0.03 + 0.012 * index as f32);
    state
}

/// Lets these programs have windows, and no others.
pub fn run(state: &mut State, keys: &[&str]) {
    let open =
        |id: isize, title: &str| Open { id: WindowId(id), title: title.to_owned(), here: true, monitor: 1, ..Open::default() };
    for (place, app) in state.apps.iter_mut().enumerate() {
        app.windows.clear();
        if keys.contains(&&*app.key) {
            app.windows = match &*app.key {
                "word" => vec![open(1, names::draft())],
                TRELLIS => vec![open(2, names::logbook())],
                "edge" => vec![open(3, names::row()), open(4, names::light())],
                "excel" => vec![open(5, names::records())],
                "ppt" => vec![open(6, names::slides())],
                "code" => vec![open(7, "plot_day.py")],
                _ => vec![open(20 + place as isize, &app.name)],
            };
        }
    }
}

/// Programs without a window. They have no pictures here, so signs stand for them.
fn tray() -> Vec<TrayIcon> {
    let icons =
        [Icon::Cloud, Icon::Refresh, Icon::Star, Icon::Tag, Icon::Download, Icon::Disk, Icon::Note, Icon::Clock, Icon::Keyboard];
    let names = [
        either("클라우드", "Cloud"),
        either("동기화", "Sync"),
        either("즐겨찾기", "Favorites"),
        either("이름표", "Labels"),
        either("내려받기", "Downloads"),
        either("백업", "Backup"),
        either("음악 재생기", "Music player"),
        either("집중 타이머", "Focus timer"),
        either("키보드 도우미", "Keyboard helper"),
    ];
    names
        .into_iter()
        .zip(icons)
        .enumerate()
        .map(|(index, (name, icon))| TrayIcon {
            id: name.to_owned(),
            key: Some(format!("tray-{index}")),
            promoted: index < 6,
            name: name.to_owned(),
            look: Look::Icon(icon),
            plain: true,
            calls: false,
        })
        .collect()
}

fn sunny(degrees: i32, now: u16) -> Weather {
    let hour = |hour, sky, degrees, feels| Hour { hour, sky, degrees, feels };
    let (rain, cold) = ((Sky::Rain, 6, 3), Sky::Overcast);
    let first = hour(now, Sky::Clear, degrees, degrees - 2);
    let hours = vec![
        first,
        hour(17, Sky::Cloudy, 8, 6),
        hour(20, rain.0, rain.1, rain.2),
        hour(23, Sky::Rain, 4, 1),
        hour(26, cold, 2, -1),
        hour(29, cold, 2, -1),
    ];
    let outlook = either("저녁부터 밤까지 비가 와요", "Rain this evening").to_owned();
    let day = Some(DayFacts { high: 9, low: 2, humidity: 48, wind: 7, sunrise: 463, sunset: 1040 });
    Weather { city: CITIES[0].name().to_owned(), now: first, hours, outlook, day }
}

fn rainy() -> Weather {
    let hour = |hour, sky, degrees, feels| Hour { hour, sky, degrees, feels };
    let first = hour(18, Sky::Rain, 7, 4);
    let hours = vec![
        first,
        hour(21, Sky::Rain, 5, 2),
        hour(24, Sky::Rain, 3, 0),
        hour(27, Sky::Overcast, 2, -1),
        hour(30, Sky::Overcast, 2, -1),
        hour(33, Sky::Clear, 6, 5),
    ];
    let outlook = either("자정까지 비가 오고 아침에 개요", "Rain until midnight, clear by dawn").to_owned();
    let day = Some(DayFacts { high: 8, low: 2, humidity: 91, wind: 12, sunrise: 463, sunset: 1040 });
    Weather { city: CITIES[0].name().to_owned(), now: first, hours, outlook, day }
}

fn songs() -> [(&'static str, &'static str, u64); 3] {
    [
        (either("비가 그친 뒤", "Rain at Six"), either("담쟁이 언덕", "Ivy Ink"), 236),
        (either("유리 온실의 밤", "Glass at Dusk"), either("담쟁이 언덕", "Ivy Ink"), 204),
        (either("바다로 가는 전차", "Last Tram"), either("담쟁이 언덕", "Ivy Ink"), 251),
    ]
}

fn song(index: usize) -> Song {
    let songs = songs();
    let (title, artist, length) = songs[index % songs.len()];
    Song {
        title: title.to_owned(),
        artist: artist.to_owned(),
        app: "Music".to_owned(),
        cover: None,
        playing: true,
        length: Duration::from_secs(length),
        can: Buttons { play_pause: true, next: true, previous: true, seek: true },
        place: (Duration::from_secs(if index == 0 { 102 } else { 0 }), tsuta_ui::layers::now()),
    }
}

fn sounds() -> Sounds {
    let voice = |id: &str, name: &str, look, volume| Voice {
        id: id.to_owned(),
        name: name.to_owned(),
        look,
        volume,
        muted: false,
        sounding: id == "music",
    };
    Sounds {
        output: Some("speakers".to_owned()),
        outputs: vec![Output { id: "speakers".to_owned(), name: either("스피커", "Speakers").to_owned() }],
        volume: 0.54,
        muted: false,
        voices: vec![
            voice("music", either("음악", "Music"), Look::Icon(Icon::Note), 0.62),
            voice("edge", either("Edge", "Browser"), Look::Icon(Icon::App), 0.35),
            voice("alerts", either("알림", "Notifications"), Look::Icon(Icon::Bell), 0.48),
            voice("scenery", either("배경음", "Scenery"), Look::Icon(Icon::Waves), 0.24),
        ],
    }
}

fn clips() -> Vec<Clip> {
    let clip = |id: u64, kind: Copied, title: &str, from: &str, pinned| Clip {
        id,
        title: title.to_owned(),
        from: from.to_owned(),
        pinned,
        copied: Some(Moment { date: DAY, minute: 860 - 23 * id as u16 }),
        words: match kind {
            Copied::Text => title.into(),
            Copied::Link => "https://example.com/greenhouse/winter-light".into(),
            _ => Arc::default(),
        },
        files: if matches!(kind, Copied::Files) { vec![path_of(title)] } else { Vec::new() },
        kind,
        size: None,
    };
    vec![
        clip(1, Copied::Text, either("먼저 핀 꽃이 먼저 익습니다", "Fruit near the stem ripens first"), names::draft(), true),
        clip(2, Copied::Files, names::truss(), "Tsuta Trellis", false),
        clip(3, Copied::Colour([0xD8, 0x43, 0x2B]), "#D8432B", either("화면에서 고른 색", "Picked on screen"), false),
        clip(4, Copied::Link, names::light(), either("Edge", "Browser"), false),
        clip(5, Copied::Text, either("20일 밤 최저 기온 14.2°C", "Dec 20 low · 14.2°C"), names::records(), false),
        clip(6, Copied::Files, names::row(), either("화면 캡처", "Screenshot"), false),
    ]
}

pub fn drawer(state: &mut State) {
    use crate::drawer::{Kind, Thing};
    let now = when::seconds(state.now) as u64;
    let photos = vec![names::row(), names::seedlings(), names::harvest()];
    for (kind, title, from, paths, words) in [
        (
            Kind::Picture,
            either("발표용 사진 3장", "3 photos for the talk"),
            either("온실 폴더에서", "From Greenhouse"),
            photos,
            "",
        ),
        (
            Kind::Text,
            either("그림 2. 아침 두 시간 동안 오르는 잎 온도", "Fig. 2. Leaf temperature at dawn"),
            either("참고 문헌.pdf에서 복사", "Copied from Sources.pdf"),
            vec![either("잎 온도.txt", "Leaf temperature.txt")],
            either("그림 2. 아침 두 시간 동안 오르는 잎 온도", "Fig. 2. Leaf temperature at dawn"),
        ),
        (Kind::File, names::records(), either("관찰 기록 폴더에서", "From Field notes"), vec![names::records()], ""),
        (
            Kind::Picture,
            names::chart(),
            either("오후 5:48에 잘라 냄", "Clipped at 5:48 PM"),
            vec![either("기온 그래프.png", "Temperature chart.png")],
            "",
        ),
        (
            Kind::Link,
            either("온실 토마토의 착색과 온도", "How heat affects ripening"),
            either("Edge에서 복사한 학술지 링크", "Journal link from the browser"),
            vec![either("착색과 온도.url", "Heat and color.url")],
            "https://example.org/tomato",
        ),
    ] {
        let id = state.drawer.len() as u64 + 1;
        state.drawer.push(Thing {
            id,
            kind,
            title: title.into(),
            source: from.into(),
            when: now - id * 540,
            paths: paths.into_iter().map(path_of).collect(),
            words: words.into(),
            pictures: vec![],
            missing: false,
            stamp: None,
        });
    }
}

/// Thumbnail in the drawer sketch. The night of the twentieth has no reading.
fn chart() -> Picture {
    const DAY: [f32; 11] = [23.4, 22.8, 24.1, 23.6, 21.9, 22.4, 24.8, 25.2, 24.4, 22., 21.6];
    const NIGHT: [f32; 11] = [16.1, 15.9, 16.2, 16., 15.8, 15.9, 16.4, 16.7, f32::NAN, 15.7, 15.5];
    // Twice the size of the picture card. Leave the missing night as a gap.
    const WIDTH: usize = 292 * 2;
    const HEIGHT: usize = 84 * 2;
    const MARGIN: usize = 24;
    let mut pixels = [248, 254, 255, 255].repeat(WIDTH * HEIGHT);
    let y = |temp: f32| (148. - (temp - 14.) * 128. / 12.).round() as usize;
    for x in MARGIN..WIDTH - MARGIN {
        let mut mark = |at: usize, colour: [u8; 4]| {
            let start = (at * WIDTH + x) * 4;
            pixels[start..start + 4].copy_from_slice(&colour);
        };
        for line in [15., 20., 25.] {
            mark(y(line), [223, 231, 223, 255]);
        }
        let place = (x - MARGIN) as f32 * (DAY.len() - 1) as f32 / (WIDTH - 2 * MARGIN) as f32;
        let i = place.floor() as usize;
        for (data, ink) in [(&DAY, [31, 80, 200, 255]), (&NIGHT, [75, 122, 11, 255])] {
            let value = data[i] + (data[i + 1] - data[i]) * place.fract();
            if value.is_finite() {
                for at in y(value) - 2..=y(value) + 2 {
                    mark(at, ink)
                }
            }
        }
    }
    Picture { width: WIDTH as u32, height: HEIGHT as u32, pixels }
}

pub fn moments(state: &mut State) {
    use crate::moments::{Id, Moment};
    use tsuta_shell::workspace::{
        downloads::Received,
        link::{Deed, DeedKind, Work as Transfer, WorkState},
    };
    let now = when::seconds(state.now) as u64;
    let m = &mut state.moments;
    let folder = path_of(names::logbook());
    let path = path_of(either("다운로드", "Downloads")).join(names::harvest());
    m.moved(&path, &folder.join(names::harvest()));
    m.offer(Received { path, bytes: 3_565_158, from: None });
    let total = 12_455_405_158;
    for speed in [62, 69, 75, 68, 71, 81, 83, 85, 76, 74, 86, 88, 79, 82, 84, 86] {
        m.update(
            Id::Trellis(1),
            Transfer {
                id: 1,
                title: either("온실 영상 12개", "12 greenhouse videos").into(),
                text: either("관찰 기록으로 옮기는 중", "Moving to Field notes").into(),
                done: total * 64 / 100,
                total,
                bytes_per_second: speed << 20,
                state: WorkState::Running,
                window: 0,
            },
        );
    }
    m.enqueue(Moment::Reading(
        either("방울토마토\n씨 뿌린 날 11월 28일\n옮겨 심는 날 1월 6일", "Cherry tomatoes\nSown Nov 28\nTransplant Jan 6").into(),
    ));
    for (id, kind, title, text, minutes) in [
        (1, DeedKind::Move, either("파일 12개 옮김", "Moved 12 files"), names::logbook(), 2),
        (2, DeedKind::Rename, either("이름 5개 바꿈", "Renamed 5 files"), names::house(), 6),
        (3, DeedKind::Recycle, either("휴지통으로 보냄", "Sent to Recycle Bin"), names::aisle(), 9),
    ] {
        m.done(
            Id::Trellis(id),
            Deed {
                id,
                kind: Some(kind),
                title: title.into(),
                text: text.into(),
                when: now - 60 * minutes,
                files: vec![path_of(text)],
            },
        );
    }
    m.enqueue(Moment::Deeds);
}

fn notes() -> Notes {
    let mut notes = Notes::default();
    let todos = [
        (either("표지에 쓸 사진 고르기", "Pick a cover photo"), true),
        (names::figures(), true),
        (names::paper(), false),
        (either("20일 밤 기온 채우기", "Find the Dec 20 low"), false),
        (either("발표 자료 한 장 줄이기", "Cut one slide"), false),
        (either("모종 놓을 자리 치우기", "Make room for seedlings"), false),
        (either("잎 사진 날짜별로 옮기기", "Sort leaf photos by date"), false),
    ];
    let first = when::seconds(Moment { date: Date { year: 2026, month: 12, day: 21 }, minute: 570 });
    for (number, (text, done)) in todos.into_iter().enumerate() {
        let created = first + number as i64 * 37_020;
        if let Some(todo) = notes.add_todo(text, created).and_then(|id| notes.todo(id)) {
            todo.done = done;
        }
    }
    let plans = [
        (3, Some(900), either("모종 받기", "Pick up seedlings")),
        (10, Some(600), either("안내서 회의", "Guide meeting")),
        (17, Some(810), either("온실 유리 점검", "Check the glass")),
        (21, Some(690), names::talk()),
        (24, Some(630), either("온습도계 점검", "Check the sensor")),
        (24, Some(900), either("안내서 사진 고르기", "Choose guide photos")),
        (24, Some(1170), either("가족과 저녁", "Family dinner")),
        (25, None, either("성탄절", "Christmas")),
        (28, Some(960), either("인쇄소에 원고 보내기", "Send to the printer")),
        (31, Some(1020), either("온실 기록 마감", "Finish the log")),
    ];
    for (day, begin, title) in plans {
        notes.add_plan(Date { day, ..DAY }, begin, 60, title);
    }
    let _ = notes.add_memo(
        either("표지 사진", "Cover photo"),
        either("해가 들기 전에 찍은 온실 사진을 고르기", "Use the greenhouse shot from just before sunrise."),
        when::seconds(Moment { date: DAY, minute: 836 }),
    );
    if let Some(task) = notes.todos.get_mut(2) {
        task.date = Some(DAY);
        task.minute = Some(870);
    }
    if let Some(plan) = notes.plans.get_mut(5) {
        plan.memo = either("표지와 3장에 쓸 사진", "For the cover and chapter 3").into();
    }
    notes
}

/// On a screen like that of the pictures.
fn place((left, top, width, height): (i32, i32, i32, i32)) -> Place {
    let area = Pixels::new(0, 0, 1600, 900);
    let monitor = Monitor { handle: 1, name: "demo".to_owned(), area, work: area, dpi: 96, primary: true };
    Place { frame: Pixels::new(left, top, width, height), stand: Stand::Usual, monitor }
}

fn desk_window(app: &str, title: &str, frame: (i32, i32, i32, i32)) -> DeskWindow {
    let what = match app {
        TRELLIS => Opened::Folder(Path::new(folder()).join(title.trim_end_matches(either(" 폴더", " folder")))),
        _ if title.rsplit_once('.').is_some_and(|(_, ending)| ending.is_ascii()) => Opened::Document(path_of(title)),
        _ => Opened::Program,
    };
    let certainty = if app != "notes" && what == Opened::Program { Certainty::ProgramOnly } else { Certainty::Exact };
    DeskWindow { what, certainty, title: title.to_owned(), path: Some(PathBuf::from(app)), app_id: None, place: place(frame) }
}

/// Puts away what is open, one window a little below the other.
fn put_away(state: &State, name: String, note: String) -> Desk {
    let open = state.apps.iter().flat_map(|app| app.windows.iter().map(move |window| (&*app.key, &*window.title)));
    let windows =
        open.zip([(620, 150, 910, 560), (70, 90, 760, 770), (300, 330, 700, 480), (980, 420, 560, 420)].into_iter().cycle());
    let windows = windows.map(|((app, title), frame)| desk_window(app, title, frame)).collect();
    // Several can be put away within a minute.
    Desk { id: when::seconds(state.now) as u64 * 1000 + state.desks.len() as u64, name, note, windows }
}

fn desks() -> Vec<Desk> {
    type Window<'a> = (&'a str, &'a str, (i32, i32, i32, i32));
    let desk = |day: i64, minute, name: &str, note: &str, windows: &[Window]| Desk {
        id: when::seconds(Moment { date: DAY.plus(day as _), minute }) as u64 * 1000,
        name: name.to_owned(),
        note: note.to_owned(),
        windows: windows.iter().map(|(app, title, frame)| desk_window(app, title, *frame)).collect(),
    };
    vec![
        desk(
            -1,
            1120,
            names::guide(),
            either("표지에 쓸 사진 다시 고르기.\n익어 가는 쪽으로.", "Try another cover photo.\nUse the ripening truss."),
            &[
                ("notes", either("메모, 할 일 두 개", "Notes"), (500, 664, 300, 176)),
                ("photo", names::truss(), (80, 560, 470, 300)),
                ("word", names::draft(), (716, 120, 800, 744)),
                (TRELLIS, names::folder_name(), (56, 84, 1010, 520)),
            ],
        ),
        desk(
            -2,
            972,
            either("온실 기록 정리", "Greenhouse log"),
            either("20일 밤 기온이 비어 있음.\n센서 파일에서 다시 찾기.", "Missing the Dec 20 low.\nCheck the sensor log."),
            &[
                ("photo", names::row(), (1010, 470, 470, 380)),
                ("code", "plot_day.py", (860, 120, 670, 380)),
                ("excel", names::records(), (70, 86, 900, 660)),
            ],
        ),
        desk(
            -3,
            690,
            names::talk(),
            either("두 번째 장 글을 더 짧게.\n사진을 먼저 보여 주기.", "Trim the second slide.\nShow the photo first."),
            &[("ppt", names::slides(), (60, 120, 1080, 680)), ("edge", names::light(), (1010, 100, 540, 740))],
        ),
        desk(
            -4,
            1265,
            either("영수증 정리", "Receipts"),
            either("택배비 한 건이 빠졌음.\n끝나면 연구실에 보내기.", "Add the delivery fee.\nSend it to the lab."),
            &[("excel", names::bills(), (600, 150, 940, 620)), ("edge", names::orders(), (60, 90, 620, 760))],
        ),
    ]
}

fn day() -> DayView {
    type Piece<'a> = (usize, f32, f32, &'a str, &'a str, &'a str, &'a [(&'a str, u32)]);
    let pieces: [Piece; 8] = [
        (
            0,
            9.1,
            10.4,
            "word",
            either("3장 첫 문단", "Opening"),
            either("3장 첫 문단을 쓰던 때", "Starting chapter 3"),
            &[(names::draft(), 62), (names::truss(), 11), (names::flower(), 5)],
        ),
        (
            1,
            10.4,
            11.2,
            "excel",
            either("기온", "Temps"),
            either("20일 밤 기온을 채우던 때", "Checking the Dec 20 low"),
            &[(names::records(), 39), (names::row(), 9)],
        ),
        (
            0,
            11.2,
            12.0,
            TRELLIS,
            names::photos(),
            either("표지에 쓸 사진을 고르던 때", "Choosing a cover photo"),
            &[(names::folder_name(), 31), (names::truss(), 0), (names::harvest(), 10), (names::leaf(), 7)],
        ),
        (
            2,
            12.9,
            13.8,
            "ppt",
            either("둘째 장", "Slide 2"),
            either("두 번째 장 글을 줄이던 때", "Trimming slide 2"),
            &[(names::slides(), 44), (names::light(), 10), (names::truss(), 0), (names::row(), 0)],
        ),
        (
            0,
            13.8,
            15.4,
            "word",
            either("그림 7 설명", "Figure 7"),
            either("그림 7 아래 설명을 쓰던 때", "Writing the caption for figure 7"),
            &[
                (names::draft(), 73),
                (names::folder_name(), 14),
                (names::truss(), 9),
                (names::harvest(), 0),
                (names::seedlings(), 0),
            ],
        ),
        (
            1,
            15.4,
            16.25,
            "code",
            either("그래프", "Chart"),
            either("기온 그래프를 그리던 때", "Plotting the temperatures"),
            &[("plot_day.py", 38), (names::records(), 13), (names::row(), 0)],
        ),
        (
            2,
            16.25,
            17.1,
            "ppt",
            either("읽을 말", "Notes"),
            either("발표할 때 읽을 말을 적던 때", "Writing speaker notes"),
            &[(names::slides(), 51), (names::seedlings(), 0), (names::leaf(), 0)],
        ),
        (
            0,
            17.1,
            18.4,
            "word",
            either("3장 끝 문단", "Ending"),
            either("3장 끝 문단을 다듬던 때", "Finishing chapter 3"),
            &[(names::draft(), 61), (names::harvest(), 0), (names::truss(), 17)],
        ),
    ];
    let used = |(name, minutes): &(&str, u32)| Used {
        name: (*name).to_owned(),
        path: name.contains('.').then(|| path_of(name)),
        app: app_of(name).to_owned(),
        minutes: *minutes,
    };
    let work = |(lane, from, to, app, label, sentence, files): Piece| Work {
        lane,
        from,
        to,
        app: app.to_owned(),
        label: label.to_owned(),
        sentence: sentence.to_owned(),
        used: files.iter().map(used).collect(),
    };
    let lanes = [names::guide(), either("온실 기록", "Climate"), names::talk()].map(str::to_owned).to_vec();
    DayView { lanes, works: pieces.into_iter().map(work).collect() }
}

fn app_of(name: &str) -> &'static str {
    match name.rsplit('.').next() {
        Some("docx") => "word",
        Some("xlsx") => "excel",
        Some("pptx") => "ppt",
        Some("py") => "code",
        Some("jpg") => "photo",
        _ if name.ends_with(either("폴더", "folder")) => TRELLIS,
        _ => "edge",
    }
}

/// A right click on the background, a folder, or a desktop icon.
pub fn desktop(state: &mut State, which: &str, size: (u32, u32)) -> Command {
    use tsuta_shell::desk_menu::{Item, Menu, Size, Sort, View};
    let folder = PathBuf::from(r"C:\Desktop");
    let items = match which {
        "folder" => vec![Item { path: folder.join("Photos"), folder: true, virtual_item: false }],
        "file" => vec![Item { path: folder.join("Sea.jpg"), folder: false, virtual_item: false }],
        "program" => vec![Item { path: folder.join("Notes.exe"), folder: false, virtual_item: false }],
        "bin" => vec![Item { path: "::RecycleBin".into(), folder: true, virtual_item: true }],
        _ => Vec::new(),
    };
    let at = if which == "corner" { (size.0 as i32 - 8, size.1 as i32 - 8) } else { (size.0 as i32 / 3, size.1 as i32 / 5) };
    let view = View { size: Size::Medium, sort: Sort::Name, descending: false, auto_arrange: false, align: true, icons: true };
    state.settings.instead = true;
    Command::DesktopMenu(Box::new(Menu { at, keyboard: which == "keyboard", folder, items, view }))
}

pub(crate) fn desktop_entries(menu: &tsuta_shell::desk_menu::Menu) -> Vec<trellis_actions::desktop::Entry> {
    use trellis_actions::desktop::Entry;
    let entry =
        |id, verb: &str, text: &str| Entry { id, text: text.into(), verb: verb.into(), enabled: true, ..Entry::default() };
    if menu.items.iter().any(|item| item.virtual_item) {
        return vec![entry(1, "empty", either("휴지통 비우기", "Empty Recycle Bin"))];
    }
    let mut entries = vec![entry(1, "paste", ""), entry(2, "archive", either("ZIP 파일로 압축", "Compress to ZIP file"))];
    if menu.items.is_empty() {
        let children = vec![
            entry(4, "text", either("텍스트 문서", "Text document")),
            entry(5, "image", either("비트맵 이미지", "Bitmap image")),
            entry(6, "zip", either("압축 폴더", "Compressed folder")),
        ];
        entries.push(Entry { children, ..entry(3, "new", "") });
        entries.push(entry(7, "undo", either("이름 바꾸기 실행 취소", "Undo rename")));
    }
    entries
}

/// Answers like the real engines, from the content of the pictures alone.
pub struct Demo {
    /// Where the icons and photos of the drafts lie. Without it there are none.
    art: Option<PathBuf>,
    photos: HashMap<String, Option<Arc<Picture>>>,
    song: usize,
    radios: Option<(Option<bool>, Option<bool>)>,
    finder: Option<(Finder, Receiver<Event>, PathBuf)>,
}

impl Demo {
    pub fn new(art: Option<PathBuf>) -> Demo {
        Demo { art, photos: HashMap::new(), song: 0, radios: None, finder: None }
    }

    /// The same messages as an actual gesture, with an imaginary monitor and windows.
    pub fn split(
        &mut self,
        state: &mut State,
        screen: Screen,
        which: &str,
        size: (u32, u32),
        scale: f32,
        bottom: bool,
    ) -> Command {
        use tsuta_shell::snap::{Plan, SnapChange, zones};
        let px = |n: f32| (n * scale).round() as i32;
        let area = Pixels::new(0, 0, size.0 as i32, size.1 as i32);
        let bar = px(tsuta_ui::desk::BAR_HEIGHT);
        let work = Pixels::new(0, if bottom { 0 } else { bar }, area.width(), area.height() - bar);
        let monitor = Monitor { handle: 1, name: "1".into(), area, work, dpi: px(96.0) as u32, primary: true };
        state.settings.instead = true;
        state.tidying.monitors = vec![monitor.clone()];
        let window = WindowId(1);
        let plan = if which == "quarter" { Plan::Quarters } else { Plan::Halves };
        let mut spaces = zones(&monitor, plan).into_iter().enumerate();
        let target = spaces.next().map(|(_, place)| place);
        let change = match screen {
            Screen::SnapPicker => {
                run(state, &["word"]);
                let count = match which {
                    "one" => 1,
                    "many" => 26,
                    "long" => 5,
                    _ => 6,
                };
                let photos = files();
                for i in 0..count {
                    let id = WindowId(100 + i as isize);
                    let app = &mut state.apps[[0, 1, 2, 4, 5, 7][i % 6]];
                    let title = if which == "long" {
                        format!("{} – {}.docx", crate::words::switch_sample(), i + 1)
                    } else {
                        photos[i % 11].0.to_owned()
                    };
                    app.windows.push(Open { id, title, here: true, monitor: 1, ..Open::default() });
                    state.switches.recent.push(id);
                }
                state.switches.samples =
                    photos.into_iter().take(11).filter_map(|(_, name, ..)| self.photo(name, "jpg", Some((620, 370)))).collect();
                SnapChange::Placed { window, monitor, plan, zone: 0, free: spaces.collect(), occupied: vec![window] }
            }
            Screen::SnapPlate => SnapChange::Drag { window, monitor, at: (0, 0), pane: false, target, over: None },
            _ if which == "keys" => SnapChange::Ask { window: WindowId(0), monitor },
            _ if matches!(which, "top" | "lit" | "drag") => SnapChange::Drag {
                window,
                monitor,
                at: (0, 0),
                pane: true,
                target: target.filter(|_| which == "drag"),
                over: (which != "top").then_some((plan, 0)),
            },
            _ => {
                let button = Pixels::new(work.right - px(92.0), work.top + px(12.0), px(46.0), px(32.0));
                SnapChange::HoverMaximize { window, button, monitor }
            }
        };
        Command::SnapChanged(Box::new(change))
    }

    fn photo(&mut self, name: &str, ending: &str, size: Option<(u32, u32)>) -> Option<Arc<Picture>> {
        let art = self.art.as_ref()?;
        let known = format!("{name}.{ending} {size:?}");
        let read = || assets::decoded(&std::fs::read(art.join(format!("{name}.{ending}"))).ok()?, size).ok();
        self.photos.entry(known).or_insert_with(read).clone()
    }

    /// Puts the icons and photos into the state.
    pub fn dress(&mut self, state: &mut State) {
        if state.switches.visit.is_some() {
            for key in ["studio", "phyto", "termapp"] {
                if let Some(icon) = self.photo(key, "png", None) {
                    state.icons.insert(key.to_owned(), icon);
                }
            }
            state.switches.samples =
                files().into_iter().take(11).filter_map(|(_, name, ..)| self.photo(name, "jpg", Some((620, 370)))).collect();
        }
        for (key, _) in apps() {
            if let Some(icon) = self.photo(key, "png", None) {
                state.icons.insert(key.to_owned(), icon);
            }
        }
        for item in &mut state.drawer {
            if item.id == 4 {
                item.pictures = vec![Arc::new(chart())];
                continue;
            }
            item.pictures = item
                .paths
                .iter()
                .filter_map(|path| {
                    let p = self.photo(art_of(path)?, "jpg", Some((112, 90)))?;
                    Some(Arc::new(Picture { width: p.width, height: p.height, pixels: p.pixels.clone() }))
                })
                .collect();
        }
        for app in &mut state.apps {
            app.icon = state.icons.get(&app.key).cloned();
        }
        if let Some(song) = &mut state.song {
            song.cover = self.photo(["cross-s", "green-s", "summer-s"][self.song % 3], "jpg", Some((200, 200)));
        }
        if let Some(edge) = state.icons.get("edge").cloned() {
            state
                .sounds
                .voices
                .iter_mut()
                .filter(|voice| voice.id == "edge")
                .for_each(|voice| voice.look = Look::Picture(edge.clone()));
        }
        for (id, name) in [(2, "truss"), (6, "greenhouse")] {
            if let Some(photo) = self.photo(name, "jpg", Some((160, 120)))
                && let Some(clip) = state.clips.iter_mut().find(|clip| clip.id == id)
            {
                clip.kind = Copied::Picture(photo);
            }
        }
    }

    /// A real index over files that do not exist. It answers within a few milliseconds.
    fn find(&mut self, state: &mut State, text: &str, limit: usize) {
        if self.finder.is_none() {
            let (tell, told) = channel();
            let count = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos());
            let file = std::env::temp_dir().join(format!("tsuta-win-demo-{}-{count}.index", std::process::id()));
            let report = move |event| drop(tell.send(event));
            let started = Finder::start(&file, vec![Box::new(Papers)], deeds::commands(), report);
            self.finder = started.ok().map(|finder| (finder, told, file));
        }
        let Some((finder, told, _)) = &self.finder else { return };
        let end = Instant::now() + Duration::from_secs(5);
        while finder.state().entries < FILE_COUNT && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(2));
        }
        let id = finder.ask(Ask { text: text.to_owned(), now: state.now, near: None, limit });
        state.find.asked = id;
        while let Ok(event) = told.recv_timeout(end.saturating_duration_since(Instant::now())) {
            if let Event::Answer(answer) = event
                && answer.id == id
            {
                state.find.answer = Some(Arc::from(answer));
                break;
            }
        }
        state.find.known = finder.state().entries;
    }

    fn thumbnails(&mut self, state: &mut State, wanted: Vec<ThumbnailKey>, reply: &mut Reply) {
        // As in Engines, a cached answer (including a miss) needs no new delivery.
        state.thumbnails.retain(|key, _| wanted.contains(key));
        for key in wanted {
            if state.thumbnails.contains_key(&key) {
                continue;
            }
            let picture = art_of(&key.path).and_then(|name| self.photo(name, "jpg", Some((key.edge, key.edge * 3 / 4))));
            state.thumbnails.insert(key, picture);
            reply.change(What::Files);
        }
    }

    fn preview(&mut self, path: &Path, edge: u32) -> Option<Preview> {
        let picture = self.photo(art_of(path)?, "jpg", Some((edge, edge * 2 / 3)))?;
        let facts = Facts { type_name: "JPG".to_owned(), pixels: Some((3600, 2400)), ..Facts::default() };
        Some(Preview { path: path.to_owned(), facts, body: PreviewBody::Picture(picture) })
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        if let Some((finder, _, file)) = self.finder.take() {
            drop(finder);
            let _ = std::fs::remove_file(file);
        }
    }
}

/// The photo of a file of the pictures.
fn art_of(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?;
    files().into_iter().find(|file| file.0 == name && name.ends_with(".jpg")).map(|file| file.1)
}

impl Engine for Demo {
    fn carry_out(&mut self, state: &mut State, command: Command) -> Reply {
        let mut reply = Reply::default();
        if let Command::Calendar(action) = command {
            calendars::action(state, action, &mut reply);
            return reply;
        }
        if let Some(delivery) = state.delivery(&command, &mut reply) {
            calendars::deliver(state, delivery, &mut reply);
            return reply;
        }
        if let Some(what) = state.apply(&command) {
            reply.change(what);
        }
        match command {
            Command::Programs(wish) => load::action(state, wish, &mut reply),
            Command::VisitAlerts(true) if !state.tidying.sharing => {
                state.alerts.unread = false;
                reply.change(What::Alerts);
            }
            Command::Alert(wish) if !state.tidying.sharing => {
                state.alerts.finish(wish, Ok(Vec::new()), &mut reply);
            }
            Command::DismissAlerts(keys) if state.alerts.dismiss(&keys) => reply.change(What::Alerts),
            Command::RestoreAlerts if state.alerts.restore() => reply.change(What::Alerts),
            Command::ForgetAlerts => {
                state.alerts.settle();
                state.alerts.gone.clear();
                reply.change(What::Alerts);
            }
            Command::Link(wish) => {
                demo_link(&mut state.links, &mut self.radios, wish);
                reply.change(What::Network);
            }
            Command::ClearDrawer => {
                state.drawer.clear();
                reply.change(What::Drawer);
            }
            Command::RemoveThing(id) => {
                state.drawer.retain(|t| t.id != id);
                reply.change(What::Drawer);
            }
            Command::OrderThing(id, at) => {
                crate::drawer::reorder(&mut state.drawer, id, at);
                reply.change(What::Drawer);
            }
            Command::HoldWork(id, hold) => {
                use tsuta_shell::workspace::link::WorkState;
                if let Some(r) = state.moments.works.iter_mut().find(|r| r.id == id) {
                    r.work.state = if hold { WorkState::Held } else { WorkState::Running };
                    reply.change(What::Moments);
                }
            }
            Command::UndoDeed(id) => {
                state.moments.deeds.retain(|(key, _)| *key != id);
                reply.change(What::Moments);
            }
            Command::Find { text, limit } => {
                self.find(state, &text, limit);
                reply.change(What::Find);
            }
            Command::Thumbnails(wanted) => self.thumbnails(state, wanted, &mut reply),
            Command::Preview(path, edge) => {
                state.preview = self.preview(&path, edge).map(Arc::new);
                reply.change(What::Files);
            }
            Command::Media(wish) => {
                let now = tsuta_ui::layers::now();
                match wish {
                    MediaWish::PlayPause => {
                        if let Some(song) = &mut state.song {
                            song.place = (song.position(now), now);
                            song.playing = !song.playing;
                        }
                    }
                    MediaWish::Next | MediaWish::Previous => {
                        self.song += if wish == MediaWish::Next { 1 } else { songs().len() - 1 };
                        state.song = Some(song(self.song));
                        self.dress(state);
                    }
                    MediaWish::Seek(to) => state.song.iter_mut().for_each(|song| song.place = (to, now)),
                }
                reply.change(What::Song);
            }
            Command::TryLayout(layout) => {
                let work = Pixels::new(0, 44, 1600, 856);
                let (side, share) = (state.tidying.main_right, state.tidying.main_share);
                let places = frames_with(layout, work, 12, side, share, &vec![Smallest::default(); state.tidying.windows.len()]);
                state.tidying.frames = Some((layout, places));
                reply.change(What::Tidying);
            }
            Command::KeepOnTop(window, on) => {
                state.tidying.on_top.retain(|known| *known != window);
                if on {
                    state.tidying.on_top.push(window);
                }
                reply.change(What::Tidying);
            }
            Command::Bring(window) => {
                for open in state.apps.iter_mut().flat_map(|app| &mut app.windows) {
                    open.active = open.id == window;
                }
                reply.change(What::Windows);
            }
            Command::PutAway { name, note } => {
                state.desks.insert(0, put_away(state, name, note));
                reply.change(What::Desks);
            }
            Command::ShowDay(date) => {
                // The day before was a shorter one, and there is nothing about all others.
                let mut view = if state.day.days.contains(&date) { day() } else { DayView::default() };
                view.works.truncate(if date == DAY { 8 } else { 4 });
                (state.day.date, state.day.view) = (Some(date), Arc::new(view));
                reply.change(What::Day);
            }
            Command::ForgetDay(date) => {
                state.day.days.retain(|known| *known != date);
                state.day.view = Arc::default();
                reply.change(What::Day);
            }
            _ => {}
        }
        reply
    }

    fn take(&mut self, _: &mut State) -> Reply {
        Reply::default()
    }

    fn minute(&mut self, _: &mut State) -> Reply {
        Reply::default()
    }
}

/// Lists the files of the pictures.
struct Papers;

impl Source for Papers {
    fn run(self: Box<Self>, desk: tsuta_index::Desk) {
        let root = PathBuf::from(folder());
        let mut folders: HashMap<&str, Listing> = HashMap::new();
        for (name, _, (month, day, hour, minute), folder, size) in files() {
            let changed = Moment { date: Date { month, day, ..DAY }, minute: hour * 60 + minute };
            let details = Details { folder: false, size, modified: when::seconds(changed) };
            folders.entry(folder).or_default().push(&name.encode_utf16().collect::<Vec<_>>(), details);
        }
        let mut top = Listing::default();
        let details = Details { folder: true, size: 0, modified: when::seconds(Moment { date: DAY.plus(-1), minute: 1118 }) };
        for folder in [names::house(), names::guide(), names::logbook(), names::seminar()] {
            top.push(&folder.encode_utf16().collect::<Vec<_>>(), details);
        }
        let about = Root { path: root.clone(), names: Vec::new(), distance: 0 };
        let deliver = |delivery| {
            desk.deliver(delivery);
        };
        deliver(Delivery::Roots(vec![about]));
        deliver(Delivery::Begin(vec![root.clone()]));
        deliver(Delivery::Folder(root.clone(), top));
        for (folder, listing) in folders {
            deliver(Delivery::Folder(root.join(folder), listing));
        }
        deliver(Delivery::End);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trellis_words::Language;

    #[test]
    fn the_line_of_the_picture_finds_the_photos_of_last_week() {
        let _turn = crate::words::speak(Language::Korean);
        let mut state = state(true);
        let mut demo = Demo::new(None);
        demo.carry_out(&mut state, Command::Find { text: "지난주 온실 사진".to_owned(), limit: 30 });
        let answer = state.find.answer.as_ref().expect("an answer");
        assert_eq!(answer.total, 6, "{:?}", answer.hits.iter().map(|hit| &hit.name).collect::<Vec<_>>());
    }

    #[test]
    fn the_film_finds_the_same_photographs_in_both_languages() {
        for language in [Language::English, Language::Korean] {
            let _turn = crate::words::speak(language);
            let mut state = state(false);
            let mut demo = Demo::new(None);
            for text in ["j", "jp", "jpg"] {
                demo.carry_out(&mut state, Command::Find { text: text.into(), limit: 30 });
            }
            let answer = state.find.answer.as_ref().unwrap();
            assert_eq!(answer.total, 11);
            for hit in &answer.hits {
                assert!(art_of(&hit.path).is_some());
            }
            let query = either("지난주 온실 사진", "last week greenhouse photos");
            demo.carry_out(&mut state, Command::Find { text: query.into(), limit: 30 });
            let answer = state.find.answer.as_ref().unwrap();
            assert_eq!(answer.total, 6);
            assert!(answer.hits.iter().any(|hit| hit.name == names::truss()));
        }
    }

    #[test]
    fn the_day_of_the_picture_is_whole() {
        let state = state_of(Some(Screen::Resume), Part::Day, false);
        assert_eq!((state.day.view.works.len(), state.day.view.lanes.len(), state.notes.left()), (8, 3, 5));
        assert_eq!(when::moment((state.desks[0].id / 1000) as i64).minute, 1120);
    }
}
