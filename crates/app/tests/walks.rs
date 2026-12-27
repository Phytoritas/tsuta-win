//! Walks through the app with mouse and keyboard, without a window. Folders, both engines and the drawing are
//! real, so a row is pressed where the picture shows it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};
use trellis_actions::api as actions;
use trellis_files::api::{Entry, Failure, FileTime, FilesEvent, FolderState, Found, Listing, Reason};
use tsuta_trellis::app::*;
use tsuta_trellis::canvas::Canvas;
use tsuta_trellis::choosing::Question;
use tsuta_trellis::engine::{Engine, Event};
use tsuta_trellis::geometry::Point;
use tsuta_trellis::graphics::Device;
use tsuta_trellis::lines::Line;
use tsuta_trellis::settings::{Beginning, Favorite, Group, Settings};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface};

const NONE: Mods = Mods { ctrl: false, shift: false, alt: false };
const CTRL: Mods = Mods { ctrl: true, ..NONE };
const SHIFT: Mods = Mods { shift: true, ..NONE };
const ALT: Mods = Mods { alt: true, ..NONE };

/// Results that reach the app only later.
#[derive(Clone, Copy, PartialEq)]
enum Late {
    Nothing,
    Lists,
    All,
}

struct Walk {
    app: App,
    canvas: Canvas,
    target: ID2D1Bitmap1,
    folder: PathBuf,
    requests: Vec<Request>,
    held: Vec<Event>,
    late: Late,
    /// The time for the app while everything has to happen at once, however slow this PC is.
    moment: Option<Instant>,
}

impl Walk {
    /// Shows a new folder with these files. A name that ends with a backslash is a folder.
    fn new(name: &str, files: &[&str]) -> Walk {
        static HOME: Once = Once::new();
        let ground = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        HOME.call_once(|| unsafe { std::env::set_var("TRELLIS_HOME", ground.join("home")) });
        let folder = ground.join(format!("{name}-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        for file in files {
            let path = folder.join(file.trim_end_matches('\\'));
            if file.ends_with('\\') {
                std::fs::create_dir_all(path).unwrap();
            } else {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, file).unwrap();
            }
        }
        let favorite = Favorite { name: "시작".into(), path: folder.to_str().unwrap().into() };
        let settings = Settings {
            language: Some(trellis_words::Language::Korean),
            favorites: vec![favorite],
            preview: false,
            ..Settings::default()
        };
        let mut app = App::new(Engine::start(), settings, Some(folder.clone()), Instant::now());
        (app.width, app.height, app.scale) = (1240.0, 780.0, 1.0);

        let canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let about = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };
        let size = D2D_SIZE_U { width: 1240, height: 780 };
        let target = unsafe { canvas.device.context.CreateBitmap(size, None, 0, &about) }.unwrap();
        let (requests, held, late) = (Vec::new(), Vec::new(), Late::Nothing);
        let mut walk = Walk { app, canvas, target, folder, requests, held, late, moment: None };
        walk.until("the first list", |app| app.pane().column().is_some_and(|column| column.listing.is_some()));
        walk.settle();
        walk
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    /// The window that chooses a folder for another program. The last folder is one it used lately.
    fn choosing(name: &str, files: &[&str], start: &str) -> Walk {
        let mut walk = Walk::new(name, files);
        let recent = files.last().map(|last| walk.path(last.trim_end_matches('\\'))).into_iter().collect();
        let question = Question { start: Some(walk.path(start)), recent, ..Question::default() };
        let settings = walk.app.settings.clone();
        walk.app = App::to_choose(Engine::for_a_question(), settings, question, Instant::now());
        (walk.app.width, walk.app.height, walk.app.scale) = (980.0, 640.0, 1.0);
        walk.until("the first list", |app| app.pane().column().is_some_and(|column| column.listing.is_some()));
        walk.settle();
        walk.requests.clear();
        walk
    }

    /// The folder that is about to be given back, as seen from the folder of this walk.
    fn chosen_folder(&self) -> String {
        let folder = self.app.chosen_folder().unwrap();
        folder.strip_prefix(&self.folder).unwrap().to_str().unwrap().to_owned()
    }

    fn answer(&self) -> Option<&Path> {
        self.app.choosing.as_ref().unwrap().answer.as_deref()
    }

    /// Ends the app and starts it with these settings, as the next day would.
    fn restart(&mut self, settings: Settings) {
        self.app = App::new(Engine::start(), settings, None, Instant::now());
        (self.app.width, self.app.height, self.app.scale) = (1240.0, 780.0, 1.0);
        self.until("the first list", |app| app.pane().column().is_some_and(|column| column.listing.is_some()));
        self.settle();
    }

    fn now(&self) -> Instant {
        self.moment.unwrap_or_else(Instant::now)
    }

    fn frame(&mut self) -> bool {
        let results = std::mem::take(&mut self.held).into_iter().chain(self.app.engine.results.take());
        let is_late = |event: &Event| match self.late {
            Late::Nothing => false,
            Late::Lists => matches!(event, Event::Files(_)),
            Late::All => true,
        };
        let (held, ready): (Vec<_>, Vec<_>) = results.partition(is_late);
        let fresh = !ready.is_empty();
        self.held = held;
        self.app.now = self.now();
        if fresh {
            self.app.events(ready);
        }
        self.app.tick(self.now());
        self.requests.append(&mut self.app.requests);
        let context = self.canvas.device.context.clone();
        unsafe {
            context.SetTarget(&self.target);
            context.BeginDraw();
        }
        self.canvas.begin(1.0);
        let moving = self.app.paint(&mut self.canvas);
        unsafe {
            context.EndDraw(None, None).unwrap();
            context.SetTarget(None);
            // Pictures that nobody sees would pile up in memory.
            self.canvas.device.d3d.GetImmediateContext().unwrap().Flush();
        }
        moving || fresh
    }

    /// Until nothing moves and no result came for a while. A folder that is still being read gets more time.
    fn settle(&mut self) {
        let start = Instant::now();
        let mut quiet = start;
        while quiet.elapsed() < Duration::from_millis(300)
            || (self.is_reading() || self.is_working()) && start.elapsed() < Duration::from_secs(30)
        {
            if self.frame() {
                quiet = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn is_reading(&self) -> bool {
        let mut columns = self.app.tab().panes.iter().flat_map(|pane| &pane.columns);
        let unread = columns.any(|column| column.listing.is_none() && column.failure.is_none());
        self.late == Late::Nothing && (unread || self.app.looking.is_some())
    }

    /// Work on files that no question holds up. A busy PC can need longer than a moment for it.
    fn is_working(&self) -> bool {
        self.late == Late::Nothing && self.app.dialogs.is_empty() && !self.asks_for_nothing()
    }

    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(&self.app) {
            assert!(start.elapsed() < Duration::from_secs(60), "waited in vain for {what}");
            self.frame();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The middle of a file name in a pane.
    fn place(&self, pane: usize, name: &str) -> Point {
        let path = self.path(name);
        let columns = &self.app.tab().panes[pane].columns;
        let column = columns.iter().find(|column| Some(column.path.as_path()) == path.parent()).expect("the column is open");
        let row = column.row_named(path.file_name().unwrap()).expect("the row is there");
        let line = column.lines.of_row(row).expect("it is not folded away");
        let top = line as f64 * f64::from(self.app.row_height()) - column.scroll.at;
        Point { x: column.area.x + 60.0, y: column.area.y + top as f32 + self.app.row_height() / 2.0 }
    }

    fn press(&mut self, at: Point, mods: Mods) {
        self.app.now = self.now();
        self.app.mouse_down(at, Button::Left, mods, 1);
    }

    fn release(&mut self, at: Point) {
        self.app.now = self.now();
        self.app.mouse_up(at, Button::Left);
        self.frame();
    }

    fn move_to(&mut self, at: Point) {
        self.app.now = self.now();
        self.app.mouse_move(at, NONE);
        self.frame();
    }

    fn click(&mut self, pane: usize, name: &str, mods: Mods) {
        let at = self.place(pane, name);
        self.press(at, mods);
        self.release(at);
    }

    fn click_on(&mut self, target: Target, mods: Mods) {
        let at = self.area(target);
        self.press(at, mods);
        self.release(at);
    }

    fn right_click(&mut self, pane: usize, name: &str) {
        self.right_click_at(self.place(pane, name));
    }

    fn right_click_at(&mut self, at: Point) {
        self.app.now = self.now();
        self.app.mouse_down(at, Button::Right, NONE, 1);
        self.app.mouse_up(at, Button::Right);
        self.frame();
    }

    fn key(&mut self, key: VIRTUAL_KEY, mods: Mods) {
        self.app.now = self.now();
        self.app.key(key, mods, false);
        self.frame();
    }

    fn letters(&mut self, text: &str) {
        text.chars().for_each(|letter| self.app.character(letter));
        self.frame();
    }

    /// The middle of something that reacts to the mouse.
    fn area(&self, target: Target) -> Point {
        self.app.areas.iter().rev().find(|(_, other)| *other == target).expect("it is in sight").0.center()
    }

    fn chosen(&self) -> Vec<PathBuf> {
        self.app.context().unwrap().paths()
    }

    /// The names and headings of the first column from the top.
    fn lines(&self) -> Vec<String> {
        let column = &self.app.pane().columns[0];
        let listing = column.listing.as_ref().unwrap();
        let text = |line| match line {
            Line::Row(row) => listing.entries[row].name.to_string_lossy().into_owned(),
            Line::Heading(section) => format!("[{}]", tsuta_trellis::format::section(&listing.sections[section].kind)),
        };
        (0..).map_while(|line| column.lines.at(line)).map(text).collect()
    }

    fn favorites(&self) -> Vec<&str> {
        self.app.settings.favorites.iter().map(|favorite| favorite.name.as_str()).collect()
    }

    /// Presses the entry of the open menu that does this.
    fn choose(&mut self, command: Command) {
        let menu = self.app.menu.as_ref().expect("a menu is open");
        let index = menu.entries.iter().position(|entry| entry.command == command).expect("it is in the menu");
        self.click_on(Target::Menu(index), NONE);
    }

    fn tags(&self, name: &str) -> Vec<String> {
        self.app.tags_of(&self.path(name)).into_iter().map(|tag| tag.name).collect()
    }

    fn drag(&self, name: &str) -> actions::Drag {
        let paths = vec![self.path(name)];
        actions::Drag { paths, x: 0, y: 0, control: false, shift: false, can_copy: true, can_move: true, own: true }
    }

    fn asks_for_nothing(&self) -> bool {
        self.app.asked.is_empty() && self.app.jobs.is_empty()
    }

    /// Writes a file and shows it in the panel at the right side.
    fn preview(&mut self, name: &str, text: &str) {
        std::fs::write(self.path(name), text).unwrap();
        self.until("the new file", |app| app.pane().columns[0].row_named(OsStr::new(name)).is_some());
        self.app.settings.preview = true;
        self.click(0, name, NONE);
        self.until("its content", |app| app.subject.is_read());
        self.settle();
    }

    /// The page at the upper edge of the document in sight.
    fn page(&self) -> usize {
        let paper = self.app.subject.paper.as_ref().expect("it has pages");
        paper.page_at(self.app.subject.scroll.at + 1.0, paper.lay())
    }

    /// What the question about deleting for good is about.
    fn doomed(&self) -> Vec<actions::Doomed> {
        match self.app.dialogs.front() {
            Some(Dialog::Delete { items, .. }) => items.clone(),
            _ => panic!("nobody asks about deleting"),
        }
    }
}

impl Drop for Walk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn entry(name: &str, folder: bool, size: u64) -> Entry {
    Entry {
        name: name.into(),
        folder,
        size,
        modified: FileTime(1),
        created: FileTime(1),
        attributes: 0,
        hidden: false,
        link: false,
        online_only: false,
    }
}

#[test]
fn desktop_properties_can_rename_undo_and_close_without_opening_a_folder() {
    use tsuta_trellis::properties::Button as Key;
    let mut walk = Walk::new("desktop-properties", &["one.txt"]);
    let settings = walk.app.settings.clone();
    walk.app = App::for_properties(Engine::for_a_question(), settings, vec![walk.path("one.txt")], Instant::now());
    (walk.app.width, walk.app.height, walk.app.scale) = (514.0, 456.0, 1.0);
    walk.requests.clear();
    let ready = |app: &App| app.properties.as_ref().is_some_and(|c| c.details.is_some()) && !app.is_busy();
    walk.until("desktop file", ready);
    assert!(walk.app.pane().column().is_none());
    assert!(!walk.app.resident);
    walk.key(VK_F2, NONE);
    walk.letters("두 번째");
    walk.key(VK_RETURN, NONE);
    walk.until("desktop name", ready);
    assert_eq!(walk.app.properties.as_ref().unwrap().paths[0], walk.path("두 번째.txt"));
    walk.key(VK_Z, CTRL);
    walk.until("undo from desktop", ready);
    assert_eq!(walk.app.properties.as_ref().unwrap().paths[0], walk.path("one.txt"));
    assert!(walk.path("one.txt").is_file());
    walk.click_on(Target::Property(Key::Hidden), NONE);
    assert!(walk.app.properties.as_ref().unwrap().dirty());
    assert!(!walk.requests.contains(&Request::Close));
    walk.key(VK_ESCAPE, NONE);
    walk.settle();
    assert!(walk.requests.contains(&Request::Close));
}

#[test]
fn properties_follows_the_selection_cancels_and_renames_with_undo() {
    use tsuta_trellis::properties::Button as Key;
    let mut walk = Walk::new("properties", &["one.txt", "two.txt", r"folder\child.txt"]);
    walk.click(0, "one.txt", NONE);
    walk.key(VK_RETURN, ALT);
    walk.until("file properties", |app| app.properties.as_ref().is_some_and(|c| c.details.is_some()));
    walk.key(VK_TAB, NONE);
    assert_eq!(walk.app.properties.as_ref().unwrap().focus, Key::Name);
    walk.key(VK_RETURN, NONE);
    walk.letters("?");
    walk.key(VK_RETURN, NONE);
    assert_eq!(walk.app.properties.as_ref().unwrap().focus, Key::Name);
    walk.key(VK_BACK, NONE);
    walk.letters("바꾼 이름");
    walk.key(VK_RETURN, NONE);
    assert!(walk.app.properties.is_none());
    walk.settle();
    assert!(walk.path("바꾼 이름.txt").is_file());
    walk.key(VK_Z, CTRL);
    walk.settle();
    assert!(walk.path("one.txt").is_file());
    walk.right_click(0, "folder");
    walk.choose(Command::Properties);
    let details = |app: &App| app.properties.as_ref().and_then(|c| c.details.as_ref()).is_some_and(|d| d.count.totals.complete);
    walk.until("folder count", details);
    let folder = walk.app.properties.as_ref().unwrap();
    assert_eq!(folder.details.as_ref().unwrap().count.totals.files, 1);
    assert!(!folder.controls.contains(&Key::ReadOnly));
    walk.click_on(Target::Property(Key::Hidden), NONE);
    assert!(walk.app.properties.as_ref().unwrap().dirty());
    walk.key(VK_ESCAPE, NONE);
    walk.click(0, "one.txt", NONE);
    walk.click(0, "two.txt", CTRL);
    walk.key(VK_RETURN, ALT);
    walk.until("selection properties", details);
    let card = walk.app.properties.as_ref().unwrap();
    assert_eq!(card.details.as_ref().unwrap().count.totals.files, 2);
    assert!(!card.controls.contains(&Key::Name));
    walk.key(VK_UP, NONE);
    walk.key(VK_LEFT, NONE);
    assert_eq!(walk.app.properties.as_ref().unwrap().focus, Key::Hidden);
    walk.key(VK_SPACE, NONE);
    assert!(walk.app.properties.as_ref().unwrap().dirty());
    let outside = Point { x: 5.0, y: 5.0 };
    walk.press(outside, NONE);
    walk.release(outside);
    assert!(walk.app.properties.is_none());
    walk.late = Late::All;
    walk.key(VK_RETURN, ALT);
    walk.key(VK_RETURN, ALT);
    walk.late = Late::Nothing;
    walk.settle();
    assert!(walk.app.properties.is_none());
}

#[test]
fn a_press_counts_only_for_the_question_it_was_made_on() {
    let mut walk = Walk::new("questions", &["a.txt", "b.txt"]);
    walk.click(0, "a.txt", NONE);
    walk.key(VK_DELETE, SHIFT);
    walk.app.ask_to_delete(vec![actions::Doomed { path: walk.path("b.txt"), shown: None }], true);
    walk.frame();
    let delete = walk.area(Target::Dialog(0));
    walk.press(delete, NONE);
    walk.moment = Some(Instant::now());
    walk.key(VK_ESCAPE, NONE);
    assert_eq!(walk.app.dialogs.len(), 1);
    walk.release(walk.area(Target::Dialog(0)));
    // Nobody can have read the second question yet.
    walk.press(walk.area(Target::Dialog(0)), NONE);
    walk.release(walk.area(Target::Dialog(0)));
    walk.key(VK_ESCAPE, NONE);
    assert_eq!(walk.app.dialogs.len(), 1);
    walk.moment = None;
    walk.settle();
    assert!(walk.asks_for_nothing() && walk.path("a.txt").exists() && walk.path("b.txt").exists());
    walk.key(VK_ESCAPE, NONE);
    assert!(walk.app.dialogs.is_empty());
}

#[test]
fn a_folder_question_stays_whole_when_a_long_path_gives_way() {
    use tsuta_trellis::canvas::{Style, Weight};

    let middle = "A long folder name between the starting point and the selected folder";
    let leaf = format!("{middle}\\Leaves");
    let mut walk = Walk::choosing("question-header", &[&format!("{leaf}\\")], "");
    walk.click(0, middle, NONE);
    walk.settle();
    walk.click(0, &leaf, NONE);
    walk.settle();
    assert_eq!(walk.app.pane().columns.len(), 3);
    walk.app.mouse = Some(Point { x: 70.0, y: 29.0 });
    for (width, search) in [(980.0, false), (800.0, false), (640.0, false), (640.0, true)] {
        walk.app.width = width;
        if search {
            walk.key(VK_F, CTRL);
            assert!(walk.app.find.is_some());
        }
        for title in [
            "Choose where to move",
            "Choose where to collect",
            "Choose where to create the ZIP",
            "Select folder",
            "옮길 폴더 선택",
            "모을 폴더 선택",
            "ZIP을 만들 폴더 선택",
            "작업 폴더 선택",
        ] {
            walk.app.choosing.as_mut().unwrap().title = title.into();
            walk.frame();
            let end = 51.0 + walk.canvas.width(title, Style::new(18.0, Weight::Semibold));
            let areas = &walk.app.areas;
            let back = areas
                .iter()
                .find(|(area, target)| area.y < 20.0 && matches!(target, Target::History { .. } | Target::Blank))
                .unwrap()
                .0;
            assert!(back.x > end && walk.app.tip.is_none(), "{title} at {width}, ends at {end}, arrows at {}", back.x);
            let crumb = |column| areas.iter().find(|(_, target)| *target == Target::Crumb { pane: 0, column });
            let find = areas.iter().find(|(_, target)| *target == Target::FindBox).unwrap().0;
            assert!(crumb(2).unwrap().0.right() < find.x);
            if width <= 800.0 {
                assert!(crumb(1).is_none());
                let room = find.x - 12.0 - (back.x + 60.0 + 10.0);
                let first = walk.canvas.width("시작", Style::new(14.5, Weight::Medium));
                let last = walk.canvas.width("Leaves", Style::new(15.0, Weight::Bold));
                assert!(crumb(2).unwrap().0.w >= last + 13.0, "leaf cut for {title} at {width}");
                // Only the middle goes if both padded labels and the separators around … still fit.
                let need = first + last + 2.0 * 13.0 + 2.0 * 16.0 + 20.0;
                assert_eq!(crumb(0).is_some(), room >= need, "{title} at {width}, room {room}, need {need}");
            }
        }
    }
}

#[test]
fn only_folders_can_be_chosen_for_another_program() {
    let mut walk = Walk::choosing("folders-only", &["가\\a.txt", "나\\안\\", "다.txt", "가\\"], "");
    assert_eq!(walk.chosen_folder(), "");
    walk.click(0, "가", NONE);
    assert_eq!(walk.chosen_folder(), "가");
    walk.click(0, "다.txt", NONE);
    assert_eq!((walk.chosen_folder().as_str(), walk.app.pane().columns.len()), ("", 1));
    for (key, expected) in [(VK_DOWN, "가"), (VK_DOWN, "나"), (VK_DOWN, "나"), (VK_HOME, "가"), (VK_END, "나")] {
        walk.key(key, SHIFT);
        assert_eq!(walk.chosen_folder(), expected);
    }
    walk.letters("다");
    assert_eq!(walk.chosen_folder(), "나");
    walk.settle();
    walk.key(VK_RIGHT, NONE);
    assert_eq!(walk.chosen_folder(), "나\\안");
    walk.settle();
    // There is nothing to go to in there.
    walk.key(VK_RIGHT, NONE);
    assert_eq!((walk.chosen_folder().as_str(), walk.app.pane().focus), ("나\\안", 1));

    let others = [
        (VK_DELETE, NONE),
        (VK_DELETE, SHIFT),
        (VK_X, CTRL),
        (VK_C, CTRL),
        (VK_V, CTRL),
        (VK_A, CTRL),
        (VK_T, CTRL),
        (VK_2, CTRL),
        (VK_F2, NONE),
        (VK_OEM_COMMA, CTRL),
        (VK_RETURN, ALT),
    ];
    others.into_iter().for_each(|(key, mods)| walk.key(key, mods));
    walk.letters(" ");
    let at = walk.place(0, "가");
    walk.press(at, NONE);
    walk.move_to(Point { x: at.x + 40.0, y: at.y + 60.0 });
    walk.release(Point { x: at.x + 40.0, y: at.y + 60.0 });
    assert!(walk.asks_for_nothing() && walk.app.dialogs.is_empty() && walk.app.editing.is_none());
    assert!(walk.app.large.is_none() && walk.app.settings_open.is_none());
    assert_eq!((walk.app.tabs.len(), walk.app.tab().split), (1, false));
    assert!(walk.requests.iter().all(|request| matches!(request, Request::Title(_) | Request::EndComposition)));

    assert_eq!((walk.chosen_folder().as_str(), walk.answer()), ("가", None));
    walk.key(VK_RETURN, NONE);
    walk.until("the answer", |app| app.choosing.as_ref().unwrap().answer.is_some());
    assert_eq!(walk.answer(), Some(walk.path("가").as_path()));
    assert!(walk.requests.contains(&Request::Close));
}

#[test]
fn a_new_folder_is_given_with_its_new_name() {
    let mut walk = Walk::choosing("new-folder", &["가\\a.txt"], "가");
    walk.click_on(Target::Command(Command::NewFolder), NONE);
    walk.until("the field for its name", |app| app.editing.is_some());
    walk.letters("실험 3");
    // The button is pressed while the name is still being typed.
    walk.click_on(Target::Command(Command::GiveFolder), NONE);
    walk.until("the answer", |app| app.choosing.as_ref().unwrap().answer.is_some());
    assert_eq!(walk.answer(), Some(walk.path("가\\실험 3").as_path()));
    assert!(walk.path("가\\실험 3").is_dir() && !walk.path("가\\새 폴더").exists());
}

#[test]
fn a_name_that_exists_already_keeps_the_window_open() {
    let mut walk = Walk::choosing("taken-name", &["가\\실험\\", "가\\"], "가");
    walk.key(VK_N, Mods { ctrl: true, shift: true, alt: false });
    walk.until("the field for its name", |app| app.editing.is_some());
    walk.letters("실험");
    walk.key(VK_RETURN, NONE);
    walk.key(VK_RETURN, NONE);
    walk.until("the end of the work", |app| !app.is_busy());
    walk.settle();
    assert_eq!((walk.answer(), walk.chosen_folder().as_str()), (None, "가\\새 폴더"));
    assert!(walk.app.notice.as_ref().is_some_and(|notice| notice.bad));
    // A folder that was made here can get another name.
    walk.key(VK_F2, NONE);
    walk.letters("실험 2");
    walk.key(VK_RETURN, NONE);
    walk.key(VK_RETURN, NONE);
    walk.until("the answer", |app| app.choosing.as_ref().unwrap().answer.is_some());
    assert_eq!(walk.answer(), Some(walk.path("가\\실험 2").as_path()));
}

#[test]
fn a_folder_that_is_gone_leads_to_the_one_above() {
    let mut walk = Walk::choosing("missing-folder", &["가\\a.txt", "없음\\더"], "없음\\더\\여기");
    walk.until("the folder above", |app| app.pane().columns.len() == 2);
    std::fs::remove_dir_all(walk.path("없음")).unwrap();
    walk.until("the start", |app| app.pane().columns.len() == 1);
    assert_eq!(walk.chosen_folder(), "");
    // A folder that was used lately and does not exist any more.
    walk.click_on(Target::Recent(0), NONE);
    walk.until("the start again", |app| app.pane().columns.len() == 1 && app.notice.is_some());
    walk.key(VK_RETURN, NONE);
    walk.until("the answer", |app| app.choosing.as_ref().unwrap().answer.is_some());
    assert_eq!(walk.answer(), Some(walk.folder.as_path()));
}

#[test]
fn paths_and_searches_lead_to_folders_only() {
    let mut walk = Walk::choosing("ways-to-folders", &["가\\나무\\", "나무\\잎.txt", "나무.txt", "가\\"], "가");
    walk.key(VK_L, CTRL);
    let file = walk.path("나무\\잎.txt");
    walk.key(VK_A, CTRL);
    walk.letters(file.to_str().unwrap());
    walk.key(VK_RETURN, NONE);
    walk.until("the folder of the file", |app| app.pane().folder().is_some_and(|folder| folder.ends_with("나무")));
    walk.settle();
    assert_eq!((walk.chosen_folder().as_str(), walk.app.pane().columns.len()), ("나무", 2));
    walk.click_on(Target::Recent(0), NONE);
    walk.settle();
    assert_eq!(walk.chosen_folder(), "가");

    // The search begins at the start of the path, and nothing changes until something is chosen.
    walk.key(VK_F, CTRL);
    walk.letters("나무");
    walk.until("both folders", |app| app.find.as_ref().is_some_and(|find| find.complete && find.found.len() == 2));
    assert_eq!(walk.chosen_folder(), "가");
    walk.key(VK_RETURN, NONE);
    assert_eq!(walk.chosen_folder(), "나무");
    walk.key(VK_DOWN, NONE);
    assert_eq!(walk.chosen_folder(), "가\\나무");
    walk.key(VK_ESCAPE, NONE);
    assert!(walk.app.find.is_none() && !walk.requests.contains(&Request::Close));
    walk.key(VK_ESCAPE, NONE);
    assert!(walk.requests.contains(&Request::Close) && walk.answer().is_none());
}

#[test]
fn folders_from_outside_wait_for_an_open_question() {
    let mut walk = Walk::new("outside", &["나\\sample.txt", "sample.txt"]);
    walk.click(0, "sample.txt", NONE);
    walk.key(VK_DELETE, SHIFT);
    let other = walk.path("나\\sample.txt");
    walk.app.open_outside(other.to_str().unwrap());
    walk.until("the answer", |app| !app.postponed.is_empty());
    walk.settle();
    assert_eq!((walk.app.tabs.len(), walk.chosen()), (1, vec![walk.path("sample.txt")]));
    walk.key(VK_ESCAPE, NONE);
    walk.until("the second tab", |app| app.tabs.len() == 2);
    walk.until("the file", |app| !app.context().unwrap().items.is_empty());
    assert_eq!(walk.chosen(), [other]);
}

#[test]
fn the_shell_can_send_a_long_literal_name_or_a_folder_that_is_gone() {
    let name = format!(r"한 글 [2], %TEMP%\{}end", "a long name\\".repeat(23));
    let mut walk = Walk::new("shell", &[&format!("{name}\\example.txt")]);
    let folder = walk.path(&name);
    walk.app.open_at(folder.to_str().unwrap(), None);
    walk.until("the literal folder", |app| app.looking.is_none() && app.pane().folder() == Some(&folder));
    let gone = walk.path("사라진 폴더");
    walk.app.open_at(gone.to_str().unwrap(), None);
    walk.until("the missing folder notice", |app| app.notice.as_ref().is_some_and(|notice| notice.bad));
    assert!(walk.app.notice.as_ref().unwrap().text.contains("사라진 폴더"));
    assert_eq!(walk.app.pane().folder(), Some(folder.as_path()));
}

#[test]
fn a_folder_that_is_open_already_gets_no_second_tab() {
    let mut walk = Walk::new("tabs", &["나\\sample.txt", "다\\sample.txt"]);
    for (name, tabs, tab) in [("나", 2, 1), ("다", 3, 2), ("나", 3, 1), ("나", 3, 1)] {
        let folder = walk.path(name);
        walk.app.open_outside(folder.to_str().unwrap());
        walk.until("the folder", |app| app.looking.is_none() && app.pane().folder() == Some(&folder));
        assert_eq!((walk.app.tabs.len(), walk.app.tab), (tabs, tab));
    }
}

#[test]
fn a_shortcut_to_a_folder_leads_there() {
    let mut walk = Walk::new("shortcut", &["다른 곳\\", "자료\\sample.txt"]);
    let (link, target) = (walk.path("바로 가기.LNK"), walk.path("자료"));
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap();
        let shortcut: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        shortcut.SetPath(&HSTRING::from(target.as_path())).unwrap();
        shortcut.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(link.as_path()), true).unwrap();
    }
    walk.until("the shortcut", |app| app.pane().column().unwrap().entries().len() == 3);
    walk.click(0, "바로 가기.LNK", NONE);
    walk.key(VK_RETURN, ALT);
    walk.until("shortcut properties", |app| app.properties.as_ref().is_some_and(|c| c.details.is_some()));
    assert_eq!(walk.app.properties.as_ref().unwrap().details.as_ref().unwrap().target.as_ref(), Some(&target));
    walk.key(VK_ESCAPE, NONE);
    walk.key(VK_RETURN, NONE);
    walk.until("the folder", |app| app.pane().folder() == Some(&target));

    // Going elsewhere before the answer counts more.
    walk.key(VK_LEFT, ALT);
    walk.settle();
    walk.late = Late::All;
    walk.click(0, "바로 가기.LNK", NONE);
    walk.key(VK_RETURN, NONE);
    walk.click(0, "다른 곳", NONE);
    std::thread::sleep(Duration::from_millis(300));
    walk.late = Late::Nothing;
    walk.settle();
    assert_eq!(walk.app.pane().folder(), Some(walk.path("다른 곳").as_path()));
}

#[test]
fn the_keys_begin_at_the_right_end_of_the_list() {
    let mut walk = Walk::new("ends", &["a.txt", "b.txt", "c.txt"]);
    for (key, name) in [(VK_HOME, "a.txt"), (VK_END, "c.txt"), (VK_DOWN, "a.txt"), (VK_UP, "c.txt")] {
        walk.app.pane_mut().columns[0].selection = Default::default();
        walk.key(key, NONE);
        assert_eq!(walk.chosen(), [walk.path(name)]);
    }
    walk.key(VK_HOME, NONE);
    walk.key(VK_END, SHIFT);
    assert_eq!(walk.chosen().len(), 3);
}

#[test]
fn an_older_list_never_replaces_a_newer_one() {
    let mut walk = Walk::new("older", &["sample"]);
    walk.click(0, "sample", NONE);
    let column = walk.app.pane().column().unwrap();
    let (id, known) = (column.id, column.listing.clone().unwrap());
    let state = |folder: bool, later: u64| {
        let entries = vec![entry("sample", folder, 0)];
        let listing = Listing { entries, revision: known.revision + later, ..(*known).clone() };
        Event::Files(FilesEvent::Folder { id, state: FolderState::Listing(Arc::new(listing)) })
    };
    walk.app.events(vec![state(true, 2), state(false, 1)]);
    let column = walk.app.pane().column().unwrap();
    assert!(column.entries()[0].folder);
    // The folder is something else than the file that was chosen.
    assert!(column.selection.chosen.is_empty());
    // A list from before a failure is just as old.
    let failure = Failure { code: 5, reason: Reason::AccessDenied, message: "열 수 없습니다.".into() };
    let failed = Event::Files(FilesEvent::Folder { id, state: FolderState::Failed(failure) });
    walk.app.events(vec![failed, state(false, 1)]);
    assert!(walk.app.pane().column().unwrap().listing.is_none());
    walk.app.events(vec![state(false, 3)]);
    assert!(walk.app.pane().column().unwrap().listing.is_some());
}

#[test]
fn a_name_field_closes_when_its_file_is_gone() {
    let mut walk = Walk::new("gone", &["a.txt", "b.txt"]);
    walk.click(0, "a.txt", NONE);
    walk.key(VK_F2, NONE);
    assert!(walk.app.editing.is_some());
    std::fs::remove_file(walk.path("a.txt")).unwrap();
    walk.until("the end of the field", |app| app.editing.is_none());
    walk.settle();
    assert!(walk.asks_for_nothing());
}

#[test]
fn nothing_behind_the_column_in_use_stays_chosen() {
    let mut walk = Walk::new("behind", &["폴더\\x.txt", "폴더\\y.txt"]);
    walk.click(0, "폴더", NONE);
    walk.settle();
    walk.click(0, "폴더\\x.txt", NONE);
    walk.click(0, "폴더\\y.txt", CTRL);
    assert_eq!(walk.chosen().len(), 2);
    walk.click(0, "폴더", NONE);
    walk.settle();
    assert_eq!(walk.chosen(), [walk.path("폴더")]);
    assert!(walk.app.pane().columns.iter().skip(1).all(|column| column.selection.chosen.is_empty()));

    // A menu and Escape leave the folder open.
    walk.click(0, "폴더\\x.txt", NONE);
    walk.right_click(0, "폴더");
    assert!(walk.app.menu.is_some());
    walk.key(VK_ESCAPE, NONE);
    assert_eq!((walk.chosen(), walk.app.pane().columns.len()), (vec![walk.path("폴더")], 2));
    assert!(walk.app.pane().columns[1].selection.chosen.is_empty());
    assert_eq!(walk.app.subject.path, walk.path("폴더"));
}

#[test]
fn files_go_where_the_frame_was_shown() {
    let mut walk = Walk::new("drop", &["나\\", "파일.txt"]);
    let at = walk.place(0, "나");
    let drag = walk.drag("파일.txt");
    assert_eq!(walk.app.drag_over(at, &drag), actions::DropEffect::Move);
    assert_eq!(walk.app.drop_words(), Some(("%1 폴더로 옮기기", "나".to_owned())));
    std::fs::create_dir(walk.path("가")).unwrap();
    walk.until("the new folder", |app| app.pane().columns[0].row_named(OsStr::new("가")).is_some());
    walk.app.dropped(at, drag.paths.clone(), actions::DropEffect::Move);
    assert!(walk.asks_for_nothing() && walk.app.notice.as_ref().is_some_and(|notice| notice.bad));
    // While the files are still held, the frame moves on to the folder that is there now.
    walk.app.drag_over(at, &drag);
    std::fs::rename(walk.path("가"), walk.path("다")).unwrap();
    walk.until("the other name", |app| app.pane().columns[0].row_named(OsStr::new("다")).is_some());
    walk.app.drag_over(at, &drag);
    assert_eq!(walk.app.drop.as_ref().unwrap().into, Some(walk.path("나")));
}

#[test]
fn search_results_belong_to_their_pane() {
    let mut walk = Walk::new("search", &["위\\찾기.txt", "아래\\보통.txt"]);
    let (upper, lower) = (walk.path("위"), walk.path("아래"));
    walk.app.go_to(0, &upper, &upper, false);
    walk.key(VK_2, CTRL);
    walk.app.go_to(1, &lower, &lower, false);
    walk.settle();
    walk.click(0, "위\\찾기.txt", NONE);
    walk.key(VK_F, CTRL);
    walk.letters("찾기");
    walk.until("the result", |app| app.find.as_ref().is_some_and(|find| find.found.len() == 1));
    walk.key(VK_TAB, NONE);
    assert_eq!(walk.chosen(), [walk.path("위\\찾기.txt")]);
    walk.key(VK_TAB, NONE);
    assert_eq!((walk.app.tab().active, walk.app.context().unwrap().folder), (1, lower.clone()));
    walk.requests.clear();
    walk.key(VK_V, CTRL);
    assert!(walk.requests.contains(&Request::PasteFiles { into: lower }));
    // A drag takes the file it began on, although a result is chosen in the other pane.
    let at = walk.place(1, "아래\\보통.txt");
    walk.press(at, NONE);
    walk.app.mouse_move(Point { x: at.x + 20.0, y: at.y }, NONE);
    walk.frame();
    let file = actions::Item { path: walk.path("아래\\보통.txt"), folder: false };
    assert!(walk.requests.contains(&Request::Drag(vec![file])));
    assert_eq!(walk.app.find.as_ref().map(|find| (find.pane, find.found.len())), Some((0, 1)));
    walk.release(at);
    // The same for a result, when the keyboard goes to the other pane in between.
    let at = walk.area(Target::Found(0));
    walk.press(at, NONE);
    walk.release(at);
    walk.press(at, NONE);
    walk.key(VK_TAB, NONE);
    walk.app.mouse_move(Point { x: at.x + 20.0, y: at.y }, NONE);
    walk.frame();
    let file = actions::Item { path: walk.path("위\\찾기.txt"), folder: false };
    assert_eq!(walk.requests.last(), Some(&Request::Drag(vec![file])));
}

#[test]
fn the_way_back_from_results_is_the_folder() {
    let mut walk = Walk::new("back", &["폴더\\찾기.txt", "a.txt"]);
    walk.click(0, "폴더", NONE);
    walk.settle();
    walk.click(0, "폴더\\찾기.txt", NONE);
    for leave in [(VK_LEFT, ALT), (VK_UP, ALT), (VK_BACK, NONE), (VK_ESCAPE, NONE)] {
        walk.key(VK_F, CTRL);
        walk.letters("찾기");
        walk.until("the result", |app| app.find.as_ref().is_some_and(|find| !find.found.is_empty()));
        walk.key(VK_RETURN, NONE);
        walk.key(leave.0, leave.1);
        assert!(walk.app.find.is_none());
        assert_eq!(walk.app.pane().folder(), Some(walk.path("폴더").as_path()));
        assert_eq!(walk.chosen(), [walk.path("폴더\\찾기.txt")]);
    }
}

#[test]
fn words_in_files_are_found_where_they_stand() {
    let mut walk = Walk::new("words", &["안\\덩굴.txt", "표.csv", "다른.txt"]);
    let lines: String = (1..=300).map(|number| format!("{number}번째 줄\n")).collect();
    std::fs::write(walk.path("안\\덩굴.txt"), format!("{lines}시렁을 타는 담쟁이\n{lines}")).unwrap();
    std::fs::write(walk.path("표.csv"), "이름,값\n장미,1\n담쟁이,2\n").unwrap();
    let pages: Vec<String> = (1..=9).map(|page| format!("Page {page}")).collect();
    std::fs::write(walk.path("글.rtf"), format!("{{\\rtf1\\ansi {}}}", pages.join("\\page "))).unwrap();
    walk.app.settings.preview = true;
    walk.key(VK_F, Mods { shift: true, ..CTRL });
    walk.letters("담쟁이");
    let done = |app: &App| app.find.as_ref().is_some_and(|find| find.due.is_none() && find.complete);
    walk.until("the hits", done);
    let row_of = |app: &App, name: &str| {
        app.find.as_ref().unwrap().found.iter().position(|found| found.entry.name == name).expect("it was found")
    };
    assert_eq!(walk.app.find.as_ref().unwrap().found.len(), 2);
    walk.settle();

    // A result opens at its line, and stays where the reader goes from there.
    walk.click_on(Target::Found(row_of(&walk.app, "덩굴.txt")), NONE);
    walk.until("the line", |app| !app.subject.sheet.marked(false).is_empty());
    walk.settle();
    let sheet = &walk.app.subject.sheet;
    let (start, end) = sheet.page(false).rows[sheet.marked(false).start];
    assert_eq!(&sheet.text[start..end], "시렁을 타는 담쟁이");
    assert!(walk.app.subject.scroll.at > 100.0);
    walk.app.wheel(walk.area(Target::PreviewSheet), 0.0, 3.0, NONE);
    walk.settle();
    let here = walk.app.subject.scroll.at;
    walk.app.choice_changed(false);
    walk.settle();
    assert_eq!(walk.app.subject.scroll.at, here);
    walk.click_on(Target::Found(row_of(&walk.app, "표.csv")), NONE);
    walk.until("the row", |app| app.subject.sheet.grid.is_some() && !app.subject.sheet.marked(false).is_empty());
    assert_eq!(walk.app.subject.sheet.marked(false), 1..2);

    // A document opens at its page.
    walk.key(VK_F, CTRL);
    walk.key(VK_A, CTRL);
    walk.letters("Page 7");
    walk.until("the page", |app| done(app) && app.find.as_ref().unwrap().text == "Page 7");
    walk.settle();
    walk.key(VK_RETURN, NONE);
    walk.until("its pages", |app| app.subject.paper.as_ref().is_some_and(|paper| paper.is_complete()));
    walk.settle();
    assert_eq!(walk.page(), 6);

    // The names are looked through again with the same words.
    walk.click_on(Target::FindIn(false), NONE);
    walk.until("no name", done);
    let find = walk.app.find.as_ref().unwrap();
    assert_eq!((find.inside, find.found.len(), find.text.as_str()), (false, 0, "Page 7"));
}

#[test]
fn a_folder_shows_what_takes_its_room() {
    let mut walk = Walk::new("weights", &["폴더\\큰 것\\속\\가.bin", "폴더\\작은 것\\나.bin", "폴더\\중간.bin"]);
    std::fs::write(walk.path("폴더\\큰 것\\속\\가.bin"), vec![7; 60_000]).unwrap();
    std::fs::write(walk.path("폴더\\중간.bin"), vec![7; 30_000]).unwrap();
    std::fs::write(walk.path("폴더\\작은 것\\나.bin"), vec![7; 10_000]).unwrap();
    let weighed = |app: &App| app.subject.weighing.as_ref().is_some_and(|weighing| weighing.complete);
    let names = |walk: &Walk| -> Vec<String> {
        let parts = &walk.app.subject.weighing.as_ref().unwrap().parts;
        parts.iter().map(|part| part.name.to_string_lossy().into_owned()).collect()
    };
    walk.click(0, "폴더", NONE);
    walk.settle();
    walk.letters(" ");
    walk.until("the sizes", weighed);
    walk.settle();
    assert_eq!(names(&walk), ["큰 것", "중간.bin", "작은 것"]);
    let weighing = walk.app.subject.weighing.as_ref().unwrap();
    assert_eq!((weighing.total().bytes, weighing.total().files), (100_000, 3));
    let areas: Vec<f32> = weighing.parts.iter().map(|part| part.tile().w * part.tile().h).collect();
    assert!((areas[0] / areas[1] - 2.0).abs() < 0.02 && (areas[1] / areas[2] - 3.0).abs() < 0.03, "{areas:?}");

    // A tile leads into the folder, and the way back shows the map again.
    walk.click_on(Target::Part(0), NONE);
    walk.until("the next sizes", weighed);
    assert_eq!((walk.chosen(), names(&walk)), (vec![walk.path("폴더\\큰 것")], vec!["속".to_owned()]));
    walk.key(VK_BACK, NONE);
    walk.until("the sizes again", |app| weighed(app) && app.subject.path.ends_with("폴더"));
    walk.settle();
    assert!(walk.app.large.is_some());
    walk.click_on(Target::Part(1), NONE);
    walk.settle();
    assert_eq!(walk.chosen(), [walk.path("폴더\\중간.bin")]);

    // The panel lists the same without the map.
    walk.key(VK_ESCAPE, NONE);
    walk.app.settings.preview = true;
    walk.click(0, "폴더", NONE);
    walk.settle();
    assert!(walk.app.subject.weighing.is_none());
    walk.click_on(Target::Command(Command::MeasureFolder), NONE);
    walk.until("the sizes in the panel", weighed);
    walk.settle();
    walk.click_on(Target::Part(2), NONE);
    // The totals and the listing that names the individual files arrive separately.
    walk.until("the last folder", |app| {
        weighed(app)
            && app
                .pane()
                .columns
                .iter()
                .any(|column| column.path == app.subject.path && column.listing.as_ref().is_some_and(|list| list.complete))
    });
    assert_eq!((walk.chosen(), names(&walk)), (vec![walk.path("폴더\\작은 것")], vec!["나.bin".to_owned()]));
}

#[test]
fn the_map_shows_whole_folders_and_goes_up() {
    let mut walk = Walk::new("whole-map", &["가\\큰.bin", "가\\속\\중간.bin", "나.bin"]);
    std::fs::write(walk.path("가\\큰.bin"), vec![7; 50_000]).unwrap();
    std::fs::write(walk.path("가\\속\\중간.bin"), vec![7; 20_000]).unwrap();
    std::fs::write(walk.path("나.bin"), vec![7; 30_000]).unwrap();
    assert!(std::process::Command::new("attrib").arg("+h").arg(walk.path("가\\속")).status().unwrap().success());
    let weighed = |app: &App| app.subject.weighing.as_ref().is_some_and(|weighing| weighing.complete);
    let map = |walk: &Walk| -> (PathBuf, Vec<String>) {
        assert!(walk.app.large.is_some());
        let subject = &walk.app.subject;
        let parts = &subject.weighing.as_ref().unwrap().parts;
        (subject.path.clone(), parts.iter().map(|part| part.name.to_string_lossy().into_owned()).collect())
    };
    walk.settle();
    let whole = (walk.folder.clone(), vec!["가".to_owned(), "나.bin".to_owned()]);
    assert!(walk.chosen().is_empty());
    walk.letters(" ");
    walk.until("the sizes of the open folder", weighed);
    walk.settle();
    assert_eq!(map(&walk), whole);
    // A new file changes the list, and the map stays open.
    std::fs::write(walk.path("다.txt"), "1").unwrap();
    walk.until("the new file", |app| app.pane().columns[0].listing.as_ref().is_some_and(|listing| listing.entries.len() == 3));
    walk.settle();
    assert_eq!((map(&walk).0, &map(&walk).1[..2]), (whole.0, &whole.1[..]));

    // Down, also into a folder that no list shows.
    walk.click_on(Target::Part(0), NONE);
    walk.until("the sizes of the folder", weighed);
    walk.settle();
    assert_eq!(map(&walk), (walk.path("가"), vec!["큰.bin".to_owned(), "속".to_owned()]));
    walk.click_on(Target::Part(1), NONE);
    walk.until("the sizes of the hidden folder", weighed);
    walk.settle();
    assert_eq!(map(&walk), (walk.path("가\\속"), vec!["중간.bin".to_owned()]));

    // And up again, further than the first column.
    walk.key(VK_BACK, NONE);
    walk.until("the sizes of the folder again", weighed);
    walk.settle();
    assert_eq!(map(&walk).0, walk.path("가"));
    std::fs::write(walk.path("가\\새.bin"), vec![7; 90_000]).unwrap();
    walk.settle();
    walk.key(VK_F5, NONE);
    walk.until("the sizes with the new file", weighed);
    assert_eq!(map(&walk).1[0], "새.bin");
    walk.key(VK_BACK, NONE);
    walk.until("the sizes of the first folder again", weighed);
    walk.settle();
    assert_eq!((map(&walk).0, walk.chosen()), (walk.folder.clone(), Vec::new()));
    walk.key(VK_BACK, NONE);
    walk.until("the sizes of the folder above", weighed);
    walk.settle();
    assert_eq!(map(&walk).0, walk.folder.parent().unwrap());
    walk.key(VK_ESCAPE, NONE);
    assert!(walk.app.large.is_none());

    let folder = walk.folder.clone();
    walk.app.go_to(0, &folder, &folder, false);
    walk.settle();
    walk.right_click(0, "가");
    walk.choose(Command::SpaceMap);
    walk.until("the sizes from the menu", weighed);
    assert_eq!((map(&walk).0, walk.chosen()), (walk.path("가"), vec![walk.path("가")]));
}

#[test]
fn a_pane_out_of_sight_is_never_used() {
    for (name, late) in [("hidden", Late::All), ("hidden-list", Late::Lists)] {
        let mut walk = Walk::new(name, &["위\\a.txt", "아래\\b.txt"]);
        let (upper, lower) = (walk.path("위"), walk.path("아래"));
        walk.app.go_to(0, &upper, &upper, false);
        walk.key(VK_2, CTRL);
        walk.app.go_to(1, &lower, &lower, false);
        walk.settle();
        walk.late = late;
        walk.key(VK_N, Mods { ctrl: true, shift: true, alt: false });
        let made = walk.path("아래\\새 폴더");
        walk.until("the new folder", |app| made.exists() && (app.asked.is_empty() || late == Late::All));
        walk.click(0, "위\\a.txt", NONE);
        walk.key(VK_1, CTRL);
        walk.late = Late::Nothing;
        walk.settle();
        assert_eq!((walk.app.tab().active, walk.app.editing.is_none()), (0, true));
        assert_eq!((walk.app.context().unwrap().folder, walk.chosen()), (upper.clone(), vec![upper.join("a.txt")]));
    }
}

#[test]
fn what_the_user_chose_meanwhile_stays_chosen() {
    for (name, late) in [("meanwhile", Late::All), ("meanwhile-list", Late::Lists)] {
        let mut walk = Walk::new(name, &["다른 곳\\x.txt", "다른 곳\\z.txt", "y.txt"]);
        walk.late = late;
        let into = walk.folder.clone();
        walk.app.bring(vec![walk.path("다른 곳\\x.txt")], into.clone(), false);
        let copy = walk.path("x.txt");
        walk.until("the copy", |app| copy.exists() && (app.asked.is_empty() || late == Late::All));
        walk.click(0, "y.txt", NONE);
        walk.late = Late::Nothing;
        walk.settle();
        assert_eq!(walk.chosen(), [walk.path("y.txt")]);
        // Whoever waits gets the new file.
        walk.app.bring(vec![walk.path("다른 곳\\z.txt")], into, false);
        walk.until("the second copy", |app| app.context().unwrap().items.iter().any(|item| item.path.ends_with("z.txt")));
        assert_eq!(walk.chosen(), [walk.path("z.txt")]);
    }
}

#[test]
fn an_open_menu_keeps_its_file_when_others_arrive() {
    let mut walk = Walk::new("arriving", &["다른 곳\\x.txt", "y.txt"]);
    walk.click(0, "y.txt", NONE);
    walk.late = Late::All;
    walk.app.bring(vec![walk.path("다른 곳\\x.txt")], walk.folder.clone(), false);
    let copy = walk.path("x.txt");
    walk.until("the copy", |_| copy.exists());
    walk.right_click(0, "y.txt");
    walk.late = Late::Nothing;
    walk.until("the new list", |app| app.pane().columns[0].entries().len() == 3);
    walk.settle();
    let menu = walk.app.menu.as_ref().expect("the menu is still open");
    assert_eq!(menu.context.as_ref().unwrap().paths(), [walk.path("y.txt")]);
    walk.key(VK_ESCAPE, NONE);
    assert_eq!(walk.chosen(), [walk.path("y.txt")]);
}

#[test]
fn only_a_chosen_file_gets_another_name() {
    let mut walk = Walk::new("lead", &["a.txt", "b.txt"]);
    walk.click(0, "a.txt", NONE);
    walk.click(0, "b.txt", CTRL);
    walk.click(0, "b.txt", CTRL);
    assert_eq!(walk.chosen(), [walk.path("a.txt")]);
    walk.key(VK_F2, NONE);
    let purpose = walk.app.editing.as_ref().map(|editing| editing.purpose.clone());
    assert_eq!(purpose, Some(Purpose::Rename { folder: walk.folder.clone(), name: "a.txt".into(), is_folder: false }));
}

#[test]
fn all_the_new_names_are_checked_before_one_action_and_one_undo() {
    let mut walk = Walk::new("all-names", &["a.txt", "b.txt", "trial 010.txt"]);
    walk.click(0, "a.txt", NONE);
    walk.click(0, "b.txt", CTRL);
    walk.key(VK_F2, NONE);
    walk.letters("trial 009");
    walk.until("collision", |app| app.batch.as_ref().is_some_and(|names| names.problem == Some(1)));
    walk.key(VK_RETURN, NONE);
    assert!(walk.path("a.txt").exists());
    assert!(!walk.path("trial 009.txt").exists());
    walk.key(VK_A, CTRL);
    walk.letters("관찰 009");
    walk.until("preview", |app| app.batch.as_ref().is_some_and(|names| names.valid()));
    let plan = &walk.app.batch.as_ref().unwrap().plan;
    assert_eq!(plan[0].name, "관찰 009.txt");
    assert_eq!(plan[1].name, "관찰 010.txt");
    assert!(walk.path("a.txt").exists());
    walk.key(VK_RETURN, NONE);
    walk.until("both renames", |app| app.asked.is_empty());
    assert!(walk.path("관찰 009.txt").exists());
    assert!(walk.path("관찰 010.txt").exists());
    assert_eq!(walk.app.engine.actions.history().len(), 1);
    walk.key(VK_Z, CTRL);
    walk.until("undo", |app| app.asked.is_empty());
    assert!(walk.path("a.txt").exists());
    assert!(walk.path("b.txt").exists());
    assert!(walk.path("trial 010.txt").exists());
}

#[test]
fn replace_moves_between_fields_and_never_applies_on_escape() {
    let mut walk = Walk::new("replace-names", &["one-a.txt", "one-b.txt"]);
    walk.key(VK_A, CTRL);
    walk.key(VK_F2, NONE);
    walk.key(VK_R, CTRL);
    walk.letters("one");
    walk.key(VK_TAB, NONE);
    walk.letters("two");
    walk.until("replacement", |app| app.batch.as_ref().is_some_and(|n| n.valid() && n.plan[1].name == "two-b.txt"));
    walk.key(VK_E, CTRL);
    assert!(!walk.app.batch.as_ref().unwrap().keep);
    walk.key(VK_ESCAPE, NONE);
    assert!(walk.app.batch.is_none() && walk.app.editing.is_none());
    assert!(walk.path("one-a.txt").exists());
    assert!(walk.path("one-b.txt").exists());
}

#[test]
fn a_closed_file_is_renamed_only_after_release_and_never_after_cancel() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::atomic::AtomicBool;
    use trellis_actions::locks::Release;

    let mut walk = Walk::new("held-name", &["draft.txt"]);
    let original = walk.path("draft.txt");
    let changed = walk.path("complete.txt");
    let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&original).unwrap();
    let request = actions::Request::Rename { path: original.clone(), name: "complete.txt".into() };
    walk.app.ask(request.clone(), Asked::default());
    walk.until("owner of the file", |app| matches!(app.dialogs.front(), Some(Dialog::Held(_))));
    let Some(Dialog::Held(dialog)) = walk.app.dialogs.front_mut() else { unreachable!() };
    assert!(dialog.holders.iter().any(|h| h.own));
    let id = dialog.retry.id;
    dialog.waiting = Some(Arc::new(AtomicBool::new(false)));
    walk.app.events(vec![Event::Released(id, Release::Held)]);
    assert!(matches!(walk.app.dialogs.front(),Some(Dialog::Held(h)) if h.message.is_some() && h.waiting.is_none()));
    let last = walk.app.dialogs.front().unwrap().last_button();
    walk.app.answer(last);
    walk.app.events(vec![Event::Released(id, Release::Free)]);
    assert!(walk.app.asked.is_empty() && original.exists());
    walk.app.ask(request, Asked::default());
    walk.until("second question", |app| matches!(app.dialogs.front(), Some(Dialog::Held(_))));
    let Some(Dialog::Held(dialog)) = walk.app.dialogs.front_mut() else { unreachable!() };
    let id = dialog.retry.id;
    dialog.waiting = Some(Arc::new(AtomicBool::new(false)));
    drop(held);
    walk.app.events(vec![Event::Released(id, Release::Free)]);
    walk.until("retried rename", |app| app.asked.is_empty());
    assert!(changed.exists() && !original.exists());
    assert!(walk.app.dialogs.is_empty());
}

/// Two processes are needed: Trellis must never ask one of its own windows to close.
#[test]
#[ignore = "creates a minimized test window in a child process"]
fn asking_the_holder_to_close_retries_the_requested_move() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;
    const CHILD: &str = "TRELLIS_WALK_HOLDER";
    if let Some(folder) = std::env::var_os(CHILD) {
        let folder = PathBuf::from(folder);
        assert!(folder.starts_with(env!("CARGO_TARGET_TMPDIR")));
        let _lock = std::fs::OpenOptions::new().read(true).share_mode(1).open(folder.join("draft.txt")).unwrap();
        unsafe {
            let window = CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("draft.txt - Trellis test holder"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                420,
                140,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(window, SW_SHOWMINNOACTIVE);
            assert!(IsIconic(window).as_bool());
            assert_ne!(SetTimer(Some(window), 1, 20000, None), 0);
            std::fs::write(folder.join("ready"), b"").unwrap();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                if message.hwnd == window && matches!(message.message, WM_CLOSE | WM_TIMER) {
                    DestroyWindow(window).unwrap();
                    assert_eq!(message.message, WM_CLOSE);
                    return;
                }
                DispatchMessageW(&message);
            }
        }
        panic!("holder did not see WM_CLOSE");
    }
    let mut walk = Walk::new("real-holder", &["draft.txt", "into\\"]);
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "asking_the_holder_to_close_retries_the_requested_move"])
        .env(CHILD, &walk.folder)
        .spawn()
        .unwrap();
    let ready = walk.path("ready");
    walk.until("minimized holder", |_| ready.exists());
    let source = walk.path("draft.txt");
    let destination = walk.path("into");
    walk.app.ask(actions::Request::Move { sources: vec![source.clone()], into: destination.clone() }, Asked::default());
    walk.until("holder of move source", |app| matches!(app.dialogs.front(), Some(Dialog::Held(_))));
    let Some(Dialog::Held(dialog)) = walk.app.dialogs.front() else { unreachable!() };
    assert_eq!(dialog.holder().process, child.id());
    assert!(dialog.enabled(1));
    walk.app.answer(1);
    walk.until("automatically retried move", |app| app.dialogs.is_empty() && app.asked.is_empty());
    assert!(child.wait().unwrap().success());
    assert!(destination.join("draft.txt").exists() && !source.exists());
}

#[test]
fn a_half_typed_name_is_kept_when_going_elsewhere() {
    let mut walk = Walk::new("elsewhere", &["폴더\\b.txt", "a.txt"]);
    let inner = walk.path("폴더");
    walk.app.go_to(0, &inner, &inner, false);
    walk.settle();
    walk.click(0, "폴더\\b.txt", NONE);
    walk.key(VK_F2, NONE);
    walk.letters("새 이름");
    walk.key(VK_LEFT, ALT);
    assert!(walk.app.editing.is_none());
    assert_eq!(walk.app.pane().folder(), Some(walk.folder.as_path()));
    let renamed = walk.path("폴더\\새 이름.txt");
    walk.until("the new name", |_| renamed.exists());
    assert!(walk.path("a.txt").exists());
}

#[test]
fn an_old_button_takes_nothing_newer_back() {
    let mut walk = Walk::new("undo", &["폴더\\x.txt", "a.txt"]);
    let action = |app: &App| app.notice.as_ref().and_then(|notice| notice.action);
    let takes_back = |app: &App| matches!(action(app), Some((_, Command::TakeBack(_))));
    walk.app.bring(vec![walk.path("폴더\\x.txt")], walk.folder.clone(), false);
    walk.until("the notice", takes_back);
    let request = actions::Request::Rename { path: walk.path("a.txt"), name: "b.txt".into() };
    walk.app.ask(request, Asked { count: 1, ..Asked::default() });
    walk.until("the new name", |app| app.asked.is_empty());
    assert!(walk.path("b.txt").exists() && !takes_back(&walk.app));
    // The button of the next sentence comes to lie under a mouse button that is held down already.
    let back = Command::TakeBack(walk.app.undo.unwrap().0);
    let undo = Some(("되돌리기", back));
    walk.app.say("앞", undo, false);
    walk.frame();
    let button = walk.area(Target::Command(back));
    walk.press(button, NONE);
    walk.app.say("뒤", undo, false);
    walk.frame();
    walk.release(button);
    walk.settle();
    assert!(walk.path("b.txt").exists() && takes_back(&walk.app));
    walk.press(button, NONE);
    walk.release(button);
    let before = walk.path("a.txt");
    walk.until("the old name", |_| before.exists());
}

#[test]
fn undo_means_the_last_work_even_before_its_end() {
    let mut walk = Walk::new("unwanted", &["가\\x.txt", "나\\", "다\\y.txt"]);
    let (copy, inner) = (walk.path("나\\x.txt"), walk.path("다\\y.txt"));
    walk.app.bring(vec![walk.path("가\\x.txt")], walk.path("나"), false);
    walk.until("the copy", |app| app.asked.is_empty());
    // The app hears only later that the folder is gone.
    walk.late = Late::All;
    walk.click(0, "다", NONE);
    walk.key(VK_DELETE, NONE);
    walk.until("the end of the folder", |_| !inner.exists());
    walk.key(VK_Z, CTRL);
    walk.key(VK_Z, CTRL);
    walk.late = Late::Nothing;
    walk.until("the folder", |app| app.asked.is_empty());
    walk.settle();
    assert!(inner.exists() && copy.exists());
    walk.key(VK_Z, CTRL);
    walk.until("the end of the copy", |app| app.asked.is_empty());
    assert!(inner.exists() && !copy.exists());
}

#[test]
fn long_work_is_taken_back_only_with_a_second_word() {
    let mut walk = Walk::new("long", &["가\\x.txt", "나\\"]);
    let copy = walk.path("나\\x.txt");
    walk.late = Late::All;
    walk.app.bring(vec![walk.path("가\\x.txt")], walk.path("나"), false);
    let status = loop {
        walk.frame();
        let status = walk.held.iter().find_map(|event| match event {
            Event::Actions(actions::ActionEvent::Status(status)) => Some(status.clone()),
            _ => None,
        });
        if let Some(status) = status {
            break status;
        }
    };
    let button = Target::Command(Command::TakeBack(status.id));
    walk.app.jobs.push(Job { status, since: Instant::now() - LATELY });
    walk.key(VK_Z, CTRL);
    assert!(walk.app.asked.values().all(|asked| !asked.unwanted));
    let button = walk.area(button);
    walk.press(button, NONE);
    walk.release(button);
    walk.late = Late::Nothing;
    walk.until("the end of the copy", |app| app.asked.is_empty());
    assert!(!copy.exists() && walk.path("가\\x.txt").exists());
}

#[test]
fn files_stand_in_groups_of_their_kind() {
    let mut walk = Walk::new("groups", &["나\\안.txt", "b.md", "a.csv", "c.CSV", "d"]);
    let grouped = |app: &App| !app.pane().columns[0].listing.as_ref().unwrap().sections.is_empty();
    walk.key(VK_G, CTRL);
    walk.until("the groups", grouped);
    walk.settle();
    let all = ["나", "[CSV]", "a.csv", "c.CSV", "[MD]", "b.md", "[확장자 없음]", "d"];
    assert_eq!(walk.lines(), all);

    // A click folds a group. What it held is not chosen any more, and the keyboard passes over it.
    let heading = |section| Target::Heading { pane: 0, column: 0, section };
    walk.click(0, "a.csv", NONE);
    walk.click_on(heading(1), NONE);
    assert_eq!(walk.lines(), ["나", "[CSV]", "[MD]", "b.md", "[확장자 없음]", "d"]);
    assert!(walk.chosen().is_empty());
    walk.key(VK_HOME, NONE);
    walk.key(VK_DOWN, NONE);
    assert_eq!(walk.chosen(), [walk.path("b.md")]);
    walk.key(VK_END, SHIFT);
    assert_eq!(walk.chosen(), [walk.path("b.md"), walk.path("d")]);
    walk.key(VK_A, CTRL);
    assert_eq!(walk.chosen().len(), 3);

    // Typing a name opens its group again.
    walk.letters("c");
    assert_eq!((walk.chosen(), walk.lines().len()), (vec![walk.path("c.CSV")], 8));

    // A group is chosen as a whole, by its button or beside others.
    walk.settle();
    walk.move_to(walk.area(heading(2)));
    walk.click_on(Target::ChooseGroup { pane: 0, column: 0, section: 2 }, NONE);
    assert_eq!(walk.chosen(), [walk.path("b.md")]);
    walk.click_on(heading(1), CTRL);
    assert_eq!(walk.chosen(), ["a.csv", "c.CSV", "b.md"].map(|name| walk.path(name)));
    walk.click_on(heading(2), CTRL);
    assert_eq!(walk.chosen(), [walk.path("a.csv"), walk.path("c.CSV")]);

    walk.right_click_at(walk.area(heading(1)));
    walk.choose(Command::OnlyGroup(1));
    assert_eq!(walk.lines(), ["나", "[CSV]", "a.csv", "c.CSV", "[MD]", "[확장자 없음]"]);
    walk.right_click_at(walk.area(heading(2)));
    walk.choose(Command::ViewMenu);
    walk.choose(Command::Group(Group::None));
    walk.until("plain rows", |app| !grouped(app));
    assert_eq!(walk.lines(), ["나", "a.csv", "b.md", "c.CSV", "d"]);
}

#[test]
fn the_heading_stays_in_sight_while_its_files_pass() {
    let names: Vec<String> = (0..60).map(|number| format!("{number:02}.csv")).chain(["끝.md".into()]).collect();
    let mut walk = Walk::new("heading", &names.iter().map(String::as_str).collect::<Vec<_>>());
    walk.key(VK_G, CTRL);
    walk.until("the groups", |app| !app.pane().columns[0].listing.as_ref().unwrap().sections.is_empty());
    walk.click(0, "00.csv", NONE);
    for _ in 0..50 {
        walk.key(VK_DOWN, NONE);
    }
    walk.settle();
    let csv = Target::Heading { pane: 0, column: 0, section: 0 };
    let top = |walk: &Walk| walk.area(csv).y - walk.app.pane().columns[0].area.y;
    assert!(walk.app.pane().columns[0].scroll.at > 500.0);
    assert!((top(&walk) - walk.app.row_height() / 2.0).abs() < 1.0);

    // On the way back a row never hides behind the heading.
    for _ in 0..40 {
        walk.key(VK_UP, NONE);
    }
    walk.settle();
    let row = walk.place(0, "10.csv").y - walk.app.pane().columns[0].area.y;
    assert!(row > walk.app.row_height());

    // Folding from there leaves nothing to scroll.
    walk.click_on(csv, NONE);
    walk.settle();
    assert_eq!(walk.lines(), ["[CSV]", "[MD]", "끝.md"]);
    assert_eq!(walk.app.pane().columns[0].scroll.at, 0.0);
}

#[test]
fn a_document_is_read_in_the_panel_and_in_the_large_view() {
    let mut walk = Walk::new("pages", &["다음.txt"]);
    let pages: Vec<String> = (1..=12).map(|page| format!("Page {page}")).collect();
    walk.preview("글.rtf", &format!("{{\\rtf1\\ansi {}}}", pages.join("\\page ")));
    walk.until("all pages", |app| app.subject.paper.as_ref().is_some_and(|paper| paper.is_complete()));
    assert_eq!(walk.app.subject.paper.as_ref().unwrap().count(), 12);
    walk.app.wheel(walk.area(Target::PreviewSheet), 0.0, -8.0, NONE);
    walk.settle();
    let here = walk.page();
    assert!(here > 0 && walk.app.subject.paper.as_ref().unwrap().picture(here).0.is_some());

    // The large view begins at the same page. The arrow keys turn the pages there.
    walk.letters(" ");
    walk.settle();
    assert!(walk.app.large.is_some());
    assert_eq!(walk.page(), here);
    walk.key(VK_RIGHT, NONE);
    walk.settle();
    assert_eq!(walk.page(), here + 1);
    walk.key(VK_OEM_PLUS, CTRL);
    walk.settle();
    assert!(walk.app.subject.grown() > 1.1);
    assert_eq!(walk.page(), here + 1);
    walk.key(VK_0, CTRL);
    walk.key(VK_END, NONE);
    walk.settle();
    let subject = &walk.app.subject;
    assert_eq!((subject.grown(), subject.scroll.at), (1.0, subject.limits.1));
    walk.key(VK_ESCAPE, NONE);
    assert!(walk.app.large.is_none());
}

#[test]
fn the_wheel_goes_through_the_files_and_reads_texts() {
    let mut walk = Walk::new("wheel", &["1.bin", "2.bin", "3.txt", "4.bin"]);
    let lines: String = (1..=300).map(|number| format!("{number}번째 줄\n")).collect();
    std::fs::write(walk.path("3.txt"), lines).unwrap();
    walk.click(0, "1.bin", NONE);
    walk.letters(" ");
    walk.settle();
    walk.moment = Some(Instant::now());
    let middle = Point { x: 620.0, y: 390.0 };
    // Turns after so many milliseconds and tells which file is chosen then.
    let turn = |walk: &mut Walk, at: Point, after: u64, down: f32| {
        walk.moment = Some(walk.now() + Duration::from_millis(after));
        walk.app.now = walk.now();
        walk.app.wheel(at, 0.0, down, NONE);
        walk.frame();
        walk.chosen()[0].file_name().unwrap().to_str().unwrap().to_owned()
    };
    let is_there = |app: &App| app.subject.is_read() && app.subject.limits.1 > 0.0;

    // One notch is one file, also in the small parts of a fine wheel. A text on the way does not hold it up.
    assert_eq!(turn(&mut walk, middle, 0, -1.0), "2.bin");
    let parts: Vec<String> = (0..8).map(|_| turn(&mut walk, middle, 20, -0.125)).collect();
    assert_eq!((parts[2].as_str(), parts[7].as_str()), ("2.bin", "3.txt"));
    walk.until("the text", is_there);
    assert_eq!(turn(&mut walk, middle, 200, -1.0), "4.bin");
    assert_eq!(turn(&mut walk, middle, 200, -1.0), "4.bin");
    assert_eq!(turn(&mut walk, middle, 200, 1.0), "3.txt");

    // After a pause the text is read. A quick turn stays at its end, a later one goes on.
    walk.until("the text again", is_there);
    assert_eq!(turn(&mut walk, middle, 500, -1.0), "3.txt");
    assert!(walk.app.subject.scroll.to > 0.0 && walk.app.subject.scroll.to < walk.app.subject.limits.1);
    assert_eq!(turn(&mut walk, middle, 20, -500.0), "3.txt");
    assert_eq!(walk.app.subject.scroll.to, walk.app.subject.limits.1);
    assert_eq!(turn(&mut walk, middle, 20, -1.0), "3.txt");
    assert_eq!(turn(&mut walk, middle, 300, -1.0), "3.txt");
    assert_eq!(turn(&mut walk, middle, 500, -1.0), "4.bin");

    // The panel does the same, the list only scrolls.
    walk.key(VK_ESCAPE, NONE);
    walk.app.settings.preview = true;
    walk.frame();
    let (panel, list) = (walk.app.preview_area.center(), walk.place(0, "1.bin"));
    assert_eq!(turn(&mut walk, list, 1_000, 1.0), "4.bin");
    // A wheel that was turned over the list runs out before the panel uses it.
    assert_eq!(turn(&mut walk, panel, 20, 1.0), "4.bin");
    assert_eq!(turn(&mut walk, panel, 500, 1.0), "3.txt");
    assert_eq!(turn(&mut walk, panel, 200, 1.0), "2.bin");

    // Below the content, where the name and the facts are, it goes on at once.
    let facts = Point { y: walk.app.preview_area.bottom() - 40.0, ..panel };
    assert_eq!(turn(&mut walk, facts, 1_000, -1.0), "3.txt");
    walk.until("the text in the panel", is_there);
    assert_eq!(turn(&mut walk, facts, 1_000, -1.0), "4.bin");
}

#[test]
fn a_file_opens_at_a_line_and_stays_there_when_it_is_saved_again() {
    let mut walk = Walk::new("line", &["다음.txt"]);
    let text = |last: &str| (1..=400).map(|number| format!("{number}번째 줄\n")).collect::<String>() + last;
    let path = walk.path("기록.txt");
    std::fs::write(&path, text("끝")).unwrap();
    walk.app.settings.preview = true;
    walk.app.open_at(path.to_str().unwrap(), Some(250));
    walk.until("the line", |app| !app.subject.sheet.marked(false).is_empty());
    walk.settle();
    assert_eq!(walk.chosen(), [path.as_path()]);
    let (subject, sheet) = (&walk.app.subject, &walk.app.subject.sheet);
    let row = sheet.marked(false).start;
    let (start, end) = sheet.page(false).rows[row];
    assert_eq!(&sheet.text[start..end], "250번째 줄");
    let place = subject.scroll.at;
    let top = row as f64 * f64::from(sheet.line(false)) - place;
    assert!(top > 0.0 && top + 20.0 < f64::from(subject.area.h), "{top}");

    std::fs::write(&path, text("새 끝")).unwrap();
    walk.until("the new content", |app| app.subject.sheet.text.ends_with("새 끝"));
    walk.settle();
    assert_eq!(walk.app.subject.scroll.at, place);
}

#[test]
fn a_file_saved_while_it_is_being_read_still_opens_at_its_line() {
    let mut walk = Walk::new("line-saved", &["다음.txt"]);
    let path = walk.path("기록.txt");
    let text: String = (1..=400).map(|number| format!("{number}번째 줄\n")).collect();
    std::fs::write(&path, text).unwrap();
    walk.app.settings.preview = true;
    walk.app.open_at(path.to_str().unwrap(), Some(250));
    walk.until("the choice", |app| app.subject.path == path);
    assert!(!walk.app.subject.is_read());
    // The list learns of the new size before the preview has come.
    walk.app.subject.entry.as_mut().unwrap().size += 1;
    walk.app.choice_changed(false);
    walk.until("the line", |app| !app.subject.sheet.marked(false).is_empty());
    walk.settle();
    assert!(walk.app.subject.scroll.at > 0.0);

    // Another program asks for a line of a file that was saved a moment ago.
    walk.app.subject.entry.as_mut().unwrap().size += 1;
    walk.app.line = Some((path, 100));
    walk.app.choice_changed(false);
    let sheet = &walk.app.subject.sheet;
    let (start, end) = sheet.page(false).rows.get(sheet.marked(false).start).copied().unwrap_or_default();
    assert!(start == end || &sheet.text[start..end] == "100번째 줄");
    walk.settle();
    let at = walk.app.subject.scroll.at / f64::from(walk.app.subject.sheet.line(false));
    assert!((70.0..100.0).contains(&at), "{at}");
}

#[test]
fn a_text_is_written_for_the_room_it_has() {
    let mut walk = Walk::new("reflow", &["다음.txt"]);
    let text: String = (1..=80).map(|part| format!("## {part}\n\n남쪽 가지의 과실이 먼저 붉어졌다.\n\n")).collect();
    walk.preview("글.md", &text);
    let width = |app: &App| app.subject.paper.as_ref().map_or(0.0, |paper| paper.widest());
    let narrow = width(&walk.app);
    assert!(narrow > 200.0 && narrow < 320.0, "{narrow}");
    walk.app.wheel(walk.area(Target::PreviewSheet), 0.0, -30.0, NONE);
    walk.settle();
    let part = |app: &App| app.subject.scroll.at / app.subject.content;
    let before = part(&walk.app);
    assert!(before > 0.2);

    walk.letters(" ");
    walk.until("the wide text", |app| width(app) == 500.0);
    walk.settle();
    let now = part(&walk.app);
    assert!((now - before).abs() < 0.06, "{before} {now}");
    walk.key(VK_ESCAPE, NONE);
    walk.until("the narrow text", |app| width(app) == narrow);
}

#[test]
fn text_keeps_its_place_when_the_new_width_arrives_in_parts() {
    use trellis_files::api::{Pages, Preview, PreviewBody};
    use tsuta_trellis::geometry::Glide;
    let mut walk = Walk::new("partial-reflow", &[]);
    walk.preview("chapter.md", "# A chapter");
    let pages = |walk: &mut Walk, width, count, complete| {
        let subject = &walk.app.subject;
        let sizes = vec![(width, 900.0); count].into();
        let preview = Preview {
            path: subject.path.clone(),
            facts: subject.facts.clone(),
            body: PreviewBody::Pages(Pages { sizes, complete, paper: false }),
        };
        walk.app.events(vec![Event::Files(FilesEvent::Preview { id: subject.id.unwrap(), preview })]);
        walk.frame();
    };
    pages(&mut walk, 260.0, 8, true);
    walk.app.subject.scroll = Glide::still(walk.app.subject.content / 2.0);
    pages(&mut walk, 500.0, 1, false);
    pages(&mut walk, 500.0, 6, true);
    assert_eq!(walk.app.subject.scroll.at, walk.app.subject.content / 2.0);

    // A wheel movement during the next change takes precedence.
    pages(&mut walk, 260.0, 4, false);
    walk.app.wheel(walk.area(Target::PreviewSheet), 0.0, 1.0, NONE);
    let moved = walk.app.subject.scroll.to;
    pages(&mut walk, 260.0, 8, true);
    assert_eq!(walk.app.subject.scroll.to, moved);
}

#[test]
fn the_first_favourite_is_where_a_start_begins() {
    let mut walk = Walk::new("favourites", &["가\\", "나\\", "다\\"]);
    let favorite = |name: &str| Favorite { name: name.into(), path: walk.path(name).to_str().unwrap().into() };
    walk.app.settings.favorites = ["가", "나", "다"].map(favorite).to_vec();
    walk.frame();
    let (first, last) = (walk.area(Target::Favorite(0)), walk.area(Target::Favorite(2)));
    let above = Point { y: first.y - 14.0, ..first };
    for (ends, names) in [(false, ["가", "나", "다"]), (true, ["다", "가", "나"])] {
        walk.press(last, NONE);
        walk.move_to(Point { y: last.y - 9.0, ..last });
        walk.move_to(above);
        assert_eq!(walk.app.carried, Some((2, 0)));
        if !ends {
            walk.key(VK_ESCAPE, NONE);
        }
        walk.release(above);
        assert_eq!(walk.favorites(), names);
    }
    assert_eq!(walk.app.pane().folder(), Some(walk.folder.as_path()));

    walk.app.keep();
    let settings = walk.app.settings.clone();
    walk.restart(settings.clone());
    assert_eq!(walk.app.pane().folder(), Some(walk.path("다").as_path()));
    walk.restart(Settings { beginning: Beginning::Last, ..settings });
    assert_eq!(walk.app.pane().folder(), Some(walk.folder.as_path()));
}

#[test]
fn a_folder_from_outside_takes_the_first_tab_nobody_used() {
    let mut walk = Walk::new("untouched", &["가\\", "나\\안.txt", "다\\"]);
    let settings = walk.app.settings.clone();
    walk.restart(settings);
    for (name, tabs) in [("나", 1), ("다", 2)] {
        let folder = walk.path(name);
        walk.app.open_outside(folder.to_str().unwrap());
        walk.until("the folder", |app| app.looking.is_none() && app.pane().folder() == Some(&folder));
        assert_eq!(walk.app.tabs.len(), tabs);
    }
}

#[test]
fn closing_hides_the_window_and_quitting_ends_it() {
    let mut walk = Walk::new("tray", &["a.txt"]);
    let asked = |walk: &mut Walk| {
        walk.frame();
        std::mem::take(&mut walk.requests).into_iter().find(|request| matches!(request, Request::Close | Request::Hide))
    };
    walk.click_on(Target::Close, NONE);
    assert_eq!(asked(&mut walk), Some(Request::Close));
    walk.app.resident = true;
    walk.click_on(Target::Close, NONE);
    assert_eq!(asked(&mut walk), Some(Request::Hide));

    walk.app.hide();
    walk.app.say("끝났습니다.", None, false);
    walk.frame();
    assert!(walk.requests.contains(&Request::Tell("끝났습니다.".into())));
    std::fs::write(walk.path("b.txt"), "b").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    walk.frame();
    assert_eq!(walk.app.pane().columns[0].entries().len(), 1);
    walk.app.appear();
    walk.until("the new file", |app| app.pane().columns[0].entries().len() == 2);

    walk.key(VK_Q, CTRL);
    assert_eq!(asked(&mut walk), Some(Request::Close));
    walk.app.settings.tray = false;
    walk.app.close();
    assert_eq!(asked(&mut walk), Some(Request::Close));
}

#[test]
fn tiles_share_selection_and_open_only_on_the_second_click_or_enter() {
    let mut walk = Walk::new("tiles-enter", &["Alpha\\a.txt", "Beta\\b.txt", "c.txt", "d.txt"]);
    let tile = |row| Target::Row { pane: 0, column: 0, row };
    walk.click_on(Target::Command(Command::Tiles), NONE);
    assert!(walk.app.settings.tiles);
    let (a, b) = (walk.area(tile(0)), walk.area(tile(1)));
    assert!(a.x < b.x && a.y == b.y);
    walk.click_on(tile(0), NONE);
    assert_eq!(walk.app.pane().folder(), Some(walk.folder.as_path()));
    assert_eq!(walk.chosen(), [walk.path("Alpha")]);
    walk.click_on(tile(1), CTRL);
    assert_eq!(walk.chosen(), [walk.path("Alpha"), walk.path("Beta")]);
    walk.right_click_at(b);
    assert!(walk.app.menu.as_ref().unwrap().entries.iter().any(|entry| entry.command == Command::Rename));
    walk.key(VK_ESCAPE, NONE);
    walk.click_on(tile(0), NONE);
    walk.app.mouse_down(a, Button::Left, NONE, 2);
    walk.release(a);
    walk.settle();
    assert_eq!(walk.app.pane().folder(), Some(walk.path("Alpha").as_path()));
    walk.click_on(Target::Parent(0), NONE);
    walk.settle();
    assert_eq!(walk.app.pane().folder(), Some(walk.folder.as_path()));
    assert_eq!(walk.chosen(), [walk.path("Alpha")]);
    walk.key(VK_RIGHT, NONE);
    assert_eq!(walk.chosen(), [walk.path("Beta")]);
    walk.key(VK_RETURN, NONE);
    walk.settle();
    assert_eq!(walk.app.pane().folder(), Some(walk.path("Beta").as_path()));
    walk.key(VK_UP, ALT);
    walk.settle();
    assert_eq!(walk.chosen(), [walk.path("Beta")]);
    walk.key(VK_RIGHT, NONE);
    walk.key(VK_F2, NONE);
    walk.area(Target::Field);
    walk.letters("renamed");
    walk.key(VK_RETURN, NONE);
    walk.settle();
    assert!(walk.path("renamed.txt").is_file() && !walk.path("c.txt").exists());
    assert_eq!(walk.chosen(), [walk.path("renamed.txt")]);
    walk.key(VK_3, CTRL);
    assert!(!walk.app.settings.tiles);
    assert_eq!(walk.chosen(), [walk.path("renamed.txt")]);
    assert!(walk.app.pane().column().unwrap().tiles.is_none());
    walk.click_on(Target::Command(Command::ViewMenu), NONE);
    walk.choose(Command::Tiles);
    assert!(walk.app.settings.tiles);
    assert_eq!(walk.chosen(), [walk.path("renamed.txt")]);
}

#[test]
fn tiled_rows_reflow_scroll_and_fold_without_changing_the_file_under_the_keyboard() {
    let names: Vec<_> = (0..110).map(|i| format!("name-{i:03}.txt")).collect();
    let mut walk = Walk::new("tiles-scroll", &names.iter().map(String::as_str).collect::<Vec<_>>());
    (walk.app.width, walk.app.height) = (640., 430.);
    walk.key(VK_3, CTRL);
    let tile = |row| Target::Row { pane: 0, column: 0, row };
    let crumb = walk.area(Target::Crumb { pane: 0, column: 0 });
    assert!(walk.area(Target::Parent(0)).x < crumb.x && crumb.x < walk.area(Target::Command(Command::Tiles)).x);
    let across = walk.app.pane().column().unwrap().tiles.as_ref().unwrap().across;
    assert!(across > 1);
    walk.click_on(tile(1), NONE);
    walk.key(VK_DOWN, NONE);
    assert_eq!(walk.chosen(), [walk.path(&names[1 + across])]);
    walk.key(VK_UP, SHIFT);
    assert_eq!(walk.chosen().len(), across + 1);
    walk.key(VK_END, NONE);
    walk.settle();
    let end = walk.area(tile(109));
    assert_eq!(walk.chosen(), [walk.path(&names[109])]);
    walk.app.width = 920.;
    walk.frame();
    assert_ne!(end, walk.area(tile(109)));
    assert_eq!(walk.chosen(), [walk.path(&names[109])]);
    walk.key(VK_HOME, NONE);
    walk.settle();
    let first = walk.area(tile(0));
    let start = walk.app.pane().column().unwrap().area;
    walk.press(Point { x: start.x + 1., y: start.y + 1. }, NONE);
    walk.move_to(walk.area(tile(1)));
    walk.release(walk.area(tile(1)));
    assert_eq!(walk.chosen(), [walk.path(&names[0]), walk.path(&names[1])]);
    walk.app.wheel(first, 0., -4., NONE);
    walk.settle();
    assert!(walk.app.pane().column().unwrap().scroll.at > 200.);
    walk.key(VK_HOME, NONE);
    walk.key(VK_G, CTRL);
    walk.settle();
    let heading = Target::Heading { pane: 0, column: 0, section: 0 };
    walk.click_on(heading, NONE);
    assert!(!walk.app.areas.iter().any(|(_, t)| *t == tile(0)));
    walk.click_on(heading, NONE);
    walk.area(tile(0));
}

#[test]
fn this_pc_is_a_history_destination_not_a_folder_or_a_drop_target() {
    use trellis_files::api::{Drive, DriveKind};
    let mut walk = Walk::new("computer", &["test\\a.txt"]);
    // Both drives stand for private test directories. The machine's drives are never opened.
    let drive = |letter, root| Drive {
        letter,
        root,
        label: "Test".into(),
        kind: DriveKind::Fixed,
        ready: true,
        capacity: 1000,
        free: 200,
        target: None,
    };
    let drives = vec![drive('Q', walk.folder.clone()), drive('R', walk.path("test"))];
    walk.late = Late::Lists;
    walk.app.drives = drives.clone().into();
    walk.click_on(Target::Parent(0), NONE);
    assert!(walk.app.pane().computer.is_some());
    assert!(walk.app.context().is_none() && walk.app.pane().folder().is_none());
    let at = walk.area(Target::Volume { pane: 0, letter: 'Q' });
    assert_eq!(walk.app.drag_over(at, &walk.drag("test\\a.txt")), actions::DropEffect::None);
    walk.app.drag_leave();
    walk.requests.clear();
    for (key, mods) in [(VK_V, CTRL), (VK_X, CTRL), (VK_F2, NONE), (VK_DELETE, NONE), (VK_N, Mods { shift: true, ..CTRL })] {
        walk.key(key, mods);
    }
    assert!(walk.app.editing.is_none() && walk.app.dialogs.is_empty() && !walk.app.is_busy());
    assert!(!walk.requests.iter().any(|r| matches!(r, Request::PasteFiles { .. } | Request::CopyFiles { .. })));
    walk.key(VK_LEFT, ALT);
    assert_eq!(walk.app.pane().folder(), Some(walk.folder.as_path()));
    walk.key(VK_UP, ALT);
    assert!(walk.app.pane().computer.is_some());
    walk.key(VK_HOME, NONE);
    walk.key(VK_RIGHT, NONE);
    walk.key(VK_RETURN, NONE);
    assert_eq!(walk.app.pane().folder(), Some(walk.path("test").as_path()));
    walk.key(VK_LEFT, ALT);
    assert!(walk.app.pane().computer.is_some());
    walk.key(VK_RIGHT, ALT);
    assert_eq!(walk.app.pane().folder(), Some(walk.path("test").as_path()));
    walk.click_on(Target::Command(Command::Computer), NONE);
    walk.key(VK_L, CTRL);
    walk.area(Target::Field);
    walk.key(VK_ESCAPE, NONE);
    walk.click_on(Target::Volume { pane: 0, letter: 'Q' }, NONE);
    assert_eq!(walk.app.pane().folder(), Some(walk.folder.as_path()));
    walk.key(VK_2, CTRL);
    walk.click_on(Target::Parent(1), NONE);
    assert!(walk.app.tab().panes[1].computer.is_some() && walk.app.tab().panes[0].computer.is_none());
    walk.click_on(Target::Parent(0), NONE);
    assert_eq!(walk.app.tab().active, 0);
    assert!(walk.app.tab().panes.iter().all(|pane| pane.computer.is_some()));
    walk.click_on(Target::Volume { pane: 1, letter: 'Q' }, NONE);
    assert_eq!(walk.app.tab().active, 1);
    assert!(walk.app.tab().panes[0].computer.is_some());
    walk.key(VK_UP, ALT);
    walk.key(VK_T, CTRL);
    assert!(walk.app.pane().computer.is_some() && walk.app.tabs.len() == 2);
    walk.key(VK_W, CTRL);
    assert_eq!(walk.app.tabs.len(), 1);

    walk.click_on(Target::Volume { pane: 0, letter: 'Q' }, NONE);
    walk.key(VK_3, CTRL);
    walk.app.keep();
    let settings = Settings { beginning: Beginning::Last, ..walk.app.settings.clone() };
    let lower = settings.tabs[0].lower.as_ref().unwrap();
    assert!(lower.computer && lower.folder.is_empty() && lower.root.is_empty());
    walk.late = Late::Nothing;
    walk.held.clear();
    walk.restart(settings);
    assert!(walk.app.settings.tiles && walk.app.tab().split);
    assert_eq!(walk.app.pane().folder(), Some(walk.folder.as_path()));
    assert!(walk.app.tab().panes[1].computer.is_some());
}

#[test]
fn parent_follows_the_path_even_when_a_column_was_opened_with_one_click() {
    let mut walk = Walk::new("parent", &["A\\B\\x.txt"]);
    walk.click(0, "A", NONE);
    walk.settle();
    walk.click(0, "A\\B", NONE);
    walk.settle();
    walk.click_on(Target::Parent(0), NONE);
    assert_eq!(walk.app.pane().folder(), Some(walk.path("A").as_path()));
    assert_eq!(walk.chosen(), [walk.path("A\\B")]);
    walk.key(VK_UP, ALT);
    assert_eq!(walk.app.pane().folder(), Some(walk.folder.as_path()));
    walk.key(VK_LEFT, ALT);
    walk.settle();
    assert_eq!(walk.app.pane().folder(), Some(walk.path("A").as_path()));
    assert_eq!(walk.chosen(), [walk.path("A\\B")]);
}

#[test]
fn a_tiny_window_can_be_drawn() {
    let mut walk = Walk::new("tiny", &["폴더\\안쪽\\a.txt", "b.txt"]);
    let (root, inner) = (walk.folder.clone(), walk.path("폴더\\안쪽"));
    walk.app.go_to(0, &root, &inner, false);
    for view in [VK_1, VK_G, VK_2] {
        walk.key(view, CTRL);
        (walk.app.width, walk.app.height) = (1240.0, 780.0);
        walk.settle();
        for height in 1..160 {
            (walk.app.width, walk.app.height) = (height as f32 * 3.0, height as f32);
            walk.frame();
        }
    }
}

#[test]
fn sizes_beyond_all_disks_can_be_added() {
    let mut walk = Walk::new("sizes", &["a.txt"]);
    walk.app.settings.preview = true;
    walk.key(VK_F, CTRL);
    walk.letters("없는 이름");
    walk.until("the end of the search", |app| app.find.as_ref().is_some_and(|find| find.id.is_some() && find.complete));
    let id = walk.app.find.as_ref().unwrap().id.unwrap();
    let found = |name: &str| Found { folder: walk.folder.clone(), entry: entry(name, false, u64::MAX), place: None };
    let found = vec![found("하나"), found("둘")];
    walk.app.events(vec![Event::Files(FilesEvent::Search { id, found, folders_read: 1, complete: true })]);
    walk.key(VK_RETURN, NONE);
    walk.key(VK_A, CTRL);
    assert_eq!(walk.app.found().unwrap().selection.chosen.len(), 2);
}

#[test]
fn a_typed_path_does_not_pull_the_user_back() {
    let mut walk = Walk::new("typed", &["가\\", "나\\"]);
    walk.key(VK_L, CTRL);
    let other = walk.path("나");
    walk.key(VK_A, CTRL);
    walk.letters(other.to_str().unwrap());
    walk.late = Late::All;
    walk.key(VK_RETURN, NONE);
    walk.click(0, "가", NONE);
    std::thread::sleep(Duration::from_millis(200));
    walk.late = Late::Nothing;
    walk.settle();
    assert_eq!(walk.app.pane().folder(), Some(walk.path("가").as_path()));
    assert_eq!(walk.app.tabs.len(), 1);

    // It opens where it was asked for, while the keyboard is in the other pane.
    walk.key(VK_2, CTRL);
    walk.settle();
    walk.key(VK_TAB, NONE);
    assert_eq!(walk.app.tab().active, 0);
    walk.key(VK_L, CTRL);
    walk.key(VK_A, CTRL);
    walk.letters(other.to_str().unwrap());
    walk.late = Late::All;
    walk.key(VK_RETURN, NONE);
    walk.key(VK_TAB, NONE);
    std::thread::sleep(Duration::from_millis(200));
    walk.late = Late::Nothing;
    walk.settle();
    let folders = walk.app.tab().panes.each_ref().map(|pane| pane.folder().unwrap().to_owned());
    assert_eq!((folders, walk.app.tab().active), ([other, walk.path("가")], 1));
}

#[test]
fn a_typed_file_is_chosen_only_where_it_was_asked_for() {
    let mut walk = Walk::new("typed-file", &["a.txt", "b.txt", "c.txt"]);
    walk.key(VK_2, CTRL);
    walk.settle();
    walk.click(1, "b.txt", NONE);
    walk.click(0, "a.txt", NONE);
    let ask = |walk: &mut Walk, name: &str| {
        let path = walk.path(name);
        walk.key(VK_L, CTRL);
        walk.key(VK_A, CTRL);
        walk.letters(path.to_str().unwrap());
        walk.key(VK_RETURN, NONE);
    };
    let chosen = |walk: &Walk, pane: usize| walk.app.tab().panes[pane].columns[0].chosen_paths();
    ask(&mut walk, "c.txt");
    walk.until("the file", |app| app.looking.is_none());
    walk.settle();
    assert_eq!((chosen(&walk, 0), chosen(&walk, 1)), (vec![walk.path("c.txt")], vec![walk.path("b.txt")]));

    // A drag takes the file under the mouse button, whatever answer comes in between.
    walk.late = Late::All;
    ask(&mut walk, "b.txt");
    std::thread::sleep(Duration::from_millis(200));
    let at = walk.place(0, "a.txt");
    walk.press(at, NONE);
    walk.late = Late::Nothing;
    walk.settle();
    walk.app.mouse_move(Point { x: at.x + 20.0, y: at.y }, NONE);
    walk.frame();
    let file = actions::Item { path: walk.path("a.txt"), folder: false };
    assert!(walk.requests.contains(&Request::Drag(vec![file])));
    walk.release(at);
    walk.settle();
    assert_eq!((chosen(&walk, 0), chosen(&walk, 1)), (vec![walk.path("b.txt")], vec![walk.path("b.txt")]));
}

#[test]
fn a_file_with_the_same_name_is_not_deleted_in_place_of_another() {
    let mut walk = Walk::new("replaced", &["a.txt", "b.txt"]);
    walk.click(0, "a.txt", NONE);
    walk.click(0, "b.txt", CTRL);
    walk.key(VK_DELETE, SHIFT);
    walk.settle();
    std::fs::remove_file(walk.path("a.txt")).unwrap();
    walk.until("the shorter list", |app| app.pane().columns[0].entries().len() == 1);
    std::fs::create_dir(walk.path("a.txt")).unwrap();
    walk.until("the folder", |app| app.pane().columns[0].entries().iter().any(|entry| entry.folder));
    walk.key(VK_RETURN, NONE);
    let gone = walk.path("b.txt");
    walk.until("the end of the work", |app| app.asked.is_empty() && !Path::new(&gone).exists());
    assert!(walk.path("a.txt").is_dir());
    assert!(walk.app.dialogs.is_empty());
    assert!(matches!(walk.app.failures.as_slice(), [only] if only.reason == actions::Reason::Changed));
}

#[test]
fn the_question_before_deleting_is_about_the_file_that_was_chosen() {
    let mut walk = Walk::new("records", &["a.txt"]);
    let shown = |walk: &Walk, pane: usize| walk.app.tab().panes[pane].columns[0].entries()[0].created.0;
    let first = shown(&walk, 0);
    walk.key(VK_2, CTRL);
    walk.settle();
    // The list in the lower pane knows of another file with this name already.
    let column = &walk.app.tab().panes[1].columns[0];
    let (id, known) = (column.id, column.listing.clone().unwrap());
    let entries = vec![Entry { created: FileTime(first + 1), ..known.entries[0].clone() }];
    let listing = Listing { entries, revision: known.revision + 1, ..(*known).clone() };
    walk.app.events(vec![Event::Files(FilesEvent::Folder { id, state: FolderState::Listing(Arc::new(listing)) })]);
    assert_eq!((shown(&walk, 0), shown(&walk, 1)), (first, first + 1));
    for (pane, created) in [(0, first), (1, first + 1)] {
        walk.click(pane, "a.txt", NONE);
        walk.key(VK_DELETE, SHIFT);
        assert_eq!(walk.doomed(), [actions::Doomed { path: walk.path("a.txt"), shown: Some((false, created)) }]);
        walk.key(VK_ESCAPE, NONE);
    }
}

#[test]
fn without_a_recycle_bin_the_question_is_about_the_same_file() {
    let mut walk = Walk::new("no-bin", &["a.txt", "b.txt"]);
    let doomed = |name: &str| actions::Doomed { path: walk.path(name), shown: Some((false, 7)) };
    let deleted = vec![doomed("a.txt"), doomed("b.txt")];
    let failure =
        |name: &str, reason| actions::Failure { path: walk.path(name), code: 1, reason, message: "안 됩니다.".into() };
    let failures = vec![failure("a.txt", actions::Reason::RecycleUnavailable)];
    let id = actions::ActionId(u64::MAX);
    let status = actions::ActionStatus {
        id,
        undoes: None,
        kind: actions::ActionKind::Recycle,
        state: actions::ActionState::Finished,
        items_done: 2,
        items_total: 2,
        bytes_done: 0,
        bytes_total: 0,
        bytes_per_second: 0,
        remaining: None,
        current: None,
        into: None,
        results: Vec::new(),
        arrivals: Vec::new(),
        stayed: Vec::new(),
        removed: Vec::new(),
        failures,
    };
    walk.app.asked.insert(id, Asked { count: 2, deleted, ..Asked::default() });
    walk.app.events(vec![Event::Actions(actions::ActionEvent::Status(status))]);
    assert_eq!(walk.doomed(), [actions::Doomed { path: walk.path("a.txt"), shown: Some((false, 7)) }]);
    walk.settle();
    walk.key(VK_ESCAPE, NONE);
    assert!(walk.asks_for_nothing() && walk.app.dialogs.is_empty() && walk.path("a.txt").exists());
}

#[test]
fn files_copied_meanwhile_are_not_pasted_by_mistake() {
    let mut walk = Walk::new("paste", &["폴더\\", "a.txt", "b.txt"]);
    walk.click(0, "a.txt", NONE);
    walk.key(VK_C, CTRL);
    let before = walk.app.copies;
    walk.click(0, "b.txt", NONE);
    walk.key(VK_X, CTRL);
    let cut = actions::ClipboardFiles { paths: vec![walk.path("b.txt")], cut: true };
    let into = walk.path("폴더");
    walk.app.events(vec![Event::Pasted { files: Ok(Some(cut.clone())), into: into.clone(), copies: before }]);
    assert!(walk.asks_for_nothing() && walk.app.notice.as_ref().is_some_and(|notice| notice.bad));
    assert_eq!(walk.app.cut.len(), 1);
    walk.app.events(vec![Event::Pasted { files: Ok(Some(cut)), into: into.clone(), copies: walk.app.copies }]);
    walk.until("the file", |app| app.asked.is_empty() && into.join("b.txt").exists());
    assert!(!walk.path("b.txt").exists() && walk.app.cut.is_empty());
}

#[test]
fn new_work_keeps_the_window_open() {
    let mut walk = Walk::new("leaving", &["다른 곳\\안쪽\\", "폴더\\x.txt", "폴더\\y.txt"]);
    for (leaving, name) in [(Leaving::AfterWork, "폴더\\x.txt"), (Leaving::Now, "폴더\\y.txt")] {
        walk.app.leaving = leaving;
        walk.app.bring(vec![walk.path(name)], walk.folder.clone(), false);
        walk.until("the copy", |app| app.asked.is_empty());
        walk.settle();
        assert!(!walk.requests.contains(&Request::Close));
    }
    // The next work begins together with the end of the last one.
    walk.late = Late::All;
    walk.app.bring(vec![walk.path("폴더\\x.txt")], walk.path("다른 곳"), false);
    walk.app.leaving = Leaving::AfterWork;
    let ended = |event: &Event| matches!(event, Event::Actions(actions::ActionEvent::Status(status)) if status.state == actions::ActionState::Finished);
    while !walk.held.iter().any(ended) {
        walk.frame();
    }
    let files = actions::ClipboardFiles { paths: vec![walk.path("폴더\\y.txt")], cut: false };
    let into = walk.path("다른 곳");
    walk.held.push(Event::Pasted { files: Ok(Some(files)), into, copies: walk.app.copies });
    walk.late = Late::Nothing;
    walk.settle();
    assert!(walk.path("다른 곳\\y.txt").exists() && walk.asks_for_nothing());
    assert!(!walk.requests.contains(&Request::Close));
    walk.app.bring(vec![walk.path("x.txt")], walk.path("다른 곳\\안쪽"), false);
    walk.app.leaving = Leaving::AfterWork;
    walk.until("the end of the work", |app| app.asked.is_empty());
    walk.settle();
    assert!(walk.requests.contains(&Request::Close));
}

#[test]
fn folders_do_not_open_under_a_half_typed_name() {
    let mut walk = Walk::new("spring", &["폴더\\x.txt", "a.txt", "b.txt"]);
    walk.click(0, "a.txt", NONE);
    walk.key(VK_F2, NONE);
    let (at, drag) = (walk.place(0, "폴더"), walk.drag("b.txt"));
    walk.app.drag_over(at, &drag);
    std::thread::sleep(SPRING + Duration::from_millis(50));
    walk.frame();
    assert!(walk.app.pane().columns.len() == 1 && walk.app.editing.is_some());
    walk.key(VK_ESCAPE, NONE);
    walk.frame();
    assert_eq!(walk.app.pane().folder(), Some(walk.path("폴더").as_path()));
}

#[test]
fn tags_keep_to_their_files_when_folders_are_merged_and_taken_back() {
    let files =
        ["가\\사진\\1.txt", "가\\사진\\2.txt", "가\\사진\\안쪽\\3.txt", "나\\사진\\1.txt", "나\\사진\\4.txt", "나\\5.txt"];
    let mut walk = Walk::new("tags", &files);
    let paths = |walk: &Walk, names: &[&str]| names.iter().map(|name| walk.path(name)).collect::<Vec<_>>();
    walk.app.tag_named(None, "새로 온 것", 0, &paths(&walk, &["가\\사진\\1.txt", "가\\사진\\안쪽\\3.txt"]));
    walk.app.tag_named(None, "있던 것", 1, &paths(&walk, &["나\\사진\\1.txt", "나\\사진\\4.txt"]));
    let before = files.map(|name| walk.tags(name));

    walk.app.bring(paths(&walk, &["가\\사진"]), walk.path("나"), true);
    walk.until("the question", |app| matches!(app.dialogs.front(), Some(Dialog::Conflict { .. })));
    walk.settle();
    walk.key(VK_SPACE, NONE);
    walk.press(walk.area(Target::Dialog(0)), NONE);
    walk.release(walk.area(Target::Dialog(0)));
    walk.until("the end of the work", |app| app.asked.is_empty());
    assert!(walk.app.failures.is_empty() && !walk.path("가\\사진").exists());
    assert_eq!(walk.tags("나\\사진\\1.txt"), ["새로 온 것", "있던 것"]);
    assert_eq!(walk.tags("나\\사진\\안쪽\\3.txt"), ["새로 온 것"]);
    assert_eq!((walk.tags("나\\사진\\4.txt").len(), walk.tags("가\\사진\\1.txt").len()), (1, 0));
    let tag = walk.app.tags.named("새로 온 것").unwrap();
    walk.app.toggle_tag(tag, &paths(&walk, &["나\\사진\\4.txt"]));

    walk.key(VK_Z, CTRL);
    walk.until("the end of the undo", |app| app.asked.is_empty());
    assert!(walk.app.failures.is_empty());
    assert_eq!(walk.tags("나\\사진\\4.txt"), ["새로 온 것", "있던 것"]);
    walk.app.toggle_tag(tag, &paths(&walk, &["나\\사진\\4.txt"]));
    assert_eq!(files.map(|name| walk.tags(name)), before);
    assert_eq!(std::fs::read(walk.path("나\\사진\\1.txt")).unwrap(), "나\\사진\\1.txt".as_bytes());
    for name in ["새로 온 것", "있던 것"] {
        let id = walk.app.tags.named(name).unwrap();
        walk.app.remove_tag(id);
    }
}

/// Numbers that look random and are the same in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 33) as usize % sides
    }

    fn pick(&mut self, from: &[PathBuf]) -> PathBuf {
        from[self.roll(from.len())].clone()
    }
}

/// Files with their content, and folders without one.
type Things = BTreeMap<PathBuf, Option<String>>;

fn things_below(folder: &Path, things: &mut Things) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            things_below(&path, things);
            things.insert(path, None);
        } else {
            let content = std::fs::read_to_string(&path).unwrap();
            things.insert(path, Some(content));
        }
    }
}

/// No two files have the same content. Every folder has a mark that tells it from all others.
fn grow(dice: &mut Dice, folder: &Path, depth: usize, number: &mut usize) {
    let write = |name: &str, number: &mut usize| {
        *number += 1;
        std::fs::write(folder.join(name), number.to_string()).unwrap();
    };
    std::fs::create_dir_all(folder).unwrap();
    write(&format!("표시 {number}"), number);
    for name in ["가", "나", "다.txt", "라.txt"] {
        match dice.roll(5) {
            0 => {}
            1 | 2 if depth > 0 => grow(dice, &folder.join(name), depth - 1, number),
            _ => write(name, number),
        }
    }
}

fn is_mark(path: &Path) -> bool {
    path.file_name().unwrap().to_string_lossy().starts_with("표시")
}

fn marks<'a>(things: &'a Things, folder: &'a Path) -> impl Iterator<Item = &'a String> {
    let marks = things.iter().filter(move |(path, _)| path.parent() == Some(folder) && is_mark(path));
    marks.filter_map(|(_, content)| content.as_ref())
}

/// A tree of files and the tags of every place that was ever used in it.
#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    things: Things,
    tags: BTreeMap<PathBuf, BTreeSet<String>>,
}

impl Walk {
    fn state(&self, grounds: &[PathBuf], before: &State) -> State {
        let mut things = Things::new();
        grounds.iter().for_each(|ground| things_below(ground, &mut things));
        let places: BTreeSet<&PathBuf> = before.tags.keys().chain(things.keys()).collect();
        let tags = |place: &PathBuf| self.app.tags_of(place).into_iter().map(|tag| tag.name).collect();
        let tags = places.into_iter().map(|place| (place.clone(), tags(place))).collect();
        State { things, tags }
    }

    /// Lets the work run to its end and answers every question on the way. Tells whether it was taken back
    /// before the end.
    fn work(&mut self, dice: &mut Dice) -> bool {
        let start = Instant::now();
        let mut patience = if dice.roll(4) == 0 { dice.roll(6) } else { usize::MAX };
        let mut unwanted = false;
        while !self.app.asked.is_empty() {
            let jobs = || self.app.jobs.iter().map(|job| &job.status).collect::<Vec<_>>();
            assert!(start.elapsed() < Duration::from_secs(30), "the work does not end, {:?}", jobs());
            self.frame();
            if let Some(Dialog::Conflict { for_all, .. }) = self.app.dialogs.front_mut() {
                *for_all = dice.roll(4) == 0;
                let button = if dice.roll(12) == 0 { 3 } else { dice.roll(3) };
                self.app.answer(button);
            } else if patience == 0 && !unwanted && !self.app.asked.is_empty() {
                self.key(VK_Z, CTRL);
                unwanted = true;
            } else {
                patience = patience.saturating_sub(1);
            }
        }
        unwanted
    }
}

/// Everything has to be as it was.
fn same(now: &State, before: &State, what: &str) {
    assert_eq!(now.things, before.things, "after taking back, {what}");
    for (place, tags) in &now.tags {
        let expected = before.tags.get(place).cloned().unwrap_or_default();
        assert_eq!(*tags, expected, "{} after taking back, {what}", place.display());
    }
}

/// What the tags have to be after some work, found out from nothing but the content of the files. Whatever goes
/// away takes its tags along, and whatever arrives at a place adds them.
fn check(before: &State, after: &State, sources: &[PathBuf], copied: bool, what: &str) {
    let with_content = |things: &Things| -> HashMap<String, PathBuf> {
        things.iter().filter_map(|(path, content)| Some((content.clone()?, path.clone()))).collect()
    };
    let (was_at, is_at) = (with_content(&before.things), with_content(&after.things));
    let tags_before = |path: &Path| before.tags.get(path).cloned().unwrap_or_default();
    // Whether what was here before is somewhere else now.
    let left = |path: &Path| {
        let sign = match before.things.get(path) {
            Some(Some(content)) => Some(content),
            Some(None) => marks(&before.things, path).next(),
            None => None,
        };
        !copied && sign.is_some_and(|sign| is_at.get(sign).is_some_and(|now| *now != was_at[sign]))
    };
    // Files from different places that can come to the same place, one after the other.
    let below = |path: &Path| sources.iter().filter(|source| path.starts_with(source)).map(PathBuf::as_path).collect::<Vec<_>>();
    let mut same_way: BTreeMap<PathBuf, BTreeSet<&PathBuf>> = BTreeMap::new();
    for path in before.things.keys() {
        for source in below(path) {
            same_way.entry(path.strip_prefix(source.parent().unwrap()).unwrap().to_owned()).or_default().insert(path);
        }
    }

    for (path, tags) in &after.tags {
        let (there, kept) = (before.things.get(path), tags_before(path));
        // The tags that have to be here, and those that can be here as well.
        let (mut sure, mut maybe) = (if left(path) { BTreeSet::new() } else { kept.clone() }, BTreeSet::new());
        match after.things.get(path) {
            Some(Some(content)) => {
                let from = &was_at[content];
                if from != path && !below(path).is_empty() {
                    // The file that was here may have gone away first and been replaced somewhere else then.
                    sure.clear();
                    maybe.extend(kept);
                }
                sure.extend(tags_before(from));
                let others = same_way.values().filter(|places| places.contains(from)).flatten().filter(|place| **place != from);
                maybe.extend(others.flat_map(|place| tags_before(place)));
            }
            Some(None) => {
                let from: Vec<_> = marks(&after.things, path).map(|mark| was_at[mark].parent().unwrap()).collect();
                match (from.is_empty(), there) {
                    // The work was stopped before the mark came.
                    (true, None) => continue,
                    // Only a part of the folder went away.
                    (true, Some(_)) => sure.extend(kept),
                    (false, _) => maybe.extend(kept),
                }
                from.into_iter().for_each(|from| sure.extend(tags_before(from)));
            }
            None => match there {
                Some(Some(_)) if !below(path).is_empty() => sure.clear(),
                Some(None) if marks(&before.things, path).next().is_none() => continue,
                _ => {}
            },
        }
        let fits = sure.is_subset(tags) && tags.iter().all(|tag| sure.contains(tag) || maybe.contains(tag));
        assert!(fits, "{} has {tags:?}, not {sure:?} and perhaps {maybe:?}, after {what}", path.display());
    }
}

/// Other files and other work come with TRELLIS_SEED, TRELLIS_FIRST and TRELLIS_ROUNDS. With
/// TRELLIS_OTHER_DRIVE, an empty folder there, half of the files lie on the other drive.
#[test]
#[ignore = "sends some hundred small files through the recycle bin"]
fn files_and_tags_end_up_where_they_belong() {
    let number = |name: &str, usual: u64| std::env::var(name).map_or(usual, |text| text.parse().unwrap());
    let (seed, first, rounds) = (number("TRELLIS_SEED", 1), number("TRELLIS_FIRST", 0), number("TRELLIS_ROUNDS", 25));
    let mut walk = Walk::new("shuffle", &["a.txt"]);
    let names = ["하나", "둘", "셋"];
    let mut counts = [0usize; 6];
    for round in first..first + rounds {
        let mut dice = Dice((seed * 1_000_003 + round).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let other = std::env::var_os("TRELLIS_OTHER_DRIVE").map_or(walk.folder.clone(), PathBuf::from);
        let grounds = [walk.path(&format!("왼쪽 {round}")), other.join(format!("오른쪽 {round}"))];
        let mut content = 0;
        grounds.iter().for_each(|ground| grow(&mut dice, ground, 2, &mut content));
        let mut states = vec![walk.state(&grounds, &State::default())];
        for name in names {
            let places: Vec<PathBuf> = states[0].things.keys().filter(|_| dice.roll(4) == 0).cloned().collect();
            walk.app.tag_named(None, name, 0, &places);
        }
        states[0] = walk.state(&grounds, &State::default());

        for step in 0..=dice.roll(3) {
            let now = states.last().unwrap();
            // A mark goes only where its folder goes.
            let all: Vec<PathBuf> = now.things.keys().filter(|path| !is_mark(path)).cloned().collect();
            let mut folders: Vec<PathBuf> = all.iter().filter(|path| now.things[*path].is_none()).cloned().collect();
            folders.extend(grounds.clone());
            let kind = dice.roll(6);
            let (what, sources) = if kind == 0 {
                let path = dice.pick(&all);
                let name = ["가", "나", "다.txt", "새 이름"][dice.roll(4)];
                let renamed = path.is_dir().then(|| path.clone());
                let what = format!("naming {} {name}", path.display());
                let sources = vec![path.clone()];
                walk.app
                    .ask(actions::Request::Rename { path, name: name.into() }, Asked { count: 1, renamed, ..Asked::default() });
                (what, sources)
            } else if kind == 2 {
                let gone: BTreeSet<PathBuf> = (0..=dice.roll(2)).map(|_| dice.pick(&all)).collect();
                let what = format!("recycling {gone:?}");
                let chosen = gone.into_iter().map(|path| Chosen { folder: path.is_dir(), path, created: None });
                walk.app.recycle(chosen.collect());
                (what, Vec::new())
            } else {
                let into = dice.pick(&folders);
                let mut sources: Vec<PathBuf> = (0..=dice.roll(3)).map(|_| dice.pick(&all)).collect();
                sources.sort();
                sources.dedup();
                sources.retain(|source| !into.starts_with(source));
                let what = format!("bringing {sources:?} into {}, moved {}", into.display(), kind != 1);
                walk.app.bring(sources.clone(), into, kind != 1);
                (what, sources)
            };
            let what = format!("{what}, seed {seed}, round {round}, step {step}");
            let unwanted = walk.work(&mut dice);
            let next = walk.state(&grounds, states.last().unwrap());
            let failures = std::mem::take(&mut walk.app.failures);
            assert!(!unwanted || failures.is_empty(), "{failures:?}, {what}");
            if unwanted {
                same(&next, states.last().unwrap(), &what);
                counts[5] += 1;
                continue;
            }
            check(states.last().unwrap(), &next, &sources, kind == 1, &what);
            counts[kind.min(3)] += 1;
            if next.things != states.last().unwrap().things {
                states.push(next);
            }
            if kind == 1 {
                // From here on several files have the same content.
                break;
            }
        }
        while states.len() > 1 {
            walk.until("something to take back", |app| app.undo.is_some());
            walk.key(VK_Z, CTRL);
            let start = Instant::now();
            assert!(!walk.app.asked.is_empty());
            walk.app.failures.clear();
            while !walk.app.asked.is_empty() {
                assert!(
                    walk.app.now < start + Duration::from_secs(60),
                    "{:?}",
                    walk.app.jobs.iter().map(|job| &job.status).collect::<Vec<_>>()
                );
                walk.frame();
            }
            assert!(walk.app.failures.is_empty(), "{:?}, seed {seed}, round {round}", walk.app.failures);
            let undone = walk.state(&grounds, states.last().unwrap());
            states.pop();
            same(&undone, states.last().unwrap(), &format!("seed {seed}, round {round}"));
            counts[4] += 1;
        }
        for name in names {
            let id = walk.app.tags.named(name).unwrap();
            walk.app.remove_tag(id);
        }
        grounds.iter().for_each(|ground| std::fs::remove_dir_all(ground).unwrap());
    }
    let [named, copied, recycled, moved, undone, unwanted] = counts;
    println!("moved {moved}, copied {copied}, named {named}, recycled {recycled}");
    println!("taken back {undone}, taken back before the end {unwanted}");
}
