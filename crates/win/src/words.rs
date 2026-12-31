//! Texts of Tsuta Win in Korean and English. A screen can keep texts nobody else needs in its own file with
//! [either].

use trellis_words::Language;

pub fn paste_copied() -> &'static str {
    either("붙여넣을 수 없어 클립보드에 복사했어요", "Couldn’t paste. Copied to the clipboard.")
}
pub fn copy_failed() -> &'static str {
    either("클립보드에 복사하지 못했어요", "Couldn’t copy to the clipboard.")
}

use crate::updates::Version;
use tsuta_index::{Date, Moment};
use tsuta_ui::emblems::Tone;

/// The text in the language of the program.
pub fn either(korean: &'static str, english: &'static str) -> &'static str {
    if is_korean() { korean } else { english }
}

pub fn is_korean() -> bool {
    Language::current() == Language::Korean
}

macro_rules! words {
    ($($name:ident: $korean:literal, $english:literal;)+) => {
        $(pub fn $name() -> &'static str { either($korean, $english) })+
    };
}

words! {
    hub: "츠타 설정", "Tsuta Settings";
    takeover: "Windows 대신", "In place of Windows";
    drawer: "모음 서랍", "Drawer";
    collect: "폴더로 모으기", "Collect in folder";
    pack: "ZIP으로 묶기", "Create ZIP";
    empty_drawer: "비우기", "Empty drawer";
    move_where: "옮길 폴더 선택", "Choose where to move";
    move_here: "여기로 옮기기", "Move here";
    collect_where: "모을 폴더 선택", "Choose where to collect";
    collect_here: "여기에 모으기", "Collect here";
    pack_where: "ZIP을 만들 폴더 선택", "Choose where to create the ZIP";
    pack_here: "여기에 묶기", "Create here";
    gather: "서랍에 담기", "Add to drawer";
    missing_item: "찾을 수 없는 항목이 있어요", "An item is no longer available";
    skipped_items: "찾을 수 없는 파일은 건너뛰었어요", "Files that are gone were skipped";
    both_kept: "같은 이름의 파일이 있어 둘 다 남겼어요", "Both files with this name were kept";
    gather_failed: "서랍에 담지 못했어요", "Couldn’t add to the drawer";
    no_space: "디스크에 빈 공간이 부족해요", "Not enough disk space";
    move_failed: "작업을 마치지 못했어요", "Couldn’t finish the operation";
    moments: "그때그때", "Moments";
    received: "받은 파일 제자리로", "File this download";
    moving: "옮기는 중", "Moving";
    copying: "복사하는 중", "Copying";
    packing: "ZIP으로 묶는 중", "Creating ZIP";
    undoing: "되돌리는 중", "Undoing";
    recent_deeds: "방금 한 일", "Recent actions";
    take_back: "되돌리기", "Undo";
    undo_failed: "지금은 되돌릴 수 없어요", "Can’t undo this now";
    hold_work: "잠시 멈추기", "Pause";
    continue_work: "이어서 하기", "Resume";
    read_screen: "화면에서 글자 뽑기", "Read text on screen";
    no_letters: "글자가 없어요", "No text found";
    read_failed: "글자를 읽지 못했어요", "Couldn’t read the text";
    drop_source: "끌어다 놓은 항목", "Dropped item";
    drawer_picture: "그림", "Picture";
    drawer_text: "글", "Text";
    drawer_link: "링크", "Link";

    // The bar.
    start: "지금 한눈에와 한 줄 찾기", "At a glance and Find in one line";
    find_line: "한 줄 찾기", "Find in one line";
    calendar: "달력과 일정", "Calendar and appointments";
    weather: "날씨", "Weather";
    pick_city: "날씨 도시 고르기", "Choose a city";
    music: "지금 재생", "Now playing";
    play: "재생", "Play";
    pause: "멈추기", "Pause";
    resume: "작업 이어하기", "Pick up work";
    notes: "메모", "Notes";
    clipboard: "클립보드", "Clipboard";
    capture: "화면 캡처", "Capture the screen";
    processor: "CPU", "CPU";
    memory: "RAM", "RAM";
    graphics: "GPU", "GPU";
    menu: "메뉴", "Menu";
    typing: "입력 언어", "Input language";
    network: "네트워크", "Network";
    battery: "배터리", "Battery";
    sound: "풍경 소리", "Scenery sounds";
    sheet: "가득 펼침", "Full sheet";
    alerts: "알림", "Notifications";
    sharing: "공유 중", "Sharing";
    hidden_icons: "숨겨진 아이콘", "Hidden icons";
    tray_pins: "표시줄에 고정", "Pinned to the bar";
    windows_tray: "Windows에서 숨겨진 아이콘 보기", "Show hidden icons in Windows";
    tray_missing: "아이콘을 확인하는 중", "Checking for icons";
    tidy: "창 정리", "Tidy windows";

    // Menus.
    new_window: "새 창", "New window";
    pin: "고정", "Pin";
    unpin: "고정 해제", "Unpin";
    close: "닫기", "Close";
    close_all: "모두 닫기", "Close all";
    light: "밝은 테마", "Light theme";
    dark: "어두운 테마", "Dark theme";
    follow: "Windows 테마 따르기", "Follow the theme of Windows";
    to_light: "밝은 테마로 바꾸기", "Switch to the light theme";
    to_dark: "어두운 테마로 바꾸기", "Switch to the dark theme";
    light_short: "밝게", "Light";
    dark_short: "어둡게", "Dark";
    follow_short: "Windows 따르기", "Follow Windows";
    gauges: "CPU, RAM, GPU 보기", "Show CPU, RAM and GPU";
    share: "화면 공유 모드", "Screen sharing mode";
    language: "언어", "Language";
    follow_language: "Windows 언어 따르기", "Follow Windows";
    open_trellis: "Tsuta Trellis 열기", "Open Tsuta Trellis";
    with_windows: "Windows를 켤 때 함께 켜기", "Start with Windows";
    windows_colours: "Windows 창에도 테마 적용", "Use this theme in Windows";
    colours_failed: "Windows 색을 바꾸지 못했어요", "Couldn’t change Windows colours";
    colours_trial: "시험 실행 중에는 Windows 색을 바꿀 수 없어요", "Windows colours are unavailable in a trial";
    wallpaper: "배경화면으로 쓰기", "Use as wallpaper";
    change_wallpaper: "배경 바꾸기", "Change wallpaper";
    former_wallpaper: "원래 배경", "Previous";
    mix_sounds: "소리 섞기", "Mix sounds";
    wallpaper_failed: "배경화면을 바꾸지 못했어요", "Couldn’t change the wallpaper";
    wallpaper_trial: "시험 실행 중에는 배경화면을 바꿀 수 없어요", "Wallpaper is unavailable in a trial";
    folder_icons: "폴더 아이콘", "Folder icons";
    windows_folders: "원래대로", "Original";
    folders_refused: "허용하지 않아 폴더 아이콘을 그대로 두었어요", "Not allowed, so the folder icons stay as they are";
    folders_failed: "폴더 아이콘을 바꾸지 못했어요", "Couldn’t change the folder icons";
    folders_trial: "시험 실행 중에는 폴더 아이콘을 바꿀 수 없어요", "Folder icons are unavailable in a trial";
    tone_jade: "청옥", "Jade";
    tone_moss: "이끼", "Moss";
    tone_mist: "안개", "Mist";
    tone_rain: "비", "Rain";
    tone_plum: "자두", "Plum";
    tone_camellia: "동백", "Camellia";
    tone_ginkgo: "은행", "Ginkgo";
    tone_sunset: "노을", "Sunset";
    instead: "Windows 작업 표시줄 대신 쓰기", "Replace the Windows taskbar";
    notification_shortcuts: "작업 표시줄에서 Windows 키 조합 사용", "Use Windows key shortcuts on the bar";
    group_alt_tab: "Alt+Tab을 앱별로 묶기", "Group Alt+Tab by app";
    snap: "화면 분할에 Tsuta Win 사용", "Split the screen with Tsuta Win";
    desktop_menu: "바탕 화면 메뉴에 Tsuta Win 사용", "Use Tsuta Win for the desktop menu";
    snap_pick: "빈칸에 놓을 창 고르기", "Choose a window for this space";
    snap_skip: "Esc  비워 두기", "Esc  Leave empty";
    switch_all: "모든 모니터", "All monitors";
    switch_here: "이 모니터만", "This monitor only";
    switch_bring: "이 모니터로 가져오기", "Bring to this monitor";
    switch_minimized: "최소화됨", "Minimized";
    switch_attention: "확인 요청", "Needs attention";
    switch_keys: "Tab  앱 전환     ↑ ↓  창 전환", "Tab  Switch app     ↑ ↓  Switch window";
    switch_move_key: "Shift+Enter  이 모니터로 가져오기", "Shift+Enter  Bring to this monitor";
    switch_close_key: "Delete  닫기", "Delete  Close";
    switch_space: "Space", "Space";
    switch_monitor: "모니터", "Monitor";
    switch_empty: "이 모니터에 열린 창이 없어요", "No open windows on this monitor";
    switch_sample: "토마토 생육 단계별 광합성 측정 결과와 온실 환경 기록을 정리한 최종 보고서", "Final report on photosynthesis and greenhouse conditions across stages of tomato growth";
    no_weather: "날씨 끄기", "Turn weather off";
    weather_source: "날씨 자료 Open-Meteo.com", "Weather data by Open-Meteo.com";
    quit: "Tsuta Win 끝내기", "Quit Tsuta Win";
    update_news: "새 버전 알려 주기", "Tell me about new versions";
    update_source: "하루에 한 번 GitHub에서 확인", "Checks GitHub once a day";
    update_check: "Tsuta Win 새 버전 확인", "Check for a new Tsuta Win";
    update_checking: "확인하는 중", "Checking";
    update_page: "새로운 기능 보기", "See what’s new";
    update_skip: "이 버전 건너뛰기", "Skip this version";

    // Messages at the lower edge.
    key_taken: "Alt+Space는 다른 프로그램이 쓰고 있어요", "Another program uses Alt+Space";
    copied: "복사했어요", "Copied";
    not_saved: "설정을 저장하지 못했어요", "The settings could not be saved";
    startup_failed: "Windows의 시작 프로그램 목록을 바꾸지 못했어요", "The list of startup programs could not be changed";
    taskbar_stays: "Windows 작업 표시줄을 숨기지 못했어요", "The Windows taskbar could not be hidden";
    folders_stay: "폴더를 Trellis로 열도록 바꾸지 못했어요", "Folders could not be opened in Trellis";
    not_allowed: "Windows가 이 창을 바꾸지 못하게 했어요", "Windows did not let this window change";
    not_started: "프로그램을 시작하지 못했어요", "The program did not start";
    not_opened: "열지 못했어요", "It could not be opened";
    up_to_date: "지금 버전이 최신이에요", "You have the latest version";
    update_failed: "새 버전을 확인하지 못했어요", "Couldn’t check for a new version";
    noted: "할 일에 넣었어요", "Added to your tasks";
    planned: "일정에 넣었어요", "Added to your plans";
    calendars: "캘린더 연결", "Calendars";
    this_pc: "이 PC", "This PC";
    kept_here: "캘린더에 보내지 못해 이 PC에 저장했어요", "Couldn’t reach the calendar. Saved on this PC.";
    five_minutes: "톡캘린더는 5분 단위로 시간을 정해 주세요", "Use five-minute intervals for KakaoTalk.";
    put_away: "책상을 저장했어요", "The desk is saved";
    laid_out: "책상을 다시 열었어요", "The desk is open again";
    slept: "풍경 소리를 천천히 껐어요", "The scenery sounds faded out";
    no_sound: "소리를 불러오지 못했어요", "The sound could not be read";
    share_on: "화면 공유 모드를 켰어요", "Screen sharing mode is on";
    share_off: "화면 공유 모드를 껐어요", "Screen sharing mode is off";
    no_weather_now: "날씨를 불러오지 못했어요", "The weather could not be read";

    // The sky.
    clear: "맑음", "Clear";
    partly: "구름 많음", "Partly cloudy";
    overcast: "흐림", "Overcast";
    fog: "안개", "Fog";
    rain: "비", "Rain";
    snow: "눈", "Snow";
    storm: "천둥비", "Thunderstorm";
    now: "지금", "Now";
    all_day: "종일", "All day";
    today: "오늘", "Today";
    untitled: "이름 없는 창", "Window without a name";
    windows_sounds: "알림", "Notifications";
}

pub fn tone(tone: Tone) -> &'static str {
    match tone {
        Tone::Jade => tone_jade(),
        Tone::Moss => tone_moss(),
        Tone::Mist => tone_mist(),
        Tone::Rain => tone_rain(),
        Tone::Plum => tone_plum(),
        Tone::Camellia => tone_camellia(),
        Tone::Ginkgo => tone_ginkgo(),
        Tone::Sunset => tone_sunset(),
    }
}

/// 오후 6:24, from minutes since midnight.
pub fn clock(minute: u16) -> String {
    let (hour, rest) = (minute / 60 % 24, minute % 60);
    let twelve = (hour + 11) % 12 + 1;
    if is_korean() {
        format!("{} {twelve}:{rest:02}", half(hour))
    } else {
        format!("{twelve}:{rest:02} {}", if hour < 12 { "AM" } else { "PM" })
    }
}

/// 오후 3시 20분, for sentences.
pub fn clock_words(minute: u16) -> String {
    let (hour, rest) = (minute / 60 % 24, minute % 60);
    if !is_korean() {
        return clock(minute);
    }
    let twelve = (hour + 11) % 12 + 1;
    let rest = if rest == 0 { String::new() } else { format!(" {rest}분") };
    format!("{} {twelve}시{rest}", half(hour))
}

/// 5시, the hour alone.
pub fn hour(hour: u16) -> String {
    let twelve = (hour % 24 + 11) % 12 + 1;
    if is_korean() { format!("{twelve}시") } else { format!("{twelve} {}", if hour % 24 < 12 { "AM" } else { "PM" }) }
}

fn half(hour: u16) -> &'static str {
    if hour < 12 { "오전" } else { "오후" }
}

/// 1시간 13분.
pub fn length(minutes: u32) -> String {
    let (hours, rest) = (minutes / 60, minutes % 60);
    let (hour, minute) = if is_korean() { ("시간", "분") } else { (" h", " min") };
    match (hours, rest) {
        (0, rest) => format!("{rest}{minute}"),
        (hours, 0) => format!("{hours}{hour}"),
        (hours, rest) => format!("{hours}{hour} {rest}{minute}"),
    }
}

/// 목, or Thu. Weeks begin with Monday at 0 in [Date::weekday].
pub fn weekday(date: Date) -> &'static str {
    const KOREAN: [&str; 7] = ["월", "화", "수", "목", "금", "토", "일"];
    const ENGLISH: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let day = usize::from(date.weekday()) % 7;
    if is_korean() { KOREAN[day] } else { ENGLISH[day] }
}

pub fn month(month: u8) -> String {
    const NAMES: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    if is_korean() { format!("{month}월") } else { NAMES[usize::from(month.clamp(1, 12)) - 1].to_owned() }
}

/// 12월 24일.
pub fn day(date: Date) -> String {
    if is_korean() { format!("{}월 {}일", date.month, date.day) } else { format!("{} {}", &month(date.month)[..3], date.day) }
}

/// 12월 24일 목.
pub fn day_short(date: Date) -> String {
    if is_korean() { format!("{} {}", day(date), weekday(date)) } else { format!("{}, {}", weekday(date), day(date)) }
}

/// 12월 24일 목요일.
pub fn day_long(date: Date) -> String {
    if is_korean() { format!("{} {}요일", day(date), weekday(date)) } else { day_short(date) }
}

/// 12월 19일 토요일 오전 10:12.
pub fn moment(moment: Moment) -> String {
    format!("{} {}", day_long(moment.date), clock(moment.minute))
}

pub fn percent(part: f32) -> u32 {
    (part.clamp(0.0, 1.0) * 100.0).round() as u32
}

/// 체감 4°.
pub fn feels(degrees: i32) -> String {
    if is_korean() { format!("체감 {degrees}°") } else { format!("Feels like {degrees}°") }
}

/// 창 3개.
pub fn windows(count: usize) -> String {
    if is_korean() { format!("창 {count}개") } else { format!("{count} windows") }
}

/// Tsuta Win 0.3.15 버전이 나왔어요.
pub fn version_out(version: Version) -> String {
    if is_korean() { format!("Tsuta Win {version} 버전이 나왔어요") } else { format!("Tsuta Win {version} is available") }
}

/// 새 버전 0.3.15, for a name.
pub fn version_new(version: Version) -> String {
    format!("{} {version}", either("새 버전", "New version"))
}

pub fn version_here(version: Version) -> String {
    if is_korean() { format!("지금은 {version} 버전을 쓰고 있어요") } else { format!("You have {version}") }
}

pub fn version_skipped(version: Version) -> String {
    if is_korean() {
        format!("{version} 버전은 다시 알리지 않아요")
    } else {
        format!("You won’t hear about {version} again")
    }
}

/// After windows were arranged, with the number of those Windows did not let us move and of those that are gone.
pub fn arranged_but(refused: usize, gone: usize) -> String {
    if is_korean() {
        return match (refused, gone) {
            (refused, 0) => format!("창 {refused}개는 Windows가 옮기지 못하게 했어요"),
            (0, gone) => format!("창 {gone}개는 찾지 못했어요"),
            (refused, gone) => format!("창 {refused}개는 Windows가 옮기지 못하게 했고 {gone}개는 찾지 못했어요"),
        };
    }
    let windows = |count: usize| if count == 1 { "one window".to_owned() } else { format!("{count} windows") };
    match (refused, gone) {
        (refused, 0) => format!("Windows did not let {} move", windows(refused)),
        (0, gone) => format!("{} could not be found", windows(gone)),
        (refused, gone) => format!("Windows did not let {} move, {} could not be found", windows(refused), windows(gone)),
    }
}

/// After a desk was laid out, with the same numbers.
pub fn laid_out_but(refused: usize, gone: usize) -> String {
    match (refused + gone, is_korean()) {
        (0, _) => laid_out().to_owned(),
        (_, true) => format!("책상을 다시 펼쳤지만 {}", arranged_but(refused, gone)),
        (_, false) => format!("{}. {}", laid_out(), arranged_but(refused, gone)),
    }
}

/// 5개 남음.
pub fn left(count: usize) -> String {
    if is_korean() { format!("{count}개 남음") } else { format!("{count} left") }
}

/// 음량 62 퍼센트.
pub fn volume(part: f32, muted: bool) -> String {
    let percent = percent(part);
    match (is_korean(), muted) {
        (true, true) => format!("음량 {percent}%, 음소거"),
        (true, false) => format!("음량 {percent}%"),
        (false, true) => format!("Volume {percent}%, muted"),
        (false, false) => format!("Volume {percent}%"),
    }
}

/// The sounds of a landscape.
pub fn sounds_of(landscape: &str) -> String {
    if is_korean() { format!("{landscape} 소리") } else { format!("{landscape} sounds") }
}

pub fn play_or_pause(what: &str, playing: bool) -> String {
    let does = if playing { pause() } else { play() };
    if is_korean() { format!("{what} {does}") } else { format!("{does} {what}") }
}

/// Which part of the day an hour belongs to.
fn part_of_day(hour: u16) -> &'static str {
    match hour % 24 {
        0..=5 => either("새벽", "the early hours"),
        6..=8 => either("아침", "the morning"),
        9..=11 => either("오전", "late morning"),
        12..=16 => either("낮", "the afternoon"),
        17..=20 => either("저녁", "the evening"),
        _ => either("밤", "the night"),
    }
}

/// One sentence about rain or snow in the hours to come. The hours count from midnight of today.
pub fn wet(thing: &str, from: Option<u16>, until: Option<u16>) -> String {
    let (from, until) = (from.map(part_of_day), until.map(part_of_day));
    match (is_korean(), from, until) {
        (true, None, None) => format!("계속 {thing} 소식이 있어요"),
        (true, None, Some(until)) => format!("{until}까지 {thing} 소식이 있고 그 뒤에 개요"),
        (true, Some(from), Some(until)) if from != until => format!("{from}부터 {until}까지 {}", comes(thing)),
        (true, Some(from), _) => format!("{from}에 {}", comes(thing)),
        (false, None, None) => format!("{thing} all day"),
        (false, None, Some(until)) => format!("{thing} until {until}, then it clears up"),
        (false, Some(from), Some(until)) if from != until => format!("{thing} from {from} until {until}"),
        (false, Some(from), _) => format!("{thing} in {from}"),
    }
}

/// 비가 와요, 눈이 와요.
fn comes(thing: &str) -> String {
    let closed =
        thing.chars().last().is_some_and(|last| ('가'..='힣').contains(&last) && !(last as u32 - 0xAC00).is_multiple_of(28));
    format!("{thing}{} 와요", if closed { "이" } else { "가" })
}

pub fn dry(clear: bool) -> &'static str {
    if clear {
        either("오늘은 내내 맑아요", "Clear all day")
    } else {
        either("오늘은 구름이 지나가요", "Clouds pass by today")
    }
}

/// Selecting a language is global, so tests that do it take turns.
#[cfg(test)]
pub(crate) fn speak(language: Language) -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let turn = TURN.lock().unwrap_or_else(|broken| broken.into_inner());
    language.select();
    turn
}

pub fn provider(service: tsuta_agenda::Service) -> &'static str {
    match service {
        tsuta_agenda::Service::Google => either("Google 캘린더", "Google Calendar"),
        tsuta_agenda::Service::Kakao => either("톡캘린더", "KakaoTalk Calendar"),
    }
}

pub fn calendar_trouble(problem: tsuta_agenda::Trouble) -> &'static str {
    use tsuta_agenda::Trouble::*;
    match problem {
        Offline => either("인터넷 연결을 확인해 주세요", "Check your internet connection."),
        Refused => either("다시 연결하고 캘린더 접근을 허용해 주세요", "Connect again and allow calendar access."),
        WrongKeys => either("앱 키와 리다이렉트 주소를 확인해 주세요", "Check your app keys and redirect URI."),
        SignedOut => either("로그인이 만료돼 다시 연결해 주세요", "Your session ended. Connect again."),
        NotAllowed => either("캘린더 API와 접근 권한을 확인해 주세요", "Check the calendar API and permissions."),
        Gone => either(
            "다른 곳에서 바뀐 일정이라 최신 내용을 확인해 주세요",
            "The event changed elsewhere. Check the latest version.",
        ),
        Busy => either("요청이 많아 잠시 후 다시 연결할게요", "Too many requests. We’ll retry shortly."),
        Other => either("잠시 후 다시 시도해 주세요", "Try again in a moment."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_days_read_like_in_the_pictures() {
        let _turn = speak(Language::Korean);
        let date = Date { year: 2026, month: 12, day: 24 };
        assert_eq!((clock(18 * 60 + 24), day_short(date)), ("오후 6:24".into(), "12월 24일 목".into()));
        assert_eq!((clock(0), clock(12 * 60 + 5)), ("오전 12:00".into(), "오후 12:05".into()));
        assert_eq!((clock_words(895), clock_words(540)), ("오후 2시 55분".into(), "오전 9시".into()));
        assert_eq!((length(73), length(120), length(9)), ("1시간 13분".into(), "2시간".into(), "9분".into()));
    }

    #[test]
    fn the_sky_gets_one_sentence() {
        let _turn = speak(Language::Korean);
        assert_eq!(wet("비", Some(18), Some(23)), "저녁부터 밤까지 비가 와요");
        assert_eq!(wet("눈", Some(7), None), "아침에 눈이 와요");
    }
}
