//! A tool draws only visible rows. Hit targets live for one frame and use stable,
//! tool-chosen IDs, independent of the order in which they were painted.
use std::path::PathBuf;
use std::time::Duration;
use trellis_words::Language;
pub use tsuta_ui::canvas::{Align, Canvas, Style, Weight};
pub use tsuta_ui::geometry::{Color, Point, Rect};
pub use tsuta_ui::theme::Theme;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub fn tr<'a>(ko: &'a str, en: &'a str) -> &'a str {
    if Language::current() == Language::Korean { ko } else { en }
}

pub trait Tool {
    fn title(&self) -> String;
    fn draw(&mut self, ui: &mut Ui<'_>);
    fn event(&mut self, _cx: &mut Context, _event: Event) {}
    /// Preferred client size in DIPs.
    fn size(&self) -> (i32, i32) { (920, 620) }
    fn interval(&self) -> Option<Duration> { None }
    fn can_close(&mut self, _cx: &mut Context) -> bool { true }
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Event {
    Start,
    Tick,
    Click(u64),
    Double(u64),
    Right(u64),
    Drag(u64),
    Release(u64),
    Input(u64, String),
    Submit(u64),
    /// Virtual key. Text input including IME commits arrives separately.
    Key(u16),
    Text(String),
    /// Signed number of notches, positive towards the top.
    Wheel(i32),
    Drop(Vec<PathBuf>),
    Resize,
    /// Scroll thumb, the first visible row.
    Scroll(u64, usize),
}

pub struct Context {
    pub hwnd: HWND,
    pub point: Point,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub focused: Option<u64>,
    pub area: Rect,
    pub scale: f32,
    closing: bool,
}

impl Context {
    pub fn focus(&mut self, id: u64) { self.focused = Some(id); }
    pub fn blur(&mut self) { self.focused = None; }
    pub fn close(&mut self) { self.closing = true; }
    pub fn confirm(&self, title: &str, body: &str) -> bool { todo!() }
    pub fn notice(&self, title: &str, body: &str) { todo!() }
    pub fn prompt(&self, title: &str, initial: &str, multiline: bool) -> Option<String> { todo!() }
    /// Extension without a dot, or "" for all files.
    pub fn open_file(&self, extension: &str) -> Option<PathBuf> { todo!() }
    pub fn save_file(&self, extension: &str, initial_name: &str) -> Option<PathBuf> { todo!() }
    pub fn copy(&self, text: &str) { todo!() }
    pub fn paste(&self) -> Option<String> { todo!() }
    pub fn menu(&self, entries: &[(u64, &str)]) -> Option<u64> { todo!() }
}

const WAKE: u32 = WM_APP + 150;
/// Workers may pass hwnd.0 as isize. Payloads stay in their own channel.
pub fn wake(hwnd: isize) {
    unsafe { let _ = PostMessageW(Some(HWND(hwnd as _)), WAKE, Default::default(), Default::default()); }
}

enum Role {
    Button,
    Row,
    Tab,
    Tree,
    Field,
    Scroll(usize, usize),
}

struct Hit {
    id: u64,
    area: Rect,
    name: String,
    role: Role,
}

pub struct Ui<'a> {
    pub canvas: &'a mut Canvas,
    pub theme: Theme,
    pub area: Rect,
    pub hwnd: HWND,
    pub scale: f32,
    pub point: Point,
    pub focused: Option<u64>,
    hits: &'a mut Vec<Hit>,
}

const BODY: Style = Style::new(13.0, Weight::Regular);

impl Ui<'_> {
    fn target(&mut self, area: Rect, id: u64, name: &str, role: Role) {
        let area = self.area.overlap(area);
        if !area.is_empty() { self.hits.push(Hit { area, id, name: name.to_owned(), role }); }
    }

    pub fn hit(&mut self, area: Rect, id: u64, accessible_name: &str) {
        self.target(area, id, accessible_name, Role::Button);
    }

    pub fn label(&mut self, area: Rect, text: &str) {
        self.canvas.text(text, area, BODY, self.theme.ink);
    }

    fn surface(&mut self, area: Rect, id: u64, selected: bool, plain: bool) {
        let t = self.theme;
        let fill = if selected { t.chosen } else if area.contains(self.point) { t.hover } else if plain { t.capsule } else { t.ink.alpha(0.0) };
        self.canvas.round(area, 6.0, fill);
        if self.focused == Some(id) {
            self.canvas.outline(area.inset(0.5,0.5),6.0,1.0,t.accent);
        }
    }

    pub fn button(&mut self, area: Rect, id: u64, text: &str) {
        self.hit(area,id,text);
        self.surface(area,id,false,true);
        self.canvas.text(text,area.inset(4.0,0.0),BODY.aligned(Align::Center),self.theme.ink);
    }

    pub fn tab(&mut self, area: Rect, id: u64, text: &str, selected: bool) {
        self.target(area,id,text,Role::Tab);
        self.surface(area,id,selected,false);
        self.canvas.text(text,area.inset(4.0,0.0),BODY.aligned(Align::Center),self.ink(selected));
    }

    fn ink(&self, selected: bool) -> Color {
        if selected { self.theme.chosen_ink } else { self.theme.ink }
    }

    pub fn row(&mut self, area: Rect, id: u64, text: &str, selected: bool) {
        self.target(area,id,text,Role::Row);
        self.surface(area,id,selected,false);
        self.canvas.text(text,area.inset(8.0,0.0),BODY,self.ink(selected));
    }

    pub fn columns(&mut self, area: Rect, id: u64, cells: &[(&str,f32)], selected: bool) {
        let name = cells.iter().map(|(text,_)| *text).collect::<Vec<_>>().join(", ");
        self.target(area,id,&name,Role::Row);
        self.surface(area,id,selected,false);
        let mut x = area.x;
        for &(text,width) in cells {
            if x >= area.right() { break; }
            let cell = Rect::new(x,area.y,width.min(area.right()-x),area.h).inset(7.0,0.0);
            if !cell.is_empty() { self.canvas.text(text,cell,BODY,self.ink(selected)); }
            x += width;
        }
    }

    pub fn tree(&mut self, area: Rect, id: u64, text: &str, depth: usize, expanded: Option<bool>, selected: bool) {
        self.target(area,id,text,Role::Tree);
        self.surface(area,id,selected,false);
        let x = area.x + 4.0 + 15.0 * depth as f32;
        let ink = self.ink(selected);
        if let Some(open) = expanded {
            self.canvas.text(if open { "⌄" } else { "›" },Rect::new(x,area.y,16.0,area.h),BODY.aligned(Align::Center),ink);
        }
        if x+20.0 < area.right() {
            self.canvas.text(text,Rect::new(x+18.0,area.y,area.right()-x-20.0,area.h),BODY,ink);
        }
    }

    pub fn field(&mut self, area: Rect, id: u64, value: &str, placeholder: &str) {
        self.target(area,id,value,Role::Field);
        self.surface(area,id,false,true);
        self.canvas.text(if value.is_empty() { placeholder } else { value },area.inset(9.0,0.0),BODY,
            if value.is_empty() { self.theme.ink_faint } else { self.theme.ink });
    }

    /// Pass a narrow vertical track. Call once after drawing the visible slice.
    pub fn scrollbar(&mut self, area: Rect, id: u64, first: usize, visible: usize, total: usize) {
        if total <= visible || area.is_empty() { return; }
        let h = (area.h * visible as f32 / total as f32).max(16.0).min(area.h);
        let y = (area.h-h) * first.min(total-visible) as f32 / (total-visible) as f32;
        self.target(area,id,tr("스크롤","Scroll"),Role::Scroll(visible,total));
        self.canvas.round(Rect::new(area.center().x-2.0,area.y+y,4.0,h),2.0,self.theme.ink_faint);
    }
}
