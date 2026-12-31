//! Draws the panels of Tsuta Win into picture files, without a window and without touching this PC. All content is
//! that of the approved pictures. Usage
//!     capture_win [screen=sheet] [part=notes] [theme=light|dark] [size=1600x900] [scale=2] [lang=ko|en]
//!                 [wall=summer|file] [art=folder] [edge=top|bottom] [with=drawer|two|three|mixed] step...
//! With screen the state is that of the picture of this screen, and the screen is opened first. Steps are
//!     click:100,20 right:100,20 middle:100,20 double:100,20 move:100,20 down:100,20 up:100,20 wheel:100,20,-1
//!     key:ctrl+a type:text compose:text commit:text wait:300
//!     screen=calendars [with=ready|asking|connected|trouble] [calendars:kakao]
//!     screen=sheet part=calendar [with=busy-day|empty-day]
//!     screen=connections [with=crowded|empty|hotspot|mixed]
//!     screen=settings [part=control|system|display|sound|power|mouse|keyboard|apps|software|access|tsuta]
//!     screen=load [part=cpu|ram|gpu|startup] [with=empty|crowded]
//!     screen=alerts with=new-version, or without a screen for the mark on the bar
//!     screen=snap [with=top|lit|keys|drag] or screen=plate
//!     screen=picker [with=many|one|long|quarter] [size=900x1600]
//!     screen=desktop [with=folder|file|program|bin|corner|keyboard] key:home key:right
//!     with=split split:move,x,y split:top split:drag split:drop split:picker split:pick,x,y split:edge,x
//!     A move, drop, pick or change of edge takes the length of the next film step.
//!     open:sheet,notes toggle:sheet close:sheet theme:dark time:864 run:word,excel say:text share:on
//!     bar:hover:word sheet:step, for steps only this panel knows
//!     back:file.jpg for another background, names for the areas of everything that has a name
//!     shot:file.png film:folder,frames,milliseconds
//! A picture shows the moment, so wait for movements first. Places count from the corner of the screen.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use trellis_files::api::Picture;
use trellis_words::Language;
use tsuta_shell::snap::{Plan, SnapChange, zones};
use tsuta_shell::{Rect as Pixels, WindowId};
use tsuta_ui::canvas::Canvas;
use tsuta_ui::desk::BAR_HEIGHT;
use tsuta_ui::geometry::{Color, Point, Rect};
use tsuta_ui::graphics::Device;
use tsuta_ui::icons::Icon;
use tsuta_ui::layers::{self, Stage};
use tsuta_ui::theme::Desk;
use tsuta_win::demo::{self, Demo};
use tsuta_win::panel::*;
use tsuta_win::program::{Frames, Program, Site};
use tsuta_win::screens::Screen;
use tsuta_win::settings::ThemeChoice;
use tsuta_win::shown::Shown;
use tsuta_win::state::{Command, Part, State};
use tsuta_win::{assets, parts, words};
use windows::core::Result;

/// The blur of Windows behind glass, as a standard deviation.
const BLUR: f32 = 20.0;

/// Stands in for the windows.
#[derive(Default)]
struct Paper {
    jobs: Vec<(u64, Job)>,
    /// Stands in for the clipboard.
    copied: String,
    pastes: Vec<u64>,
}

struct Sheet {
    backdrop: Backdrop,
}

impl Frames for Paper {
    type Frame = Sheet;

    fn make(&mut self, device: &Device, _: Manners, _: Pixels) -> Result<(Sheet, Stage)> {
        Ok((Sheet { backdrop: Backdrop::None }, Stage::without_window(device, 1.0)))
    }

    fn window(&self, _: &Sheet) -> WindowId {
        WindowId::default()
    }

    fn place(&mut self, _: &mut Sheet, _: &Device, _: Pixels) -> Result<()> {
        Ok(())
    }

    fn shape(&mut self, frame: &mut Sheet, _: &Canvas, _: &Desk, backdrop: &Backdrop) -> Result<()> {
        frame.backdrop = backdrop.clone();
        Ok(())
    }

    fn is_ready(&self, _: &Sheet) -> bool {
        true
    }

    fn draw(&mut self, _: &mut Sheet, _: &mut Canvas, _: f32, _: Paint, _: &mut dyn FnMut(&mut Canvas, Rect)) -> Result<()> {
        // Everything is painted when a picture is asked for.
        Ok(())
    }

    fn show(&mut self, _: &mut Sheet, _: Manners, _: Option<&Sheet>) {}

    fn hide(&mut self, _: &mut Sheet) {}

    fn focus(&mut self, _: &Sheet) {}

    fn work(&mut self, pane: u64, job: Job) {
        self.jobs.push((pane, job));
    }

    fn paste(&mut self, pane: u64) {
        self.pastes.push(pane);
    }
}

struct Walk {
    program: Program<Paper>,
    wall: Arc<Picture>,
    size: (u32, u32),
    scale: f32,
    split: Option<Split>,
    /// The panel that has the pointer, and whether a button holds it there.
    over: Option<u64>,
    held: bool,
}

fn main() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| arguments.iter().find_map(|word| word.strip_prefix(name)?.strip_prefix('='));
    if option("lang") == Some("en") { Language::English } else { Language::Korean }.select();
    let dark = option("theme") == Some("dark");
    let screen = option("screen").map(|name| Screen::from_name(name).expect("a screen, see Screen::name"));
    let part = option("part").map_or(Part::Usual, part_of);
    let scale: f32 = option("scale").map_or(1.0, |scale| scale.parse().expect("a number"));
    let (width, height) = option("size").and_then(|size| size.split_once('x')).unwrap_or(("1600", "900"));
    let (width, height): (f32, f32) = (width.parse().expect("a width"), height.parse().expect("a height"));
    let size = ((width * scale).round() as u32, (height * scale).round() as u32);
    let sketch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/.desktop-stage-243b/draft2/sketch18/art");
    let art = option("art").map_or(sketch, PathBuf::from);
    let usual = match (screen, dark) {
        (Some(Screen::Sheet | Screen::Drawer), false) => "roof",
        (_, false) => "summer",
        (Some(Screen::Sheet | Screen::Sound | Screen::Tidy | Screen::Landing), true) => "green",
        (_, true) => "cross",
    };
    let wall = option("wall").unwrap_or(usual);
    let file = if wall.contains('.') { PathBuf::from(wall) } else { art.join(format!("{wall}.jpg")) };
    let wall = assets::decoded(&std::fs::read(&file).expect("the wallpaper, see art and wall"), Some(size))?;

    let mut demo = Demo::new(Some(art.clone()));
    let mut state = demo::state_of(screen, part, dark);
    match option("with") {
        Some(which) if screen == Some(Screen::Load) => demo::programs(&mut state, if which == "empty" { 0 } else { 80 }),
        Some(sizes) if screen == Some(Screen::Switcher) => {
            if let Some((apps, windows)) = sizes.split_once('x') {
                demo::switcher(&mut state, apps.parse().expect("program count"), windows.parse().expect("window count"));
            }
        }
        Some("drawer") => demo::drawer(&mut state),
        Some("new-version") => demo::new_version(&mut state),
        Some(which) if matches!(screen, Some(Screen::Connections | Screen::Settings)) => demo::connections(&mut state, which),
        Some(which @ ("desktops" | "crowded-desktops")) => demo::virtual_desktops(&mut state, which == "crowded-desktops"),
        Some(which) if screen == Some(Screen::Calendars) => demo::calendars(&mut state, which),
        Some(which @ ("busy-day" | "empty-day")) if screen == Some(Screen::Sheet) => demo::calendars(&mut state, which),
        Some(which @ ("two" | "three" | "mixed")) if screen == Some(Screen::Tidy) => {
            demo::tidy_monitors(&mut state, which, size, scale);
        }
        Some("empty") if screen == Some(Screen::Sheet) => {
            state.settings.city = None;
            state.weather = None;
            state.song = None;
            state.sounds = Default::default();
            state.notes = Default::default();
            state.clips.clear();
            state.desks.clear();
            state.day = Default::default();
        }
        _ => {}
    }
    let at_bottom = option("edge") == Some("bottom");
    let initial = screen.map(|screen| match screen {
        Screen::Desktop => demo::desktop(&mut state, option("with").unwrap_or(""), size),
        Screen::Snap | Screen::SnapPlate | Screen::SnapPicker => {
            demo.split(&mut state, screen, option("with").unwrap_or(""), size, scale, at_bottom)
        }
        _ => Command::Open(screen, part),
    });
    let split = if option("with") == Some("split") {
        Some(Split::new(&mut demo, &mut state, &art, size, scale, at_bottom)?)
    } else {
        None
    };
    demo.dress(&mut state);
    let mut program = Program::new(state, Box::new(demo), Device::quick()?, Paper::default())?;
    let whole = Rect::new(0.0, 0.0, width, height);
    let bar = Rect::new(0.0, if at_bottom { height - BAR_HEIGHT } else { 0.0 }, width, BAR_HEIGHT);
    let room = Room { screen: whole, work: whole, bar, at_bottom, anchor: None, monitor: 1 };
    program.windows_dark = dark;
    program.set_sites(vec![Site { room, scale, corner: (0, 0), slim: false, covered: false }]);
    let mut walk = Walk { program, wall, size, scale, split, over: None, held: false };
    if let Some(initial) = initial {
        walk.program.command(initial);
        walk.settle();
    }
    let options = ["lang", "theme", "screen", "part", "scale", "size", "art", "wall", "edge", "with"];
    let is_step = |word: &&String| !word.split_once('=').is_some_and(|(name, _)| options.contains(&name));
    for step in arguments.iter().filter(is_step) {
        walk.step(step)?;
    }
    Ok(())
}

fn part_of(name: &str) -> Part {
    use tsuta_win::screens::settings::Page;
    match name {
        "weather" => Part::Weather,
        "search" => Part::Search,
        "run" => Part::Run,
        "music" => Part::Music,
        "clips" => Part::Clips,
        "notes" => Part::Notes,
        "calendar" => Part::Calendar,
        "desks" => Part::Desks,
        "day" => Part::Day,
        "bluetooth" => Part::Bluetooth,
        "cpu" => Part::Processor,
        "ram" => Part::Memory,
        "gpu" => Part::Graphics,
        "startup" => Part::Startup,
        "control" => Part::Settings(Page::Control),
        "system" => Part::Settings(Page::System),
        "display" => Part::Settings(Page::Display),
        "sound" => Part::Settings(Page::Sound),
        "power" => Part::Settings(Page::Power),
        "storage" => Part::Settings(Page::Storage),
        "about" => Part::Settings(Page::About),
        "devices" => Part::Settings(Page::Devices),
        "mouse" => Part::Settings(Page::Mouse),
        "keyboard" => Part::Settings(Page::Keyboard),
        "network" => Part::Settings(Page::Network),
        "appearance" => Part::Settings(Page::Appearance),
        "apps" => Part::Settings(Page::Apps),
        "software" => Part::Settings(Page::Software),
        "accounts" => Part::Settings(Page::Accounts),
        "time" => Part::Settings(Page::Time),
        "gaming" => Part::Settings(Page::Gaming),
        "access" => Part::Settings(Page::Access),
        "privacy" => Part::Settings(Page::Privacy),
        "update" => Part::Settings(Page::Update),
        "tsuta" => Part::Settings(Page::Tsuta),
        _ => Part::Usual,
    }
}

/// The guide and the photograph behind the real panels. These two stand in for the windows moved by the shell.
struct Split {
    scenes: std::collections::HashMap<&'static str, Command>,
    halves: [Rect; 2],
    from: [Rect; 2],
    at: [Rect; 2],
    to: [Rect; 2],
    garden: Arc<Picture>,
    truss: Arc<Picture>,
    flower: Arc<Picture>,
    leaf: Arc<Picture>,
}

impl Split {
    fn new(demo: &mut Demo, state: &mut State, art: &Path, size: (u32, u32), scale: f32, bottom: bool) -> Result<Self> {
        let mut scene = |screen, name| demo.split(state, screen, name, size, scale, bottom);
        let scenes = std::collections::HashMap::from([
            ("top", scene(Screen::Snap, "top")),
            ("drag", scene(Screen::Snap, "drag")),
            ("drop", Command::SnapChanged(Box::new(SnapChange::DragEnded))),
            ("picker", scene(Screen::SnapPicker, "")),
        ]);
        let halves = zones(&state.tidying.monitors[0], Plan::Halves);
        let units = |px: i32| px as f32 / scale;
        let photo = |name: &str| assets::decoded(&std::fs::read(art.join(name)).expect("the photo for the guide"), None);
        Ok(Self {
            scenes,
            halves: std::array::from_fn(|i| {
                let area = halves[i];
                Rect::new(units(area.left), units(area.top), units(area.width()), units(area.height()))
            }),
            from: [Rect::default(); 2],
            at: [Rect::default(); 2],
            to: [Rect::default(); 2],
            garden: photo("greenhouse.jpg")?,
            truss: photo("truss.jpg")?,
            flower: photo("flower.jpg")?,
            leaf: photo("leaf.jpg")?,
        })
    }

    fn step(&mut self, stage: &str, numbers: &[f32]) -> Option<Command> {
        self.from = self.at;
        let [left, right] = self.halves;
        match stage {
            "move" => self.to[0] = Rect::new(numbers[0] - 124.0, numbers[1] - 18.0, 584.0, 558.0),
            "drop" => self.to[0] = left,
            "pick" => {
                self.from[1] = Rect::new(numbers[0] - 146.0, numbers[1] - 104.0, 292.0, 208.0);
                self.to[1] = right;
            }
            "edge" => {
                let dx = numbers[0] - left.right();
                self.to = [Rect { w: left.w + dx, ..left }, Rect { x: right.x + dx, w: right.w - dx, ..right }];
            }
            "top" | "drag" | "picker" => {}
            _ => panic!("unknown split step {stage}"),
        }
        self.scenes.remove(stage)
    }

    fn advance(&mut self, t: f32) {
        let mix = |a, b| a + (b - a) * t;
        self.at = std::array::from_fn(|i| {
            let (a, b) = (self.from[i], self.to[i]);
            Rect::new(mix(a.x, b.x), mix(a.y, b.y), mix(a.w, b.w), mix(a.h, b.h))
        });
        if t == 1.0 {
            self.from = self.to;
        }
    }

    fn paint(&self, canvas: &mut Canvas, state: &State) {
        let desk = state.desk();
        for (i, (key, id)) in [("word", 1), ("chrome", 102)].into_iter().enumerate() {
            let frame = self.at[i];
            if frame.is_empty() {
                continue;
            }
            for shade in desk.shades {
                canvas.shade(frame, 8.0, shade);
            }
            let title = state.title(WindowId(id));
            canvas.clipped_round(frame, 8.0, |canvas| {
                canvas.fill(frame, desk.ground);
                let (x, y, w) = (frame.x, frame.y, frame.w);
                if let Some(icon) = state.icon(key) {
                    canvas.app_icon(icon, Rect::new(x + 12.0, y + 9.0, 18.0, 18.0));
                }
                canvas.text(title, Rect::new(x + 40.0, y, w - 168.0, 36.0), parts::fact(state.dark), desk.ink);
                for (n, icon) in [Icon::Close, Icon::Maximize, Icon::Minimize].into_iter().enumerate() {
                    let area = Rect::new(frame.right() - 31.0 - n as f32 * 41.0, y + 8.0, 20.0, 20.0);
                    canvas.icon(icon, area, 1.25, desk.ink);
                }
                let body = Rect::new(x, y + 36.0, w, frame.h - 36.0);
                if i == 0 {
                    self.guide(canvas, desk, title, body);
                } else {
                    canvas.picture(&self.garden, body, 0.0, 1.0);
                }
            });
            canvas.outline(frame, 8.0, 1.0, desk.line);
        }
    }

    fn guide(&self, canvas: &mut Canvas, desk: &Desk, title: &str, body: Rect) {
        let sheet = if desk.theme.dark { Color::rgb(0x1E2A31) } else { Color::rgb(0xFFFFFD) };
        canvas.fill(body, desk.ink.fade(0.09));
        let page = Rect::new((body.center().x - 264.0).round(), body.y + 18.0, 528.0, 672.0);
        canvas.fill(page, sheet);
        canvas.outline(page, 0.0, 0.8, desk.line);
        let line = |x, y, w, h| Rect::new(page.x + x, page.y + y, w, h);
        let name = words::either("관찰 기록    /    온실", "Field notes    /    Greenhouse");
        canvas.text(name, line(32.0, 28.0, 464.0, 22.0), parts::bold(13.0), desk.accent);
        canvas.text(title.trim_end_matches(".docx"), line(30.0, 52.0, 464.0, 50.0), parts::bold(33.0), desk.ink);
        canvas.picture(&self.truss, line(32.0, 122.0, 464.0, 247.0), 0.0, 1.0);
        let caption = words::either("익어 가는 화방", "Ripening truss");
        canvas.text(caption, line(32.0, 373.0, 464.0, 27.0), parts::body(desk.theme.dark), desk.ink_soft);
        for (x, photo, name) in [
            (32.0, &self.flower, words::either("첫 화방 개화", "First flowers")),
            (270.0, &self.leaf, words::either("토마토 잎", "Tomato leaves")),
        ] {
            canvas.picture(photo, line(x, 432.0, 226.0, 154.0), 0.0, 1.0);
            canvas.text(name, line(x, 590.0, 226.0, 27.0), parts::body(desk.theme.dark), desk.ink_soft);
        }
    }
}

impl Walk {
    fn step(&mut self, step: &str) -> Result<()> {
        let (name, rest) = step.split_once(':').unwrap_or((step, ""));
        let numbers: Vec<f32> = rest.split(',').filter_map(|number| number.parse().ok()).collect();
        let place = || Point { x: numbers[0], y: numbers[1] };
        let of_screen = |rest: &str| {
            let (screen, part) = rest.split_once(',').unwrap_or((rest, ""));
            (Screen::from_name(screen).expect("a screen"), part_of(part))
        };
        match name {
            "move" => self.pointer(Pointer::Move(place())),
            "down" => self.pointer(Pointer::Down(place(), Button::Left, 1)),
            "up" => self.pointer(Pointer::Up(place(), Button::Left)),
            "click" => self.click(place(), Button::Left, 1),
            "double" => {
                self.click(place(), Button::Left, 1);
                self.click(place(), Button::Left, 2);
            }
            "right" => self.click(place(), Button::Right, 1),
            "middle" => self.click(place(), Button::Middle, 1),
            "wheel" => self.pointer(Pointer::Wheel(place(), numbers[2])),
            "key" => self.key(rest),
            "type" => rest.chars().for_each(|letter| {
                self.write(|shown, state, canvas| shown.letters(state, canvas, &letter.to_string()));
            }),
            "compose" => self.write(|shown, state, canvas| shown.compose(state, canvas, rest)),
            "commit" => self.write(|shown, state, canvas| shown.commit(state, canvas, rest)),
            "wait" => self.wait(Duration::from_millis(numbers[0] as u64)),
            "split" => {
                let stage = rest.split(',').next().unwrap();
                let split = self.split.as_mut().expect("start with with=split");
                if let Some(command) = split.step(stage, &numbers) {
                    self.program.command(command);
                }
            }
            "open" => self.program.command({
                let (screen, part) = of_screen(rest);
                Command::Open(screen, part)
            }),
            "toggle" => self.program.command({
                let (screen, part) = of_screen(rest);
                Command::Toggle(screen, part)
            }),
            "close" => self.program.command(Command::Close(of_screen(rest).0)),
            "theme" => {
                let choice = if rest == "dark" { ThemeChoice::Dark } else { ThemeChoice::Light };
                self.program.command(Command::Theme(choice));
            }
            "time" => {
                let now = tsuta_index::Moment { minute: numbers[0] as u16, ..self.program.state.now };
                self.program.minute(now);
            }
            "run" => {
                let keys: Vec<&str> = rest.split(',').collect();
                demo::run(&mut self.program.state, &keys);
                let changed = vec![tsuta_win::state::What::Windows];
                self.program.take_over(tsuta_win::engine::Reply { changed, commands: Vec::new() });
            }
            "say" => self.program.command(Command::Say(rest.to_owned())),
            "share" => self.program.command(Command::Share(rest == "on")),
            "back" => {
                let file = std::fs::read(rest).expect("the background");
                self.wall = assets::decoded(&file, Some(self.size))?;
            }
            "names" => {
                for shown in self.program.panes.iter().filter(|pane| pane.is_open()).map(|pane| &pane.shown) {
                    for named in shown.panel.names(&shown.view(&self.program.state)) {
                        let at = named.area.moved(shown.area.x, shown.area.y).center();
                        println!("{:.0},{:.0} {} {}", at.x, at.y, shown.screen.map_or("bar", Screen::name), named.name);
                    }
                }
            }
            "shot" => self.shot(Path::new(rest))?,
            "film" => {
                let mut parts = rest.split(',');
                let folder = PathBuf::from(parts.next().unwrap_or_default());
                let count: u32 = parts.next().and_then(|count| count.parse().ok()).expect("how many pictures");
                let time: u64 = parts.next().and_then(|time| time.parse().ok()).expect("milliseconds between them");
                std::fs::create_dir_all(&folder).expect("a folder for the pictures");
                for number in 0..count {
                    if let Some(split) = &mut self.split {
                        let t = (number + 1) as f32 / count as f32;
                        split.advance(t * t * (3.0 - 2.0 * t));
                    }
                    self.shot(&folder.join(format!("{number:04}.png")))?;
                    self.wait(Duration::from_millis(time));
                }
            }
            "drawer" if rest == "empty" => self.program.command(Command::ClearDrawer),
            "moments" if matches!(rest, "got" | "move" | "read" | "back") => {
                use tsuta_win::moments::Moment;
                let moment = self
                    .program
                    .state
                    .moments
                    .queue
                    .iter()
                    .find(|m| {
                        matches!(
                            (rest, m),
                            ("got", Moment::Download { .. })
                                | ("move", Moment::Work(_))
                                | ("read", Moment::Reading(_))
                                | ("back", Moment::Deeds)
                        )
                    })
                    .expect("start with screen=moments")
                    .clone();
                self.program.command(Command::ShowMoment(moment));
            }
            "bar" => assert!(self.program.demo(None, rest), "the bar does not know {rest}"),
            other => {
                let screen = Screen::from_name(other).unwrap_or_else(|| panic!("{step} is no step"));
                assert!(self.program.demo(Some(screen), rest), "{other} does not know {rest}");
            }
        }
        self.settle();
        Ok(())
    }

    fn click(&mut self, at: Point, button: Button, clicks: u32) {
        self.pointer(Pointer::Move(at));
        self.pointer(Pointer::Down(at, button, clicks));
        self.pointer(Pointer::Up(at, button));
    }

    /// Finds the panel under the pointer, as Windows would.
    fn pointer(&mut self, pointer: Pointer) {
        let at = match pointer {
            Pointer::Move(at) | Pointer::Down(at, ..) | Pointer::Up(at, _) | Pointer::Wheel(at, _) => at,
            Pointer::Leave => return,
        };
        let found = match self.over.filter(|_| self.held) {
            Some(holder) => self.program.pane(holder).map(|pane| {
                let area = pane.shown.area;
                (holder, Point { x: at.x - area.x, y: at.y - area.y })
            }),
            None => self.program.panel_at(1, at),
        };
        let number = found.map(|(number, _)| number);
        if self.over != number
            && let Some(before) = std::mem::replace(&mut self.over, number)
        {
            self.program.pointer(before, Pointer::Leave, Mods::default());
        }
        let Some((number, at)) = found else {
            if matches!(pointer, Pointer::Down(..)) {
                self.program.leave_all();
                self.program.settle();
            }
            return;
        };
        let pointer = match pointer {
            Pointer::Move(_) => Pointer::Move(at),
            Pointer::Down(_, button, clicks) => Pointer::Down(at, button, clicks),
            Pointer::Up(_, button) => Pointer::Up(at, button),
            Pointer::Wheel(_, notches) => Pointer::Wheel(at, notches),
            Pointer::Leave => Pointer::Leave,
        };
        match pointer {
            Pointer::Down(..) => self.held = true,
            Pointer::Up(..) => self.held = false,
            _ => {}
        }
        self.program.pointer(number, pointer, Mods::default());
    }

    fn key(&mut self, name: &str) {
        let mut mods = Mods::default();
        let mut last = name;
        for word in name.split('+') {
            match word {
                "ctrl" => mods.ctrl = true,
                "shift" => mods.shift = true,
                "alt" => mods.alt = true,
                word => last = word,
            }
        }
        let key = match last {
            "enter" => Key::Enter,
            "escape" => Key::Escape,
            "tab" => Key::Tab,
            "space" => Key::Space,
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" => Key::PageUp,
            "pagedown" => Key::PageDown,
            "backspace" => Key::Backspace,
            "delete" => Key::Delete,
            word => match word.strip_prefix('f').and_then(|number| number.parse().ok()) {
                Some(number) => Key::Function(number),
                None => Key::Letter(word.to_uppercase().chars().next().expect("a key")),
            },
        };
        let focused = self.program.focused().expect("a panel that takes keys");
        self.program.key(focused, key, mods);
    }

    fn write(&mut self, write: impl FnOnce(&mut Shown, &tsuta_win::state::State, &mut Canvas) -> bool) {
        let focused = self.program.focused().expect("a panel that takes keys");
        self.program.write(focused, write);
    }

    /// Lets time go by without waiting, with everything that was set for it.
    fn wait(&mut self, time: Duration) {
        let end = layers::now() + time;
        while let Some(next) = self.program.next_wake().filter(|next| *next <= end) {
            layers::pass(next.saturating_duration_since(layers::now()));
            self.program.wake();
            self.settle();
        }
        layers::pass(end.saturating_duration_since(layers::now()));
    }

    /// Does what other threads would do.
    fn settle(&mut self) {
        loop {
            self.program.settle();
            if let Some((pane, job)) = self.program.frames.jobs.pop() {
                self.program.done(pane, job());
                continue;
            }
            if let Some(pane) = self.program.frames.pastes.pop() {
                let text = self.program.frames.copied.clone();
                self.program.pasted(pane, &text);
                continue;
            }
            self.program.paint();
            return;
        }
    }

    fn shot(&mut self, file: &Path) -> Result<()> {
        let now = layers::now();
        let program = &mut self.program;
        // Sheets lie under their bar, everything else above it.
        let mut order: Vec<usize> = (0..program.panes.len()).filter(|index| program.panes[*index].is_seen()).collect();
        let level = |pane: &tsuta_win::program::Pane<Sheet>| match (pane.manners().under_bar, pane.shown.screen) {
            (true, _) => 0,
            (_, None) => 1,
            _ => 2,
        };
        order.sort_by_key(|index| level(&program.panes[*index]));
        let (panes, state) = (&mut program.panes, &program.state);
        let whole = Rect::new(0.0, 0.0, self.size.0 as f32 / self.scale, self.size.1 as f32 / self.scale);
        let (wall, scale) = (self.wall.clone(), self.scale);
        let picture = program.canvas.picture_of(self.size, scale, |canvas| {
            canvas.picture(&wall, whole, 0.0, 1.0);
            if let Some(split) = &self.split {
                split.paint(canvas, state);
            }
            for index in order {
                let shown = &mut panes[index].shown;
                let area = shown.area;
                let seen = Rect::new(
                    area.x.max(0.0),
                    area.y.max(0.0),
                    area.right().min(whole.w) - area.x.max(0.0),
                    area.bottom().min(whole.h) - area.y.max(0.0),
                );
                let frost = canvas.frost_in(seen, BLUR, Some(shown.view(state).desk.light));
                let backdrop = shown.backdrop(state);
                let shape = match &backdrop {
                    Backdrop::Shape(corners) => canvas.shape_of(corners),
                    _ => None,
                };
                let view = shown.view(state);
                let inside = shown.inside();
                let Shown { stage, panel, .. } = shown;
                canvas.moved(area.x, area.y, |canvas| {
                    let ground = |canvas: &mut Canvas| {
                        let Some(frost) = &frost else { return };
                        // The blurred copy belongs to the screen, so it is drawn from its corner.
                        let mut put = |part: Rect, radius: f32| {
                            canvas.moved(-area.x, -area.y, |canvas| {
                                canvas.frosted(frost, part.moved(area.x, area.y), radius);
                            });
                        };
                        match &backdrop {
                            Backdrop::None => {}
                            Backdrop::Whole => put(inside, 0.0),
                            Backdrop::Rounds(rounds) => rounds.iter().for_each(|(part, radius)| put(*part, *radius)),
                            Backdrop::Shape(_) => {
                                if let Some(shape) = &shape {
                                    canvas.frosted_shape(frost, shape);
                                }
                            }
                        }
                    };
                    stage.paint(canvas, inside, now, ground, |canvas| panel.paint(canvas, inside, &view));
                });
            }
        })?;
        let picture = tsuta_shell::Picture { width: picture.width, height: picture.height, pixels: picture.pixels.into() };
        std::fs::write(file, picture.to_png()?).expect("the picture can be written");
        println!("{} at {}", file.display(), words::clock(self.program.state.now.minute));
        Ok(())
    }
}
