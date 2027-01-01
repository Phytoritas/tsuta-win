//! What every screen of Tsuta Win is. The bar, a sheet, a menu and a small message are all a [Panel]. The host owns
//! the window, the loop and the state, and a panel only answers. Lengths are device independent pixels, measured from
//! the upper left corner of its own window.
//!
//! A panel paints rarely and moves often. What moves belongs into layers, which Windows moves by itself. What changes
//! is painted again with [Orders::repaint_area], as small as possible.

use crate::state::{Command, Part, State, What};
use std::any::Any;
use std::ops::Deref;
use std::time::{Duration, Instant};
use tsuta_shell::WindowId;
use tsuta_ui::canvas::Canvas;
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::layers::Stage;
use tsuta_ui::outline::Corner;
use tsuta_ui::text_field::TextField;
use tsuta_ui::theme::Desk;

/// The monitor a panel opens on. Places count from its upper left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    pub screen: Rect,
    /// Without edges that are reserved, for example for the taskbar of Windows.
    pub work: Rect,
    /// Our own bar. Screens unfold from its lower edge, or from the upper one when it stands at the bottom.
    pub bar: Rect,
    pub at_bottom: bool,
    /// What was pressed to open the panel, None for a key.
    pub anchor: Option<Rect>,
    pub monitor: isize,
}

impl Room {
    /// The free area between the bar and the other end of the screen.
    pub fn free(&self) -> Rect {
        let work = self.work;
        if self.at_bottom {
            Rect::new(work.x, work.y, work.w, (self.bar.y - work.y).max(0.0))
        } else {
            let top = self.bar.bottom().max(work.y);
            Rect::new(work.x, top, work.w, (work.bottom() - top).max(0.0))
        }
    }

    /// A small panel of this size beside the bar, centred on what was pressed and inside the screen.
    pub fn beside_bar(&self, width: f32, height: f32, gap: f32) -> Rect {
        let free = self.free();
        let middle = self.anchor.map_or(free.center().x, |anchor| anchor.center().x);
        let x = (middle - width / 2.0).min(free.right() - width - 8.0).max(free.x + 8.0);
        let y = if self.at_bottom { free.bottom() - gap - height } else { free.y + gap };
        Rect::new(x, y, width, height)
    }
}

/// How a panel behaves among other windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Manners {
    /// Takes the keyboard when it opens.
    pub focus: bool,
    /// Closes when the user presses something else or goes to another window.
    pub leaves: bool,
    /// Closes the other screens with this mark when it opens.
    pub alone: bool,
    /// Lies under the bar, which has no ground of its own meanwhile.
    pub under_bar: bool,
    /// The pointer goes through to what is below.
    pub through: bool,
}

impl Manners {
    /// A screen the user works in.
    pub const SCREEN: Manners = Manners { focus: true, leaves: true, alone: true, under_bar: false, through: false };
    /// The same, unfolding from the bar as one piece with it.
    pub const SHEET: Manners = Manners { under_bar: true, ..Manners::SCREEN };
    /// A list of choices.
    pub const MENU: Manners = Manners { alone: false, ..Manners::SCREEN };
    /// Something to look at that leaves the keyboard where it is.
    pub const QUIET: Manners = Manners { focus: false, leaves: false, alone: false, under_bar: false, through: false };
}

/// Where the blurred desktop shines through the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Backdrop {
    /// Nowhere.
    None,
    Whole,
    /// In areas with round corners.
    Rounds(Vec<(Rect, f32)>),
    /// In one shape of any form.
    Shape(Vec<Corner>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Move(Point),
    /// With 1 for a click and 2 for a double click. The panel gets every move until the button is up again.
    Down(Point, Button, u32),
    Up(Point, Button),
    /// It went away, or something else took it.
    Leave,
    /// Notches of the wheel, up is more than 0. A touch pad sends small parts.
    Wheel(Point, f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Enter,
    Escape,
    Tab,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Backspace,
    Delete,
    /// F2 is 2.
    Function(u8),
    /// A shortcut, a letter in the desktop menu, or a number in the pane opened by Win+Z.
    Letter(char),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    Text,
    /// Something can be moved in every direction.
    Move,
    Sideways,
    /// For choosing a part of the screen.
    Cross,
}

/// What a part of a panel is, for programs that read the screen aloud.
#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    Button,
    /// Is on or off.
    Switch(bool),
    /// From 0 to 1.
    Slider(f32),
    Entry(bool),
    Text,
    Field(String),
}

/// A part that can be named. Using it by name presses the middle of its area.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub area: Rect,
    pub name: String,
    pub role: Role,
}

/// What a panel can see.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub state: &'a State,
    /// The colours of the theme.
    pub desk: &'static Desk,
    /// Ask this one for the time, because pictures for tests set it.
    pub now: Instant,
    /// Physical pixels per device independent pixel.
    pub scale: f32,
    /// The whole window, beginning at 0, 0.
    pub area: Rect,
    pub room: Room,
    pub part: Part,
    /// For thumbnails of other windows. 0 when a picture is drawn without a window.
    pub window: WindowId,
}

/// Something slow for another thread.
pub type Job = Box<dyn FnOnce() -> Box<dyn Any + Send> + Send>;

/// What a panel wants to happen. The host carries it out after the panel returned.
#[derive(Default)]
pub struct Orders {
    pub commands: Vec<Command>,
    /// The whole window, or the parts that changed.
    pub paint: Option<Paint>,
    pub wake: Option<Instant>,
    pub close: bool,
    /// Its place is asked for again.
    pub moved: bool,
    pub cursor: Option<Cursor>,
    /// The area that the commands of this moment come from.
    pub anchor: Option<Rect>,
    pub jobs: Vec<Job>,
    pub keyboard: bool,
    /// Paste into the active field through the same route as Ctrl+V.
    pub paste: bool,
}

/// Comes to [Panel::done] when something from another program is dragged over the window, and when it goes again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragOver(pub bool);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    All,
    Only(Areas),
}

/// A few areas apart from each other.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Areas {
    list: [Rect; 4],
    count: usize,
}

impl Areas {
    pub fn all(&self) -> &[Rect] {
        &self.list[..self.count]
    }

    /// Areas that touch become the one around them, and so do the last ones when there are too many.
    fn with(mut self, mut area: Rect) -> Areas {
        while let Some(near) = self.all().iter().position(|known| !known.inset(-1.0, -1.0).overlap(area).is_empty()) {
            area = around(area, self.take(near));
        }
        if self.count == self.list.len() {
            let last = self.take(self.count - 1);
            return self.with(around(area, last));
        }
        self.list[self.count] = area;
        self.count += 1;
        self
    }

    pub(crate) fn and(self, others: Areas) -> Areas {
        others.all().iter().fold(self, |areas, area| areas.with(*area))
    }

    fn take(&mut self, index: usize) -> Rect {
        let taken = self.list[index];
        self.count -= 1;
        self.list[index] = self.list[self.count];
        self.list[self.count] = Rect::default();
        taken
    }
}

impl Orders {
    pub fn send(&mut self, command: Command) {
        self.commands.push(command);
    }

    pub fn repaint(&mut self) {
        self.paint = Some(Paint::All);
    }

    /// Paints a part again. Parts that touch are painted as one, the others each on its own.
    pub fn repaint_area(&mut self, area: Rect) {
        self.paint = Some(match self.paint {
            None => Paint::Only(Areas::default().with(area)),
            Some(Paint::All) => Paint::All,
            Some(Paint::Only(known)) => Paint::Only(known.with(area)),
        });
    }

    /// Panels that these commands open stand beside this area.
    pub fn from(&mut self, area: Rect) {
        self.anchor = Some(area);
    }

    /// Calls [Panel::woke] then, or earlier when it was asked for before.
    pub fn wake_at(&mut self, time: Instant) {
        self.wake = Some(self.wake.map_or(time, |known| known.min(time)));
    }

    pub fn close(&mut self) {
        self.close = true;
    }

    /// The panel wants another size or place now.
    pub fn place_again(&mut self) {
        self.moved = true;
    }

    /// The shape of the pointer, until the next move.
    pub fn cursor(&mut self, cursor: Cursor) {
        self.cursor = Some(cursor);
    }

    /// A quiet panel asks for the keyboard, because the user has turned to it.
    pub fn take_keyboard(&mut self) {
        self.keyboard = true;
    }

    /// Does something slow on another thread. The result comes to [Panel::done], unless the panel is gone by then.
    pub fn work<T: Any + Send>(&mut self, work: impl FnOnce() -> T + Send + 'static) {
        self.jobs.push(Box::new(move || Box::new(work())));
    }
}

pub(crate) fn around(one: Rect, other: Rect) -> Rect {
    let (x, y) = (one.x.min(other.x), one.y.min(other.y));
    Rect::new(x, y, one.right().max(other.right()) - x, one.bottom().max(other.bottom()) - y)
}

/// Everything a panel works with while it answers. It sees the [View] through this as well.
pub struct Cx<'a> {
    pub view: View<'a>,
    pub stage: &'a Stage,
    /// For measuring texts and for painting layers.
    pub canvas: &'a mut Canvas,
    pub orders: &'a mut Orders,
}

impl<'a> Deref for Cx<'a> {
    type Target = View<'a>;

    fn deref(&self) -> &View<'a> {
        &self.view
    }
}

impl Cx<'_> {
    pub fn send(&mut self, command: Command) {
        self.orders.send(command);
    }

    pub fn wake_in(&mut self, time: Duration) {
        self.orders.wake_at(self.view.now + time);
    }
}

/// One screen. Everything but [Panel::place] and [Panel::paint] can be left out.
pub trait Panel {
    /// Where the window lies on the monitor. Asked when it opens, when the monitor changes, and after
    /// [Orders::place_again].
    fn place(&mut self, room: &Room, state: &State, canvas: &mut Canvas) -> Rect;

    fn manners(&self) -> Manners {
        Manners::SCREEN
    }

    /// Asked after every change of size and after [Orders::repaint].
    fn backdrop(&self, _view: &View) -> Backdrop {
        Backdrop::None
    }

    /// Makes the layers. Comes before the first picture, and again after a change of theme, resolution or device,
    /// when all earlier layers are gone. They belong where they rest, movements begin in [Panel::opened].
    fn layers(&mut self, _cx: &mut Cx) {}

    /// The window appears now. Also comes when it is opened again while it was closing, or with another part.
    fn opened(&mut self, _cx: &mut Cx) {}

    /// A panel handing the foreground to another program's menu may stay open.
    fn defer_dismissal(&self) -> bool {
        false
    }

    /// The window should go. Starts the movement for it and tells how long that takes.
    fn closing(&mut self, _cx: &mut Cx) -> Duration {
        Duration::ZERO
    }

    /// Paints the content. Only the given area is needed, and what is painted beside it is cut off. The window is
    /// empty there before.
    fn paint(&mut self, canvas: &mut Canvas, area: Rect, view: &View);

    fn pointer(&mut self, _pointer: Pointer, _mods: Mods, _cx: &mut Cx) {}

    /// Whether the window has something at this place. Elsewhere a press closes panels that leave.
    fn holds(&self, _at: Point) -> bool {
        true
    }

    /// A held Enter or Space is still the first press.
    fn confirming(&self) -> bool {
        false
    }

    /// Gets every key first. Returns whether it used the key. Otherwise the text field takes it, and Escape closes
    /// the panel.
    fn key(&mut self, _key: Key, _mods: Mods, _cx: &mut Cx) -> bool {
        false
    }

    /// A program on the bar can be pressed even while another window has the focus.
    fn shortcut(&mut self, _action: tsuta_shell::WinKey, _cx: &mut Cx) -> bool {
        false
    }

    /// The field that takes letters now. The host does typing, Korean composition, clipboard and moving the caret.
    /// Set its area and stops while painting, see [crate::parts::edit].
    fn field(&mut self) -> Option<&mut TextField> {
        None
    }

    /// A paste reached the field that asked for it.
    fn pasted(&mut self, _text: &str, _cx: &mut Cx) {}

    /// The text or the caret of the field changed.
    fn edited(&mut self, cx: &mut Cx) {
        cx.orders.repaint();
    }

    /// A part of the state changed.
    fn changed(&mut self, _what: What, _cx: &mut Cx) {}

    /// The time asked for with [Orders::wake_at] has come.
    fn woke(&mut self, _cx: &mut Cx) {}

    /// The result of [Orders::work].
    fn done(&mut self, _result: Box<dyn Any + Send>, _cx: &mut Cx) {}

    /// Names for programs that read the screen aloud. Asked only when one of them is there.
    fn names(&self, _view: &View) -> Vec<Named> {
        Vec::new()
    }

    /// Steps of the example capture_win that only this panel knows. Returns false for an unknown one.
    fn demo(&mut self, _step: &str, _cx: &mut Cx) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_that_touch_join() {
        let mut orders = Orders::default();
        orders.repaint_area(Rect::new(10.0, 10.0, 5.0, 5.0));
        orders.repaint_area(Rect::new(30.0, 0.0, 10.0, 8.0));
        let Some(Paint::Only(areas)) = orders.paint else { panic!("parts") };
        assert_eq!(areas.all(), [Rect::new(10.0, 10.0, 5.0, 5.0), Rect::new(30.0, 0.0, 10.0, 8.0)]);
        orders.repaint_area(Rect::new(14.0, 7.0, 17.0, 4.0));
        let Some(Paint::Only(areas)) = orders.paint else { panic!("parts") };
        assert_eq!(areas.all(), [Rect::new(10.0, 0.0, 30.0, 15.0)]);
        let many = (0..6).fold(Areas::default(), |areas, step| areas.with(Rect::new(step as f32 * 20.0, 0.0, 5.0, 5.0)));
        assert_eq!((many.all().len(), many.all()[3]), (4, Rect::new(60.0, 0.0, 45.0, 5.0)));
        orders.repaint();
        orders.repaint_area(Rect::new(0.0, 0.0, 1.0, 1.0));
        assert_eq!(orders.paint, Some(Paint::All));
        let now = Instant::now();
        orders.wake_at(now + Duration::from_secs(2));
        orders.wake_at(now + Duration::from_secs(5));
        assert_eq!(orders.wake, Some(now + Duration::from_secs(2)));
    }

    #[test]
    fn small_panels_stay_on_the_screen() {
        let bar = Rect::new(0.0, 0.0, 1600.0, 44.0);
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let mut room = Room { screen, work: Rect::new(0.0, 0.0, 1600.0, 852.0), bar, ..Room::default() };
        room.anchor = Some(Rect::new(1570.0, 8.0, 20.0, 28.0));
        assert_eq!(room.beside_bar(200.0, 100.0, 6.0), Rect::new(1392.0, 50.0, 200.0, 100.0));
        (room.bar.y, room.at_bottom, room.anchor) = (808.0, true, None);
        assert_eq!(room.free(), Rect::new(0.0, 0.0, 1600.0, 808.0));
        assert_eq!(room.beside_bar(200.0, 100.0, 6.0), Rect::new(700.0, 702.0, 200.0, 100.0));
    }
}
