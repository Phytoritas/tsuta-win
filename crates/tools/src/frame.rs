//! A tool draws only visible rows. Hit targets live for one frame and use stable,
//! tool-chosen IDs, independent of the order in which they were painted.
mod activation;
mod aloud;
mod dialogs;
mod window;

pub(crate) use activation::image_path;
use std::path::PathBuf;
use std::time::Duration;
use trellis_words::Language;
pub use tsuta_ui::canvas::{Align, Canvas, Style, Weight};
pub use tsuta_ui::geometry::{Color, Point, Rect};
pub use tsuta_ui::icons::Icon;
use tsuta_ui::text_field::TextField;
pub use tsuta_ui::theme::Theme;
#[cfg(test)]
pub use window::snapshot;
pub(crate) use window::{home, prepare, run};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub fn tr<'a>(ko: &'a str, en: &'a str) -> &'a str {
    if Language::current() == Language::Korean { ko } else { en }
}

pub trait Tool {
    #[cfg(test)]
    fn identity(&self) -> Option<tsuta_takeover::Tool> {
        None
    }
    fn title(&self) -> String;
    /// Start background reads while the frame gets ready. Collect replies on Start.
    fn prefetch(&mut self, _cx: &Context) {}
    fn draw(&mut self, ui: &mut Ui<'_>);
    fn event(&mut self, _cx: &mut Context, _event: Event) {}
    /// Preferred client size in DIPs.
    fn size(&self) -> (i32, i32) {
        (920, 620)
    }
    fn interval(&self) -> Option<Duration> {
        None
    }
    fn accepts_tab(&self) -> bool {
        false
    }
    fn can_close(&mut self, _cx: &mut Context) -> bool {
        true
    }
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Event {
    Start,
    Visibility(bool),
    Reopen(usize),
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
    pub fn focus(&mut self, id: u64) {
        self.focused = Some(id);
    }
    pub fn blur(&mut self) {
        self.focused = None;
    }
    pub fn close(&mut self) {
        self.closing = true;
    }
}

const WAKE: u32 = WM_APP + 150;
/// Workers may pass hwnd.0 as isize. Payloads stay in their own channel.
pub fn wake(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as _)), WAKE, Default::default(), Default::default());
    }
}

#[derive(Clone)]
enum Role {
    Button,
    Document,
    Row,
    Tab,
    Tree,
    Field(String),
    Scroll(usize, usize),
}

#[derive(Clone)]
struct Hit {
    id: u64,
    area: Rect,
    name: String,
    role: Role,
}

pub struct Ui<'a> {
    pub canvas: &'a mut Canvas,
    pub(crate) layers: Option<&'a windows::UI::Composition::ContainerVisual>,
    pub theme: Theme,
    pub area: Rect,
    pub hwnd: HWND,
    pub scale: f32,
    pub point: Point,
    pub focused: Option<u64>,
    hits: &'a mut Vec<Hit>,
    editing: &'a mut Option<(u64, TextField)>,
    caret: &'a mut Option<Rect>,
}

const BODY: Style = Style::new(13.0, Weight::Regular);

impl Ui<'_> {
    fn target(&mut self, area: Rect, id: u64, name: &str, role: Role) {
        let area = self.area.overlap(area);
        if !area.is_empty() {
            self.hits.push(Hit { area, id, name: name.to_owned(), role });
        }
    }

    pub fn hit(&mut self, area: Rect, id: u64, accessible_name: &str) {
        self.target(area, id, accessible_name, Role::Button);
    }

    pub fn document(&mut self, area: Rect, id: u64, visible: &str) {
        self.target(area, id, visible, Role::Document);
    }

    pub fn label(&mut self, area: Rect, text: &str) {
        self.canvas.text(text, area, BODY, self.theme.ink);
    }

    fn surface(&mut self, area: Rect, id: u64, selected: bool, plain: bool) {
        let t = self.theme;
        let fill = if selected {
            t.chosen
        } else if area.contains(self.point) {
            t.hover
        } else if plain && !t.dark {
            t.accent.alpha(0.055)
        } else if plain {
            t.capsule
        } else {
            t.ink.alpha(0.0)
        };
        self.canvas.round(area, 6.0, fill);
        if self.focused == Some(id) {
            self.canvas.outline(area.inset(0.5, 0.5), 6.0, 1.0, t.accent);
        }
    }

    pub fn button(&mut self, area: Rect, id: u64, text: &str) {
        // Compact toolbars also use these labels as commands. Draw their
        // geometry instead of depending on the installed symbol/emoji fonts.
        let command = match text {
            "‹" => Some((Icon::Left, tr("이전", "Previous"))),
            "›" => Some((Icon::Right, tr("다음", "Next"))),
            "←" => Some((Icon::Back, tr("이전", "Previous"))),
            "→" => Some((Icon::Forward, tr("다음", "Next"))),
            "↑" => Some((Icon::Up, tr("위로", "Up"))),
            "↻" => Some((Icon::Refresh, tr("새로 고침", "Refresh"))),
            "|◀" => Some((Icon::Previous, tr("이전 항목", "Previous track"))),
            "▶|" => Some((Icon::Next, tr("다음 항목", "Next track"))),
            "▶" => Some((Icon::PlayFull, tr("재생", "Play"))),
            "Ⅱ" => Some((Icon::Pause, tr("일시 정지", "Pause"))),
            _ => None,
        };
        if let Some((icon, name)) = command {
            self.icon_button(area, id, icon, name);
            return;
        }
        self.hit(area, id, text);
        self.surface(area, id, false, true);
        if let Some(label) = text.strip_suffix("  ⌄") {
            self.canvas.text(
                label,
                Rect::new(area.x + 4., area.y, (area.w - 26.).max(1.), area.h),
                BODY.aligned(Align::Center),
                self.theme.ink,
            );
            self.canvas.icon(Icon::Down, Rect::new(area.right() - 21., area.center().y - 8., 16., 16.), 1.5, self.theme.ink);
        } else {
            self.canvas.text(text, area.inset(4.0, 0.0), BODY.aligned(Align::Center), self.theme.ink);
        }
    }

    pub fn icon_button(&mut self, area: Rect, id: u64, icon: Icon, name: &str) {
        self.hit(area, id, name);
        self.surface(area, id, false, true);
        self.canvas.icon(icon, area.centered(18., 18.), 1.5, self.theme.ink);
    }

    pub fn tab(&mut self, area: Rect, id: u64, text: &str, selected: bool) {
        self.target(area, id, text, Role::Tab);
        self.surface(area, id, selected, false);
        self.canvas.text(text, area.inset(4.0, 0.0), BODY.aligned(Align::Center), self.ink(selected));
    }

    fn ink(&self, selected: bool) -> Color {
        if selected { self.theme.chosen_ink } else { self.theme.ink }
    }

    pub fn row(&mut self, area: Rect, id: u64, text: &str, selected: bool) {
        let ink = self.row_surface(area, id, text, selected);
        self.canvas.text(text, area.inset(8.0, 0.0), BODY, ink);
    }

    pub(crate) fn row_surface(&mut self, area: Rect, id: u64, text: &str, selected: bool) -> Color {
        self.target(area, id, text, Role::Row);
        self.surface(area, id, selected, false);
        self.ink(selected)
    }

    pub fn columns(&mut self, area: Rect, id: u64, cells: &[(&str, f32)], selected: bool) {
        let name = cells.iter().map(|(text, _)| *text).collect::<Vec<_>>().join(", ");
        let ink = self.row_surface(area, id, &name, selected);
        let mut x = area.x;
        for &(text, width) in cells {
            if x >= area.right() {
                break;
            }
            let cell = Rect::new(x, area.y, width.min(area.right() - x), area.h).inset(7.0, 0.0);
            if !cell.is_empty() {
                self.canvas.text(text, cell, BODY, ink);
            }
            x += width;
        }
    }

    pub fn tree(&mut self, area: Rect, id: u64, text: &str, depth: usize, expanded: Option<bool>, selected: bool) {
        self.target(area, id, text, Role::Tree);
        self.surface(area, id, selected, false);
        let x = area.x + 4.0 + 15.0 * depth as f32;
        let ink = self.ink(selected);
        if let Some(open) = expanded {
            self.canvas.icon(if open { Icon::Down } else { Icon::Right }, Rect::new(x, area.center().y - 8., 16., 16.), 1.5, ink);
        }
        if x + 20.0 < area.right() {
            self.canvas.text(text, Rect::new(x + 18.0, area.y, area.right() - x - 20.0, area.h), BODY, ink);
        }
    }

    pub fn caret(&mut self, area: Rect) {
        *self.caret = Some(area);
    }

    pub fn field(&mut self, area: Rect, id: u64, value: &str, placeholder: &str) {
        self.target(area, id, placeholder, Role::Field(value.to_owned()));
        self.surface(area, id, false, true);
        let inner = area.inset(9.0, 0.0);
        if inner.is_empty() {
            return;
        }
        if self.focused != Some(id) {
            self.canvas.text(
                if value.is_empty() { placeholder } else { value },
                inner,
                BODY,
                if value.is_empty() { self.theme.ink_faint } else { self.theme.ink },
            );
            return;
        }
        if !matches!(self.editing.as_ref(), Some((active, editor)) if *active == id && editor.text() == value) {
            *self.editing = Some((id, TextField::new(value)));
        }
        let Some((_, editor)) = self.editing else { return };
        editor.stops = self.canvas.stops_of(value, BODY);
        editor.area = inner;
        editor.follow_caret();
        let left = inner.x - editor.scroll;
        let select = editor.selection();
        let x = left + editor.caret_x();
        let caret = Rect::new(x, inner.center().y - 8.5, 1.3, 17.0);
        *self.caret = Some(caret);
        let t = self.theme;
        self.canvas.clipped(inner, |c| {
            if !select.is_empty() {
                let a = editor.x_of(select.start);
                let b = editor.x_of(select.end);
                c.fill(Rect::new(left + a, caret.y, b - a, caret.h), t.accent_soft);
            }
            if value.is_empty() {
                c.text(placeholder, inner, BODY, t.ink_faint);
            } else {
                let text_width = editor.stops.last().map_or(inner.w, |(_, end)| end.max(inner.w));
                c.text(value, Rect::new(left, inner.y, text_width + 4.0, inner.h), BODY, t.ink);
            }
            c.fill(caret, t.accent);
        });
    }

    /// Pass a narrow vertical track. Call once after drawing the visible slice.
    pub fn scrollbar(&mut self, area: Rect, id: u64, first: usize, visible: usize, total: usize) {
        if total <= visible || area.is_empty() {
            return;
        }
        let h = (area.h * visible as f32 / total as f32).max(16.0).min(area.h);
        let y = (area.h - h) * first.min(total - visible) as f32 / (total - visible) as f32;
        self.target(area, id, tr("스크롤", "Scroll"), Role::Scroll(visible, total));
        self.canvas.round(Rect::new(area.center().x - 2.0, area.y + y, 4.0, h), 2.0, self.theme.ink_faint);
    }
}

#[cfg(test)]
pub(crate) fn preview(tool: &mut dyn Tool, name: &str, w: u32, h: u32) {
    let prior = Language::current();
    for (language, dark, scale) in [(Language::Korean, false, 1.), (Language::English, true, 1.5)] {
        language.select();
        let width = (w as f32 * scale) as u32;
        let height = (h as f32 * scale) as u32;
        let pixels = snapshot(tool, width, height, scale, dark).unwrap();
        assert_eq!(pixels.len(), width as usize * height as usize * 4);
        let (samples, _) = pixels.as_chunks::<4>();
        assert!(samples.iter().any(|p| *p != samples[0]));
        if let Some(folder) = std::env::var_os("TSUTA_TOOL_PREVIEWS") {
            let path = PathBuf::from(folder).join(format!("{name}-{width}-{height}.bgra"));
            std::fs::write(path, pixels).unwrap();
        }
    }
    prior.select();
}
