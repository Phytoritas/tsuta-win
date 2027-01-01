//! Everything the screens show, in one place, and everything they can ask for. A screen reads [State] and sends
//! [Command]. Only the engines change the state, so all screens always agree.

use crate::menu::Menu;
use crate::notes::Notes;
use crate::scenery::{Scene, Scenery};
use crate::screens::Screen;
use crate::settings::{Settings, ThemeChoice};
use crate::updates::{Updates, Version};
use crate::weather::{City, Weather};
use crate::words;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use trellis_files::api::{Picture, Preview, ThumbnailKey};
use tsuta_index::{Answer, Date, Moment};
use tsuta_shell::system::input::InputState;
use tsuta_shell::system::load::LoadState;
use tsuta_shell::system::media::{Buttons, MediaWish};
use tsuta_shell::system::network::NetworkState;
use tsuta_shell::system::power::PowerState;
use tsuta_shell::system::quiet::Quiet;
use tsuta_shell::system::sound::Output;
use tsuta_shell::system::tray::TrayWish;
use tsuta_shell::tidy::Layout;
use tsuta_shell::windows::Start;
use tsuta_shell::workspace::desks::Desk as PutAway;
use tsuta_shell::{Monitor, Rect as Pixels, WindowId};
use tsuta_ui::desk::Ground;
use tsuta_ui::emblems::Tone;
use tsuta_ui::icons::Icon;
use tsuta_ui::theme::{DESK_DARK, DESK_LIGHT, Desk};

/// A program in the bar, with its open windows.
#[derive(Clone, Debug, Default)]
pub struct App {
    /// Windows and icons with the same key belong together.
    pub key: String,
    pub name: String,
    pub icon: Option<Arc<Picture>>,
    /// The shell identity used to ask for this program's Jump List.
    pub program: Option<Arc<tsuta_shell::windows::Program>>,
    /// Its place among the pinned programs.
    pub pin: Option<usize>,
    /// In the order they were opened.
    pub windows: Vec<Open>,
    /// It wants the user to look, but has hidden the window.
    pub calls: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Open {
    pub id: WindowId,
    pub process: u32,
    pub title: String,
    pub minimized: bool,
    /// A stronger program owns it. Even a minimized window cannot be offered for placement.
    pub held: bool,
    pub active: bool,
    /// The program wants the user to look.
    pub attention: bool,
    /// On the virtual desktop that is shown.
    pub here: bool,
    /// The monitor by its handle.
    pub monitor: isize,
}

impl App {
    pub fn is_active(&self) -> bool {
        self.windows.iter().any(|window| window.active)
    }

    pub fn wants_attention(&self) -> bool {
        self.calls || self.windows.iter().any(|window| window.attention)
    }

    /// Trellis is shown as a folder of its own look.
    pub fn is_trellis(&self) -> bool {
        self.key.ends_with("tsuta-trellis.exe")
    }
}

/// A UI provider may only know an ordinal. Keep meaningful names such as "Icon Studio 2".
pub(crate) fn display_name(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| {
        if line.is_empty() {
            return false;
        }
        let Some((prefix, suffix)) = line.split_once(char::is_whitespace) else { return true };
        let number = suffix.trim().trim_start_matches('#').trim();
        !(matches!(prefix, "아이콘" | "앱") || prefix.eq_ignore_ascii_case("icon") || prefix.eq_ignore_ascii_case("app"))
            || !number.chars().all(|c| c.is_ascii_digit())
    })
}

impl Open {
    pub(crate) fn caption<'a>(&'a self, application: Option<&'a str>) -> &'a str {
        display_name(&self.title).or_else(|| application.and_then(display_name)).unwrap_or(crate::words::untitled())
    }
}

/// An icon that a program without a window keeps beside the clock.
#[derive(Clone, Debug)]
pub struct TrayIcon {
    pub id: String,
    pub key: Option<String>,
    pub promoted: bool,
    pub name: String,
    pub look: Look,
    /// Its picture has only one grey tone, so it is shown in the colour of the text.
    pub plain: bool,
    /// Its program wants the user to look.
    pub calls: bool,
}

/// What a media player plays.
#[derive(Clone, Debug)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub app: String,
    pub cover: Option<Arc<Picture>>,
    pub playing: bool,
    pub length: Duration,
    pub can: Buttons,
    /// Where it was at a moment. It goes on by the clock.
    pub place: (Duration, Instant),
}

impl Song {
    pub fn position(&self, now: Instant) -> Duration {
        let moved = if self.playing { now.saturating_duration_since(self.place.1) } else { Duration::ZERO };
        let position = self.place.0 + moved;
        if self.length.is_zero() { position } else { position.min(self.length) }
    }
}

/// How something is drawn that may have a picture of its own.
#[derive(Clone, Debug)]
pub enum Look {
    Icon(Icon),
    Picture(Arc<Picture>),
}

/// The volume of one program, from 0 to 1.
#[derive(Clone, Debug)]
pub struct Voice {
    pub id: String,
    pub name: String,
    pub look: Look,
    pub volume: f32,
    pub muted: bool,
    pub sounding: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Sounds {
    /// None without any output.
    pub output: Option<String>,
    pub outputs: Vec<Output>,
    pub volume: f32,
    pub muted: bool,
    pub voices: Vec<Voice>,
}

#[derive(Clone, Debug)]
pub enum Copied {
    Text,
    Link,
    Colour([u8; 3]),
    Files,
    Picture(Arc<Picture>),
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub id: u64,
    pub kind: Copied,
    /// One line.
    pub title: String,
    /// Where it was copied from.
    pub from: String,
    pub pinned: bool,
    pub copied: Option<Moment>,
    /// The whole text or the address of a link, up to [crate::engines::MOST_WORDS] letters. Empty for others.
    pub words: Arc<str>,
    pub files: Vec<PathBuf>,
    /// Of a picture, in pixels.
    pub size: Option<(u32, u32)>,
}

#[derive(Clone, Debug, Default)]
pub struct Find {
    /// The answer to the newest question that has one.
    pub answer: Option<Arc<Answer>>,
    /// The number of the newest question, which its answer will have.
    pub asked: u64,
    /// Entries that are known.
    pub known: usize,
    /// Folders are still being read, so something may be missing.
    pub reading: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Tidying {
    /// The layout that was used last.
    pub layout: Option<Layout>,
    pub main_right: bool,
    /// The part of the width for the main window in the wide layout. None for the usual one.
    pub main_share: Option<f32>,
    /// The screens in Windows order, including those without a bar.
    pub monitors: Vec<Monitor>,
    /// Where the front window was before the bar took the keys.
    pub front: Option<isize>,
    /// Where the board starts this time.
    pub start: Option<isize>,
    /// Last layout by the lasting name of the monitor.
    pub layouts: HashMap<String, Layout>,
    /// Windows in order of use, across all screens.
    pub windows: Vec<WindowId>,
    /// Windows of stronger programs, which Windows does not let us move.
    pub held: Vec<WindowId>,
    /// Where they would go, in pixels of the screen. Answers [Command::TryLayout].
    pub frames: Option<(Layout, Vec<Pixels>)>,
    pub on_top: Vec<WindowId>,
    /// Our own windows do not appear in recordings.
    pub sharing: bool,
    /// Arrangements that can be taken back.
    pub undo: usize,
}

impl State {
    pub fn screen_of(&self, window: WindowId) -> Option<isize> {
        self.apps.iter().flat_map(|app| &app.windows).find(|open| open.id == window && !open.minimized).map(|open| open.monitor)
    }

    pub fn order_on(&self, layout: Layout, monitor: isize) -> tsuta_shell::tidy::Order {
        let tidy = &self.tidying;
        let windows =
            tidy.windows.iter().copied().filter(|id| !tidy.on_top.contains(id) && self.screen_of(*id) == Some(monitor)).collect();
        tsuta_shell::tidy::Order { layout, monitor, main_right: tidy.main_right, main_share: tidy.main_share, windows }
    }

    pub fn first_screen(&self) -> isize {
        self.tidying.windows.iter().find_map(|id| self.screen_of(*id)).unwrap_or_default()
    }
}

/// A day as pieces of work that go on in lanes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DayView {
    pub lanes: Vec<String>,
    /// In the order of time.
    pub works: Vec<Work>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
    pub lane: usize,
    /// Hours since midnight.
    pub from: f32,
    pub to: f32,
    /// The key of the program, see [State::icon].
    pub app: String,
    pub label: String,
    /// 3장 첫 문단을 쓰던 때.
    pub sentence: String,
    pub used: Vec<Used>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Used {
    pub name: String,
    pub path: Option<PathBuf>,
    pub app: String,
    pub minutes: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Days {
    pub recording: bool,
    /// The day that is shown.
    pub date: Option<Date>,
    pub view: Arc<DayView>,
    /// Days with a record, oldest first.
    pub days: Vec<Date>,
}

pub struct State {
    pub now: Moment,
    pub dark: bool,
    pub ground: Ground,
    pub settings: Settings,
    /// Whether Windows starts this program. None while it is only tried and must not change anything of Windows.
    pub starts: Option<bool>,
    pub takeover: Option<tsuta_takeover::State>,
    pub changing_windows: bool,
    /// The Tsuta Trellis that came with this program.
    pub trellis: Option<PathBuf>,
    /// The screens that are open.
    pub open: Vec<Screen>,
    /// The monitor whose bar has no ground of its own, because a sheet lies under it.
    pub melted: Option<isize>,
    /// Pinned programs first, then the others in the order they were opened.
    pub apps: Vec<App>,
    pub session: crate::session::Session,
    pub(crate) switches: crate::screens::switcher::Switches,
    pub(crate) split: Option<crate::screens::snap::Split>,
    /// Icons by the key of their program.
    pub icons: HashMap<String, Arc<Picture>>,
    /// The programs beside the clock, including those behind the arrow.
    pub tray: Vec<TrayIcon>,
    /// Windows has more of them behind an arrow.
    pub hides_icons: bool,
    pub tray_attention: bool,
    pub song: Option<Song>,
    pub sounds: Sounds,
    pub links: tsuta_shell::system::links::Links,
    pub network: NetworkState,
    pub power: Option<PowerState>,
    pub input: Option<InputState>,
    /// None until it was measured.
    pub load: Option<LoadState>,
    /// Reserve the gauge until the card worker has checked the hardware.
    pub graphics_available: bool,
    pub programs: crate::screens::load::Programs,
    pub alerts: crate::alerts::Inbox,
    pub updates: Updates,
    pub quiet: Quiet,
    /// Pinned clips first, then the newest.
    pub clips: Vec<Clip>,
    pub notes: Notes,
    pub calendars: crate::calendars::Calendars,
    pub drawer: Vec<crate::drawer::Thing>,
    pub moments: crate::moments::Moments,
    pub weather: Option<Weather>,
    pub scenery: Scenery,
    pub find: Find,
    /// None means that a file has no picture of its own.
    pub thumbnails: HashMap<ThumbnailKey, Option<Arc<Picture>>>,
    /// Answers [Command::Preview].
    pub preview: Option<Arc<Preview>>,
    pub tidying: Tidying,
    /// Newest first.
    pub desks: Vec<PutAway>,
    pub day: Days,
    /// What the menu, the message at the lower edge and the preview show.
    pub menu: Menu,
    pub(crate) desktop: Option<Arc<tsuta_shell::desk_menu::Menu>>,
    pub notice: String,
    pub banner: Option<tsuta_shell::system::alerts::Banner>,
    pub hint: Option<Hint>,
    /// The pointer is over the preview, so it stays.
    pub hint_held: bool,
    /// How loud a sound of the scene is right now, from 0 to 1, by its place in the scene.
    pub level: Rc<dyn Fn(usize) -> f32>,
}

impl State {
    /// An icon behind the arrow has a new picture, or its program wants the user to look.
    pub fn hidden_icons_call(&self) -> bool {
        let shown = self.tray_pins();
        let hidden = |icon: &TrayIcon| !shown.iter().any(|pin| pin.id == icon.id);
        self.tray_attention || self.tray.iter().any(|icon| icon.calls && hidden(icon))
    }

    /// Keep deliberate pins in the order chosen, followed by Windows' defaults.
    pub fn tray_pins(&self) -> Vec<&TrayIcon> {
        let pins = &self.settings.tray_pins;
        let mut shown: Vec<_> = self
            .tray
            .iter()
            .filter(|icon| {
                icon.key
                    .as_ref()
                    .map_or(icon.promoted, |key| pins.contains(key) || icon.promoted && !self.settings.tray_hidden.contains(key))
            })
            .collect();
        if !pins.is_empty() {
            shown.sort_by_key(|icon| {
                icon.key.as_ref().and_then(|key| pins.iter().position(|pin| pin == key)).unwrap_or(pins.len())
            });
        }
        shown
    }

    /// The newer version the user wants to hear about. Like all news it stays away while the screen is shared.
    pub fn new_version(&self) -> Option<Version> {
        self.updates.news().filter(|_| self.settings.update_news && !self.tidying.sharing)
    }

    /// Nobody has answered the card of the first start yet. A program that is only tried does not ask.
    pub fn is_new(&self) -> bool {
        self.starts.is_some() && !self.settings.welcomed
    }

    pub fn new(now: Moment, settings: Settings, notes: Notes) -> State {
        let scenery = settings.scenery.clone().unwrap_or_default().mended();
        State {
            now,
            dark: false,
            ground: Ground::Glass,
            settings,
            starts: None,
            takeover: None,
            changing_windows: false,
            trellis: None,
            open: Vec::new(),
            melted: None,
            apps: Vec::new(),
            session: Default::default(),
            switches: Default::default(),
            split: None,
            icons: HashMap::new(),
            tray: Vec::new(),
            hides_icons: false,
            tray_attention: false,
            song: None,
            sounds: Sounds::default(),
            links: Default::default(),
            network: NetworkState::default(),
            power: None,
            input: None,
            load: None,
            graphics_available: true,
            programs: Default::default(),
            alerts: Default::default(),
            updates: Updates::default(),
            quiet: Quiet::Off,
            clips: Vec::new(),
            notes,
            calendars: Default::default(),
            drawer: Vec::new(),
            moments: Default::default(),
            weather: None,
            scenery,
            find: Find::default(),
            thumbnails: HashMap::new(),
            preview: None,
            tidying: Tidying::default(),
            desks: Vec::new(),
            day: Days::default(),
            menu: Menu::default(),
            desktop: None,
            notice: String::new(),
            banner: None,
            hint: None,
            hint_held: false,
            level: Rc::new(|_| 0.0),
        }
    }

    pub fn desk(&self) -> &'static Desk {
        if self.dark { &DESK_DARK } else { &DESK_LIGHT }
    }

    pub fn is_open(&self, screen: Screen) -> bool {
        self.open.contains(&screen)
    }

    /// Whether the bar of this monitor is one piece with the sheet under it.
    pub fn melts(&self, monitor: isize) -> bool {
        self.melted == Some(monitor)
    }

    pub fn app(&self, key: &str) -> Option<&App> {
        self.apps.iter().find(|app| app.key == key)
    }

    pub fn icon(&self, key: &str) -> Option<&Arc<Picture>> {
        self.icons.get(key)
    }

    /// The window title, falling back to the same name as its taskbar button.
    pub fn title(&self, window: WindowId) -> &str {
        self.apps
            .iter()
            .find_map(|app| app.windows.iter().find(|open| open.id == window).map(|open| open.caption(Some(&app.name))))
            .unwrap_or(words::untitled())
    }
}

/// What the small preview beside the bar shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hint {
    /// The windows of the program with this key.
    App(String),
    Words(String),
}

/// What changed, so that a screen paints only when it shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum What {
    Clock,
    Settings,
    Language,
    /// A screen opened or closed.
    Screens,
    Switcher,
    Snap,
    Windows,
    VirtualDesktops,
    /// The icon of a program arrived.
    Icons,
    Tray,
    Song,
    Sounds,
    Network,
    Power,
    Input,
    Load,
    Programs,
    Alerts,
    /// What is known of a newer version.
    Updates,
    Quiet,
    Clips,
    Notes,
    Calendars,
    Drawer,
    Moments,
    Weather,
    Scenery,
    Find,
    /// Thumbnails or the preview.
    Files,
    Tidying,
    Desks,
    Day,
}

/// Which part of a screen to begin with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Part {
    #[default]
    Usual,
    Peek {
        window: WindowId,
        monitor: isize,
        frame: Pixels,
        minimized: bool,
    },
    Settings(crate::screens::settings::Page),
    Search,
    Run,
    Processor,
    Memory,
    Graphics,
    Startup,
    Bluetooth,
    PairedDevice(u64),
    WifiNetwork(u64),
    Weather,
    Music,
    Clips,
    Notes,
    Calendar,
    Desks,
    Day,
}

/// Everything a screen can ask for. Nothing here waits, the result comes as a change of the state.
#[derive(Clone, Debug)]
pub enum Command {
    // Screens.
    Shortcut(tsuta_shell::Shortcut),
    Open(Screen, Part),
    /// Closes it when it shows this part already.
    Toggle(Screen, Part),
    Close(Screen),
    CloseAll,
    /// Opens a menu at the place that was pressed.
    Menu(Menu),
    DesktopMenu(Box<tsuta_shell::desk_menu::Menu>),
    DesktopAction(tsuta_shell::desk_menu::Action),
    DesktopChoice(Arc<trellis_actions::desktop::Menu>, u32, (i32, i32)),
    DesktopVerb(Box<trellis_actions::desktop::Request>, &'static str),
    TerminalHere(PathBuf),
    /// Shows the windows of a program or a few words beside the bar. None takes it away, unless it is held.
    Hint(Option<Hint>),
    HoldHint,
    /// A short message at the lower edge.
    Say(String),
    Banner(tsuta_shell::system::alerts::Banner),
    OpenBanner(tsuta_shell::system::alerts::Banner),

    // Windows of all programs.
    Bring(WindowId),
    Minimize(WindowId),
    CloseWindow(WindowId),
    /// Every window of a program by its key.
    CloseApp(String),
    /// Another window of a program by its key.
    NewWindow(String),
    App(crate::apps::Wish),
    Start(Start),
    /// Opens a file or a folder with the program that belongs to it.
    OpenFile(PathBuf),
    /// Opens the folder a file lies in.
    OpenFolderOf(PathBuf),
    Pin(String),
    Unpin(String),
    MovePin {
        from: usize,
        to: usize,
    },

    // Music and volume.
    Media(MediaWish),
    Volume(f32),
    /// By so much, with a small display.
    VolumeBy(f32),
    Mute(bool),
    VoiceVolume {
        id: String,
        volume: f32,
    },
    VoiceMute {
        id: String,
        muted: bool,
    },
    Output(String),

    // Scenery.
    PlayScenery(bool),
    Scene(Scene),
    SceneryVolume(u8),
    /// By its place in the scene. A volume switches it on.
    SpotVolume(usize, u8),
    SpotOn(usize, bool),
    Sleep(bool),
    Duck(bool),
    Wallpaper(bool),
    /// None for the icons of Windows.
    FolderIcons(Option<Tone>),

    // Drawer. An absent destination asks for a folder.
    AddToDrawer(Vec<PathBuf>),
    AddClip(u64),
    AddContent(tsuta_shell::system::clipboard::Content, String),
    RefreshDrawer,
    RemoveThing(u64),
    OrderThing(u64, usize),
    ClearDrawer,
    Collect(Option<PathBuf>),
    Pack(Option<PathBuf>),
    DragThings(Vec<u64>),

    // Moments.
    ShowMoment(crate::moments::Moment),
    DismissMoment,
    MoveDownload {
        path: PathBuf,
        into: Option<PathBuf>,
    },
    HoldWork(crate::moments::Id, bool),
    UndoDeed(crate::moments::Id),
    ReadScreen,
    ReadArea(tsuta_ui::geometry::Rect),
    ReadPixels(Pixels),

    // Clipboard.
    PasteClip(u64),
    CopyAgain(u64),
    CopyText(String),
    PinClip(u64, bool),
    RemoveClip(u64),
    ClearClips,

    // Notes.
    AddMemo {
        title: String,
        text: String,
    },
    ChangeMemo {
        id: u64,
        title: String,
        text: String,
    },
    RemoveMemo(u64),
    AddTodo(String),
    AddTask {
        text: String,
        date: Option<Date>,
        minute: Option<u16>,
    },
    ChangeTask {
        id: u64,
        text: String,
        date: Option<Date>,
        minute: Option<u16>,
    },
    ChangeTodo(u64, String),
    TickTodo(u64, bool),
    RemoveTodo(u64),
    AddPlan {
        date: Date,
        begin: Option<u16>,
        length: u16,
        title: String,
    },
    AddAppointment {
        date: Date,
        begin: Option<u16>,
        length: u16,
        title: String,
        memo: String,
    },
    ChangePlan(crate::notes::Plan),
    Calendar(crate::calendars::Action),
    WriteTo(Option<crate::calendars::Destination>),
    RemovePlan(u64),

    // Weather.
    City(Option<City>),
    AskWeather,

    // One line.
    /// The answer appears in [State::find].
    Find {
        text: String,
        limit: usize,
    },
    StopFinding,
    /// Opens a hit and remembers it, so that it comes earlier next time.
    OpenHit(PathBuf),
    /// These appear in [State::thumbnails], and all others are called off.
    Thumbnails(Vec<ThumbnailKey>),
    /// Reads a file for [State::preview], with the longest side in pixels.
    Preview(PathBuf, u32),

    // Windows in order.
    /// Fills [Tidying::frames].
    TryLayout(Layout),
    Arrange(Layout),
    ArrangeOn(Layout, Vec<isize>),
    SendTo {
        window: WindowId,
        from: isize,
        to: isize,
    },
    MainRight(bool),
    MainShare(Option<f32>),
    UndoArrange,
    KeepOnTop(WindowId, bool),
    Share(bool),

    // Desks and the day.
    PutAway {
        name: String,
        note: String,
    },
    SaveDesk(PutAway),
    RemoveDesk(u64),
    /// Opens the chosen windows of a desk, counted in its list.
    LayOut(u64, Vec<usize>),
    Record(bool),
    ShowDay(Date),
    ForgetDay(Date),

    // Windows itself.
    System(crate::session::Action),
    EmptyBin(tsuta_shell::session::Bin),
    Tray(TrayWish),
    TrayPlaces(Vec<(String, tsuta_ui::geometry::Rect)>),
    PinTray {
        key: String,
        pin: bool,
    },
    Drives(crate::drives::Wish),
    Capture,
    Alerts,
    AlertSettings,
    AlertAccess,
    VisitAlerts(bool),
    Alert(tsuta_shell::system::alerts::Wish),
    DismissAlerts(Vec<tsuta_shell::system::alerts::Key>),
    /// Takes back the last step that cleared notifications.
    RestoreAlerts,
    /// The time to take it back is over.
    ForgetAlerts,
    Updates(crate::updates::Wish),
    /// Whether to ask for a newer version once a day.
    UpdateNews(bool),
    NetworkSettings,
    BluetoothSettings,
    LocationSettings,
    WindowsSettings,
    Link(tsuta_shell::system::links::Wish),
    SoundSettings,

    Theme(ThemeChoice),
    WindowsColours(bool),
    Gauges(bool),
    StartWithWindows(bool),
    Takeover(Vec<(tsuta_takeover::Part, bool)>),
    /// Hide the taskbar of Windows as long as this program runs.
    Instead(bool),
    NotificationShortcuts(bool),
    GroupAltTab(bool),
    Snap(bool),
    UseDesktopMenu(bool),
    SnapChanged(Box<tsuta_shell::snap::SnapChange>),
    SnapPane(Option<Pixels>, Vec<tsuta_shell::snap::Hit>),
    SnapTo {
        window: WindowId,
        monitor: isize,
        plan: tsuta_shell::snap::Plan,
        zone: usize,
        fill: bool,
    },
    SwitchThisMonitor(bool),
    Switch(tsuta_shell::Switch),
    BringHere {
        window: WindowId,
        from: isize,
        to: isize,
    },
    /// What was chosen in the card of the first start.
    Welcomed {
        starts: bool,
        instead: bool,
        wallpaper: bool,
        windows_colours: bool,
        folders: bool,
    },
    /// The code of a language, None for the one of Windows.
    Speak(Option<String>),
    OpenTrellis,
    /// Measure the load all the time, while somebody looks at it. Otherwise it is measured now and then.
    WatchLoad(bool),
    Programs(crate::screens::load::Wish),
    Quit,
}
