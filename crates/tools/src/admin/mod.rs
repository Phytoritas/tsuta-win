//! The four administration tools draw the visible slice and send slow Windows calls to workers.
use crate::frame::{Context, Rect, Ui, tr, wake};
use std::{
    fmt::Display,
    sync::mpsc::{self, Receiver, Sender},
};

pub type Result<T> = std::result::Result<T, String>;
pub fn msg(error: impl Display) -> String {
    error.to_string()
}

pub struct Work<T> {
    send: Sender<T>,
    receive: Receiver<T>,
}

impl<T> Default for Work<T> {
    fn default() -> Self {
        let (send, receive) = mpsc::channel();
        Self { send, receive }
    }
}

impl<T: Send + 'static> Work<T> {
    pub fn sender(&self, cx: &Context) -> Out<T> {
        Out { send: self.send.clone(), hwnd: cx.hwnd.0 as isize }
    }

    pub fn run(&self, cx: &Context, f: impl FnOnce() -> T + Send + 'static) {
        let out = self.sender(cx);
        std::thread::spawn(move || {
            out.post(f());
        });
    }

    pub fn receive(&self) -> Option<T> {
        self.receive.try_recv().ok()
    }
}

pub struct Out<T> {
    send: Sender<T>,
    hwnd: isize,
}

impl<T> Out<T> {
    pub fn post(&self, value: T) -> bool {
        if self.send.send(value).is_err() {
            return false;
        }
        wake(self.hwnd);
        true
    }
}

pub enum Window {
    Registry,
    Devices,
    Events,
    Disks,
}

// Start the installed tool in its own elevated window. Never forward a pending
// edit, a path or any other argument from this window across the UAC boundary.
pub fn command_menu(cx: &Context, tool: Window, mut items: Vec<(u64, &str)>) -> Option<u64> {
    use windows::Win32::{Foundation::ERROR_CANCELLED, UI::Shell::IsUserAnAdmin};
    const ADMIN: u64 = u64::MAX;
    if !unsafe { IsUserAnAdmin() }.as_bool() {
        if !items.is_empty() {
            items.push((0, ""));
        }
        items.push((ADMIN, tr("관리자 권한으로 새 창 열기", "Open new window as administrator")));
    }
    let command = cx.menu(&items)?;
    if command != ADMIN {
        return Some(command);
    }
    let program = match tool {
        Window::Registry => "regedit.exe",
        Window::Devices => "devmgmt.msc",
        Window::Events => "eventvwr.msc",
        Window::Disks => "diskmgmt.msc",
    };
    match tsuta_takeover::redirect_command(program.as_ref(), "", None, true) {
        Ok(true) => (),
        Ok(false) => failed(
            cx,
            tr(
                "관리자 권한으로 열려면 ‘Windows 대신’에서 이 도구를 켜 주세요.",
                "Turn this tool on in ‘In place of Windows’ to open it as administrator.",
            ),
        ),
        Err(e) if e.raw_os_error() == Some(ERROR_CANCELLED.0 as i32) => (),
        Err(e) => failed(cx, &msg(e)),
    }
    None
}

pub const ROW: f32 = 27.0;
pub const BAR: f32 = 32.0;
pub const FIRST: u64 = 1 << 32;
pub const SECOND: u64 = 2 << 32;
pub const SCROLL: u64 = 501;
pub const SIDE_SCROLL: u64 = 502;

#[derive(Default)]
pub struct Rows {
    pub first: usize,
    pub selected: usize,
    pub visible: usize,
}

impl Rows {
    pub fn draw(
        &mut self,
        ui: &mut Ui<'_>,
        area: Rect,
        total: usize,
        scroll: u64,
        mut row: impl FnMut(&mut Ui<'_>, Rect, usize, bool),
    ) {
        let first_frame = self.visible == 0;
        self.visible = (area.h / ROW).floor() as usize;
        if first_frame && self.visible > 0 {
            self.first = (self.selected + 1).saturating_sub(self.visible);
        }
        self.first = self.first.min(total.saturating_sub(self.visible));
        self.selected = self.selected.min(total.saturating_sub(1));
        let width = (area.w - 11.0).max(0.0);
        for i in self.first..(self.first + self.visible).min(total) {
            let y = area.y + (i - self.first) as f32 * ROW;
            row(ui, Rect::new(area.x, y, width, ROW), i, i == self.selected);
        }
        ui.scrollbar(Rect::new(area.x + width, area.y, 11.0, area.h), scroll, self.first, self.visible, total);
    }

    pub fn show(&mut self, idx: usize) {
        self.selected = idx;
        self.first = self.first.min(idx).max((idx + 1).saturating_sub(self.visible.max(1)));
    }

    pub fn wheel(&mut self, notches: i32) {
        self.first = self.first.saturating_add_signed(-(notches as isize) * 3);
    }

    pub fn key(&mut self, code: u16, length: usize) -> bool {
        let last = length.saturating_sub(1);
        let next = match code {
            0x26 => self.selected.saturating_sub(1),
            0x28 => self.selected + 1,
            0x21 => self.selected.saturating_sub(self.visible),
            0x22 => self.selected + self.visible,
            0x24 => 0,
            0x23 => last,
            _ => return false,
        };
        self.show(next.min(last));
        true
    }
}

pub fn bar(ui: &mut Ui<'_>, area: Rect, items: &[(u64, &str, f32)]) -> Rect {
    let mut left = area.x;
    for &(id, label, width) in items {
        ui.button(Rect::new(left, area.y, width, BAR - 4.0), id, label);
        left += width + 5.0;
    }
    Rect::new(left, area.y, (area.right() - left).max(0.0), BAR - 4.0)
}

pub fn quantity(n: usize, korean: &str, english: &str) -> String {
    use trellis_words::Language;
    if Language::current() == Language::Korean {
        format!("{korean} {n}개")
    } else if n == 1 {
        format!("1 {english}")
    } else {
        format!("{n} {english}s")
    }
}

pub fn status(ui: &mut Ui<'_>, area: Rect, label: &str) {
    ui.label(Rect::new(area.x, area.bottom() - ROW, area.w, ROW), label);
}

pub fn body(area: Rect) -> Rect {
    Rect::new(area.x, area.y + BAR, area.w, (area.h - BAR - ROW).max(0.0))
}

pub fn failed(cx: &Context, error: &str) {
    cx.notice(tr("요청을 완료하지 못했어요", "Could not complete the request"), error);
}

#[cfg(test)]
#[test]
#[ignore = "offscreen Direct2D rendering without a window"]
fn render_four_tools() {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
    }
    for (name, mut tool) in [
        ("registry", crate::registry::fixture()),
        ("events", crate::events::fixture()),
        ("devices", crate::devices::fixture()),
        ("disks", crate::disks::fixture()),
    ] {
        let (w, h) = tool.size();
        crate::frame::preview(&mut *tool, name, w as u32, h as u32);
        crate::frame::preview(&mut *tool, name, 540, 350);
    }
    unsafe {
        CoUninitialize();
    }
}
