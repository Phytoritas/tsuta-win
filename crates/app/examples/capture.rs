//! Draws the real screens into picture files, without a window. For checking the look and for scripted
//! walks through the app. Usage
//!     capture <sample folder> [lang=en|ko] [favorites=Name,Name] [size=1240x780] [scale=2] [look=light|dark] [wall=picture] [at=folder] step...
//! With recent=folder,folder it shows the window that chooses a folder for another program.
//! With places=on it shows invented cloud roots, a portable device, WSL and the editor command.
//! properties=one.txt,two.txt shows the standalone card. After Alt+Enter,
//! properties:sample substitutes an invented location and application for a picture.
//! Steps are for example click:100,80 row:0,name key:ctrl+f type:text wait:300 shot:file.png, and visit:path
//! for a path that comes from another program.
//! With pointer=on, move:200,100 film:frames,30 glide:320,150,400 click:320,150 rest:600
//! draws a numbered PNG sequence at 30 frames per second. Times are in milliseconds.
//! reach:0,name,400 moves the pointer to a row.

use std::path::PathBuf;
use std::time::{Duration, Instant};
use trellis_actions::api::{ClipboardFiles, Drag};
use trellis_files::api::{Drive, DriveKind, FilesEvent};
use trellis_words::{Language, words};
use tsuta_trellis::app::{App, Button, Mods, Request};
use tsuta_trellis::canvas::Canvas;
use tsuta_trellis::choosing::Question;
use tsuta_trellis::engine::{Engine, Event};
use tsuta_trellis::geometry::{Color, Glide, Point};
use tsuta_trellis::graphics::Device;
use tsuta_trellis::settings::{Favorite, Look, RECYCLE_BIN, Settings};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::{HSTRING, Result};
use windows_numerics::{Matrix3x2, Vector2};

struct Film {
    folder: PathBuf,
    start: Instant,
    fps: u32,
    frames: u64,
    milliseconds: u64,
}

impl Film {
    fn new(value: &str, start: Instant) -> Self {
        let (folder, rate) = value.rsplit_once(',').expect("film requires a folder and a frame rate");
        let fps = rate.parse().expect("invalid frame rate");
        assert!(fps > 0, "expected a positive frame rate");
        std::fs::create_dir_all(folder).expect("cannot create the film folder");
        Self { folder: folder.into(), start, fps, frames: 0, milliseconds: 0 }
    }

    // Round the whole running time so short steps don't lose a frame each.
    fn steps(&mut self, millis: u64) -> u64 {
        let count = |ms: u64| (ms * u64::from(self.fps) + 500) / 1000;
        let before = count(self.milliseconds);
        self.milliseconds += millis;
        count(self.milliseconds) - before
    }

    fn next(&mut self) -> (Instant, PathBuf) {
        self.frames += 1;
        let now = self.start + Duration::from_secs_f64(self.frames as f64 / f64::from(self.fps));
        (now, self.folder.join(format!("{:06}.png", self.frames)))
    }
}

struct Stage {
    app: App,
    canvas: Canvas,
    target: ID2D1Bitmap1,
    readable: ID2D1Bitmap1,
    wall: Option<ID2D1Bitmap1>,
    images: IWICImagingFactory,
    scale: f32,
    drives: Vec<Drive>,
    requests: Vec<Request>,
    /// Stands in for the clipboard of Windows, which stays untouched.
    copied: Option<ClipboardFiles>,
    film: Option<Film>,
    pointer: bool,
    click: Option<(Point, Instant)>,
}

fn main() -> Result<()> {
    // Documents are read as in the real program, in a process of their own.
    if trellis_files::serve_pages() {
        return Ok(());
    }
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let sample = PathBuf::from(&arguments[0]);
    let option = |name: &str| arguments.iter().find_map(|word| word.strip_prefix(name)?.strip_prefix('='));
    let (width, height) = option("size").and_then(|size| size.split_once('x')).unwrap_or(("1240", "780"));
    let (width, height): (f32, f32) = (width.parse().unwrap(), height.parse().unwrap());
    let scale: f32 = option("scale").map_or(2.0, |scale| scale.parse().unwrap());
    // Real folders are looked at with an absolute path after "at=". Nothing is ever written there.
    assert!(sample.join("home").is_dir(), "the first folder needs a home of its own");
    unsafe { std::env::set_var("TRELLIS_HOME", sample.join("home")) };

    let favorite = |name: &str| {
        let path = sample.join(name);
        assert!(
            PathBuf::from(name).components().all(|part| matches!(part, std::path::Component::Normal(_))) && path.is_dir(),
            "each favorite must be a folder in the sample"
        );
        Favorite { name: name.into(), path: path.to_str().unwrap().into() }
    };
    let language = Language::from_code(option("lang").unwrap_or("en")).expect("unknown language");
    language.select();
    let favorites = match option("favorites") {
        Some(list) => list.split(',').filter(|name| !name.is_empty()).map(favorite).collect(),
        None => {
            let mut folders: Vec<_> = std::fs::read_dir(&sample)
                .unwrap()
                .flatten()
                .filter(|entry| entry.file_name() != "home" && entry.path().is_dir())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            folders.sort();
            folders.iter().take(4).map(|name| favorite(name)).collect::<Vec<_>>()
        }
    };
    let start = option("at")
        .map(|at| sample.join(at))
        .or_else(|| favorites.first().map(|folder| PathBuf::from(&folder.path)))
        .unwrap_or_else(|| sample.clone());
    let mut settings = Settings {
        language: Some(language),
        look: if option("look") == Some("dark") { Look::Dark } else { Look::Light },
        favorites,
        ..Settings::default()
    };
    if option("bin").is_some() {
        settings.favorites.push(Favorite { name: words().recycle_bin.into(), path: RECYCLE_BIN.into() });
    }
    if let Some(glass) = option("glass") {
        settings.glass = glass.parse().unwrap();
    }
    let mut app = match option("recent") {
        Some(recent) => {
            let recent = recent.split(',').map(|name| sample.join(name)).collect();
            App::to_choose(
                Engine::for_a_question(),
                settings,
                Question { start: Some(start), recent, ..Question::default() },
                Instant::now(),
            )
        }
        None if let Some(paths) = option("properties") => {
            let paths = paths.split(',').map(|path| sample.join(path)).collect();
            App::for_properties(Engine::for_a_question(), settings, paths, Instant::now())
        }
        None => App::new(Engine::start(), settings, Some(start), Instant::now()),
    };
    (app.width, app.height, app.scale) = (width, height, scale);
    if option("places") == Some("on") {
        use tsuta_trellis::system::{devices, places};
        app.integrations.places = Some(places::Places {
            clouds: vec![sample.join("OneDrive"), sample.join("공동 사진 보관함")],
            distributions: vec!["Ubuntu".into(), "Debian".into()],
            code: Some(sample.join("Code.exe")),
            ..Default::default()
        });
        app.integrations.devices.push(devices::Device {
            name: option("device").unwrap_or("Camera").to_owned(),
            camera: true,
            parsing: String::new(),
            icon: None,
        });
    }

    let canvas = Canvas::new(Device::new()?)?;
    let size = D2D_SIZE_U { width: (width * scale) as u32, height: (height * scale) as u32 };
    let images: IWICImagingFactory = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
    let bitmap = |options| unsafe {
        canvas.device.context.CreateBitmap(
            size,
            None,
            0,
            &D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                bitmapOptions: options,
                ..Default::default()
            },
        )
    };
    let (target, readable) =
        (bitmap(D2D1_BITMAP_OPTIONS_TARGET)?, bitmap(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW)?);
    let wall = option("wall").map(|path| load(&images, &canvas, path)).transpose()?;
    let drives = sample_drives();
    let mut stage = Stage {
        app,
        canvas,
        target,
        readable,
        wall,
        images,
        scale,
        drives,
        requests: Vec::new(),
        copied: None,
        film: None,
        pointer: option("pointer") == Some("on"),
        click: None,
    };
    stage.settle();
    for step in arguments[1..].iter().filter(|word| word.split('=').next().is_none_or(|start| start.contains(':'))) {
        let (name, value) = step.split_once(':').unwrap();
        stage.run(name, value)?;
    }
    Ok(())
}

impl Stage {
    fn run(&mut self, name: &str, value: &str) -> Result<()> {
        let mods = Mods { ctrl: name.starts_with("ctrl-"), shift: name.starts_with("shift-"), alt: false };
        let name = name.trim_start_matches("ctrl-").trim_start_matches("shift-");
        if self.film.is_none() {
            self.app.now = Instant::now();
        }
        match name {
            "film" => {
                self.film = Some(Film::new(value, self.app.now));
                return Ok(());
            }
            "glide" => {
                let (at, millis) = value.rsplit_once(',').unwrap();
                return self.advance(millis.parse().unwrap(), Some(point(at)), mods);
            }
            "reach" => {
                let (row, millis) = value.rsplit_once(',').unwrap();
                let at = self.row(row);
                return self.advance(millis.parse().unwrap(), Some(at), mods);
            }
            "rest" | "wait" if self.film.is_some() => return self.advance(value.parse().unwrap(), None, mods),
            "click" | "double" | "right" | "row" | "rightrow" => {
                let at = if name.ends_with("row") { self.row(value) } else { point(value) };
                let button = if name.starts_with("right") { Button::Right } else { Button::Left };
                self.click = Some((at, self.app.now));
                for click in 1..=if name == "double" { 2 } else { 1 } {
                    self.app.mouse_down(at, button, mods, click);
                    self.app.mouse_up(at, button);
                }
            }
            "move" => self.app.mouse_move(point(value), mods),
            "open" if self.film.is_some() => return self.run("row", value),
            "open" => self.open(value),
            "visit" => self.app.open_at(value, None),
            "properties" => {
                use tsuta_trellis::properties::Card;
                if value == "drive" {
                    let d = &self.drives[1];
                    let mut card = Card::new(vec![d.root.clone()], self.app.now);
                    card.drive = Some(trellis_files::properties::Volume {
                        name: d.label.clone(),
                        system: "NTFS".into(),
                        capacity: d.capacity,
                        free: d.free,
                    });
                    self.app.properties = Some(Box::new(card));
                } else {
                    let card = self.app.properties.as_mut().expect("open Properties first");
                    let d = card.details.as_mut().expect("file or folder");
                    if Language::current() != Language::windows()
                        && d.kind != words().file_various
                        && d.entry.as_ref().is_some_and(|e| !e.folder)
                    {
                        let ext = card.paths[0].extension().unwrap_or_default().to_string_lossy().to_uppercase();
                        d.kind = (words().file_type)(&ext);
                    }
                    d.location = Some(r"D:\Research\온실 관찰\12월".into());
                    if d.program.is_some() {
                        d.program = Some("Notes".into());
                    }
                    if value == "counting" {
                        d.count.totals.complete = false;
                    }
                    if value == "shortcut" {
                        d.target = Some(r"D:\Research\온실 관찰\생장 기록.xlsx".into());
                    }
                    if value == "long" {
                        d.location =
                            Some(r"D:\Research\Greenhouses\2026\온실별 관찰 기록\오전 10시 관찰\조사구별 생장 기록\12월".into());
                    }
                }
            }
            // A fictitious holder for pictures. Never asks a real program to close.
            "held" => {
                use trellis_actions::{api, locks};
                use tsuta_trellis::held::{Held, Retry};
                let paths = self.app.context().expect("column").paths();
                let retry = Retry {
                    id: api::ActionId(0),
                    request: api::Request::Recycle { paths: paths.clone() },
                    paths,
                    deleted: Vec::new(),
                    renamed: None,
                };
                let holder = locks::Holder {
                    name: "Word".into(),
                    process: 0,
                    started: 0,
                    program: Some(value.into()),
                    windows: vec![locks::Window { handle: 0, title: String::new() }],
                    sure: true,
                    own: false,
                };
                self.app.ask_user(tsuta_trellis::app::Dialog::Held(Box::new(Held::new(retry, vec![holder]))));
            }
            // Files held over a place, given as the path of one of them.
            "hold" => {
                let mut parts = value.splitn(3, ',');
                let at = format!("{},{}", parts.next().unwrap(), parts.next().unwrap());
                let paths = vec![PathBuf::from(parts.next().unwrap())];
                let (control, shift) = (mods.ctrl, mods.shift);
                let drag = Drag { paths, x: 0, y: 0, control, shift, can_copy: true, can_move: true, own: true };
                println!("hold {:?}", self.app.drag_over(point(&at), &drag));
            }
            "down" => {
                self.click = Some((point(value), self.app.now));
                self.app.mouse_down(point(value), Button::Left, mods, 1);
            }
            "up" => self.app.mouse_up(point(value), Button::Left),
            "leave" => self.app.mouse_leave(),
            "wheel" => {
                let (at, notches) = value.rsplit_once(',').unwrap();
                self.app.wheel(point(at), 0.0, notches.parse().unwrap(), mods);
            }
            "key" => self.key(value),
            "type" => value.chars().for_each(|letter| self.app.character(letter)),
            "compose" => self.app.compose(value),
            "commit" => self.app.commit(value),
            "wait" => {
                let end = Instant::now() + Duration::from_millis(value.parse().unwrap());
                while Instant::now() < end {
                    self.frame();
                }
            }
            "shot" => return self.shot(value),
            "time" if self.film.is_some() => {
                for _ in 0..value.parse::<u32>().unwrap() {
                    self.record()?;
                }
                return Ok(());
            }
            "time" => self.time(value.parse().unwrap()),
            "say" => println!("{value}"),
            _ => panic!("unknown step {name}"),
        }
        if self.film.is_some() {
            self.record()
        } else {
            self.settle();
            Ok(())
        }
    }

    fn advance(&mut self, millis: u64, destination: Option<Point>, mods: Mods) -> Result<()> {
        let frames = self.film.as_mut().expect("start a film before moving the pointer").steps(millis);
        let from = self.app.mouse.unwrap_or_default();
        for i in 1..=frames {
            if let Some(to) = destination {
                let t = i as f32 / frames as f32;
                let t = t * t * (3.0 - 2.0 * t);
                let at = Point { x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t };
                self.app.mouse_move(at, mods);
            }
            self.record()?;
        }
        if frames == 0
            && let Some(to) = destination
        {
            self.app.mouse_move(to, mods);
        }
        Ok(())
    }

    fn record(&mut self) -> Result<()> {
        let (now, path) = self.film.as_mut().unwrap().next();
        self.app.now = now;
        // Reading a folder or a preview takes real time. Keep the film clock still until it arrives.
        let started = Instant::now();
        loop {
            self.update();
            let app = &self.app;
            let loading = app
                .tab()
                .panes
                .iter()
                .flat_map(|pane| &pane.columns)
                .any(|column| column.failure.is_none() && column.listing.as_ref().is_none_or(|list| !list.complete));
            let waiting = loading
                || app.looking.is_some()
                || app.subject.asked.is_some()
                || app.subject.weighing.as_ref().is_some_and(|map| !map.complete)
                || app.find.as_ref().is_some_and(|find| find.id.is_some() && !find.complete && find.due.is_none());
            if !waiting {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(30), "timed out waiting for {}", path.display());
            std::thread::sleep(Duration::from_millis(3));
        }
        self.shot(path.to_str().unwrap())?;
        // Painting asks for thumbnails and document pages as they come into view.
        while self.app.asked_thumbnails.iter().any(|key| !self.app.thumbnails.contains_key(key))
            || self.app.subject.paper.as_ref().is_some_and(|paper| paper.waiting().is_some())
        {
            assert!(started.elapsed() < Duration::from_secs(30), "timed out waiting for pictures after {}", path.display());
            std::thread::sleep(Duration::from_millis(3));
            self.update();
        }
        Ok(())
    }

    /// The middle of a row, given as column and name in the active pane. "last" is the last column.
    /// A row out of sight is scrolled to first.
    fn row(&mut self, value: &str) -> Point {
        let (column, name) = value.split_once(',').unwrap();
        let height = self.app.row_height();
        let columns = &mut self.app.pane_mut().columns;
        let column = if column == "last" { columns.last_mut().unwrap() } else { &mut columns[column.parse::<usize>().unwrap()] };
        let row = column.entries().iter().position(|entry| entry.name == *name).unwrap_or_else(|| panic!("no row {name}"));
        let line = column.lines.of_row(row).unwrap_or_else(|| panic!("{name} is folded away"));
        let top = line as f64 * f64::from(height);
        let room = f64::from(column.area.h - height);
        if top < column.scroll.at || top > column.scroll.at + room {
            column.scroll = Glide::still((top - room / 2.0).max(0.0));
        }
        let (x, y) = (column.area.x + 90.0, column.area.y + (top - column.scroll.at) as f32 + height / 2.0);
        if self.film.is_none() {
            self.settle();
        } else {
            self.draw();
        }
        Point { x, y }
    }

    fn key(&mut self, value: &str) {
        let mut mods = Mods::default();
        let mut key = VIRTUAL_KEY(0);
        for part in value.split('+') {
            key = match part {
                "ctrl" => {
                    mods.ctrl = true;
                    continue;
                }
                "shift" => {
                    mods.shift = true;
                    continue;
                }
                "alt" => {
                    mods.alt = true;
                    continue;
                }
                "enter" => VK_RETURN,
                "esc" => VK_ESCAPE,
                "tab" => VK_TAB,
                "left" => VK_LEFT,
                "right" => VK_RIGHT,
                "up" => VK_UP,
                "down" => VK_DOWN,
                "home" => VK_HOME,
                "end" => VK_END,
                "above" => VK_PRIOR,
                "below" => VK_NEXT,
                "space" => VK_SPACE,
                "plus" => VK_OEM_PLUS,
                "minus" => VK_OEM_MINUS,
                "back" => VK_BACK,
                "delete" => VK_DELETE,
                "apps" => VK_APPS,
                "f2" => VK_F2,
                "f6" => VK_F6,
                "comma" => VK_OEM_COMMA,
                letter => VIRTUAL_KEY(letter.to_ascii_uppercase().as_bytes()[0].into()),
            };
        }
        let used = self.app.key(key, mods, false);
        println!("key {value} used {used}");
    }

    /// Draws until nothing moves and no result is on its way.
    fn settle(&mut self) {
        let started = Instant::now();
        let mut quiet = Instant::now();
        while quiet.elapsed() < Duration::from_millis(350) && started.elapsed() < Duration::from_secs(4) {
            if self.frame() {
                quiet = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    fn frame(&mut self) -> bool {
        let fresh = self.update();
        self.draw() || fresh
    }

    fn update(&mut self) -> bool {
        let events: Vec<Event> = self.app.engine.results.take();
        let fresh = !events.is_empty();
        self.app.events(events);
        // File type descriptions come from the host's shell. Use the built-in
        // description when showing another language.
        if Language::current() != Language::windows() {
            self.app.subject.facts.type_name.clear();
        }
        if self.drives[0].label != words().system_drive {
            self.drives = sample_drives();
        }
        if self.app.drives.len() != self.drives.len() || self.app.drives[0] != self.drives[0] {
            self.app.events(vec![Event::Files(FilesEvent::Drives(self.drives.clone().into()))]);
        }
        self.app.tick(if self.film.is_some() { self.app.now } else { Instant::now() });
        self.requests.append(&mut self.app.requests);
        for request in self.requests.drain(..) {
            println!("request {request:?}");
            match request {
                Request::CopyFiles { items, cut } => {
                    let paths = items.into_iter().map(|item| item.path).collect();
                    self.copied = Some(ClipboardFiles { paths, cut });
                }
                Request::PasteFiles { into } => self.app.pasted(Ok(self.copied.clone()), into, self.app.copies),
                _ => {}
            }
        }
        fresh
    }

    fn draw(&mut self) -> bool {
        let context = self.canvas.device.context.clone();
        unsafe {
            context.SetTarget(&self.target);
            context.SetDpi(96.0 * self.scale, 96.0 * self.scale);
            context.BeginDraw();
            context.Clear(Some(&D2D1_COLOR_F { r: 0.5, g: 0.5, b: 0.5, a: 1.0 }));
            if let Some(wall) = &self.wall {
                // An effect puts every pixel of its source on one pixel of the picture.
                let size = wall.GetPixelSize();
                let size = D2D_SIZE_F { width: size.width as f32 / self.scale, height: size.height as f32 / self.scale };
                let grow = (self.app.width / size.width).max(self.app.height / size.height);
                let (w, h) = (size.width * grow, size.height * grow);
                let (x, y) = ((self.app.width - w) / 2.0, (self.app.height - h) / 2.0);
                let matrix = self.app.theme.light.matrix().map(f32::to_ne_bytes).concat();
                let light = context.CreateEffect(&CLSID_D2D1ColorMatrix).unwrap();
                light.SetInput(0, wall, true);
                light.SetValue(0, D2D1_PROPERTY_TYPE_MATRIX_5X4, &matrix).unwrap();
                context.SetTransform(&Matrix3x2 { m11: grow, m12: 0.0, m21: 0.0, m22: grow, m31: x, m32: y });
                context.DrawImage(
                    &light.GetOutput().unwrap(),
                    None,
                    None,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER,
                );
                context.SetTransform(&Matrix3x2::identity());
            }
        }
        self.canvas.begin(self.scale);
        let moving = self.app.paint(&mut self.canvas);
        if self.pointer {
            self.paint_pointer().unwrap();
        }
        unsafe {
            context.EndDraw(None, None).unwrap();
            context.SetTarget(None);
        }
        moving
    }

    fn paint_pointer(&self) -> Result<()> {
        if let Some((center, since)) = self.click {
            let t = self.app.now.duration_since(since).as_secs_f32() / 0.38;
            if t < 1.0 {
                let radius = 9.0 + (2.0 - t) * t * 17.0;
                let ink = Color::rgb(0x106854).fade(1.0 - t);
                self.canvas.circle(center, radius, ink.fade(0.13));
                self.canvas.arc(center, radius, 0.0, 1.0, 4.0, ink.fade(0.14));
                self.canvas.arc(center, radius, 0.0, 1.0, 1.6, ink.fade(0.65));
            }
        }
        let Some(at) = self.app.mouse else { return Ok(()) };
        let pixel = |x, y| Vector2 { x: at.x + x, y: at.y + y };
        let context = &self.canvas.device.context;
        unsafe {
            let path = self.canvas.device.d2d_factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(pixel(0.0, 0.0), D2D1_FIGURE_BEGIN_FILLED);
            for (x, y) in [(0.0, 18.0), (4.5, 13.8), (8.0, 21.0), (11.2, 19.5), (7.8, 12.5), (14.3, 12.5)] {
                sink.AddLine(pixel(x, y));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            let brush = context.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
            context.FillGeometry(&path, &brush, None);
            brush.SetColor(&D2D1_COLOR_F { r: 0.08, g: 0.10, b: 0.12, a: 1.0 });
            context.DrawGeometry(&path, &brush, 1.2, None);
        }
        Ok(())
    }

    fn time(&mut self, frames: u32) {
        self.settle();
        let started = Instant::now();
        for _ in 0..frames {
            self.app.now = Instant::now();
            self.draw();
        }
        println!("{:.3} ms for one picture", started.elapsed().as_secs_f64() * 1000.0 / f64::from(frames));
    }

    /// Clicks a folder and tells when its names were drawn.
    fn open(&mut self, value: &str) {
        let at = self.row(value);
        let name = value.split_once(',').unwrap().1;
        let started = Instant::now();
        self.app.mouse_down(at, Button::Left, Mods::default(), 1);
        self.app.mouse_up(at, Button::Left);
        let mut first = None;
        let mut busy = started.elapsed();
        loop {
            let begin = Instant::now();
            self.frame();
            busy = busy.max(begin.elapsed());
            let columns = &self.app.tab().pane().columns;
            let column = columns.last().filter(|column| column.path.ends_with(name));
            if let Some(listing) = column.and_then(|column| column.listing.as_ref()) {
                let first = *first.get_or_insert(started.elapsed());
                if listing.complete {
                    let (first, all) = (first.as_secs_f64() * 1000.0, started.elapsed().as_secs_f64() * 1000.0);
                    let (count, busy) = (listing.entries.len(), busy.as_secs_f64() * 1000.0);
                    println!("first names after {first:.1} ms, all {count} after {all:.1} ms, longest picture {busy:.1} ms");
                    return;
                }
            }
        }
    }

    fn shot(&mut self, path: &str) -> Result<()> {
        self.draw();
        unsafe {
            self.readable.CopyFromBitmap(None, &self.target, None)?;
            let mapped = self.readable.Map(D2D1_MAP_OPTIONS_READ)?;
            let size = self.readable.GetPixelSize();
            let pixels = std::slice::from_raw_parts(mapped.bits, (mapped.pitch * size.height) as usize);
            let stream = self.images.CreateStream()?;
            stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
            let encoder = self.images.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.unwrap();
            frame.Initialize(None)?;
            frame.SetSize(size.width, size.height)?;
            let mut format = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut format)?;
            frame.WritePixels(size.height, mapped.pitch, pixels)?;
            frame.Commit()?;
            encoder.Commit()?;
            self.readable.Unmap()?;
        }
        println!("{path}");
        Ok(())
    }
}

fn load(images: &IWICImagingFactory, canvas: &Canvas, path: &str) -> Result<ID2D1Bitmap1> {
    unsafe {
        let decoder =
            images.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let converter = images.CreateFormatConverter()?;
        let (format, palette) = (&GUID_WICPixelFormat32bppPBGRA, WICBitmapPaletteTypeCustom);
        converter.Initialize(&decoder.GetFrame(0)?, format, WICBitmapDitherTypeNone, None, 0.0, palette)?;
        canvas.device.context.CreateBitmapFromWicBitmap(&converter, None)
    }
}

fn point(value: &str) -> Point {
    let (x, y) = value.split_once(',').unwrap();
    Point { x: x.parse().unwrap(), y: y.parse().unwrap() }
}

fn sample_drives() -> Vec<Drive> {
    let drive = |letter: char, label: &str, kind: DriveKind, capacity: u64, free: u64| Drive {
        letter,
        root: PathBuf::from(format!("{letter}:\\")),
        label: label.into(),
        kind,
        ready: true,
        capacity: capacity << 30,
        free: free << 30,
        target: None,
    };
    vec![
        drive('C', words().system_drive, DriveKind::System, 1862, 412),
        drive('D', words().data_drive, DriveKind::Fixed, 3725, 1290),
        drive('M', words().backup_drive, DriveKind::Removable, 9313, 2200),
        drive('G', words().cloud, DriveKind::Cloud, 2048, 903),
        drive('S', words().shared_drive, DriveKind::Network, 14900, 5120),
    ]
}
