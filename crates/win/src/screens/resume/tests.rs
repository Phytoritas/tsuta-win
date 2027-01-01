//! The whole screen without a window, driven like a user would and with the demo behind it. No desk of this PC is touched.

use super::{Place, Resume, Spot, phrases as say};
use crate::demo::{self, Demo};
use crate::engine::{Engine, Reply};
use crate::panel::*;
use crate::parts;
use crate::program::{Frames, Program, Site};
use crate::screens::Screen;
use crate::shown::Shown;
use crate::state::{Command, DayView, Part, State, Used, What, Work};
use crate::words;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, MutexGuard};
use std::time::Duration;
use trellis_words::Language;
use tsuta_shell::{Rect as Pixels, WindowId};
use tsuta_ui::canvas::Canvas;
use tsuta_ui::desk::BAR_HEIGHT;
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::graphics::Device;
use tsuta_ui::layers::{self, Stage};
use tsuta_ui::theme::Desk;
use windows::core::Result;

/// The demo, and what it was asked for.
struct Watched(Demo, Rc<RefCell<Vec<Command>>>);

impl Engine for Watched {
    fn carry_out(&mut self, state: &mut State, command: Command) -> Reply {
        self.1.borrow_mut().push(command.clone());
        self.0.carry_out(state, command)
    }

    fn take(&mut self, state: &mut State) -> Reply {
        self.0.take(state)
    }

    fn minute(&mut self, state: &mut State) -> Reply {
        self.0.minute(state)
    }
}

/// Paints into a picture that nobody sees.
#[derive(Default)]
struct Paper(Vec<(u64, Job)>);

impl Frames for Paper {
    type Frame = Rect;

    fn make(&mut self, device: &Device, _: Manners, at: Pixels) -> Result<(Rect, Stage)> {
        Ok((Rect::new(0.0, 0.0, at.width() as f32, at.height() as f32), Stage::without_window(device, 1.0)))
    }

    fn window(&self, _: &Rect) -> WindowId {
        WindowId::default()
    }

    fn place(&mut self, frame: &mut Rect, _: &Device, at: Pixels) -> Result<()> {
        *frame = Rect::new(0.0, 0.0, at.width() as f32, at.height() as f32);
        Ok(())
    }

    fn shape(&mut self, _: &mut Rect, _: &Canvas, _: &Desk, _: &Backdrop) -> Result<()> {
        Ok(())
    }

    fn is_ready(&self, _: &Rect) -> bool {
        true
    }

    fn draw(
        &mut self,
        frame: &mut Rect,
        canvas: &mut Canvas,
        scale: f32,
        _: Paint,
        paint: &mut dyn FnMut(&mut Canvas, Rect),
    ) -> Result<()> {
        canvas.picture_of((frame.w as u32, frame.h as u32), scale, |canvas| paint(canvas, *frame)).map(drop)
    }

    fn show(&mut self, _: &mut Rect, _: Manners, _: Option<&Rect>) {}

    fn hide(&mut self, _: &mut Rect) {}

    fn focus(&mut self, _: &Rect) {}

    fn work(&mut self, pane: u64, job: Job) {
        self.0.push((pane, job));
    }

    fn paste(&mut self, _: u64) {}
}

struct Walk {
    program: Program<Paper>,
    asked: Rc<RefCell<Vec<Command>>>,
    _turn: MutexGuard<'static, ()>,
}

const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false };
const PLAIN: Mods = Mods { ctrl: false, shift: false, alt: false };

impl Walk {
    fn new(part: Part, language: Language, size: (f32, f32), change: impl FnOnce(&mut State)) -> Walk {
        let turn = words::speak(language);
        let mut state = demo::state_of(Some(Screen::Resume), part, false);
        change(&mut state);
        let asked = Rc::new(RefCell::new(Vec::new()));
        let engine = Box::new(Watched(Demo::new(None), asked.clone()));
        let mut program = Program::new(state, engine, Device::quick().unwrap(), Paper::default()).unwrap();
        let whole = Rect::new(0.0, 0.0, size.0, size.1);
        let bar = Rect::new(0.0, 0.0, size.0, BAR_HEIGHT);
        let room = Room { screen: whole, work: whole, bar, at_bottom: false, anchor: None, monitor: 1 };
        program.set_sites(vec![Site { room, scale: 1.0, corner: (0, 0), slim: false, covered: false }]);
        program.command(Command::Open(Screen::Resume, part));
        let mut walk = Walk { program, asked, _turn: turn };
        walk.wait(400);
        walk.asked.borrow_mut().clear();
        walk
    }

    fn usual(part: Part) -> Walk {
        Walk::new(part, Language::Korean, (1600.0, 900.0), |_| {})
    }

    /// Does what other threads would do.
    fn settle(&mut self) {
        self.program.settle();
        while let Some((pane, job)) = self.program.frames.0.pop() {
            self.program.done(pane, job());
            self.program.settle();
        }
        self.program.paint();
    }

    fn wait(&mut self, milliseconds: u64) {
        self.settle();
        let end = layers::now() + Duration::from_millis(milliseconds);
        while let Some(next) = self.program.next_wake().filter(|next| *next <= end) {
            layers::pass(next.saturating_duration_since(layers::now()));
            self.program.wake();
            self.settle();
        }
        layers::pass(end.saturating_duration_since(layers::now()));
    }

    fn shown(&mut self) -> (u64, &mut Shown) {
        let is_ours = |pane: &&mut crate::program::Pane<Rect>| pane.shown.screen == Some(Screen::Resume);
        let pane = self.program.panes.iter_mut().find(is_ours).expect("the screen is open");
        (pane.number, &mut pane.shown)
    }

    fn names(&self) -> Vec<Named> {
        let shown = &self.program.screen(Screen::Resume).expect("the screen is open").shown;
        shown.panel.names(&shown.view(&self.program.state))
    }

    /// The first part whose name begins like this.
    fn named(&self, name: &str) -> Named {
        let names = self.names();
        let found = names.iter().find(|named| named.name.starts_with(name));
        found.unwrap_or_else(|| panic!("no {name} in {names:?}")).clone()
    }

    fn has(&self, name: &str) -> bool {
        self.names().iter().any(|named| named.name.starts_with(name))
    }

    fn pointer(&mut self, pointer: Pointer) {
        let number = self.shown().0;
        self.program.pointer(number, pointer, PLAIN);
        self.settle();
    }

    fn click(&mut self, at: Point) {
        self.pointer(Pointer::Move(at));
        self.pointer(Pointer::Down(at, Button::Left, 1));
        self.pointer(Pointer::Up(at, Button::Left));
    }

    fn press(&mut self, name: &str) {
        self.click(self.named(name).area.center());
    }

    fn key(&mut self, key: Key, mods: Mods) {
        let number = self.shown().0;
        self.program.key(number, key, mods);
        self.settle();
    }

    fn write(&mut self, write: impl FnOnce(&mut Shown, &State, &mut Canvas) -> bool) {
        let number = self.shown().0;
        assert!(self.program.write(number, write), "somebody takes letters");
        self.settle();
    }

    fn letters(&mut self, letters: &str) {
        self.write(|shown, state, canvas| shown.letters(state, canvas, letters));
    }

    /// Whether exactly this was asked for since the last time.
    fn has_asked(&self, wanted: &[Command]) {
        assert_eq!(format!("{:?}", self.asked()), format!("{wanted:?}"));
    }

    /// What the engine was asked for, without what only fetches pictures.
    fn asked(&self) -> Vec<Command> {
        let asked = std::mem::take(&mut *self.asked.borrow_mut());
        asked.into_iter().filter(|command| !matches!(command, Command::Thumbnails(_))).collect()
    }

    fn change_day(&mut self, view: DayView) {
        self.program.state.day.view = Arc::new(view);
        self.program.take_over(Reply { changed: vec![What::Day], commands: Vec::new() });
        self.settle();
    }

    fn handle(&self) -> f32 {
        let names = self.names();
        let slider = names.iter().find_map(|named| match named.role {
            Role::Slider(part) => Some(part),
            _ => None,
        });
        slider.expect("the handle")
    }

    /// Presses the bar at the part with this name, or where nothing is.
    fn press_bar(&mut self, name: Option<&str>) {
        let bar = self.program.panes.iter().find(|pane| pane.is_bar()).expect("a bar");
        let names = bar.shown.panel.names(&bar.shown.view(&self.program.state));
        let at = match name {
            Some(name) => names.iter().find(|named| named.name.contains(name)).expect("the part").area.center(),
            None => (0..)
                .map(|x| Point { x: x as f32, y: BAR_HEIGHT / 2.0 })
                .find(|at| names.iter().all(|named| !named.area.inset(-2.0, 0.0).contains(*at)))
                .unwrap(),
        };
        let number = bar.number;
        for pointer in [Pointer::Move(at), Pointer::Down(at, Button::Left, 1), Pointer::Up(at, Button::Left)] {
            self.program.pointer(number, pointer, PLAIN);
            self.settle();
        }
        self.wait(400);
    }

    fn open(&self) -> Vec<(Screen, Part)> {
        let open = self.program.panes.iter().filter(|pane| pane.is_open() && pane.manners().leaves);
        open.filter_map(|pane| Some((pane.shown.screen?, pane.shown.part))).collect()
    }
}

#[test]
fn a_press_anywhere_on_the_bar_closes_the_open_screen() {
    let mut walk = Walk::usual(Part::Desks);
    walk.press_bar(None);
    assert!(walk.open().is_empty());
    // The button of a screen closes it, that of another part of it only turns to this part.
    walk.press_bar(Some(words::calendar()));
    assert_eq!(walk.open(), [(Screen::Sheet, Part::Calendar)]);
    walk.press_bar(Some(words::notes()));
    assert_eq!(walk.open(), [(Screen::Sheet, Part::Notes)]);
    walk.press_bar(Some(words::notes()));
    assert!(walk.open().is_empty());
    walk.press_bar(Some("출력 장치"));
    assert_eq!(walk.open(), [(Screen::Menu, Part::Usual)]);
    let menu = walk.program.screen(Screen::Menu).unwrap().number;
    walk.program.key(menu, Key::Down, PLAIN);
    walk.program.key(menu, Key::Enter, PLAIN);
    walk.wait(400);
    assert!(walk.asked().iter().any(|command| matches!(command, Command::Output(id) if id == "speakers")));
    assert!(walk.open().is_empty());
    walk.press_bar(Some("출력 장치"));
    let menu = walk.program.screen(Screen::Menu).unwrap().number;
    walk.program.key(menu, Key::Up, PLAIN);
    walk.program.key(menu, Key::Enter, PLAIN);
    walk.wait(400);
    assert_eq!(walk.open(), [(Screen::Sound, Part::Usual)]);
    // The three rings share the same screen and choose a different order.
    walk.press_bar(Some("RAM"));
    assert_eq!(walk.open(), [(Screen::Load, Part::Memory)]);
    walk.press_bar(Some("GPU"));
    assert_eq!(walk.open(), [(Screen::Load, Part::Graphics)]);
    walk.press_bar(Some("GPU"));
    assert!(walk.open().is_empty());
    // The keys of a calendar are fetched from the browser, so the way there leaves the screen open.
    let calendars = |walk: &Walk| walk.program.screen(Screen::Calendars).is_some_and(|pane| pane.is_open());
    walk.program.command(Command::Open(Screen::Calendars, Part::Usual));
    walk.wait(400);
    walk.press_bar(Some("Edge"));
    assert!(calendars(&walk));
    walk.press_bar(None);
    assert!(!calendars(&walk));
}

fn work(lane: usize, from: f32, to: f32, name: &str) -> Work {
    let used = Used { name: format!("{name}.txt"), path: None, app: "notepad.exe".to_owned(), minutes: 5 };
    let (app, label, sentence) = (used.app.clone(), name.to_owned(), format!("{name}를 쓰던 때"));
    Work { lane, from, to, app, label, sentence, used: vec![used] }
}

#[test]
fn a_preview_follows_the_same_app_between_the_left_and_right_bars() {
    let mut walk = Walk::new(Part::Desks, Language::Korean, (1920., 1080.), |state| {
        demo::run(state, &["edge"]);
        let app = state.apps.iter_mut().find(|app| app.key == "edge").unwrap();
        app.windows[0].monitor = 2;
        app.windows[1].monitor = 3;
    });
    walk.program.close(Screen::Resume);
    let first = walk.program.sites[0];
    let left = Site { room: Room { monitor: 2, ..first.room }, corner: (-1920, 0), slim: true, ..first };
    let right = Site { room: Room { monitor: 3, ..first.room }, corner: (1920, 0), scale: 1.25, slim: true, ..first };
    walk.program.set_sites(vec![first, left, right]);
    walk.wait(400);
    for site in [left, right] {
        let monitor = site.room.monitor;
        let bar = walk.program.panes.iter().find(|p| p.is_bar() && p.shown.room.monitor == monitor).unwrap().number;
        let icon = site.room.bar.center();
        walk.program.pointer(bar, Pointer::Move(icon), PLAIN);
        walk.wait(400);
        let preview = &walk.program.screen(Screen::Preview).filter(|pane| pane.is_open()).unwrap().shown;
        assert_eq!(preview.room.monitor, monitor);
        assert_eq!(preview.scale, site.scale);
        let strip = parts::inner(preview.area);
        assert!((strip.center().x - icon.x).abs() <= 1. / site.scale);
        assert!(strip.y >= site.room.bar.bottom() && strip.y <= site.room.bar.bottom() + 12.);
        walk.program.pointer(bar, Pointer::Leave, PLAIN);
    }
    walk.wait(400);
    assert!(!walk.program.state.is_open(Screen::Preview));
}

#[test]
fn a_screen_comes_over_to_another_monitor_with_what_was_written() {
    let mut walk = Walk::usual(Part::Desks);
    let first = walk.program.sites[0];
    let second = Site { room: Room { monitor: 2, ..first.room }, ..first };
    walk.program.set_sites(vec![first, second]);
    walk.program.command(Command::Open(Screen::Sheet, Part::Notes));
    walk.wait(400);
    let sheet = |walk: &Walk| {
        let pane = walk.program.screen(Screen::Sheet).filter(|pane| pane.is_open())?;
        Some((pane.number, pane.shown.room.monitor))
    };
    let (number, monitor) = sheet(&walk).unwrap();
    assert_eq!(monitor, 1);
    let edit = {
        let shown = &walk.program.screen(Screen::Sheet).unwrap().shown;
        let names = shown.panel.names(&shown.view(&walk.program.state));
        names.iter().find(|named| named.name == "고치기").unwrap().area.center()
    };
    walk.program.pointer(number, Pointer::Down(edit, Button::Left, 1), PLAIN);
    walk.program.pointer(number, Pointer::Up(edit, Button::Left), PLAIN);
    assert!(walk.program.write(number, |shown, state, canvas| shown.letters(state, canvas, "덩굴")));
    walk.asked.borrow_mut().clear();

    walk.program.home = 1;
    walk.program.command(crate::bar::start());
    walk.settle();
    assert_eq!(sheet(&walk).unwrap().1, 2);
    let kept = |command: &Command| matches!(command, Command::ChangeTask { text, .. } if text.contains("덩굴"));
    assert_eq!(walk.asked().iter().filter(|command| kept(command)).count(), 1);
    walk.program.command(crate::bar::start());
    assert!(sheet(&walk).is_none());
}

#[test]
fn only_ticked_windows_are_laid_out() {
    let mut walk = Walk::usual(Part::Desks);
    let desk = walk.program.state.desks[0].clone();
    let ticks: Vec<Named> = walk.names().into_iter().filter(|named| matches!(named.role, Role::Switch(_))).collect();
    assert_eq!(ticks.len(), desk.windows.len());
    // The list has the largest window first, the engine counts in the order of the desk.
    let photo = desk.windows.iter().position(|window| window.title.contains("화방")).expect("the photo");
    walk.press("익어 가는 화방.jpg");
    assert_eq!(walk.named("익어 가는 화방.jpg").role, Role::Switch(false));
    walk.press(&say::lay_out_some(desk.windows.len() - 1, desk.windows.len()));
    let asked = walk.asked();
    let Some(Command::LayOut(id, chosen)) = asked.first() else { panic!("{asked:?}") };
    assert_eq!(*id, desk.id);
    assert_eq!(*chosen, (0..desk.windows.len()).filter(|window| *window != photo).collect::<Vec<_>>());
    // The screen goes by itself while the desk comes.
    walk.wait(1500);
    assert!(!walk.program.is_busy());
}

#[test]
fn nothing_is_laid_out_without_a_tick() {
    let mut walk = Walk::usual(Part::Desks);
    let count = walk.program.state.desks[0].windows.len();
    walk.key(Key::Down, PLAIN);
    for _ in 0..count {
        walk.key(Key::Space, PLAIN);
        walk.key(Key::Down, PLAIN);
    }
    assert!(!walk.names().iter().any(|named| named.role == Role::Switch(true)));
    walk.press(&say::lay_out_some(0, count));
    assert!(walk.asked().is_empty());
    assert!(walk.program.is_busy());
}

#[test]
fn a_note_is_written_with_the_keyboard_and_kept() {
    let mut walk = Walk::usual(Part::Desks);
    let desk = walk.program.state.desks[0].clone();
    walk.key(Key::Letter('E'), CTRL);
    walk.key(Key::Enter, PLAIN);
    walk.write(|shown, state, canvas| shown.compose(state, canvas, "사"));
    walk.write(|shown, state, canvas| shown.compose(state, canvas, "산"));
    walk.write(|shown, state, canvas| shown.commit(state, canvas, "사진"));
    assert!(walk.asked().is_empty(), "nothing is kept while it is written");
    walk.key(Key::Enter, CTRL);
    let kept = format!("{}\n사진", desk.note);
    walk.has_asked(&[Command::SaveDesk(tsuta_shell::workspace::desks::Desk { note: kept.clone(), ..desk })]);
    assert_eq!(walk.program.state.desks[0].note, kept);
    // Escape takes back only what was written last.
    walk.key(Key::Letter('E'), CTRL);
    walk.letters("다른 말");
    walk.key(Key::Escape, PLAIN);
    assert!(walk.asked().is_empty() && walk.program.is_busy());
    // The other part does not lose what was being written.
    walk.key(Key::Function(2), PLAIN);
    walk.letters("새 이름");
    walk.key(Key::Tab, CTRL);
    assert!(walk.asked().iter().any(|command| matches!(command, Command::SaveDesk(desk) if desk.name == "새 이름")));
}

#[test]
fn a_removed_desk_can_come_back() {
    let mut walk = Walk::usual(Part::Desks);
    let (first, second) = (walk.program.state.desks[0].clone(), walk.program.state.desks[1].clone());
    walk.key(Key::Delete, PLAIN);
    assert!(walk.has(&format!("{}, {}", second.name, say::name())));
    walk.wait(3000);
    walk.press(say::undo());
    assert!(walk.has(&format!("{}, {}", first.name, say::name())));
    walk.wait(9000);
    assert!(walk.asked().is_empty());
    walk.key(Key::Delete, PLAIN);
    walk.key(Key::Letter('Z'), CTRL);
    walk.key(Key::Delete, PLAIN);
    walk.wait(9000);
    walk.has_asked(&[Command::RemoveDesk(first.id)]);
    assert!(!walk.has(say::undo()));
}

#[test]
fn the_present_desk_gets_a_name_and_a_note() {
    let mut walk = Walk::usual(Part::Desks);
    walk.press(say::put_away());
    walk.letters("겨울 온실");
    walk.key(Key::Enter, PLAIN);
    walk.letters("센서 바꾸기");
    walk.key(Key::Enter, CTRL);
    let (name, note) = ("겨울 온실".to_owned(), "센서 바꾸기".to_owned());
    walk.has_asked(&[Command::PutAway { name, note }]);
    assert!(walk.has(&format!("겨울 온실, {}", say::name())), "the new desk is chosen");
    // Escape leaves the new desk alone, and only the next one closes the screen.
    walk.key(Key::Letter('N'), CTRL);
    walk.key(Key::Escape, PLAIN);
    assert!(walk.program.is_busy() && walk.asked().is_empty());
    walk.key(Key::Escape, PLAIN);
    walk.wait(400);
    assert!(!walk.program.is_busy());
}

#[test]
fn saving_the_first_desk_paints_its_tile_without_waiting_for_another_job() {
    use super::layout::{BIG, TILE, TILES};
    let mut walk = Walk::new(Part::Desks, Language::English, (1600.0, 900.0), |state| state.desks.clear());
    walk.press(say::put_away());
    walk.wait(400);
    let number = walk.shown().0;
    walk.program.key(number, Key::Enter, CTRL);
    walk.program.settle();
    assert_eq!(walk.program.state.desks.len(), 1);
    // Do not run the queued worker that reads the saved positions.
    assert!(!walk.program.frames.0.is_empty());
    let program = &mut walk.program;
    let shown = &program.panes.iter().find(|pane| pane.number == number).unwrap().shown;
    let area = shown.inside();
    let grid = super::Grid::of(&shown.view(&program.state));
    let tile = grid.area(Rect::new(BIG.x, TILES, TILE.0, TILE.1)).inset(12.0, 12.0);
    let image = program
        .canvas
        .picture_of((area.w as u32, area.h as u32), 1.0, |canvas| {
            shown.stage.paint(canvas, area, layers::now(), |_| {}, |_| {});
        })
        .unwrap();
    // An empty plate is a uniform fill inside its outline.
    let (pixels, _) = image.pixels.as_chunks::<4>();
    let mut inside = pixels.iter().enumerate().filter_map(|(i, pixel)| {
        let (x, y) = (i % image.width as usize, i / image.width as usize);
        tile.contains(Point { x: x as f32, y: y as f32 }).then_some(pixel)
    });
    let first = inside.next().unwrap();
    assert!(inside.any(|pixel| pixel != first));
}

#[test]
fn without_desks_the_screen_offers_the_first_one() {
    let mut walk = Walk::new(Part::Desks, Language::Korean, (1600.0, 900.0), |state| state.desks.clear());
    walk.key(Key::Enter, PLAIN);
    walk.key(Key::Delete, PLAIN);
    walk.key(Key::Down, PLAIN);
    walk.key(Key::Right, PLAIN);
    assert!(walk.asked().is_empty());
    walk.press(say::put_away());
    walk.press(say::keep());
    assert!(matches!(&walk.asked()[..], [Command::PutAway { name, .. }] if !name.is_empty()));
}

#[test]
fn both_parts_are_one_key_away() {
    let mut walk = Walk::usual(Part::Desks);
    walk.key(Key::Tab, CTRL);
    assert!(walk.has(say::handle()));
    walk.press(say::desks());
    assert!(!walk.has(say::handle()));
    assert_eq!(walk.named(say::desks()).role, Role::Entry(true));
    walk.press(say::today());
    assert!(walk.has(say::handle()));
    assert_eq!(walk.named(say::today()).role, Role::Entry(true));
    // The open part stays as it is when it is pressed again.
    walk.asked();
    walk.press(say::today());
    assert!(walk.asked().is_empty() && walk.has(say::handle()));
}

#[test]
fn the_handle_goes_through_the_day() {
    let mut walk = Walk::usual(Part::Day);
    assert_eq!(walk.handle(), 1.0, "it begins where somebody left off");
    walk.key(Key::Left, PLAIN);
    let five = walk.handle();
    walk.key(Key::Left, Mods { shift: true, ..PLAIN });
    let six = walk.handle();
    assert!(five < 1.0 && ((1.0 - six) / (1.0 - five) - 1.2).abs() < 0.01, "{five} {six}");
    walk.key(Key::Home, PLAIN);
    assert_eq!(walk.handle(), 0.0);
    // From one piece of work to the next.
    for index in 1..walk.program.state.day.view.works.len() {
        walk.key(Key::Right, CTRL);
        assert_eq!(walk.named(&walk.program.state.day.view.works[index].sentence).role, Role::Entry(true), "{index}");
    }
    let grip = walk.named(say::handle()).area.center();
    let first = walk.program.state.day.view.works[0].clone();
    let goal = walk.named(&first.sentence).area.center();
    walk.pointer(Pointer::Move(grip));
    walk.pointer(Pointer::Down(grip, Button::Left, 1));
    // The pointer may leave the lanes while it holds the handle.
    walk.pointer(Pointer::Move(Point { x: goal.x, y: goal.y + 400.0 }));
    walk.pointer(Pointer::Up(Point { x: goal.x, y: goal.y + 400.0 }, Button::Left));
    assert_eq!(walk.named(&first.sentence).role, Role::Entry(true));
    let before = walk.handle();
    walk.pointer(Pointer::Wheel(goal, -1.0));
    assert!(walk.handle() > before);
}

#[test]
fn a_day_is_forgotten_only_after_a_question() {
    let mut walk = Walk::usual(Part::Day);
    let date = walk.program.state.day.date.expect("a day");
    walk.key(Key::Delete, PLAIN);
    assert!(walk.has(say::forget_yes()));
    // The careful answer has the outline.
    walk.key(Key::Enter, PLAIN);
    assert!(!walk.has(say::forget_yes()));
    walk.key(Key::Delete, PLAIN);
    walk.key(Key::Escape, PLAIN);
    assert!(!walk.has(say::forget_yes()) && walk.program.is_busy());
    assert!(walk.asked().is_empty());
    walk.key(Key::Delete, PLAIN);
    walk.press(say::forget_yes());
    walk.has_asked(&[Command::ForgetDay(date)]);
}

#[test]
fn other_days_are_shown_and_left() {
    let mut walk = Walk::usual(Part::Day);
    let days = walk.program.state.day.days.clone();
    let before = *days.iter().rev().nth(1).expect("another day");
    walk.key(Key::PageUp, PLAIN);
    walk.has_asked(&[Command::ShowDay(before)]);
    walk.key(Key::PageDown, PLAIN);
    walk.has_asked(&[Command::ShowDay(walk.program.state.now.date)]);
    walk.key(Key::PageDown, PLAIN);
    assert!(walk.asked().is_empty());
}

#[test]
fn nothing_is_recorded_before_the_user_wants_it() {
    let off = |state: &mut State| {
        state.day.recording = false;
        state.day.days.clear();
        state.day.view = Arc::default();
    };
    let mut walk = Walk::new(Part::Day, Language::Korean, (1600.0, 900.0), off);
    for key in [Key::Left, Key::Home, Key::Delete, Key::Enter, Key::PageUp, Key::PageDown] {
        walk.key(key, PLAIN);
    }
    walk.press(say::off_keeps());
    assert!(walk.asked().is_empty());
    walk.key(Key::Escape, PLAIN);
    walk.wait(400);
    let recorded = |command: &Command| matches!(command, Command::Record(_));
    walk.program.command(Command::Open(Screen::Resume, Part::Day));
    walk.wait(400);
    assert!(!walk.asked().iter().any(recorded));
    walk.press(say::turn_on());
    walk.has_asked(&[Command::Record(true)]);
    assert!(walk.program.state.day.recording && !walk.has(say::turn_on()));
    walk.press(say::record());
    walk.has_asked(&[Command::Record(false)]);
}

#[test]
fn what_was_used_opens_again() {
    let mut walk = Walk::usual(Part::Day);
    let last = walk.program.state.day.view.works.last().expect("work").clone();
    let used = last.used.iter().find(|used| used.minutes > 0 && used.path.is_some()).expect("a file");
    let name = format!("{}, {}", used.name, words::length(used.minutes));
    walk.press(&name);
    let asked = walk.asked();
    assert!(matches!(&asked[..], [Command::OpenFile(path)] if Some(path) == used.path.as_ref()), "{asked:?}");
    walk.wait(400);
    assert!(!walk.program.is_busy());
}

#[test]
fn crowded_and_tiny_days_stay_in_their_place() {
    let mut walk = Walk::usual(Part::Day);
    let lanes: Vec<String> = (0..5).map(|lane| format!("{lane} 아주 긴 이름을 가진 온실 관찰 기록 폴더")).collect();
    let piece = |index: usize| {
        let from = 6.0 + index as f32 * 0.12;
        work(index * 3 % 5, from, from + if index.is_multiple_of(4) { 0.004 } else { 0.1 }, "아주 긴 이름을 가진 온실 관찰 기록")
    };
    walk.change_day(DayView { lanes, works: (0..140).map(piece).collect() });
    let pane = parts::inner(walk.shown().1.inside());
    for named in walk.names() {
        assert!(named.area.w >= 1.0 && named.area.x >= pane.x && named.area.right() <= pane.right(), "{named:?}");
    }
    let one = DayView { lanes: vec!["a".to_owned()], works: vec![work(0, 23.99, 24.0, "a")] };
    walk.change_day(one);
    walk.key(Key::Left, PLAIN);
    walk.key(Key::End, PLAIN);
    walk.change_day(DayView::default());
    walk.key(Key::Left, PLAIN);
    walk.key(Key::Enter, PLAIN);
    assert!(walk.asked().is_empty());
}

/// Every state in both languages and three sizes. Names are for programs that read aloud, and the keyboard reaches
/// what they name.
#[test]
fn everything_has_a_name_a_place_and_a_key() {
    for language in [Language::Korean, Language::English] {
        for size in [(1024.0, 600.0), (1280.0, 720.0), (1600.0, 900.0), (3440.0, 1440.0)] {
            for part in [Part::Desks, Part::Day] {
                let mut walk = Walk::new(part, language, size, |_| {});
                let steps: &[(Key, Mods)] = match part {
                    Part::Desks => &[(Key::Letter('E'), CTRL), (Key::Escape, PLAIN), (Key::Letter('N'), CTRL)],
                    _ => &[(Key::Home, PLAIN), (Key::Delete, PLAIN)],
                };
                check(&mut walk);
                for (key, mods) in steps {
                    walk.key(*key, *mods);
                    check(&mut walk);
                }
            }
        }
    }
}

/// The pane is as large as it wants to be, and smaller only where the screen is.
#[test]
fn the_pane_floats_in_the_middle_of_the_free_screen() {
    for (size, wanted) in
        [((1600.0, 900.0), (1120.0, 620.0)), ((1280.0, 720.0), (1120.0, 620.0)), ((1024.0, 600.0), (971.9, 538.0))]
    {
        let mut walk = Walk::new(Part::Desks, Language::Korean, size, |_| {});
        let shown = walk.shown().1;
        let (free, pane) = (shown.room.free(), parts::inner(shown.area));
        assert!((pane.w - wanted.0).abs() < 1.1 && (pane.h - wanted.1).abs() < 1.1, "{pane:?}");
        let (one, other) = (free.center(), pane.center());
        assert!((one.x - other.x).abs() < 1.1 && (one.y - other.y).abs() < 1.1, "{pane:?} in {free:?}");
        // Around the pane there is only its shadow.
        let inside = parts::inner(shown.inside());
        assert!(!shown.panel.holds(Point { x: inside.x - 4.0, y: inside.center().y }));
        assert!(shown.panel.holds(inside.center()));
    }
}

#[test]
fn the_buttons_rename_and_remove_the_chosen_desk() {
    let mut walk = Walk::usual(Part::Desks);
    let desk = walk.program.state.desks[0].clone();
    walk.press(say::rename());
    walk.letters("봄 온실");
    walk.key(Key::Enter, PLAIN);
    walk.has_asked(&[Command::SaveDesk(tsuta_shell::workspace::desks::Desk { name: "봄 온실".to_owned(), ..desk.clone() })]);
    walk.press(say::delete());
    assert!(walk.has(say::undo()) && walk.asked().is_empty());
    walk.wait(9000);
    walk.has_asked(&[Command::RemoveDesk(desk.id)]);
}

fn check(walk: &mut Walk) {
    let inside = parts::inner(walk.shown().1.inside());
    let names = walk.names();
    assert!(names.len() > 4);
    for named in &names {
        let area = named.area;
        let fits = area.x >= inside.x && area.y >= inside.y && area.right() <= inside.right() && area.bottom() <= inside.bottom();
        assert!(fits && !named.name.trim().is_empty(), "{named:?} in {inside:?}");
    }
}

#[test]
fn tab_reaches_everything_and_comes_back() {
    let _turn = words::speak(Language::Korean);
    for part in [Part::Desks, Part::Day] {
        let state = demo::state_of(Some(Screen::Resume), part, false);
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let stage = Stage::without_window(&canvas.device, 1.0);
        let (area, mut orders) = (parts::around(Rect::new(0.0, 0.0, 1120.0, 620.0)).moved(48.0, 24.0), Orders::default());
        let (room, now, window) = (Room::default(), layers::now(), WindowId::default());
        let view = View { state: &state, desk: state.desk(), now, scale: 1.0, area, room, part, window };
        canvas.begin(1.0);
        let mut cx = Cx { view, stage: &stage, canvas: &mut canvas, orders: &mut orders };
        let mut panel = Resume::default();
        panel.layers(&mut cx);
        panel.opened(&mut cx);
        panel.arrange(cx.canvas, &view);
        let mut seen = Vec::new();
        loop {
            assert!(panel.key(Key::Tab, PLAIN, &mut cx));
            let focus = panel.common.focus.expect("something has the outline");
            if seen.contains(&focus) {
                break;
            }
            seen.push(focus);
        }
        assert_eq!(panel.common.focus, seen.first().copied(), "{part:?} {seen:?}");
        let work = seen.len();
        let missing = |place: &&Place| !place.name.is_empty() && place.role != Role::Text && !seen.contains(&place.spot);
        // Desks are removed with Delete, and photos are reached at the piece of work that is chosen.
        let is_known = |place: &&Place| matches!(place.spot, Spot::Remove(_) | Spot::Leaf(..));
        let lost: Vec<&Place> = panel.common.places.iter().filter(missing).filter(|place| !is_known(place)).collect();
        assert!(lost.is_empty() && work > 6, "{lost:?}");
        let (now, back) = (panel.common.focus, Mods { shift: true, ..PLAIN });
        panel.key(Key::Tab, back, &mut cx);
        assert_eq!(panel.common.focus, seen.last().copied());
        panel.key(Key::Tab, PLAIN, &mut cx);
        assert_eq!(panel.common.focus, now);
    }
}
