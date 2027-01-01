//! The real engines. They work on threads of their own and leave their news in mailboxes, and here the news become
//! the state. Nothing in this file waits for a disk, a network or another program.

mod alerts;
mod apps;
mod calendars;
mod colours;
mod folders;
mod links;
mod personal;
mod programs;
mod tasks;
mod updates;
mod wallpaper;
use crate::engine::{Attention, Engine, Reply};
use crate::screens::Screen;
use crate::settings::{Files as Kept, Settings};
use crate::state::*;
use crate::weather::{self, Forecast};
use crate::when;
use crate::{deeds, words};
pub use colours::{forget_colours, show_colours, try_colours};
pub use folders::{REMOVE_FOLDER_ICONS, SET_UP_FOLDER_ICONS, forget_folder_icons, remove_folder_icons, set_up_folder_icons};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use trellis_files::Files;
use trellis_files::api::{FilesEvent, PageKey, Picture, Preview, PreviewBody, PreviewId, Thumbnail};
use tsuta_audio::Player;
use tsuta_index::{Apps, Ask, Date, Finder, Folders, local_now};
use tsuta_shell::bars::{BarChange, Mode};
use tsuta_shell::startup::Startup;
use tsuta_shell::system::clipboard::{self, Content};
use tsuta_shell::system::load::LoadWatch;
use tsuta_shell::system::media::{MediaChange, Progress, Track};
use tsuta_shell::system::sound::{SoundState, SoundWish};
use tsuta_shell::system::tray::{self, TrayWish};
use tsuta_shell::tidy::{TidyChange, is_held};
use tsuta_shell::windows::{Action, Look as Seen, Pin, Pins, Program, Start, Target, WindowChange};
use tsuta_shell::workspace::day;
use tsuta_shell::workspace::desks::{DeskChange, Outcome};
use tsuta_shell::{Event, Mailbox, Options, Rect as Pixels, Service, Shell, WindowId};
use tsuta_ui::icons::Icon;
pub use wallpaper::{forget_wallpaper, former_wallpaper, prepare_desktop};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR, w};

/// The name in the list of the programs that start with Windows.
pub const PROGRAM: &str = "Tsuta Win";

/// Tray reconciliation is independent of the visible meters.
const TRAY_EVERY: Duration = Duration::from_secs(20);
/// After a question without an answer the weather waits so long.
const WEATHER_AGAIN: Duration = Duration::from_secs(10 * 60);
/// Letters of a clip that a screen gets at most.
pub const MOST_WORDS: usize = 4_000;
/// Letters of a clip that are shown in one line.
const LETTERS: usize = 200;

/// Services that listen from the start. The others begin when somebody needs them.
// Do not race the first desktop frame and icon view for COM and drivers.
// Keep input, foreground changes and notification history live from the start.
const STATUS: [Service; 5] = [Service::Media, Service::Sound, Service::Network, Service::Power, Service::Quiet];
const SERVICES: [Service; 6] =
    [Service::Windows, Service::Input, Service::Clipboard, Service::Alerts, Service::Downloads, Service::Trellis];

// Virtual Desktop items carry a parsing name, not an executable. Accept only
// exact catalog matches, never another namespace or children of these roots.
pub(crate) fn virtual_settings(name: &str) -> Option<crate::session::Action> {
    if !name.starts_with("::{") && !name.get(..6).is_some_and(|prefix| prefix.eq_ignore_ascii_case("shell:")) {
        return None;
    }
    deeds::windows::settings_command(name)
}

fn launch_settings(start: &Start) -> Option<crate::session::Action> {
    use crate::session::Action;
    if !start.arguments.is_empty() || start.folder.is_some() {
        return None;
    }
    let id = match &start.target {
        Target::File(path) if path.is_absolute() => {
            let action = crate::session::known_tool(path)?;
            return crate::screens::settings::destination(&Command::System(action)).map(|_| action);
        }
        Target::File(path) => path.to_str()?,
        Target::App(id) if id.eq_ignore_ascii_case("Microsoft.Windows.ControlPanel") => return Some(Action::Tool("control.exe")),
        Target::App(id) => id.as_str(),
    };
    virtual_settings(id).or_else(|| tsuta_takeover::settings::page(id).and_then(crate::screens::settings::action_for_uri))
}

const PHONE_LINK: &str = "Microsoft.YourPhone_8wekyb3d8bbwe!App";

/// Windows fails to start these without Explorer. A window that is still open can be shown.
const BROUGHT_WHEN_OPEN: [&str; 5] = [
    PHONE_LINK,
    "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic",
    "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
    "Microsoft.WindowsStore_8wekyb3d8bbwe!App",
    "RealtekSemiconductorCorp.RealtekAudioControl_dt26b99r8h8gj!App",
];

/// The processes which put the icon of Phone Link beside the clock.
fn is_phone_link(application: Option<&str>) -> bool {
    application
        .is_some_and(|stem| ["PhoneExperienceHost", "YourPhoneAppProxyHost"].iter().any(|host| host.eq_ignore_ascii_case(stem)))
}

/// News of everything that is no service of the shell.
enum News {
    Takeover {
        request: usize,
        applied: Option<std::io::Result<()>>,
        actual: Option<tsuta_takeover::State>,
    },
    Desktops(tsuta_shell::desktops::Desktops),
    SleepChoices(bool, bool),
    SettingsPage(crate::session::Action),
    SystemFailed,
    BinEmptied,
    Ejected(String, Result<(), tsuta_shell::system::drives::Busy>),
    Programs(programs::Update),
    Calendar(tsuta_agenda::News),
    Index(tsuta_index::Event),
    FinderClosed,
    Scenery(tsuta_audio::Event),
    Wallpaper(usize, Result<bool, ()>),
    /// False when the user did not allow it.
    FolderIcons(usize, Result<bool, ()>),
    ColoursFailed(usize),
    Files(FilesEvent),
    Weather(Option<Forecast>),
    /// The latest release. None when nobody could tell.
    Updates(Option<crate::updates::Version>),
    AlertIcon(u64, String, Option<Arc<Picture>>),
    AlertAccess(u64, Result<(), tsuta_shell::system::alerts::Problem>),
    Look {
        key: String,
        look: Seen,
    },
    Frames(tsuta_shell::tidy::Layout, Vec<Pixels>),
    Day {
        date: Date,
        view: DayView,
        days: Vec<Date>,
    },
    /// From the taskbar of Windows, for the first start.
    Pins(Vec<Pin>),
    Pasted(clipboard::Paste),
    Task(tasks::Update),
    ClipForDrawer(Option<clipboard::Clip>),
    ShowPath(PathBuf),
    DesktopCreated(PathBuf),
    NotStarted,
    NotOpened,
    AppFailed(crate::apps::Failure),
    NotSaved,
    /// Trellis did not become the program for folders.
    FoldersStay,
}

/// Like the mailbox of the shell, and with the same message.
#[derive(Clone)]
struct Post {
    news: Arc<Mutex<Vec<News>>>,
    window: WindowId,
    message: u32,
}

impl Post {
    fn put(&self, news: News) {
        let mut waiting = self.news.lock().unwrap_or_else(PoisonError::into_inner);
        // Multiple launchers may request the same page while a frame is
        // being composed. The newest destination wins, without queuing up
        // history entries or a series of window activations.
        if let News::SettingsPage(action) = news
            && let Some(News::SettingsPage(last)) = waiting.last_mut()
        {
            *last = action;
            return;
        }
        waiting.push(news);
        if waiting.len() == 1 {
            let _ = unsafe { PostMessageW(Some(self.window.handle()), self.message, WPARAM(0), LPARAM(0)) };
        }
    }

    fn take(&self) -> Vec<News> {
        std::mem::take(&mut *self.news.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

type Errand = Box<dyn FnOnce() + Send>;
type SettingsRoute = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub struct Engines {
    _settings_route: Option<SettingsRoute>,
    _desktops: Option<tsuta_shell::desktops::Watch>,
    home: PathBuf,
    mail: Mailbox,
    post: Post,
    shell: Shell,
    kept: Kept,
    tasks: tasks::Tasks,
    to: clipboard::Destination,
    pins: Vec<Pin>,
    /// The user never had any, so those of Windows are taken over.
    no_pins_yet: bool,
    /// Small slow things, one after the other. The thread ends with the sender.
    errands: Sender<Errand>,
    /// Programs that were seen, by the key they have in the state.
    programs: HashMap<String, Arc<Program>>,
    /// Keys whose icon was asked for.
    asked: HashSet<String>,
    names: HashMap<String, String>,
    /// All windows, the one that was used last first.
    recent: Vec<WindowId>,
    /// Whether these windows belong to stronger programs.
    held: HashMap<WindowId, bool>,
    side: u32,
    track: Option<Track>,
    cover: Option<Arc<Picture>>,
    tray: Vec<tray::TrayIcon>,
    /// A window opened or closed since the icons beside the clock were read.
    programs_moved: bool,
    /// Nobody can see the bar.
    away: bool,
    progress: Option<Progress>,
    sound: SoundState,
    player: Option<Rc<Player>>,
    wallpaper: Arc<std::sync::atomic::AtomicUsize>,
    wall_busy: bool,
    wall_pending: bool,
    folder_icons: Arc<std::sync::atomic::AtomicUsize>,
    desktop_folders: Option<folders::Watch>,
    colours: colours::Colours,
    agenda: Option<tsuta_agenda::Agenda>,
    key_clips: calendars::KeyClips,
    attending: bool,
    finder: Option<Finder>,
    closing_finder: bool,
    next_find: Option<(String, usize)>,
    windows_request: usize,
    windows_pane: bool,
    files: Option<Files>,
    preview: Option<PreviewId>,
    preview_edge: u32,
    bars: Vec<BarChange>,
    /// Windows of the desk being laid out that did not come back, and those Windows did not let us move.
    missed: usize,
    held_back: usize,
    forecast: Option<Forecast>,
    weather_asked: Option<Instant>,
    /// The user has just chosen a city and wants to know when that fails.
    weather_wanted: bool,
    /// From then on GitHub may be asked for a newer version.
    updates_at: Instant,
    tray_at: Instant,
    watch: Option<LoadWatch>,
    program_watch: programs::Watch,
    /// Somebody points at the rings.
    watched: bool,
    screen_on: bool,
    /// Somebody could see a prompt when news came last.
    present: bool,
    keeps_room: bool,
    pub keys: bool,
    /// None while the program is only tried.
    startup: Option<Startup>,
}

impl Engines {
    /// Reads the settings. The message goes to the window whenever there is news. With keeps_room the bars get a
    /// place of their own on every monitor.
    pub fn start(
        window: HWND,
        message: u32,
        home: &Path,
        mut options: Options,
        keeps_room: bool,
    ) -> std::io::Result<(Engines, State)> {
        std::fs::create_dir_all(home)?;
        let window = WindowId(window.0 as isize);
        let post = Post { news: Arc::default(), window, message };
        let (mail, sink) = Mailbox::new(window, message);
        let own = post.clone();
        let (mut kept, settings, notes) = Kept::open(home, move || own.put(News::NotSaved));
        let mut state = State::new(local_now(), settings, notes);
        state.switches.keys = Some(tsuta_shell::SwitchKeys::new(mail.clone(), window, message));
        let startup = if personal::allowed(keeps_room) { Startup::of_this(PROGRAM) } else { None };
        state.starts = startup.as_ref().map(Startup::is_on);
        let beside = std::env::current_exe().map(|program| program.with_file_name("tsuta-trellis.exe"));
        state.trellis = beside.ok().filter(|program| program.is_file());
        match options.bars.mode {
            Mode::Beside if state.settings.instead => options.bars.mode = Mode::Instead,
            mode => state.settings.instead = mode == Mode::Instead,
        }
        let mut shell = Shell::new(home, options, sink);
        if keeps_room && tsuta_shell::desktop::active() {
            // Progman already belongs to us. Reserve the work areas and let
            // the tray answer clients while the drawing device is created.
            // Placement events queue in the mailbox until the host is ready.
            shell.start(Service::Bars);
        }
        state.moments.folders = kept.download_folders();
        state.updates = kept.updates();
        let colours = colours::Colours::new(home, keeps_room);
        let pins = Pins::open(home);
        let (errands, waiting) = channel::<Errand>();
        std::thread::Builder::new().name("errands".to_owned()).stack_size(512 * 1024).spawn(move || {
            use windows::Win32::System::Com::*;
            let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            waiting.into_iter().for_each(|errand| errand());
            if entered {
                unsafe { CoUninitialize() }
            }
        })?;
        let real = personal::allowed(keeps_room && state.starts.is_some());
        state.session.real = real;
        let report = post.clone();
        let settings_route = (keeps_room || tsuta_shell::desktop::active()).then(|| {
            let post = post.clone();
            tsuta_shell::desktop::on_settings(move |uri| {
                let Some(action) = crate::screens::settings::action_for_uri(uri).or_else(|| virtual_settings(uri)) else {
                    return false;
                };
                post.put(News::SettingsPage(action));
                true
            })
        });
        let mut engines = Engines {
            _settings_route: settings_route,
            _desktops: (real && !tsuta_shell::desktop::active())
                .then(|| tsuta_shell::desktops::Watch::start(move |desks| report.put(News::Desktops(desks))))
                .flatten(),
            home: home.to_owned(),
            mail,
            post,
            shell,
            kept,
            tasks: Default::default(),
            to: Default::default(),
            pins: pins.list().to_vec(),
            no_pins_yet: pins.is_new(),
            errands,
            programs: HashMap::new(),
            asked: HashSet::new(),
            names: HashMap::new(),
            recent: Vec::new(),
            held: HashMap::new(),
            side: 32,
            track: None,
            cover: None,
            tray: Vec::new(),
            programs_moved: false,
            away: false,
            progress: None,
            sound: SoundState::default(),
            player: None,
            wallpaper: Arc::default(),
            wall_busy: false,
            wall_pending: personal::allowed(keeps_room) && wallpaper::pending(home),
            folder_icons: Arc::default(),
            desktop_folders: None,
            colours,
            agenda: None,
            key_clips: calendars::KeyClips::default(),
            attending: false,
            finder: None,
            closing_finder: false,
            next_find: None,
            windows_request: 0,
            windows_pane: false,
            files: None,
            preview: None,
            preview_edge: 0,
            bars: Vec::new(),
            missed: 0,
            held_back: 0,
            forecast: weather::kept(home),
            weather_asked: None,
            weather_wanted: false,
            updates_at: Instant::now() + updates::FIRST,
            tray_at: Instant::now() + Duration::from_secs(2),
            watch: None,
            program_watch: Default::default(),
            watched: false,
            screen_on: true,
            present: true,
            keeps_room,
            keys: keeps_room,
            startup,
        };
        state.day.recording = state.settings.record_day;
        if !tsuta_shell::desktop::active() {
            engines.background(&state);
        }
        engines.list_apps(&mut state);
        engines.see_weather(&mut state);
        Ok((engines, state))
    }

    // Leave icon enumeration and the first bar frame ahead of optional
    // service queries and icon maintenance, not ahead of input listeners.
    fn background(&mut self, state: &State) {
        if state.session.real {
            self.system(crate::session::Action::ReadPower, state);
            self.resume_places(state.settings.folder_icons);
            if state.settings.folder_icons.is_some() && self.desktop_folders.is_none() {
                self.follow_desktop();
            }
        }
        if self.home.join("agenda.dat").is_file() {
            self.start_agenda();
        }
    }

    // Programs.

    fn list_apps(&mut self, state: &mut State) {
        let list = self.shell.windows().map(|windows| windows.list()).unwrap_or_default();
        if let Some(running) = &self.program_watch.running {
            running.bar(&list, &self.pins);
        }
        let mut apps: Vec<App> = Vec::new();
        for (place, pin) in self.pins.iter().enumerate() {
            let key = pin.key();
            let program = match &pin.target {
                Target::App(id) => Program::new(None, Some(id.clone())),
                Target::File(path) => Program::new(Some(path.clone()), pin.window_id.clone()),
            };
            self.programs.entry(key.clone()).or_insert_with(|| Arc::new(program));
            apps.push(App { key, name: pin.name.clone(), pin: Some(place), ..App::default() });
        }
        let pinned_at = Pin::lookup(&self.pins);
        for entry in list.entries.iter().filter(|entry| entry.here) {
            let open = Open {
                id: entry.window,
                process: entry.process,
                title: entry.title.to_string(),
                minimized: entry.minimized,
                held: *self.held.entry(entry.window).or_insert_with(|| is_held(entry.window)),
                active: list.active == Some(entry.window),
                attention: entry.flashing,
                here: entry.here,
                monitor: entry.monitor,
            };
            let pinned = pinned_at(&entry.program);
            let place = pinned.or_else(|| apps.iter().position(|app| app.key == entry.program.key));
            match place {
                Some(place) => apps[place].windows.push(open),
                None => {
                    let (key, name) = (entry.program.key.clone(), entry.program.short_name());
                    apps.push(App { key, name, windows: vec![open], ..App::default() });
                }
            }
            let key = place.map_or(&entry.program.key, |place| &apps[place].key);
            self.programs.insert(key.clone(), entry.program.clone());
        }
        for call in &list.calls {
            let pinned = pinned_at(&call.program);
            if let Some(place) = pinned.or_else(|| apps.iter().position(|app| app.key == call.program.key)) {
                apps[place].calls = true;
            }
        }
        drop(pinned_at);
        let live = state.starts.is_some() && personal::allowed(self.keeps_room);
        for app in &mut apps {
            if live {
                app.program = self.programs.get(&app.key).cloned();
            }
            app.icon = state.icons.get(&app.key).cloned();
            if let Some(name) = self.names.get(&app.key).filter(|n| app.pin.is_none() && display_name(n).is_some()) {
                app.name = name.clone();
            }
            let file = self.programs.get(&app.key).and_then(|p| p.path.as_deref());
            if app.key.eq_ignore_ascii_case("com.squirrel.slack.slack") || slack_executable(file) {
                if app.name != "Slack" {
                    "Slack".clone_into(&mut app.name);
                }
            } else if display_name(&app.name).is_none() {
                app.name = file
                    .and_then(Path::file_stem)
                    .and_then(|s| s.to_str())
                    .and_then(display_name)
                    .or_else(|| app.windows.iter().find_map(|open| display_name(&open.title)))
                    .unwrap_or(words::either("앱", "Application"))
                    .to_owned();
            }
            if app.icon.is_none() && !self.asked.contains(&app.key) {
                self.ask_look(&app.key, app.windows.first().map(|open| open.id));
            }
        }
        state.apps = apps;
        self.recent.retain(|known| list.get(*known).is_some());
        self.held.retain(|known, _| list.get(*known).is_some());
        for entry in &list.entries {
            if !self.recent.contains(&entry.window) {
                self.recent.push(entry.window);
            }
        }
        // While one of our screens has the keyboard, no window is active, and the last one stays the first.
        if let Some(place) = self.recent.iter().position(|known| Some(*known) == list.active) {
            self.recent[..=place].rotate_right(1);
        }
        state.switches.recent.clone_from(&self.recent);
        state.session.windows = list.entries;
        self.choose_windows(state);
    }

    fn ask_look(&mut self, key: &str, window: Option<WindowId>) {
        let (Some(program), Some(windows)) = (self.programs.get(key), self.shell.windows()) else { return };
        self.asked.insert(key.to_owned());
        let (post, key) = (self.post.clone(), key.to_owned());
        windows.look(program.clone(), window, self.side, move |look| post.put(News::Look { key, look }));
    }

    /// The windows a layout would move, the one that was used last first. Those that are kept on top and those of
    /// stronger programs stay where they are.
    fn choose_windows(&self, state: &mut State) {
        let find = |id: &WindowId| state.apps.iter().flat_map(|app| &app.windows).find(|open| open.id == *id);
        let moves = |open: &&Open| !open.minimized && !state.tidying.on_top.contains(&open.id);
        let windows = self.recent.iter().filter_map(find).filter(moves);
        let (held, windows): (Vec<&Open>, Vec<&Open>) = windows.partition(|open| open.held);
        state.tidying.front = self.recent.iter().find_map(|id| state.screen_of(*id));
        state.tidying.windows = windows.into_iter().map(|open| open.id).collect();
        state.tidying.held = held.into_iter().map(|open| open.id).collect();
    }

    /// Changes the pins here at once and in the file on a worker.
    fn change_pins(&mut self, change: impl Fn(&mut Pins) -> std::io::Result<()> + Send + 'static) {
        let (home, post) = (self.home.clone(), self.post.clone());
        self.run(move || {
            if change(&mut Pins::open(&home)).is_err() {
                post.put(News::NotSaved);
            }
        });
    }

    fn run(&self, errand: impl FnOnce() + Send + 'static) {
        let _ = self.errands.send(Box::new(errand));
    }

    /// Opens an address that Windows itself answers.
    fn open_address(&self, address: PCWSTR) {
        let (address, post) = (unsafe { address.to_hstring() }, self.post.clone());
        self.run(move || {
            if !shell_open(&address) {
                post.put(News::NotOpened);
            }
        });
    }

    fn launch(&self, start: Start) {
        if let Some(action) = launch_settings(&start) {
            self.post.put(News::SettingsPage(action));
        } else if tsuta_shell::desktop::active() && matches!(&start.target, Target::App(id) if id.contains('!')) {
            self.launch_store_app(start);
        } else if let Some(windows) = self.shell.windows() {
            windows.start_program(start);
        } else {
            self.post.put(News::NotStarted);
        }
    }

    /// While Tsuta stands in for Explorer, Windows can take most of a minute to refuse an app.
    fn launch_store_app(&self, start: Start) {
        if let Target::App(id) = &start.target
            && start.arguments.is_empty()
            && BROUGHT_WHEN_OPEN.iter().any(|known| known.eq_ignore_ascii_case(id))
            && self.bring_app(id)
        {
            return;
        }
        let post = self.post.clone();
        match self.shell.windows() {
            Some(windows) => windows.start_store_app(start, move || post.put(News::NotStarted)),
            None => post.put(News::NotStarted),
        }
    }

    fn bring_app(&self, id: &str) -> bool {
        let Some(windows) = self.shell.windows() else { return false };
        let list = windows.list();
        let own = |entry: &&tsuta_shell::windows::Entry| {
            entry.program.app_id.as_deref().is_some_and(|known| known.eq_ignore_ascii_case(id))
        };
        let Some(entry) = list.entries.iter().rfind(own) else { return false };
        windows.bring(entry.window);
        true
    }

    fn open_file(&self, path: PathBuf) {
        // A web search is an address, never a file to show in Trellis.
        if !path.is_absolute() {
            self.launch(Start::from(Target::File(path)));
            return;
        }
        let Some(windows) = self.shell.windows() else {
            return self.post.put(News::NotOpened);
        };
        let post = self.post.clone();
        windows.open_file(path, move |result| match result {
            Ok(None) => {}
            Ok(Some(path)) => post.put(News::ShowPath(path)),
            Err(_) => post.put(News::NotOpened),
        });
    }

    fn show_path(&self, path: PathBuf) {
        use tsuta_shell::workspace::link::ToTrellis;
        if self.shell.trellis(|link| {
            if !link.is_connected() {
                return false;
            }
            link.say(ToTrellis::Show { paths: vec![path.clone()] });
            true
        }) == Some(true)
        {
            return;
        }
        let post = self.post.clone();
        self.run(move || {
            if let Some(exe) = tsuta_shell::windows::trellis_path()
                && std::process::Command::new(exe).arg(&path).spawn().is_ok()
            {
                return;
            }
            // Without Trellis, showing a file must still never execute it.
            let shown = if path.is_dir() {
                tsuta_shell::windows::leave_in_explorer(&path);
                shell_open(&HSTRING::from(path.as_os_str()))
            } else {
                tsuta_shell::windows::select_file(&path).is_ok()
            };
            if !shown {
                post.put(News::NotOpened);
            }
        });
    }

    // Sound.

    /// Programs without a window can be heard as well, and no window brings their icon.
    fn look_at_voices(&mut self, state: &State) {
        let paths: Vec<_> = self.sound.programs.iter().filter_map(|program| program.path.clone()).collect();
        for path in paths {
            let key = path.to_string_lossy().to_lowercase();
            if !state.icons.contains_key(&key) && !self.asked.contains(&key) {
                self.programs.entry(key.clone()).or_insert_with(|| Arc::new(Program::new(Some(path), None)));
                self.ask_look(&key, None);
            }
        }
    }

    fn hear(&self, state: &mut State) {
        let own = std::process::id();
        let voice = |program: &tsuta_shell::system::sound::ProgramSound| {
            let key = program.path.as_ref().map(|path| path.to_string_lossy().to_lowercase());
            let known = key.as_ref().and_then(|key| self.names.get(key).cloned());
            let short = || Program::new(program.path.clone(), None).short_name();
            let (name, look) = if program.process == own {
                (words::sound().to_owned(), Look::Icon(Icon::Waves))
            } else if program.path.is_none() {
                (words::windows_sounds().to_owned(), Look::Icon(Icon::Bell))
            } else {
                let icon = key.as_ref().and_then(|key| state.icons.get(key).cloned());
                let name = known.unwrap_or_else(|| if program.name.is_empty() { short() } else { program.name.clone() });
                (name, icon.map_or(Look::Icon(Icon::App), Look::Picture))
            };
            let (volume, muted, sounding) = (program.volume, program.muted, program.sounding);
            Voice { id: program.id.clone(), name, look, volume, muted, sounding }
        };
        state.sounds = Sounds {
            output: self.sound.output.clone(),
            outputs: self.sound.outputs.clone(),
            volume: self.sound.volume,
            muted: self.sound.muted,
            voices: self.sound.programs.iter().map(voice).collect(),
        };
    }

    fn see_song(&mut self, state: &mut State) {
        let now = Instant::now();
        state.song = self.track.as_ref().map(|track| {
            let progress = self.progress.as_ref();
            Song {
                title: track.title.clone(),
                artist: track.artist.clone(),
                app: track.app.clone(),
                cover: self.cover.clone(),
                playing: progress.is_some_and(|progress| progress.playing),
                length: progress.map_or(Duration::ZERO, |progress| progress.length),
                can: progress.map(|progress| progress.buttons).unwrap_or_default(),
                place: (progress.map_or(Duration::ZERO, |progress| progress.position(now)), now),
            }
        });
        if let Some(player) = &self.player {
            player.set_music(state.song.as_ref().is_some_and(|song| song.playing));
        }
    }

    fn wall(&mut self, state: &State) {
        use std::sync::atomic::Ordering;
        if !personal::allowed(self.keeps_room) {
            return;
        }
        let scene = state.settings.wallpaper.then_some(state.scenery.scene);
        if tsuta_shell::desktop::active() {
            // Explorer's wallpaper server is usually absent in a sign-in shell.
            // The desktop worker already follows display and work-area changes.
            tsuta_shell::desktop::set_scene(scene.map(crate::assets::original));
            self.wall_pending = false;
            return;
        }
        let (post, home, latest) = (self.post.clone(), self.home.clone(), self.wallpaper.clone());
        let number = latest.fetch_add(1, Ordering::Relaxed) + 1;
        self.wall_busy = true;
        self.run(move || {
            if latest.load(Ordering::Relaxed) == number {
                post.put(News::Wallpaper(number, wallpaper::sync(&home, scene).map_err(|_| ())));
            }
        });
    }

    /// Lets the player do what the state says. Without a loudspeaker only somebody who asked for sound hears why.
    fn play(&mut self, state: &mut State, asked: bool, reply: &mut Reply) {
        let scenery = &state.scenery;
        if self.player.is_none() && scenery.playing {
            let post = self.post.clone();
            match Player::new(move |event| post.put(News::Scenery(event))) {
                Ok(player) => {
                    player.set_music(state.song.as_ref().is_some_and(|song| song.playing));
                    self.player = Some(Rc::new(player));
                }
                Err(_) => {
                    state.scenery.playing = false;
                    if asked {
                        reply.say(words::no_sound());
                    }
                    return;
                }
            }
        }
        let Some(player) = self.player.clone() else { return };
        player.set_volume(f32::from(scenery.volume) / 100.0);
        player.set_ducking(scenery.duck);
        player.set_scene(&scenery.sounds());
        if player.playing() != scenery.playing {
            player.set_sleep(scenery.sleep.then_some(Duration::from_secs(3600)));
            player.set_playing(scenery.playing);
        }
        let places = scenery.scene.places();
        state.level = Rc::new(move |index| places.get(index).map_or(0.0, |place| player.level(&place.sound)));
    }

    // Weather, load and days.

    fn see_weather(&mut self, state: &mut State) {
        let city = state.settings.city.as_ref();
        let forecast = self.forecast.as_ref().filter(|forecast| city.is_some_and(|city| forecast.is_for(city)));
        state.weather = forecast.and_then(|forecast| forecast.at(state.now));
    }

    /// Asks when a city is chosen and what is known has become old.
    fn ask_weather(&mut self, settings: &Settings, now: bool) {
        let Some(city) = &settings.city else { return };
        let fresh = self.forecast.as_ref().is_some_and(|forecast| forecast.is_fresh(city));
        let waits = self.weather_asked.is_some_and(|asked| asked.elapsed() < WEATHER_AGAIN);
        if now || !fresh && !waits {
            self.weather_asked = Some(Instant::now());
            let post = self.post.clone();
            weather::ask(self.home.clone(), city.clone(), move |forecast| post.put(News::Weather(forecast)));
        }
    }

    fn read_day(&self, date: Date) {
        let (home, post) = (self.home.clone(), self.post.clone());
        self.run(move || {
            let Some(asked) = day::Date::parse(&format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)) else { return };
            let view = crate::screens::resume::day_view(&day::read(&home, asked), asked.begin());
            let day = |date: day::Date| Date::new(date.year.into(), date.month, date.day);
            let days = day::days(&home).into_iter().filter_map(day).collect();
            post.put(News::Day { date, view, days });
        });
    }

    // News.

    fn follow_replacement(&mut self, state: &State) {
        if personal::allowed(self.keeps_room && self.keys) && self.shell.bars().is_some() {
            self.shell.use_snap(state.settings.instead && state.settings.snap);
            self.shell.use_desk_menu(state.settings.instead && state.settings.desktop_menu);
        }
    }

    fn shell_news(&mut self, state: &mut State, event: Event, reply: &mut Reply) {
        match event {
            Event::Windows(WindowChange::Refused { action, .. }) => {
                reply.say(if action == Action::Start { words::not_started() } else { words::not_allowed() });
            }
            // Several of these come together, so the list is made once afterwards.
            Event::Windows(change) => {
                // Preserve intermediate foreground changes even when several reach us in the same batch.
                if let WindowChange::Active(Some(id)) = change {
                    self.recent.retain(|known| *known != id);
                    self.recent.insert(0, id);
                }
                self.programs_moved |= matches!(change, WindowChange::Opened(_) | WindowChange::Closed(_));
                reply.change(What::Windows);
            }
            Event::Tidy(change) => {
                match change {
                    TidyChange::Arranged { refused, gone, left } => {
                        state.tidying.undo = left;
                        if !refused.is_empty() || !gone.is_empty() {
                            reply.say(&words::arranged_but(refused.len(), gone.len()));
                        }
                    }
                    TidyChange::Undone { left } => state.tidying.undo = left,
                    TidyChange::OnTop { window, on } => {
                        state.tidying.on_top.retain(|known| *known != window);
                        if on {
                            state.tidying.on_top.push(window);
                        }
                        self.choose_windows(state);
                    }
                    TidyChange::Sharing(on) => {
                        state.tidying.sharing = on;
                        reply.say(if on { words::share_on() } else { words::share_off() });
                    }
                }
                reply.change(What::Tidying);
            }
            Event::Media(change) => {
                match change {
                    MediaChange::Track(track) => {
                        self.cover = track.as_ref().and_then(|track| track.cover.as_ref()).map(shared);
                        self.track = track.map(|track| Track { cover: None, ..track });
                        if self.track.is_none() {
                            self.progress = None;
                        }
                    }
                    MediaChange::Progress(progress) => self.progress = Some(progress),
                }
                self.see_song(state);
                reply.change(What::Song);
            }
            Event::Sound(sound) => {
                self.sound = sound;
                self.look_at_voices(state);
                self.hear(state);
                reply.change(What::Sounds);
            }
            Event::Links(links) => {
                self.link_result(state, &links, reply);
                state.links = *links;
                reply.change(What::Network);
            }
            Event::Network(network) => {
                use tsuta_shell::system::network::Reach;
                if network.reach == Reach::Internet
                    && state.network.reach != Reach::Internet
                    && let Some(agenda) = &self.agenda
                {
                    agenda.refresh();
                }
                state.network = network;
                reply.change(What::Network);
            }
            Event::Power(power) => {
                self.screen_on = power.screen_on;
                self.watch_rings(state);
                state.power = Some(power);
                reply.change(What::Power);
            }
            Event::Input(input) => {
                state.input = Some(input);
                reply.change(What::Input);
            }
            Event::Tray(tray) => {
                state.tray = tray.icons.iter().map(|icon| self.tray_icon(state, icon)).collect();
                state.hides_icons = tray.hidden;
                state.tray_attention = tray.attention;
                self.tray = tray.icons;
                self.see_calls(state);
                reply.change(What::Tray);
            }
            Event::Load(load) => {
                if self.program_watch.running.is_some() {
                    state.programs.remember(load);
                }
                state.graphics_available = load.graphics_present || load.graphics.is_some();
                state.load = Some(load);
                reply.change(What::Load);
            }
            Event::Clipboard(clips) => {
                if self.key_clips.taking {
                    self.key_clips.waiting = Some(clips);
                    return;
                }
                state.clips =
                    clips.iter().filter(|clip| self.key_clips.shows(&clip.content)).map(|clip| self.clip(clip)).collect();
                state.clips.sort_by_key(|clip| !clip.pinned);
                reply.change(What::Clips);
            }
            Event::Alerts(change) => self.alert_news(state, change, reply),
            Event::Quiet(quiet) => {
                state.quiet = quiet;
                if state.moments.quiet_hours(quiet != tsuta_shell::system::quiet::Quiet::Off) {
                    reply.change(What::Moments);
                }
                reply.change(What::Quiet);
            }
            Event::Day(_) => {
                // The view is made anew only while somebody looks at it.
                if state.is_open(Screen::Resume) && state.day.date == Some(state.now.date) {
                    self.read_day(state.now.date);
                }
            }
            Event::Desk(change) => {
                match change {
                    DeskChange::Saved(desk) => match state.desks.iter_mut().find(|known| known.id == desk.id) {
                        Some(known) => *known = desk,
                        None => {
                            state.desks.insert(0, desk);
                            reply.say(words::put_away());
                        }
                    },
                    DeskChange::NotSaved(_) => reply.say(words::not_saved()),
                    DeskChange::All(desks) => state.desks = desks,
                    DeskChange::Window { outcome, .. } => {
                        self.held_back += usize::from(outcome == Outcome::Refused);
                        self.missed += usize::from(matches!(outcome, Outcome::NotSeen | Outcome::Failed));
                        return;
                    }
                    DeskChange::LaidOut { .. } => {
                        let (refused, gone) = (std::mem::take(&mut self.held_back), std::mem::take(&mut self.missed));
                        reply.say(&words::laid_out_but(refused, gone));
                    }
                }
                reply.change(What::Desks);
            }
            Event::Switch(signal) => reply.commands.push(Command::Switch(signal)),
            Event::DeskMenu(menu) => {
                if self.shell.desk_menu().is_some() {
                    reply.commands.push(Command::DesktopMenu(Box::new(menu)));
                }
            }
            Event::Snap(change) => {
                use tsuta_shell::snap::SnapChange;
                // A fullscreen or elevated window may have taken over while the message waited.
                let closing = matches!(change, SnapChange::HoverEnded | SnapChange::DragEnded);
                if self.shell.snap().is_some_and(|snap| snap.active() || closing) {
                    reply.commands.push(Command::SnapChanged(Box::new(change)));
                }
            }
            Event::Shortcut(shortcut) => reply.commands.push(Command::Shortcut(shortcut)),
            Event::TaskView => reply.commands.push(Command::Toggle(Screen::Tidy, Part::Usual)),
            Event::SystemMenu => reply.commands.push(Command::Menu(crate::session::system_menu(state))),
            Event::Desktop(number) => {
                let change = tsuta_shell::desktops::Action::Number(number.into());
                reply.commands.push(Command::System(crate::session::Action::Desktop(change)));
            }
            Event::Start => {
                if state.settings.instead {
                    reply.commands.push(crate::bar::start());
                }
            }
            Event::Notifications | Event::QuickSettings => {
                if state.settings.instead && state.settings.notification_shortcuts {
                    reply.commands.push(if matches!(event, Event::Notifications) {
                        Command::Alerts
                    } else {
                        Command::Toggle(Screen::Connections, Part::Usual)
                    });
                }
            }
            Event::Bars(BarChange::TaskbarStays) => {
                state.settings.instead = false;
                reply.change(What::Settings);
                self.shell.use_start(Mode::Beside);
                reply.say(words::taskbar_stays());
            }
            Event::Bars(BarChange::Ready) => {
                self.follow_replacement(state);
                if state.settings.instead {
                    self.shell.start(Service::Tray);
                }
                self.start_colours(state);
            }
            Event::Bars(change) => {
                if matches!(change, BarChange::Placed { .. } | BarChange::Gone { .. }) {
                    self.desktop_changed(state);
                }
                self.bars.push(change);
            }
            Event::Received(file) => {
                state.moments.offer(file);
                reply.change(What::Moments);
            }
            Event::Trellis(change) => self.trellis_news(change, state, reply),
            Event::Refused { service: Service::Bars, .. } => {
                state.settings.instead = false;
                reply.change(What::Settings);
                self.shell.use_start(Mode::Beside);
                self.start_colours(state);
            }
            Event::Refused { service: Service::Snap, .. } => {
                state.settings.snap = false;
                self.shell.use_snap(false);
                reply.change(What::Settings);
                reply.say(words::either("지금은 화면 분할을 사용할 수 없어요", "Screen splitting is unavailable right now."));
            }
            Event::Refused { service: Service::DeskMenu, .. } => {
                state.settings.desktop_menu = false;
                self.shell.use_desk_menu(false);
                reply.change(What::Settings);
                reply.say(words::either("지금은 Windows의 바탕 화면 메뉴를 사용해요", "Using the Windows desktop menu for now."));
            }
            Event::Refused { .. } => {}
        }
    }

    /// A picture that is known already stays the same one, so that nothing is painted for it.
    fn tray_icon(&self, state: &State, icon: &tray::TrayIcon) -> TrayIcon {
        let same = |known: &&tray::TrayIcon| known.id == icon.id && known.picture == icon.picture;
        let known = self.tray.iter().find(same).and_then(|_| state.tray.iter().find(|known| known.id == icon.id));
        let look = match (known, &icon.picture) {
            (Some(known), _) => known.look.clone(),
            (None, Some(picture)) => Look::Picture(shared(picture)),
            (None, None) if icon.key.as_deref() == Some(tray::REMOVAL) => Look::Icon(Icon::UsbRemove),
            (None, None) => Look::Icon(Icon::App),
        };
        TrayIcon {
            id: icon.id.clone(),
            key: icon.key.clone(),
            promoted: icon.promoted,
            // Resolve together with the other process information in see_calls.
            name: String::new(),
            look,
            plain: icon.plain,
            calls: false,
        }
    }

    /// Marks the icons of programs that want the user to look, and tells whether that changed anything.
    fn see_calls(&self, state: &mut State) -> bool {
        let list = self.shell.windows().map(|windows| windows.list()).unwrap_or_default();
        let mut changed = false;
        for (icon, shown) in self.tray.iter().zip(&mut state.tray) {
            let name = tray_name(icon, &state.apps, &self.names);
            if shown.name != name {
                name.clone_into(&mut shown.name);
                changed = true;
            }
            let calls = icon.process.is_some_and(|process| list.is_calling(process));
            changed |= std::mem::replace(&mut shown.calls, calls) != calls;
        }
        changed
    }

    /// The icons beside the clock of Windows tell nothing by themselves.
    fn look_at_tray(&mut self, wish: TrayWish) {
        match self.shell.tray() {
            Some(tray) => tray.wish(wish),
            None => self.shell.start(Service::Tray),
        }
        self.programs_moved = false;
    }

    fn clip(&self, clip: &clipboard::Clip) -> Clip {
        let line = |text: &str| -> String {
            let words = text.split_whitespace().flat_map(|word| [word, " "]).flat_map(str::chars);
            words.take(LETTERS).collect::<String>().trim_end().to_owned()
        };
        let (kind, title) = match &clip.content {
            Content::Text(text) => (Copied::Text, line(text)),
            Content::Link { address, title } => (Copied::Link, line(title.as_ref().unwrap_or(address))),
            Content::Colour { text, colour } => (Copied::Colour(*colour), text.to_string()),
            Content::Files(files) => {
                let first = files.first().and_then(|file| file.file_name()).map(|name| name.to_string_lossy());
                let more = if files.len() > 1 { format!(" +{}", files.len() - 1) } else { String::new() };
                (Copied::Files, format!("{}{more}", first.unwrap_or_default()))
            }
            Content::Picture(picture) => {
                (Copied::Picture(shared(&picture.small)), format!("{} × {}", picture.width, picture.height))
            }
        };
        let from =
            clip.source.as_ref().map(|program| self.names.get(&program.key).cloned().unwrap_or_else(|| program.short_name()));
        let words = match &clip.content {
            Content::Text(text) | Content::Link { address: text, .. } => match text.char_indices().nth(MOST_WORDS) {
                Some((end, _)) => Arc::from(&text[..end]),
                None => text.clone(),
            },
            _ => Arc::default(),
        };
        let copied = clip.copied.duration_since(std::time::UNIX_EPOCH).ok().map(|time| when::moment(time.as_secs() as i64));
        Clip {
            id: clip.id,
            kind,
            title,
            from: from.unwrap_or_default(),
            pinned: clip.pinned,
            copied,
            words,
            files: if let Content::Files(files) = &clip.content { files.to_vec() } else { Vec::new() },
            size: if let Content::Picture(picture) = &clip.content { Some((picture.width, picture.height)) } else { None },
        }
    }

    fn other_news(&mut self, state: &mut State, news: News, reply: &mut Reply) {
        match news {
            News::Desktops(desktops) => {
                state.session.desktops = desktops;
                reply.change(What::VirtualDesktops);
            }
            News::SleepChoices(sleep, hibernate) => {
                state.session.sleep = sleep;
                state.session.hibernate = hibernate;
                reply.change(What::Power);
            }
            News::SettingsPage(action) => reply.commands.push(Command::System(action)),
            News::SystemFailed => reply.say(crate::words::either("Windows에서 실행하지 못했어요", "Windows could not do that")),
            News::BinEmptied => reply.say(crate::words::either("휴지통을 비웠어요", "Recycle Bin emptied")),
            News::Ejected(name, result) => reply.say(&crate::drives::answer(&name, result)),
            News::Programs(update) => self.program_update(update, state, reply),
            News::Calendar(news) => {
                let had_target = state.settings.calendar.is_some();
                if state.calendar_news(news, reply) {
                    self.kept.keep_notes(&state.notes);
                }
                if had_target && state.settings.calendar.is_none() {
                    self.kept.keep_settings(&state.settings);
                }
            }
            News::FinderClosed => {
                self.closing_finder = false;
                if let Some((text, limit)) = self.next_find.take() {
                    self.find(state, text, limit);
                } else if tables_enabled(state.takeover) {
                    self.start_finder(true);
                }
            }
            News::Index(_) if self.closing_finder => {}
            News::Index(tsuta_index::Event::Answer(answer)) => {
                state.find.answer = Some(Arc::from(answer));
                reply.change(What::Find);
            }
            News::Index(tsuta_index::Event::State(index)) => {
                (state.find.known, state.find.reading) = (index.entries, index.reading);
                reply.change(What::Find);
            }
            News::ColoursFailed(number) => {
                if self.failed_colours(number) {
                    reply.say(words::colours_failed());
                    if state.settings.windows_colours {
                        reply.commands.push(Command::WindowsColours(false));
                    }
                }
            }
            News::Wallpaper(number, result) => {
                if number == self.wallpaper.load(std::sync::atomic::Ordering::Relaxed) {
                    self.wall_busy = false;
                    if result.is_err() && !self.wall_pending {
                        reply.say(words::wallpaper_failed());
                    }
                    self.wall_pending = result.is_err();
                    // A failed COM call during logon does not mean that the user
                    // picked another wallpaper. Retry without losing their choice.
                    if state.settings.wallpaper && result == Ok(false) {
                        reply.commands.push(Command::Wallpaper(false));
                    }
                }
            }
            News::FolderIcons(number, result) => {
                if number != self.folder_icons.load(std::sync::atomic::Ordering::Relaxed) {
                } else if result == Ok(true) {
                    if state.settings.folder_icons.is_some() {
                        self.follow_desktop();
                    }
                } else {
                    reply.say(if result.is_ok() { words::folders_refused() } else { words::folders_failed() });
                    if state.settings.folder_icons.is_some() {
                        reply.commands.push(Command::FolderIcons(None));
                    }
                }
            }
            News::Scenery(event) => match event {
                tsuta_audio::Event::Slept => {
                    (state.scenery.playing, state.scenery.sleeps_at) = (false, None);
                    reply.say(words::slept());
                    reply.change(What::Scenery);
                }
                tsuta_audio::Event::Failed { .. } => reply.say(words::no_sound()),
                tsuta_audio::Event::Device(_) => {}
            },
            News::Files(FilesEvent::Thumbnail { key, result }) => {
                let picture = match result {
                    Thumbnail::Picture(picture) | Thumbnail::Icon(picture) => Some(picture),
                    Thumbnail::None => None,
                };
                state.thumbnails.insert(key, picture);
                reply.change(What::Files);
            }
            News::Files(FilesEvent::Preview { id, preview }) if self.preview == Some(id) => {
                let mut preview = preview;
                if let PreviewBody::Pages(pages) = &preview.body {
                    // Of a document the first page is enough, and it stays while the others are counted.
                    if !pages.sizes.is_empty() {
                        let width = self.preview_edge;
                        self.files().show_pages(id, vec![PageKey { page: 0, width }]);
                    }
                    if let Some(known) = &state.preview
                        && let PreviewBody::Picture(page) = &known.body
                    {
                        preview.body = PreviewBody::Picture(page.clone());
                    }
                }
                state.preview = Some(Arc::new(preview));
                reply.change(What::Files);
            }
            News::Files(FilesEvent::Page { id, picture: Some(page), .. }) if self.preview == Some(id) => {
                if let Some(known) = &state.preview {
                    let (path, facts) = (known.path.clone(), known.facts.clone());
                    state.preview = Some(Arc::new(Preview { path, facts, body: PreviewBody::Picture(page) }));
                    reply.change(What::Files);
                }
            }
            News::Files(_) => {}
            News::Weather(forecast) => {
                match forecast {
                    Some(forecast) => self.forecast = Some(forecast),
                    None if self.weather_wanted => reply.say(words::no_weather_now()),
                    None => {}
                }
                self.weather_wanted = false;
                self.see_weather(state);
                reply.change(What::Weather);
            }
            News::Updates(latest) => self.updates_answer(state, latest, reply),
            News::AlertAccess(visit, status) => self.alert_access_answer(state, visit, status, reply),
            News::AlertIcon(visit, app, icon) => {
                if visit == state.alerts.visit
                    && let Some(icon) = icon
                    && let Some(slot) = state.alerts.icons.get_mut(&app)
                {
                    *slot = Some(icon);
                    reply.change(What::Icons);
                }
            }
            News::Look { key, look } => {
                let icon = look.icon.as_ref().map(shared);
                // The mixer and file icons still know programs by executable.
                if let Some(pin) = self.pins.iter().find(|pin| pin.window_id.as_ref() == Some(&key)) {
                    let file = pin.target.key();
                    if let Some(icon) = &icon {
                        state.icons.entry(file.clone()).or_insert_with(|| icon.clone());
                    }
                    self.names.entry(file).or_insert_with(|| look.name.clone());
                }
                if let Some(icon) = icon {
                    state.icons.insert(key.clone(), icon);
                }
                self.names.insert(key, look.name);
                reply.change(What::Icons);
            }
            News::Frames(layout, frames) => {
                state.tidying.frames = Some((layout, frames));
                reply.change(What::Tidying);
            }
            News::Day { date, view, days } => {
                (state.day.date, state.day.view, state.day.days) = (Some(date), Arc::new(view), days);
                reply.change(What::Day);
            }
            News::Pins(mut pins) => {
                // What was pinned here in the first second stays.
                pins.extend(
                    self.pins
                        .iter()
                        .filter(|pin| !pins.iter().any(|known| known.key() == pin.key()))
                        .cloned()
                        .collect::<Vec<_>>(),
                );
                // Nobody can have pinned the Trellis that has just come along.
                if let Some(program) = &state.trellis {
                    let name = "Tsuta Trellis".to_owned();
                    let known = |pin: &Pin| pin.name == name || pin.target.key().ends_with("tsuta-trellis.exe");
                    if !pins.iter().any(known) {
                        let target = Target::File(program.clone());
                        pins.insert(0, Pin { name, target, window_id: None, arguments: String::new(), folder: None });
                    }
                }
                self.pins = pins.clone();
                self.change_pins(move |kept| kept.begin_with(pins.clone()));
                reply.change(What::Windows);
            }
            News::Takeover { request, .. } if request != self.windows_request => {}
            News::Takeover { applied, actual, .. } => {
                let repaired = applied.as_ref().is_some_and(Result::is_ok) && state.takeover.is_some_and(|s| s.needs_repair());
                let reader = tables_enabled(actual);
                if reader != tables_enabled(state.takeover) || (repaired && reader) {
                    if let Some(previous) = self.finder.take() {
                        state.find = Find::default();
                        reply.change(What::Find);
                        // Closing flushes the last journal checkpoint. Never wait for that on the UI thread.
                        self.closing_finder = true;
                        let post = self.post.clone();
                        std::thread::spawn(move || {
                            drop(previous);
                            post.put(News::FinderClosed);
                        });
                    } else if reader && !self.closing_finder {
                        self.start_finder(true);
                    }
                }
                state.takeover = actual;
                if let Some(result) = applied {
                    state.changing_windows = false;
                    reply.say(match result {
                        Ok(()) => words::either("Windows 설정을 바꿨어요", "Windows settings updated"),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            words::either("Tsuta Win을 다시 설치해 주세요", "Reinstall Tsuta Win to restore its components")
                        }
                        Err(error) if error.raw_os_error() == Some(1223) => {
                            words::either("변경을 취소했어요", "Changes cancelled")
                        }
                        Err(_) => words::either(
                            "설정을 모두 바꾸지 못했어요. 다시 시도해 주세요",
                            "Some settings couldn’t be changed. Try again.",
                        ),
                    });
                }
                reply.change(What::Screens);
            }
            News::Task(update) => self.task(update, state, reply),
            News::ClipForDrawer(Some(clip)) => {
                let source = self.clip(&clip).from;
                self.drawer_change(Command::AddContent(clip.content, source));
            }
            News::ClipForDrawer(None) => reply.say(words::missing_item()),
            News::Pasted(result) => match result {
                clipboard::Paste::Sent => {}
                clipboard::Paste::Copied => reply.say(words::paste_copied()),
                clipboard::Paste::Failed => reply.say(words::copy_failed()),
            },
            News::ShowPath(path) => self.show_path(path),
            News::DesktopCreated(path) => {
                if let Some(desktop) = self.shell.desk_menu() {
                    desktop.act(tsuta_shell::desk_menu::Action::Rename(path));
                }
            }
            News::NotStarted => reply.say(words::not_started()),
            News::NotOpened => reply.say(words::not_opened()),
            News::AppFailed(reason) => reply.say(reason.words()),
            News::NotSaved => reply.say(words::not_saved()),
            News::FoldersStay => reply.say(words::folders_stay()),
        }
    }

    fn files(&mut self) -> &Files {
        let post = self.post.clone();
        self.files.get_or_insert_with(|| Files::start(move |event| post.put(News::Files(event))))
    }

    fn windows_choices(&mut self, changes: Option<Vec<(tsuta_takeover::Part, bool)>>) {
        let post = self.post.clone();
        self.windows_request = self.windows_request.wrapping_add(1);
        let request = self.windows_request;
        let report = move |applied| {
            post.put(News::Takeover { request, applied, actual: tsuta_takeover::state().ok() });
        };
        if let Some(wishes) = changes {
            // Leave the ordinary errands worker free while UAC waits for an answer.
            std::thread::spawn(move || report(Some(apply_switches(&wishes))));
        } else {
            self.run(move || report(None));
        }
    }

    fn start_finder(&mut self, tables: bool) {
        if self.finder.is_none() {
            let post = self.post.clone();
            // Never reopen a saved all-drives index after the user has turned the reader off.
            let file = self.home.join(if tables { "index-tables.bin" } else { "index.bin" });
            tsuta_index::set_contents(trellis_files::content_reader);
            let folders = if tables { Folders::with_tables() } else { Folders::of_user() };
            let sources: Vec<Box<dyn tsuta_index::Source>> = vec![Box::new(folders), Box::new(Apps)];
            let report = move |event| post.put(News::Index(event));
            self.finder = Finder::start(&file, sources, deeds::commands(), report).ok();
        }
    }

    fn find(&mut self, state: &mut State, text: String, limit: usize) {
        if self.closing_finder {
            self.next_find = Some((text, limit));
            return;
        }
        self.start_finder(tables_enabled(state.takeover));
        if let Some(finder) = &self.finder {
            self.next_find = Some((text.clone(), limit));
            if text.is_empty() || state.find.answer.is_none() {
                finder.refresh();
            }
            state.find.asked = finder.ask(Ask { text, now: state.now, near: None, limit });
        }
    }
}

impl Engines {
    /// Wait for an absent user. Sharing hides even explicit answers such as Undo.
    fn prompt(&mut self, state: &mut State, previous: Option<crate::moments::Moment>, reply: &mut Reply) {
        let present = self.screen_on && !self.away;
        let returned = present && !self.present;
        self.present = present;
        let other = previous.as_ref() != state.moments.front();
        let is_open = state.is_open(Screen::Moments);
        if state.tidying.sharing && state.moments.defer() {
            reply.change(What::Moments);
            if is_open {
                reply.commands.push(Command::Close(Screen::Moments));
            }
            return;
        }
        if state.moments.front().is_none() {
            if other {
                reply.commands.push(Command::Close(Screen::Moments));
            }
        } else if present
            && !is_open
            && (other || returned)
            && !reply.commands.iter().any(|c| matches!(c, Command::Open(Screen::Moments, _)))
        {
            reply.commands.push(Command::Open(Screen::Moments, Part::Usual));
        }
    }
}

impl Engine for Engines {
    fn begin(&mut self, state: &State) {
        let desktop = tsuta_shell::desktop::active();
        if desktop {
            self.wall(state);
        } else {
            self.desktop_changed(state);
        }
        if !self.keeps_room {
            self.start_colours(state);
        } else if !desktop {
            // Do not touch the Explorer taskbar until our bar can take over.
            self.shell.start(Service::Bars);
        }
        if let Some(startup) = &self.startup {
            startup.make_known();
        }
        SERVICES.into_iter().for_each(|service| self.shell.start(service));
        if !desktop {
            self.after_desktop_frame(state);
        }
        if self.keeps_room && self.keys {
            if let Some(keys) = &state.switches.keys {
                self.shell.switch_keys(keys.clone());
            }
            self.shell.use_notification_shortcuts(state.settings.notification_shortcuts);
            self.shell.start(Service::Keys);
        }
        if let Some(windows) = self.shell.windows() {
            windows.follow_titles(false);
            if self.no_pins_yet {
                let post = self.post.clone();
                windows.taskbar_pins(move |pins| post.put(News::Pins(pins)));
            }
        }
        if state.settings.record_day {
            self.shell.start(Service::Day);
        }
    }

    fn after_desktop_frame(&mut self, state: &State) {
        if tsuta_shell::desktop::active() {
            self.background(state);
        }
        self.watch_rings(state);
        if personal::allowed(self.keeps_room) && self.windows_request == 0 {
            self.windows_choices(None);
        }
        STATUS.into_iter().for_each(|service| self.shell.start(service));
    }

    fn destination(&mut self, to: clipboard::Destination) {
        self.to = to;
    }
    fn carry_out(&mut self, state: &mut State, command: Command) -> Reply {
        let mut reply = Reply::default();
        if matches!(command, Command::App(_) | Command::NewWindow(_))
            && (state.starts.is_none() || !personal::allowed(self.keeps_room))
        {
            reply.say(words::either("체험 중에는 사용할 수 없어요", "Unavailable in the trial"));
            return reply;
        }
        if matches!(command, Command::WindowsColours(_)) && !personal::allowed(self.keeps_room) {
            reply.say(words::colours_trial());
            return reply;
        }
        if matches!(command, Command::Wallpaper(_)) && !personal::allowed(self.keeps_room) {
            reply.say(words::wallpaper_trial());
            return reply;
        }
        if matches!(command, Command::FolderIcons(_)) && !personal::allowed(self.keeps_room) {
            reply.say(words::folders_trial());
            return reply;
        }
        if let Command::Calendar(action) = command {
            self.calendar_action(action, state, &mut reply);
            return reply;
        }
        if let Some(delivery) = state.delivery(&command, &mut reply) {
            self.deliver(delivery);
            return reply;
        }
        if let Some(what) = state.apply(&command) {
            reply.change(what);
        }
        if matches!(command, Command::Wallpaper(_)) || (state.settings.wallpaper && matches!(command, Command::Scene(_))) {
            self.wall(state);
        }
        let windows = self.shell.windows();
        let sound = |wish| {
            if let Some(sound) = self.shell.sound() {
                sound.wish(wish);
            }
        };
        match command {
            Command::System(action) => self.system(action, state),
            Command::EmptyBin(bin) if personal::allowed(self.keeps_room && state.starts.is_some()) => {
                let post = self.post.clone();
                self.run(move || post.put(if bin.empty().is_ok() { News::BinEmptied } else { News::SystemFailed }));
            }
            Command::Bring(window) => windows.iter().for_each(|windows| windows.bring(window)),
            Command::Minimize(window) => windows.iter().for_each(|windows| windows.minimize(window)),
            Command::CloseWindow(window) => windows.iter().for_each(|windows| windows.close(window)),
            Command::CloseApp(key) => {
                let open = state.app(&key).into_iter().flat_map(|app| &app.windows);
                open.for_each(|open| windows.iter().for_each(|windows| windows.close(open.id)));
            }
            Command::App(wish) => self.app_action(state, wish, &mut reply),
            Command::NewWindow(key) => match self.app_start(&key) {
                Some(start) => self.launch(start),
                None => reply.say(words::not_started()),
            },
            Command::Start(start) => self.launch(start),
            Command::OpenFile(path) => self.open_file(path),
            // Trellis needs the full path to select the file in its folder.
            Command::OpenFolderOf(path) => self.show_path(path),
            Command::OpenHit(path) => {
                if let Some(finder) = &self.finder {
                    finder.used(&path);
                }
                // Both desktop and packaged apps use the Start menu's parsing name.
                if !path.is_absolute() {
                    let target = Target::app(&path.to_string_lossy());
                    // Start may rank the installed program ahead of the setting.
                    // Match exact app identities only, never user file names.
                    match &target {
                        Target::App(id) if id.eq_ignore_ascii_case(alerts::SETTINGS_ID) => {
                            reply.commands.push(Command::WindowsSettings)
                        }
                        Target::App(id) if id.eq_ignore_ascii_case("Microsoft.Windows.ControlPanel") => {
                            reply.commands.push(Command::System(crate::session::Action::Tool("control.exe")));
                        }
                        Target::App(id) if id.eq_ignore_ascii_case("Microsoft.Windows.Explorer") && state.trellis.is_some() => {
                            reply.commands.push(Command::OpenTrellis);
                        }
                        _ => self.launch(Start::from(target)),
                    }
                } else if let Some(tool) = crate::session::known_tool(&path) {
                    reply.commands.push(Command::System(tool));
                } else {
                    self.open_file(path);
                }
            }
            Command::Pin(key) => {
                let name = state.app(&key).map_or(String::new(), |app| app.name.clone());
                if let Some(pin) = self.programs.get(&key).and_then(|program| Pin::of(program, name)) {
                    if !self.pins.contains(&pin) {
                        self.pins.push(pin.clone());
                    }
                    self.change_pins(move |pins| pins.add(pin.clone()));
                    self.list_apps(state);
                    reply.change(What::Windows);
                }
            }
            Command::Unpin(key) => {
                if let Some(place) = self.pins.iter().position(|pin| pin.key() == key) {
                    self.pins.remove(place);
                    self.change_pins(move |pins| pins.remove(place));
                    self.list_apps(state);
                    reply.change(What::Windows);
                }
            }
            Command::MovePin { from, to } => {
                if from < self.pins.len() && to < self.pins.len() {
                    let pin = self.pins.remove(from);
                    self.pins.insert(to, pin);
                    self.change_pins(move |pins| pins.move_to(from, to));
                    self.list_apps(state);
                    reply.change(What::Windows);
                }
            }

            Command::Media(wish) => self.shell.media().into_iter().for_each(|media| media.wish(wish)),
            Command::Volume(_) => sound(SoundWish::Volume(state.sounds.volume)),
            Command::VolumeBy(step) => {
                sound(SoundWish::Volume(state.sounds.volume));
                if step > 0.0 {
                    sound(SoundWish::Mute(false));
                }
            }
            Command::Mute(muted) => sound(SoundWish::Mute(muted)),
            Command::VoiceVolume { id, volume } => sound(SoundWish::ProgramVolume { id, volume }),
            Command::VoiceMute { id, muted } => sound(SoundWish::ProgramMute { id, muted }),
            Command::Output(id) => sound(SoundWish::Output(id)),

            Command::PlayScenery(_)
            | Command::Scene(_)
            | Command::Wallpaper(_)
            | Command::SceneryVolume(_)
            | Command::SpotVolume(..)
            | Command::SpotOn(..)
            | Command::Duck(_) => {
                let along = matches!(command, Command::Scene(_) | Command::Wallpaper(_));
                self.play(state, !along, &mut reply)
            }
            Command::Sleep(on) => {
                if let Some(player) = &self.player {
                    player.set_sleep(on.then_some(Duration::from_secs(3600)));
                }
            }

            Command::AddToDrawer(_)
            | Command::AddContent(..)
            | Command::RefreshDrawer
            | Command::RemoveThing(_)
            | Command::OrderThing(..)
            | Command::ClearDrawer => self.drawer_change(command),
            Command::AddClip(id) => {
                if let Some(clipboard) = self.shell.clipboard() {
                    let post = self.post.clone();
                    clipboard.get(id, move |clip| post.put(News::ClipForDrawer(clip)));
                } else {
                    reply.say(words::missing_item());
                }
            }
            Command::Pack(_) | Command::Collect(_) | Command::MoveDownload { .. } => self.prepare_action(command, state),
            Command::HoldWork(..) | Command::UndoDeed(_) => self.control(command, &mut reply),
            Command::ReadPixels(area) => self.read_screen(area),
            Command::PasteClip(id) => {
                let to = std::mem::take(&mut self.to);
                if let Some(clipboard) = self.shell.clipboard() {
                    let post = self.post.clone();
                    clipboard.paste(id, to, move |result| post.put(News::Pasted(result)));
                } else {
                    reply.say(words::copy_failed());
                }
            }
            Command::CopyAgain(id) => self.shell.clipboard().into_iter().for_each(|clipboard| clipboard.copy_again(id)),
            Command::CopyText(text) => {
                let content = Content::Text(text.into());
                self.shell.clipboard().into_iter().for_each(|clipboard| clipboard.copy(content.clone()));
            }
            Command::PinClip(id, on) => self.shell.clipboard().into_iter().for_each(|clipboard| clipboard.pin(id, on)),
            Command::RemoveClip(id) => self.shell.clipboard().into_iter().for_each(|clipboard| clipboard.remove(id)),
            Command::ClearClips => self.shell.clipboard().into_iter().for_each(|clipboard| clipboard.clear()),

            Command::AddTodo(_) if !state.is_open(Screen::Sheet) => reply.say(words::noted()),
            Command::AddPlan { .. } if reply.commands.is_empty() && !state.is_open(Screen::Sheet) => reply.say(words::planned()),

            Command::City(city) => {
                self.weather_wanted = city.is_some();
                self.see_weather(state);
                self.ask_weather(&state.settings, true);
            }
            Command::AskWeather => self.ask_weather(&state.settings, false),

            Command::Find { text, limit } => self.find(state, text, limit),
            Command::StopFinding => {
                self.next_find = None;
                self.finder.iter().for_each(Finder::cancel);
            }
            Command::Thumbnails(wanted) => {
                state.thumbnails.retain(|key, _| wanted.contains(key));
                let missing = wanted.into_iter().filter(|key| !state.thumbnails.contains_key(key)).collect();
                self.files().show_thumbnails(missing);
            }
            Command::Preview(path, edge) => {
                state.preview = None;
                self.preview_edge = edge;
                self.preview = Some(self.files().preview(&path, edge));
            }

            Command::TryLayout(layout) => {
                let (order, post) = (state.order_on(layout, state.first_screen()), self.post.clone());
                self.shell.tidy().preview(order, move |frames| post.put(News::Frames(layout, frames)));
            }
            Command::Arrange(layout) => {
                let order = state.order_on(layout, state.first_screen());
                self.shell.tidy().arrange(order);
            }
            Command::ArrangeOn(layout, screens) => {
                let orders = state
                    .tidying
                    .monitors
                    .iter()
                    .filter(|one| screens.contains(&one.handle))
                    .map(|one| (one.clone(), state.order_on(layout, one.handle)))
                    .filter(|(_, order)| !order.windows.is_empty())
                    .collect();
                self.shell.tidy().arrange_each(orders);
            }
            Command::BringHere { window, from, to } => {
                let screen = |handle| state.tidying.monitors.iter().find(|one| one.handle == handle);
                if let (Some(from), Some(to)) = (screen(from), screen(to)) {
                    self.shell.tidy().bring_here(window, from.clone(), to.clone());
                }
            }
            Command::SendTo { window, from, to } => {
                let screen = |handle| state.tidying.monitors.iter().find(|one| one.handle == handle);
                if state.screen_of(window) == Some(from)
                    && state.tidying.windows.contains(&window)
                    && let (Some(from), Some(to)) = (screen(from), screen(to))
                {
                    self.shell.tidy().send_to(window, from.clone(), to.clone());
                }
            }
            Command::UndoArrange => self.shell.tidy().undo(),
            Command::KeepOnTop(window, on) => self.shell.tidy().keep_on_top(window, on),
            Command::Share(on) => self.shell.tidy().share(on),

            Command::PutAway { name, note } => {
                self.shell.start(Service::Trellis);
                self.shell.desks().put_away(name, note);
            }
            Command::SaveDesk(desk) => self.shell.desks().save(desk),
            Command::RemoveDesk(id) => self.shell.desks().remove(id),
            Command::LayOut(id, chosen) => {
                self.shell.start(Service::Trellis);
                if let Some(desk) = state.desks.iter().find(|desk| desk.id == id) {
                    self.shell.desks().lay_out(desk.clone(), chosen);
                }
            }
            Command::Record(on) => {
                if on {
                    self.shell.start(Service::Day)
                } else {
                    self.shell.stop(Service::Day)
                }
            }
            Command::ShowDay(date) => self.read_day(date),
            Command::ForgetDay(date) => {
                let (home, post) = (self.home.clone(), self.post.clone());
                self.run(move || {
                    let date = day::Date::parse(&format!("{:04}-{:02}-{:02}", date.year, date.month, date.day));
                    if date.is_some_and(|date| day::forget_day(&home, date).is_err()) {
                        post.put(News::NotSaved);
                    }
                });
                self.read_day(date);
            }

            Command::Tray(wish) => {
                if let TrayWish::Press(id) | TrayWish::Double(id) = &wish
                    && let Some(process) = self.tray.iter().find(|icon| icon.id == *id).and_then(|icon| icon.process)
                    && let Some(windows) = self.shell.windows()
                {
                    windows.answered(process);
                }
                if let TrayWish::Press(id) | TrayWish::Double(id) = &wish
                    && tsuta_shell::desktop::active()
                    && let Some(icon) = self.tray.iter().find(|icon| icon.id == *id)
                    && is_phone_link(icon.application.as_deref())
                    && self.bring_app(PHONE_LINK)
                {
                    return reply;
                }
                self.look_at_tray(wish);
            }
            Command::Capture => self.capture(crate::apps::Capture::Area),
            Command::AlertAccess => self.request_alert_access(state, &mut reply),
            Command::OpenBanner(alert) => self.open_banner(state, alert, &mut reply),
            Command::VisitAlerts(open) => self.visit_alerts(state, open, &mut reply),
            Command::Alert(wish) => self.ask_alerts(state, wish, &mut reply),
            Command::Updates(wish) => self.update_wish(state, wish, &mut reply),
            Command::DismissAlerts(keys) => self.dismiss_alerts(state, &keys, &mut reply),
            Command::RestoreAlerts => self.restore_alerts(state, &mut reply),
            Command::ForgetAlerts => {
                self.forget_alerts(state);
                reply.change(What::Alerts);
            }
            Command::Link(wish) => self.link(state, wish, &mut reply),
            Command::Drives(crate::drives::Wish::Eject { id, name }) => {
                let post = self.post.clone();
                // Programs may take seconds to let go, and other errands must not wait for them.
                std::thread::spawn(move || {
                    let result = tsuta_shell::system::drives::eject(&id);
                    post.put(News::Ejected(name, result));
                });
            }
            Command::Programs(wish) => self.program_wish(wish, state, &mut reply),
            Command::WatchLoad(on) => {
                self.watched = on;
                self.watch_rings(state);
            }
            Command::StartWithWindows(on) => self.own_entry(state, Some(on)),
            Command::Takeover(wishes) => {
                if personal::allowed(self.keeps_room) && !state.changing_windows && state.starts.is_some() {
                    state.changing_windows = true;
                    reply.change(What::Screens);
                    self.windows_choices(Some(wishes));
                }
            }
            Command::Instead(on) => {
                if let Some(bars) = self.shell.bars() {
                    let on = on || tsuta_shell::desktop::active();
                    let mode = if on { Mode::Instead } else { Mode::Beside };
                    bars.set_mode(mode);
                    if on {
                        self.shell.start(Service::Tray);
                    }
                    self.shell.use_start(mode);
                    self.follow_replacement(state);
                }
            }
            Command::Snap(_) | Command::UseDesktopMenu(_) => self.follow_replacement(state),
            Command::DesktopAction(action) => {
                if let Some(desktop) = self.shell.desk_menu() {
                    desktop.act(action);
                }
            }
            Command::DesktopChoice(menu, id, at) => {
                let post = self.post.clone();
                if let Some(desktop) = self.shell.desk_menu()
                    && !menu.invoke_and_edit(id, move |path| post.put(News::DesktopCreated(path)))
                {
                    desktop.act(tsuta_shell::desk_menu::Action::Windows(at));
                }
            }
            Command::DesktopVerb(request, verb) => {
                use trellis_actions::desktop;
                let trellis = state.trellis.clone();
                let post = self.post.clone();
                self.run(move || {
                    if verb == "newfolder" && request.paths.is_empty() {
                        post.put(desktop::new_folder(&request.folder).map_or(News::NotSaved, News::DesktopCreated));
                        return;
                    }
                    if verb == "properties"
                        && let Some(exe) = trellis
                        && request.paths.iter().all(|p| p.is_absolute())
                        && desktop::properties(&exe, &request.paths).is_ok()
                    {
                        return;
                    }
                    if desktop::invoke(&request, verb).is_err() {
                        post.put(News::NotOpened);
                    }
                });
            }
            Command::TerminalHere(path) => {
                let post = self.post.clone();
                self.run(move || {
                    let terminal = crate::session::tool_path("wt.exe");
                    // Keep folder names out of Terminal's command list.
                    if let Some(exe) = terminal
                        && std::process::Command::new(exe).current_dir(&path).args(["-d", "."]).spawn().is_ok()
                    {
                        return;
                    }
                    if !crate::session::tool_path("cmd.exe")
                        .is_some_and(|exe| std::process::Command::new(exe).current_dir(path).spawn().is_ok())
                    {
                        post.put(News::NotOpened);
                    }
                });
            }
            Command::SnapPane(bounds, hits) => {
                if let Some(snap) = self.shell.snap() {
                    snap.pane(bounds, hits);
                }
            }
            Command::SnapTo { window, monitor, plan, zone, fill } => {
                if let Some(snap) = self.shell.snap() {
                    if fill {
                        snap.fill(window, monitor, plan, zone);
                    } else {
                        snap.choose(window, monitor, plan, zone);
                    }
                }
            }
            Command::NotificationShortcuts(on) => self.shell.use_notification_shortcuts(on),
            Command::FolderIcons(tone) => self.dress_folders(tone),
            Command::Welcomed { starts, instead, wallpaper, windows_colours, folders } => {
                state.settings.welcomed = true;
                reply.change(What::Settings);
                if state.starts.is_some_and(|now| now != starts) {
                    reply.commands.push(Command::StartWithWindows(starts));
                }
                if state.settings.instead != instead {
                    reply.commands.push(Command::Instead(instead));
                }
                if state.settings.wallpaper != wallpaper {
                    reply.commands.push(Command::Wallpaper(wallpaper));
                }
                if state.settings.windows_colours != windows_colours {
                    reply.commands.push(Command::WindowsColours(windows_colours));
                }
                if let Some(program) =
                    state.trellis.clone().filter(|_| folders && self.keeps_room && std::env::var_os("TSUTA_HOME").is_none())
                {
                    let post = self.post.clone();
                    self.run(move || {
                        let take = |what| std::process::Command::new(&program).arg(what).status().is_ok_and(|end| end.success());
                        if !["--take-folders", "--take-win-e"].map(take).into_iter().all(|taken| taken) {
                            post.put(News::FoldersStay);
                        }
                    });
                }
            }
            Command::OpenTrellis => {
                if let Some(program) = &state.trellis {
                    self.launch(Start::from(Target::File(program.clone())));
                }
            }
            Command::Speak(_) => self.forecast.iter_mut().for_each(Forecast::translate),
            _ => {}
        }
        use What::{Day, Language, Scenery, Settings, Weather};
        if reply.changed.iter().any(|what| matches!(what, Settings | Language | Weather | Scenery | Day)) {
            state.settings.scenery = Some(state.scenery.clone());
            self.kept.keep_settings(&state.settings);
        }
        if reply.changed.contains(&What::Settings) {
            self.watch_rings(state);
        }
        if reply.changed.contains(&What::Notes) {
            self.kept.keep_notes(&state.notes);
        }
        if reply.changed.contains(&What::Updates) {
            self.kept.keep_updates(&state.updates);
        }
        reply
    }

    fn take(&mut self, state: &mut State) -> Reply {
        let mut reply = Reply::default();
        let previous = state.moments.front().cloned();
        for event in self.mail.take() {
            self.shell_news(state, event, &mut reply);
        }
        for news in self.post.take() {
            self.other_news(state, news, &mut reply);
        }
        self.prompt(state, previous, &mut reply);
        if reply.changed.iter().any(|what| matches!(what, What::Windows | What::Icons)) {
            self.list_apps(state);
            if self.see_calls(state) {
                reply.change(What::Tray);
            }
        }
        if reply.changed.contains(&What::Icons) {
            self.hear(state);
        }
        reply
    }

    fn windows_colours(&mut self, state: &State) {
        self.follow_colours(state);
    }

    fn desktop_changed(&mut self, state: &State) {
        if self.wall_pending || (state.settings.wallpaper && !tsuta_shell::desktop::active()) {
            self.wall(state);
        }
    }

    fn minute(&mut self, state: &mut State) -> Reply {
        self.desktop_changed(state);
        let mut reply = Reply::default();
        if self.screen_on {
            self.ask_weather(&state.settings, false);
        }
        let before = state.weather.clone();
        self.see_weather(state);
        if state.weather != before {
            reply.change(What::Weather);
        }
        self.follow_updates(state, &mut reply);
        // The task manager can switch it off as well.
        self.own_entry(state, None);
        reply
    }

    fn next_wake(&self) -> Option<Instant> {
        self.screen_on.then_some(self.tray_at)
    }

    fn wake(&mut self, state: &mut State) -> Reply {
        self.tray_at = Instant::now() + TRAY_EVERY;
        self.watch_rings(state);
        if !self.away {
            self.look_at_tray(if self.programs_moved { TrayWish::Look } else { TrayWish::Check });
        }
        Reply::default()
    }

    fn screens(&mut self, state: &State) {
        // A second user may have changed Windows Search while the panel was closed.
        let open = state.is_open(Screen::Takeover);
        if open && !self.windows_pane && !state.changing_windows && personal::allowed(self.keeps_room) {
            self.windows_choices(None);
        }
        self.windows_pane = open;
        if state.is_open(Screen::Calendars) {
            self.start_agenda();
        }
        let near = state.is_open(Screen::Calendars) || state.is_open(Screen::Sheet);
        if let Some(agenda) = &self.agenda
            && near != self.attending
        {
            self.attending = near;
            agenda.attend(near);
        }
    }

    fn attend(&mut self, attention: Attention) {
        self.away = attention == Attention::Away;
        if attention == Attention::Near && self.shell.is_running(Service::Tray) {
            self.look_at_tray(TrayWish::Look);
        }
        if let Some(windows) = self.shell.windows() {
            windows.follow_titles(attention == Attention::Near);
        }
        if attention == Attention::Away {
            self.shell.stop(Service::Input);
        } else if !self.shell.is_running(Service::Input) {
            // The numbers are old, too.
            self.tray_at = Instant::now();
            self.shell.start(Service::Input);
        }
    }

    fn rest(&mut self, state: &mut State) {
        (self.files, self.preview, state.preview) = (None, None, None);
        if !state.is_open(Screen::Drawer) {
            for t in &mut state.drawer {
                t.pictures.clear();
            }
            self.tasks.release_pictures();
        }
        state.thumbnails = HashMap::new();
        state.find.answer = None;
        self.finder.iter().for_each(Finder::rest);
        if !state.scenery.playing {
            self.player = None;
            state.level = Rc::new(|_| 0.0);
        }
    }

    fn icon_side(&mut self, state: &mut State, side: u32) {
        if self.side != side {
            self.side = side;
            self.asked.clear();
            state.icons.clear();
            self.list_apps(state);
        }
    }

    fn own_window(&mut self, window: WindowId) {
        // Windows may refuse it for a window that is not seen yet. Then it only appears in recordings.
        let _ = self.shell.tidy().add_own_window(window);
    }

    fn bars(&mut self) -> Vec<BarChange> {
        std::mem::take(&mut self.bars)
    }

    fn refresh_bars(&mut self) {
        if let Some(bars) = self.shell.bars() {
            bars.refresh();
        }
    }

    fn session_ends(&mut self, state: &State) {
        tsuta_shell::desktop::session_ends();
        // The next session begins with the bar again. Giving the colours back in between would only flash.
        self.colours.stay = state.starts == Some(true);
    }

    fn finish(&mut self, state: &State) {
        if let Some(notes) = state.unfinished() {
            self.kept.keep_notes(&notes);
        }
        self.shell.finish_bars();
        self.kept.finish();
        let colours = self.end_colours();
        if self.wall_busy {
            let (done, wait) = channel();
            self.run(move || {
                let _ = done.send(());
            });
            let _ = wait.recv_timeout(Duration::from_secs(3));
        }
        // Every open window hears about its new colours, and some take their time.
        if let Some(colours) = colours {
            let _ = colours.recv_timeout(Duration::from_secs(8));
        }
    }
}

impl Engines {
    fn system(&self, action: crate::session::Action, state: &State) {
        use crate::session::Action;
        use tsuta_shell::session::Power;
        if !personal::allowed(self.keeps_room && state.starts.is_some()) {
            return;
        }
        let post = self.post.clone();
        self.run(move || {
            let ok = match action {
                Action::ReadPower => return post.put(News::SleepChoices(Power::Sleep.available(), Power::Hibernate.available())),
                Action::Power(power) => power.request().is_ok(),
                Action::Desktop(change) => tsuta_shell::desktops::change(change).is_ok(),
                // Internal navigation is fully handled by Program::run. A
                // miss must not silently hand the desktop to Explorer.
                Action::Page(_) | Action::Applet(_) => false,
                Action::NativePage(name) => crate::settings_visit::explicit(name),
                Action::NativeApplet(item) => crate::screens::settings::open_applet(item),
                Action::Tool(tool) => {
                    crate::session::tool_path(tool).is_some_and(|path| shell_open(&HSTRING::from(path.as_os_str())))
                }
                Action::EmptyBin => return,
            };
            if !ok {
                post.put(News::SystemFailed);
            }
        });
    }
}

fn slack_executable(path: Option<&Path>) -> bool {
    path.and_then(Path::file_name).is_some_and(|file| file.eq_ignore_ascii_case("slack.exe"))
}

/// The shell can send a picture before its tooltip or before the first application window.
/// Only use matching process or file identities, never a row number or an internal ID.
fn tray_name<'a>(icon: &'a tray::TrayIcon, apps: &'a [App], names: &'a HashMap<String, String>) -> &'a str {
    let file = icon.key.as_deref().and_then(|key| {
        let (uid, path) = key.split_once(':')?;
        uid.parse::<u32>().ok()?;
        Path::new(path).extension()?.eq_ignore_ascii_case("exe").then_some(path)
    });
    // A Slack tooltip may contain only a workspace or notification status.
    // Identify the owner, not any program that happens to mention Slack.
    if icon.application.as_deref().is_some_and(|stem| stem.eq_ignore_ascii_case("slack")) || slack_executable(file.map(Path::new))
    {
        return "Slack";
    }
    if icon.key.as_deref() == Some(tray::REMOVAL) {
        return display_name(&icon.name).unwrap_or(words::either("안전하게 제거", "Safely remove hardware"));
    }
    if let Some(name) = file.and_then(|path| names.get(path)).and_then(|n| display_name(n)) {
        return name;
    }
    let mut matching = apps.iter().filter(|app| {
        file == Some(app.key.as_str()) || icon.process.is_some_and(|pid| pid != 0 && app.windows.iter().any(|w| w.process == pid))
    });
    if let Some(app) = matching.next()
        && matching.next().is_none()
        && let Some(name) = display_name(&app.name)
    {
        return name;
    }
    display_name(&icon.name)
        .or_else(|| icon.application.as_deref().and_then(display_name))
        .or_else(|| file.and_then(|file| Path::new(file).file_stem()?.to_str()).and_then(display_name))
        .unwrap_or(words::either("백그라운드 앱", "Background app"))
}

fn tables_enabled(state: Option<tsuta_takeover::State>) -> bool {
    state.is_some_and(|s| s.enabled(tsuta_takeover::Part::FileTables))
}

fn apply_switches(wishes: &[(tsuta_takeover::Part, bool)]) -> std::io::Result<()> {
    use tsuta_takeover::Part::Shell;
    tsuta_takeover::change(wishes)?;
    if let Some((_, on)) = wishes.iter().find(|(part, _)| *part == Shell) {
        let switch = if *on { "--shell-live" } else { "--leave-shell" };
        if let Err(error) = std::process::Command::new(std::env::current_exe()?).arg(switch).spawn() {
            tsuta_takeover::change(&[(Shell, !on)])?;
            return Err(error);
        }
    }
    Ok(())
}

fn shell_open(address: &HSTRING) -> bool {
    match tsuta_takeover::redirect(&address.to_os_string(), &[]) {
        Ok(true) => return true,
        Err(_) => return false,
        Ok(false) => {}
    }
    let opened = unsafe { ShellExecuteW(None, w!("open"), address, None, None, SW_SHOWNORMAL) };
    opened.0 as usize > 32
}

pub(crate) fn shared(picture: &tsuta_shell::Picture) -> Arc<Picture> {
    Arc::new(Picture { width: picture.width, height: picture.height, pixels: picture.pixels.to_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Engines without services. The window is nobody's, so no message arrives anywhere.
    pub(super) fn quiet() -> (Engines, State, PathBuf) {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("tsuta-win-engines-{}-{number}", std::process::id()));
        let (engines, state) = Engines::start(HWND::default(), 0, &home, Options::default(), false).unwrap();
        (engines, state, home)
    }

    /// A thread of the engines may still finish a file of its own in there.
    pub(super) fn away(home: &Path) {
        let until = Instant::now() + Duration::from_secs(3);
        while let Err(error) = std::fs::remove_dir_all(home) {
            assert!(Instant::now() < until, "{error}");
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn system_app_hits_keep_their_commands_without_hijacking_namesakes() {
        use crate::session::{Action, known_tool, tool_location};
        let (mut engines, mut state, home) = quiet();
        for name in ["control.exe", "Taskmgr.exe", "UserAccountControlSettings.exe"] {
            let path = tool_location(name).unwrap();
            assert_eq!(known_tool(&home.join(name)), None);
            let reply = engines.carry_out(&mut state, Command::OpenHit(path));
            assert!(matches!(reply.commands.as_slice(), [Command::System(Action::Tool(file))] if *file == name));
        }
        drop(engines);
        away(&home);
    }

    #[test]
    fn alerts_ignore_a_late_answer_and_only_a_visible_visit_counts_as_read() {
        use trellis_words::Language;
        use tsuta_shell::system::alerts::{Change, Wish};
        let _turn = crate::words::speak(Language::Korean);
        let (engines, mut state, home) = quiet();
        let mut reply = Reply::default();
        engines.alert_news(&mut state, Change::Added, &mut reply);
        assert!(state.alerts.unread && state.alerts.pending.is_none());
        state.open.push(Screen::Alerts);
        engines.visit_alerts(&mut state, true, &mut reply);
        let visit = state.alerts.visit;
        state.alerts.pending = Some(Wish::Read);
        let rows = crate::demo::state_of(Some(Screen::Alerts), Part::Usual, false).alerts.rows;
        let read = |visit| Change::Answer(visit, Wish::Read, Ok(rows.clone()));
        engines.alert_news(&mut state, read(visit - 1), &mut reply);
        assert!(state.alerts.rows.is_empty() && state.alerts.unread);
        state.tidying.sharing = true;
        engines.alert_news(&mut state, read(visit), &mut reply);
        assert!(state.alerts.rows.is_empty() && state.alerts.unread);
        state.tidying.sharing = false;
        engines.alert_news(&mut state, read(visit), &mut reply);
        assert_eq!(state.alerts.rows.len(), rows.len());
        assert!(!state.alerts.unread);
        engines.visit_alerts(&mut state, false, &mut reply);
        assert!(state.alerts.rows.is_empty());
        drop(engines);
        away(&home);
    }

    #[test]
    fn a_permission_answer_retries_only_the_visit_that_asked() {
        let _turn = crate::words::speak(trellis_words::Language::Korean);
        use tsuta_shell::system::alerts::{Problem, Wish};
        let (mut engines, mut state, home) = quiet();
        let mut reply = Reply::default();
        state.open.push(Screen::Alerts);
        state.alerts.visit = 2;
        state.alerts.pending = Some(Wish::Read);
        engines.other_news(&mut state, News::AlertAccess(1, Ok(())), &mut reply);
        state.tidying.sharing = true;
        engines.other_news(&mut state, News::AlertAccess(2, Ok(())), &mut reply);
        assert_eq!(state.alerts.pending, Some(Wish::Read));
        assert!(reply.changed.is_empty());
        state.tidying.sharing = false;
        engines.other_news(&mut state, News::AlertAccess(2, Err(Problem::Access)), &mut reply);
        assert_eq!(state.alerts.problem, Some(Problem::Access));
        state.alerts.pending = Some(Wish::Read);
        engines.other_news(&mut state, News::AlertAccess(2, Ok(())), &mut reply);
        // This test starts no services, so a fresh read reports the missing listener.
        assert_eq!(state.alerts.problem, Some(Problem::Read));
        assert!(state.alerts.pending.is_none());
        drop(engines);
        away(&home);
    }

    #[test]
    fn only_a_replaced_taskbar_gives_start_to_the_windows_key() {
        let _turn = crate::words::speak(trellis_words::Language::Korean);
        let (mut engines, mut state, home) = quiet();
        let mut reply = Reply::default();
        state.settings.instead = true;
        engines.shell_news(&mut state, Event::Start, &mut reply);
        let Command::Toggle(screen, part) = crate::bar::start() else { panic!("the leaf must toggle Start") };
        assert!(matches!(&reply.commands[..], [Command::Toggle(s, p)] if (*s, *p) == (screen, part)));
        engines.shell_news(&mut state, Event::Bars(BarChange::TaskbarStays), &mut reply);
        reply.commands.clear();
        engines.shell_news(&mut state, Event::Start, &mut reply);
        assert!(reply.commands.is_empty());
        drop(engines);
        away(&home);
    }

    #[test]
    fn notification_shortcuts_follow_the_switch_and_require_a_replaced_taskbar() {
        let _turn = crate::words::speak(trellis_words::Language::Korean);
        let (mut engines, mut state, home) = quiet();
        for instead in [true, false] {
            engines.carry_out(&mut state, Command::Instead(instead));
            for on in [false, true] {
                engines.carry_out(&mut state, Command::NotificationShortcuts(on));
                let mut reply = Reply::default();
                engines.shell_news(&mut state, Event::Notifications, &mut reply);
                engines.shell_news(&mut state, Event::QuickSettings, &mut reply);
                if instead && on {
                    assert!(matches!(&reply.commands[..], [Command::Alerts, Command::Toggle(Screen::Connections, Part::Usual)]));
                } else {
                    assert!(reply.commands.is_empty());
                }
            }
        }
        drop(engines);
        away(&home);
    }

    #[test]
    fn tray_labels_survive_missing_tooltips_late_names_and_unrelated_profiles() {
        let _turn = words::speak(trellis_words::Language::Korean);
        let mut icon = tray::TrayIcon {
            id: "live-5".into(),
            key: Some("guid:example".into()),
            promoted: false,
            name: " \n아이콘 1".into(),
            application: Some("Chat".into()),
            picture: None,
            plain: false,
            process: Some(27),
        };
        let mut names = HashMap::new();
        let app = |pid: u32, name: &str| App {
            name: name.into(),
            windows: vec![Open { process: pid, ..Open::default() }],
            ..App::default()
        };
        assert_eq!(tray_name(&icon, &[], &names), "Chat");
        assert_eq!(tray_name(&icon, &[app(27, "Chat Desktop")], &names), "Chat Desktop");
        assert_eq!(tray_name(&icon, &[app(27, "One"), app(27, "Two")], &names), "Chat");
        icon.name = " Icon 2\n  Icon Studio 2 \nStatus".into();
        assert_eq!(tray_name(&icon, &[], &names), "Icon Studio 2");
        icon.name.clear();
        icon.application = None;
        icon.key = Some(r"1:c:\apps\client.exe".into());
        assert_eq!(tray_name(&icon, &[], &names), "client");
        names.insert(r"c:\apps\client.exe".into(), "카카오톡".into());
        assert_eq!(tray_name(&icon, &[], &names), "카카오톡");
        icon.key = Some(tray::REMOVAL.into());
        assert_eq!(tray_name(&icon, &[], &names), "안전하게 제거");
        icon.key = None;
        assert_eq!(tray_name(&icon, &[], &names), "백그라운드 앱");
    }

    #[test]
    fn slack_identity_precedes_the_workspace_status_or_a_stale_pin() {
        let mut icon = tray::TrayIcon {
            id: "live-7".into(),
            key: Some("guid:example".into()),
            name: "Workspace\n3 unread".into(),
            application: Some("slack".into()),
            process: None,
            promoted: true,
            picture: None,
            plain: false,
        };
        let names = HashMap::new();
        assert_eq!(tray_name(&icon, &[], &names), "Slack");
        icon.promoted = false;
        icon.name = "Notifications paused".into();
        icon.application = None;
        icon.key = Some(r"0:c:\apps\slack.exe".into());
        assert_eq!(tray_name(&icon, &[], &names), "Slack");
        icon.key = Some(r"0:c:\apps\slack-helper.exe".into());
        assert_eq!(tray_name(&icon, &[], &names), "Notifications paused");
        let (mut engines, mut state, home) = quiet();
        engines.pins = vec![Pin {
            target: Target::File(r"C:\Apps\Update.exe".into()),
            window_id: Some("com.squirrel.slack.slack".into()),
            name: "Updater".into(),
            arguments: String::new(),
            folder: None,
        }];
        engines.list_apps(&mut state);
        assert_eq!(state.app("com.squirrel.slack.slack").unwrap().name, "Slack");
        drop(engines);
        away(&home);
    }

    #[test]
    fn two_browser_profiles_have_separate_bar_actions() {
        let (mut engines, mut state, home) = quiet();
        let pin = |profile: &str| Pin {
            target: Target::File(r"C:\Tools\browser.exe".into()),
            window_id: Some(profile.into()),
            name: profile.into(),
            arguments: format!("--profile={profile}"),
            folder: None,
        };
        engines.pins = vec![pin("First"), pin("Second")];
        engines.list_apps(&mut state);
        let second = state.apps[1].key.clone();
        assert_eq!(state.app(&second).unwrap().pin, Some(1));
        let icon = tsuta_shell::Picture { width: 1, height: 1, pixels: Arc::from([0; 4]) };
        let look = Seen { name: "Browser".into(), icon: Some(icon) };
        engines.other_news(&mut state, News::Look { key: second.clone(), look }, &mut Reply::default());
        let file = engines.pins[1].target.key();
        assert!(Arc::ptr_eq(state.icon(&file).unwrap(), state.icon(&second).unwrap()));
        assert!(state.icon(&state.apps[0].key).is_none());
        engines.carry_out(&mut state, Command::Unpin(second));
        assert_eq!(engines.pins, [pin("First")]);
        drop(engines);
        away(&home);
    }

    #[test]
    fn shortcuts_and_desktop_names_route_only_exact_settings_targets() {
        use crate::screens::settings::{Page, destination};
        for (target, page) in [
            (Target::app(alerts::SETTINGS_ID), Page::Home),
            (Target::app("Microsoft.Windows.ControlPanel"), Page::Control),
            (Target::File(r"shell:AppsFolder\Microsoft.Windows.ControlPanel".into()), Page::Control),
            (Target::File(crate::session::tool_location("control.exe").unwrap()), Page::Control),
            (Target::File("::{7B81BE6A-CE2B-4676-A29E-EB907A5126C5}".into()), Page::Software),
            (Target::File("ms-settings:appsfeatures".into()), Page::Software),
        ] {
            let mut start = Start::from(target);
            let action = launch_settings(&start).unwrap();
            assert_eq!(destination(&Command::System(action)), Some(page));
            start.arguments = "/other".into();
            assert_eq!(launch_settings(&start), None);
            start.arguments.clear();
            start.folder = Some(r"D:\Other".into());
            assert_eq!(launch_settings(&start), None);
        }
        for value in [
            r"D:\Other\control.exe",
            "control.exe",
            "my appwiz.cpl",
            "ms-settings:display?arg=1",
            r"::{7B81BE6A-CE2B-4676-A29E-EB907A5126C5}\child",
        ] {
            assert_eq!(launch_settings(&Start::from(Target::File(value.into()))), None);
        }
    }

    #[test]
    fn exact_settings_apps_from_start_open_the_same_pages_as_the_system_menu() {
        use crate::screens::settings::{Page, destination};
        let (mut engines, mut state, home) = quiet();
        for (id, page) in [(alerts::SETTINGS_ID, Page::Home), ("Microsoft.Windows.ControlPanel", Page::Control)] {
            let path = format!(r"shell:AppsFolder\{id}");
            let reply = engines.carry_out(&mut state, Command::OpenHit(path.into()));
            assert_eq!(reply.commands.first().and_then(destination), Some(page));
        }
        drop(engines);
        away(&home);
    }

    #[test]
    fn a_program_that_cannot_start_has_a_notice_even_without_a_windows_service() {
        let _turn = crate::words::speak(trellis_words::Language::Korean);
        let (mut engines, mut state, home) = quiet();
        let refused = |reply: Reply| matches!(&reply.commands[..], [Command::Say(text)] if text == words::not_started());
        engines.carry_out(&mut state, Command::OpenHit(r"shell:AppsFolder\Missing".into()));
        assert!(refused(engines.take(&mut state)));
        let mut reply = Reply::default();
        let failure = WindowChange::Refused { action: Action::Start, window: None };
        engines.shell_news(&mut state, Event::Windows(failure), &mut reply);
        assert!(refused(reply));
        drop(engines);
        away(&home);
    }

    #[test]
    fn a_prompt_waits_for_the_user_and_goes_away_while_others_look() {
        use crate::moments::Moment;
        let (mut engines, mut state, home) = quiet();
        let opens = |reply: &Reply| reply.commands.iter().any(|c| matches!(c, Command::Open(Screen::Moments, _)));
        let ask = |engines: &mut Engines, state: &mut State, text: &str| {
            let previous = state.moments.front().cloned();
            state.moments.enqueue(Moment::Reading(text.into()));
            let mut reply = Reply::default();
            engines.prompt(state, previous, &mut reply);
            reply
        };
        engines.away = true;
        assert!(!opens(&ask(&mut engines, &mut state, "one")));
        engines.away = false;
        assert!(opens(&engines.take(&mut state)));
        assert!(!opens(&engines.take(&mut state)));
        state.tidying.sharing = true;
        assert!(!opens(&ask(&mut engines, &mut state, "two")) && state.moments.front().is_none());
        state.tidying.sharing = false;
        assert!(opens(&ask(&mut engines, &mut state, "three")));
        drop(engines);
        away(&home);
    }

    #[test]
    fn quiet_arrivals_stay_in_history_even_while_it_is_open() {
        use crate::moments::{Id, Moment};
        use tsuta_shell::system::quiet::Quiet;
        use tsuta_shell::workspace::{
            downloads::Received,
            link::{Deed, DeedKind, FromTrellis, TrellisChange, Work, WorkState},
        };
        let (mut engines, mut state, home) = quiet();
        let (mail, send) = Mailbox::new(WindowId(0), 0);
        engines.mail = mail;
        let download = |name: &str| Event::Received(Received { path: home.join(name), bytes: 10, from: None });
        let opens = |reply: &Reply| reply.commands.iter().any(|c| matches!(c, Command::Open(Screen::Moments, _)));
        let trellis = |message| send(Event::Trellis(TrellisChange::Said(message)));
        let recycle = |id| {
            FromTrellis::Done(Deed {
                id,
                kind: Some(DeedKind::Recycle),
                title: "Sent to Recycle Bin".into(),
                text: String::new(),
                when: 123 + id,
                files: vec![home.join("leaf.txt")],
            })
        };
        send(Event::Quiet(Quiet::Priority));
        send(download("first.txt"));
        trellis(recycle(5)); // Replayed history on connection.
        assert!(!opens(&engines.take(&mut state)));
        assert_eq!(state.moments.deeds[0].0, Id::Trellis(5));
        assert!(state.moments.front().is_none());
        assert_eq!(state.moments.missed.len(), 1);
        engines.carry_out(&mut state, Command::ShowMoment(Moment::Deeds));
        state.open.push(Screen::Moments);
        send(Event::Quiet(Quiet::Off));
        send(Event::Quiet(Quiet::Alarms));
        send(download("second.txt"));
        assert!(engines.take(&mut state).commands.is_empty());
        assert_eq!(state.moments.missed.len(), 2);
        assert_eq!(state.moments.front(), Some(&Moment::Deeds));
        engines.carry_out(&mut state, Command::DismissMoment);
        state.open.clear();
        assert!(state.moments.front().is_none());
        let work = |state| {
            FromTrellis::Work(Work {
                id: 6,
                title: "leaf.txt".into(),
                text: String::new(),
                done: 1,
                total: 1,
                bytes_per_second: 0,
                state,
                window: 0,
            })
        };
        trellis(work(WorkState::Running));
        assert!(!opens(&engines.take(&mut state)));
        trellis(work(WorkState::Finished));
        trellis(recycle(6));
        assert!(opens(&engines.take(&mut state)));
        assert_eq!(state.moments.front(), Some(&Moment::Deeds));
        assert_eq!(state.moments.deeds[0].0, Id::Trellis(6));
        assert_eq!(state.moments.missed.len(), 2);
        engines.carry_out(&mut state, Command::DismissMoment);
        send(Event::Quiet(Quiet::Off));
        assert!(!opens(&engines.take(&mut state)));
        send(download("third.txt"));
        assert!(opens(&engines.take(&mut state)));
        send(Event::Quiet(Quiet::Alarms));
        assert!(!opens(&engines.take(&mut state)));
        assert!(state.moments.front().is_none());
        assert_eq!(state.moments.missed.len(), 3);
        drop(engines);
        away(&home);
    }

    #[test]
    fn a_gathered_file_survives_reopening_packing_and_clearing() {
        use tsuta_shell::workspace::link::{FromTrellis, TrellisChange};
        fn wait_for(engines: &mut Engines, state: &mut State, done: impl Fn(&State) -> bool) {
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                let reply = engines.take(state);
                assert!(!reply.commands.iter().any(|c| matches!(c, Command::Say(_))));
                if done(state) {
                    break;
                }
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let (mut engines, mut state, home) = quiet();
        let original = home.join("leaf.txt");
        std::fs::write(&original, "tomato").unwrap();
        let paths = vec![original.clone()];
        engines.trellis_news(TrellisChange::Said(FromTrellis::Gather { paths }), &mut state, &mut Reply::default());
        wait_for(&mut engines, &mut state, |state| state.drawer.len() == 1);
        drop(engines);
        let (mut engines, mut state) = Engines::start(HWND::default(), 0, &home, Options::default(), false).unwrap();
        engines.carry_out(&mut state, Command::RefreshDrawer);
        wait_for(&mut engines, &mut state, |state| state.drawer.len() == 1);
        engines.carry_out(&mut state, Command::Pack(Some(home.clone())));
        wait_for(&mut engines, &mut state, |state| !state.moments.deeds.is_empty());
        assert!(state.moments.works.is_empty());
        let archive = std::fs::read_dir(&home)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|ext| ext == "zip"))
            .unwrap();
        assert!(std::fs::read(archive).unwrap().starts_with(b"PK"));
        engines.carry_out(&mut state, Command::ClearDrawer);
        wait_for(&mut engines, &mut state, |state| state.drawer.is_empty());
        assert_eq!(std::fs::read_to_string(original).unwrap(), "tomato");
        drop(engines);
        away(&home);
    }

    #[test]
    fn failed_pack_keeps_the_drawer_and_stops_the_ring() {
        use trellis_actions::api::{ActionId, ActionKind, ActionState, ActionStatus, Failure, Reason};
        let _turn = crate::words::speak(trellis_words::Language::Korean);
        let (mut engines, mut state, home) = quiet();
        let original = home.join("tomato.txt");
        std::fs::write(&original, "harvest").unwrap();
        let mut drawer = crate::drawer::Drawer::default();
        drawer.change(&home, Command::AddToDrawer(vec![original.clone()])).unwrap();
        state.drawer = drawer.things;
        let archive = home.join("pack.zip");
        // Boundary of trellis_actions. Pack is reported as a copy with the archive as destination.
        let mut status = ActionStatus {
            id: ActionId(21),
            undoes: None,
            kind: ActionKind::Copy,
            state: ActionState::Running,
            items_done: 0,
            items_total: 1,
            bytes_done: 4,
            bytes_total: 7,
            bytes_per_second: 10,
            remaining: None,
            current: Some(original.clone()),
            into: Some(archive.clone()),
            results: vec![],
            arrivals: vec![],
            stayed: vec![],
            removed: vec![],
            failures: vec![],
        };
        engines.post.put(News::Task(tasks::Update::Status(Box::new(status.clone()))));
        engines.take(&mut state);
        assert_eq!(state.moments.works.len(), 1);
        status.state = ActionState::Finished;
        status.failures.push(Failure { path: archive, code: 112, reason: Reason::DiskFull, message: String::new() });
        engines.post.put(News::Task(tasks::Update::Status(Box::new(status))));
        let reply = engines.take(&mut state);
        assert!(reply.commands.iter().any(|c| matches!(c,Command::Say(message) if message==words::no_space())));
        assert!(state.moments.works.is_empty() && state.moments.deeds.is_empty());
        assert_eq!(crate::drawer::sources(&state.drawer).unwrap(), std::slice::from_ref(&original));
        assert_eq!(std::fs::read_to_string(original).unwrap(), "harvest");
        drop(engines);
        away(&home);
    }

    #[test]
    fn a_trial_does_not_change_windows_colours() {
        let _turn = crate::words::speak(trellis_words::Language::Korean);
        let (mut engines, mut state, home) = quiet();
        let reply = engines.carry_out(&mut state, Command::WindowsColours(true));
        assert!(matches!(&reply.commands[..], [Command::Say(_)]));
        assert!(!state.settings.windows_colours);
        assert!(engines.end_colours().is_none());
        drop(engines);
        away(&home);
    }

    #[test]
    fn unavailable_wallpaper_server_does_not_clear_the_saved_choice() {
        let (mut engines, mut state, home) = quiet();
        state.settings.wallpaper = true;
        let mut reply = Reply::default();
        engines.other_news(&mut state, News::Wallpaper(0, Err(())), &mut reply);
        assert!(engines.wall_pending);
        assert!(!reply.commands.iter().any(|c| matches!(c, Command::Wallpaper(false))));
        // An actual change of background by the user must still win.
        engines.other_news(&mut state, News::Wallpaper(0, Ok(false)), &mut reply);
        assert!(!engines.wall_pending);
        assert!(reply.commands.iter().any(|c| matches!(c, Command::Wallpaper(false))));
        drop(engines);
        away(&home);
    }

    #[test]
    fn a_trial_does_not_enable_wallpaper() {
        let _turn = crate::words::speak(trellis_words::Language::Korean);
        let (mut engines, mut state, home) = quiet();
        let reply = engines.carry_out(&mut state, Command::Wallpaper(true));
        assert!(matches!(&reply.commands[..], [Command::Say(_)]));
        assert!(!state.settings.wallpaper);
        assert!(!engines.wall_busy);
        assert!(!wallpaper::pending(&home));
        drop(engines);
        away(&home);
    }

    #[test]
    fn notes_and_settings_reach_the_disk() {
        let (mut engines, mut state, home) = quiet();
        let reply = engines.carry_out(&mut state, Command::AddTodo("종이 두께 묻기".into()));
        assert_eq!(reply.changed, [What::Notes]);
        assert!(matches!(&reply.commands[..], [Command::Say(_)]));
        engines.carry_out(&mut state, Command::Gauges(false));
        engines.carry_out(&mut state, Command::Instead(true));
        engines.finish(&state);
        drop(engines);
        let (engines, state) = Engines::start(HWND::default(), 0, &home, Options::default(), false).unwrap();
        assert_eq!((state.notes.todos.len(), state.settings.gauges, state.settings.instead), (1, false, true));
        // While it is only tried, nothing of Windows may change, so nobody is asked about it.
        assert_eq!(state.starts, None);
        assert!(!crate::bar::own_menu(&state).items.iter().any(|item| item.text == words::with_windows()));
        drop(engines);
        away(&home);
    }

    #[test]
    fn each_meter_update_uses_one_snapshot_and_keeps_a_missing_card_value_distinct_from_zero() {
        use tsuta_shell::system::load::LoadState;
        let (mut engines, mut state, home) = quiet();
        let mut reply = Reply::default();
        let next_tray = engines.tray_at;
        for (processor, graphics, graphics_present) in
            [(0.1, Some(0.42), true), (0.7, None, true), (0.0, None, false), (0.6, Some(0.0), true)]
        {
            let load = LoadState { processor, graphics, graphics_present, memory_used: 5, memory: 8, ..LoadState::default() };
            engines.shell_news(&mut state, Event::Load(load), &mut reply);
            assert_eq!(state.load, Some(load));
            assert_eq!(state.graphics_available, graphics_present);
            assert_eq!(engines.tray_at, next_tray);
        }
        drop(engines);
        away(&home);
    }

    #[test]
    fn one_sampler_for_visible_rings_stops_when_the_display_sleeps() {
        let (mut engines, mut state, home) = quiet();
        state.settings.gauges = true;
        engines.watch_rings(&state);
        assert!(engines.watch.is_some());
        engines.screen_on = false;
        engines.watch_rings(&state);
        assert!(engines.watch.is_none());
        engines.screen_on = true;
        state.settings.gauges = false;
        engines.watch_rings(&state);
        assert!(engines.watch.is_none());
        drop(engines);
        away(&home);
    }
}
