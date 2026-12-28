use super::{Context, Event, Hit, Role, Tool, Ui, WAKE, activation, aloud, tr};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::Arc;
use trellis_words::Language;
use tsuta_shell::WindowId;
use tsuta_ui::canvas::{Canvas, Style, Weight};
use tsuta_ui::emblems::{Badge, Emblem};
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::graphics::{Device, Surface, graphics_card};
use tsuta_ui::icons::Icon;
use tsuta_ui::text_field::{Step, TextField};
use tsuta_ui::theme::{DARK, LIGHT, Theme};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

const BAR: f32 = 36.0;
const BUTTON: f32 = 43.0;
const SETTINGS: u64 = u64::MAX - 3;
const MINIMIZE: u64 = u64::MAX - 2;
const MAXIMIZE: u64 = u64::MAX - 1;
const CLOSE: u64 = u64::MAX;
pub(super) const PRESS: u32 = WM_APP + 151;
pub(super) const FOCUS: u32 = WM_APP + 152;
const CARD: u32 = WM_APP + 153;
pub(super) const SET_VALUE: u32 = WM_APP + 154;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    dark: Option<bool>,
    language: Option<String>,
}

pub(crate) fn home() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("Tsuta Win").join("Tools"))
}

impl Settings {
    fn read() -> Self {
        home()
            .and_then(|path| std::fs::read(path.join("settings.json")).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn select(&self) {
        self.language.as_deref().and_then(Language::from_code).unwrap_or_else(Language::windows).select();
    }

    fn theme(&self) -> Theme {
        if self.dark.unwrap_or_else(|| preference(w!("AppsUseLightTheme")) == 0) { DARK } else { LIGHT }
    }

    fn save(&self) -> std::io::Result<()> {
        let path = home().ok_or(std::io::ErrorKind::NotFound)?;
        std::fs::create_dir_all(&path)?;
        let temp = path.join(format!("settings.{}.tmp", std::process::id()));
        std::fs::write(&temp, serde_json::to_vec(self)?)?;
        std::fs::rename(temp, path.join("settings.json"))
    }
}

fn preference(name: PCWSTR) -> u32 {
    let (mut value, mut size) = (1_u32, 4_u32);
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    unsafe {
        let _ =
            RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()), Some(&mut size));
    }
    value
}

pub(crate) struct Startup {
    launch: activation::Launch,
    settings: Settings,
    device: Option<std::thread::JoinHandle<Result<Device>>>,
}

fn graphics() -> Option<std::thread::JoinHandle<Result<Device>>> {
    // Only the window thread uses this device after the worker hands it over.
    std::thread::Builder::new().name("graphics".into()).spawn(Device::quick).ok()
}

pub(crate) fn prepare(tool: tsuta_takeover::Tool, args: &[OsString]) -> Option<Startup> {
    let launch = activation::Launch::begin(tool, args)?;
    let device = if args.is_empty() || tool == tsuta_takeover::Tool::Tasks { graphics() } else { None };
    let settings = Settings::read();
    settings.select();
    Some(Startup { launch, settings, device })
}

struct Window {
    state: RefCell<State>,
    resized: Cell<bool>,
    pending: Cell<bool>,
    page: Cell<Option<usize>>,
}

struct State {
    cx: Context,
    badge: Badge,
    tool: Box<dyn Tool>,
    canvas: Canvas,
    card: Option<std::sync::mpsc::Receiver<ID3D11Device>>,
    surface: Surface,
    hits: Vec<Hit>,
    editing: Option<(u64, TextField)>,
    accessible: Option<Arc<aloud::Page>>,
    settings: Settings,
    theme: Theme,
    glass: bool,
    title: String,
    held: Option<u64>,
    caret: Option<Rect>,
    half: Option<u16>,
    consumed_space: bool,
    wheel: i32,
    timer: u32,
    first_picture: bool,
}

fn badge(tool: tsuta_takeover::Tool) -> Badge {
    use tsuta_takeover::Tool::*;
    match tool {
        Notepad => Badge::Notepad,
        Tasks => Badge::Tasks,
        Registry => Badge::Registry,
        Events => Badge::Events,
        Disks => Badge::Disks,
        Devices => Badge::Devices,
        Calculator => Badge::Calculator,
        Player => Badge::Player,
    }
}

pub(crate) fn run(mut tool: Box<dyn Tool>, startup: Startup, identity: tsuta_takeover::Tool) -> Result<()> {
    let settings = startup.settings;
    let device = startup.device.or_else(graphics);
    let title = tool.title();
    let (w, h) = tool.size();
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = w!("TsutaTools");
        let resource = PCWSTR(std::ptr::without_provenance(usize::from(identity.icon_id())));
        let icon = |metric| {
            let side = GetSystemMetrics(metric);
            let image = LoadImageW(Some(instance), resource, IMAGE_ICON, side, side, LR_SHARED);
            image.map(|image| HICON(image.0)).unwrap_or_default()
        };
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: icon(SM_CXICON),
            hIconSm: icon(SM_CXSMICON),
            ..Default::default()
        });
        let scale = GetDpiForSystem() as f32 / 96.0;
        let mut work = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut work).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        let width = ((w as f32 * scale) as i32).min((work.right - work.left).max(420));
        let height = ((h as f32 * scale) as i32).min((work.bottom - work.top).max(260));
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            class,
            &HSTRING::from(&title),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )?;
        if let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) {
            let _ = store.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(identity.app_id()));
        }
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        DragAcceptFiles(hwnd, true);
        SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED)?;
        let cx = Context {
            hwnd,
            point: Point { x: -1., y: -1. },
            ctrl: false,
            alt: false,
            shift: false,
            focused: None,
            area: body(hwnd, scale),
            scale,
            closing: false,
        };
        tool.prefetch(&cx);
        transitions(hwnd, false);
        let surface = Surface::without_pictures(hwnd, pixels(hwnd))?;
        let theme = settings.theme();
        let quick = device.and_then(|worker| worker.join().ok()).unwrap_or_else(Device::quick)?;
        let canvas = Canvas::new(quick)?;
        let window = Window {
            state: RefCell::new(State {
                cx,
                badge: badge(identity),
                tool,
                canvas,
                card: None,
                surface,
                settings,
                title,
                theme,
                hits: Vec::new(),
                accessible: None,
                held: None,
                editing: None,
                half: None,
                consumed_space: false,
                caret: None,
                wheel: 0,
                timer: 0,
                first_picture: false,
                glass: false,
            }),
            resized: Cell::new(false),
            pending: Cell::new(false),
            page: Cell::new(None),
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw const window) as isize);
        let result = (|| -> Result<()> {
            {
                let mut state = window.state.borrow_mut();
                state.backdrop();
                // Start takes any results the workers obtained during graphics setup.
                let _ = PeekMessageW(&mut MSG::default(), Some(hwnd), WAKE, WAKE, PM_REMOVE);
                state.dispatch(Event::Start);
                state.paint()?;
                state.first_picture = true;
                let _ = state.surface.root().Compositor().and_then(|c| c.RequestCommitAsync());
            }
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            startup.launch.shown(hwnd);
            transitions(hwnd, true);
            // As in Trellis, do not wait for a graphics driver to open the window.
            let mut state = window.state.borrow_mut();
            // Windows does not send WM_SHOWWINDOW for every startup mode.
            state.dispatch(Event::Visibility(IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool()));
            if state.canvas.device.has_card() {
                let (send, card) = std::sync::mpsc::channel();
                let address = hwnd.0 as isize;
                let _ = std::thread::Builder::new().name("card".into()).spawn(move || {
                    if let Ok(device) = graphics_card()
                        && send.send(device).is_ok()
                    {
                        let _ = PostMessageW(Some(HWND(address as _)), CARD, WPARAM(0), LPARAM(0));
                    }
                });
                state.card = Some(card);
            }
            drop(state);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            Ok(())
        })();
        if IsWindow(Some(hwnd)).as_bool() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(hwnd);
        }
        result
    }
}

// Show the prepared picture without fading in from an empty window.
// Leave minimize, restore and close to the user's Windows preferences.
fn transitions(hwnd: HWND, enabled: bool) {
    let disable = windows::core::BOOL::from(!enabled);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disable).cast(),
            size_of_val(&disable) as u32,
        );
    }
}

fn pixels(hwnd: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
    }
    (r.right.max(1) as u32, r.bottom.max(1) as u32)
}

fn body(hwnd: HWND, scale: f32) -> Rect {
    let (w, h) = pixels(hwnd);
    Rect::new(8., BAR, (w as f32 / scale - 16.).max(0.), (h as f32 / scale - BAR - 8.).max(0.))
}

impl State {
    fn look(&mut self) {
        self.theme = self.settings.theme();
        self.backdrop();
    }

    fn backdrop(&mut self) {
        self.glass = preference(w!("EnableTransparency")) != 0
            && self.canvas.device.has_card()
            && self.surface.show_backdrop(Some(self.theme.light)).is_ok();
        if !self.glass {
            let _ = self.surface.show_backdrop(None);
        }
    }

    fn options(&mut self) {
        let t = tr("설정", "Settings");
        let items = [
            (1, tr("시스템 테마", "System theme")),
            (2, tr("밝게", "Light")),
            (3, tr("어둡게", "Dark")),
            (0, ""),
            (4, tr("Windows 언어", "Windows language")),
            (5, "한국어"),
            (6, "English"),
        ];
        match self.cx.menu(&items) {
            Some(1) => self.settings.dark = None,
            Some(2) => self.settings.dark = Some(false),
            Some(3) => self.settings.dark = Some(true),
            Some(4) => self.settings.language = None,
            Some(5) => self.settings.language = Some("ko".into()),
            Some(6) => self.settings.language = Some("en".into()),
            _ => return,
        }
        self.settings.select();
        self.look();
        if let Err(e) = self.settings.save() {
            self.cx.notice(t, &e.to_string());
        }
        self.dispatch(Event::Resize);
    }

    fn paint(&mut self) -> Result<()> {
        if let Some(card) = &self.card
            && let Ok(device) = card.try_recv()
        {
            self.card = None;
            if let Ok(canvas) = Device::on(device).and_then(Canvas::new)
                && self.surface.change_device(&canvas.device).is_ok()
            {
                self.canvas = canvas;
                self.look();
            }
        }
        let hwnd = self.cx.hwnd;
        let size = pixels(hwnd);
        let scale = self.cx.scale;
        self.cx.area = body(hwnd, scale);
        self.timer();
        let title = self.tool.title();
        if self.title != title {
            unsafe {
                let _ = SetWindowTextW(hwnd, &HSTRING::from(&title));
            }
            self.title = title;
        }
        let device = self.canvas.device.clone();
        self.surface.resize(&device, size)?;
        self.hits.clear();
        self.caret = None;
        let canvas = &mut self.canvas;
        let layers = self.surface.root().clone();
        self.surface.draw(&device, 96.0 * scale, |_| {
            canvas.begin(scale);
            let frame = Rect::new(0., 0., size.0 as f32 / scale, size.1 as f32 / scale);
            let mut ui = Ui {
                canvas,
                layers: Some(&layers),
                theme: self.theme,
                hwnd,
                scale,
                point: self.cx.point,
                area: frame,
                focused: self.cx.focused,
                hits: &mut self.hits,
                editing: &mut self.editing,
                caret: &mut self.caret,
            };
            decorate(&mut ui, &self.title, self.glass, Some(self.badge));
            ui.area = self.cx.area;
            self.tool.draw(&mut ui);
        })?;
        if let Some(aloud) = &self.accessible {
            aloud.write(self.hits.clone(), scale, self.cx.focused);
        }
        let focus = self.cx.focused.and_then(|id| self.hits.iter().find(|hit| hit.id == id));
        if focus.is_none() {
            self.cx.blur();
        }
        if !matches!(focus.map(|h| &h.role), Some(Role::Field(_))) {
            self.editing = None;
        }
        Ok(())
    }

    fn redraw(&mut self) {
        if self.paint().is_err()
            && let Ok(canvas) = Device::quick().and_then(Canvas::new)
        {
            self.canvas = canvas;
            if self.surface.change_device(&self.canvas.device).is_ok() {
                self.look();
                let _ = self.paint();
            }
        }
    }

    fn timer(&mut self) {
        let interval = self.tool.interval().map_or(0, |d| d.as_millis().clamp(1, u32::MAX as u128) as u32);
        if self.timer != interval {
            unsafe {
                if interval == 0 {
                    let _ = KillTimer(Some(self.cx.hwnd), 1);
                } else {
                    SetTimer(Some(self.cx.hwnd), 1, interval, None);
                }
            }
            self.timer = interval;
        }
    }

    fn dispatch(&mut self, event: Event) {
        let before = self.cx.focused;
        self.tool.event(&mut self.cx, event);
        if self.cx.focused != before {
            self.editing = None;
            if let Some(id) = self.cx.focused {
                self.focus(id);
            }
        }
        if std::mem::take(&mut self.cx.closing) {
            unsafe {
                let _ = PostMessageW(Some(self.cx.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn at(&self) -> Option<&Hit> {
        self.hits.iter().rev().find(|h| h.area.contains(self.cx.point))
    }

    fn focus(&mut self, id: u64) {
        self.cx.focus(id);
        if let Some(hit) = self.hits.iter().find(|h| h.id == id)
            && let Role::Field(text) = &hit.role
            && !matches!(self.editing,Some((old,_)) if old==id)
        {
            let mut editor = TextField::new(text);
            editor.area = hit.area.inset(9., 0.);
            editor.stops = self.canvas.stops_of(text, super::BODY);
            self.editing = Some((id, editor));
        }
    }

    fn click(&mut self, id: u64, double: bool, right: bool, mouse: bool) {
        let hwnd = self.cx.hwnd;
        match id {
            SETTINGS => self.options(),
            MINIMIZE => unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            },
            MAXIMIZE => unsafe {
                let _ = ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
            },
            CLOSE => unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            _ => {
                self.focus(id);
                if let Some((field, editor)) = &mut self.editing
                    && *field == id
                {
                    if double {
                        editor.select_word_at(self.cx.point.x);
                    } else if mouse && !right {
                        editor.press(self.cx.point.x, self.cx.shift);
                    }
                    if right {
                        let action = self.cx.menu(&[
                            (1, tr("잘라내기", "Cut")),
                            (2, tr("복사", "Copy")),
                            (3, tr("붙여넣기", "Paste")),
                            (4, tr("모두 선택", "Select all")),
                        ]);
                        if let Some(key) = action.and_then(|i| [0, 88, 67, 86, 65].get(i as usize).copied()) {
                            self.field_key(key, true);
                        }
                    }
                    return;
                }
                if !self.scroll(id) {
                    self.dispatch(if right {
                        Event::Right(id)
                    } else if double {
                        Event::Double(id)
                    } else {
                        Event::Click(id)
                    });
                }
            }
        }
    }

    fn scroll(&mut self, id: u64) -> bool {
        if let Some(hit) = self.hits.iter().find(|hit| hit.id == id)
            && let Role::Scroll(visible, total) = hit.role
        {
            let area = hit.area;
            let height = (area.h * visible as f32 / total as f32).max(16.).min(area.h);
            let part = ((self.cx.point.y - area.y - height * 0.5) / (area.h - height).max(1.)).clamp(0., 1.);
            self.dispatch(Event::Scroll(id, (part as f64 * (total - visible) as f64).round() as usize));
            true
        } else {
            false
        }
    }

    fn field_key(&mut self, key: u16, ctrl: bool) -> bool {
        let Some((id, editor)) = &mut self.editing else { return false };
        if Some(*id) != self.cx.focused {
            return false;
        }
        let id = *id;
        let extend = self.cx.shift;
        let step = if ctrl { Step::Word } else { Step::Letter };
        // The next key can arrive before WM_PAINT. Compare against the
        // editor, not against what was on screen at the last paint.
        let before = editor.text().to_owned();
        match VIRTUAL_KEY(key) {
            VK_LEFT => editor.move_back(step, extend),
            VK_RIGHT => editor.move_on(step, extend),
            VK_HOME => editor.move_back(Step::Line, extend),
            VK_END => editor.move_on(Step::Line, extend),
            VK_BACK => editor.delete_back(step),
            VK_DELETE => editor.delete_on(step),
            VK_A if ctrl => editor.select_all(),
            VK_Z if ctrl => editor.undo(),
            VK_C if ctrl => self.cx.copy(editor.selected()),
            VK_X if ctrl => {
                if self.cx.copy_text(editor.selected()) {
                    editor.insert("");
                }
            }
            VK_V if ctrl => {
                if let Some(text) = self.cx.paste() {
                    editor.insert(&text);
                }
            }
            VK_RETURN => {
                self.dispatch(Event::Submit(id));
                return true;
            }
            VK_ESCAPE => {
                self.cx.blur();
                return true;
            }
            _ => return !ctrl && (0x20..=0x6f).contains(&key) && !matches!(key, 0x21..=0x28),
        }
        if before != editor.text() {
            let event = Event::Input(id, editor.text().to_owned());
            self.dispatch(event);
        }
        true
    }

    fn key(&mut self, key: u16) {
        self.consumed_space = false;
        if (key == VK_APPS.0 || (key == VK_F10.0 && self.cx.shift))
            && let Some(hit) = self.hits.iter().find(|hit| Some(hit.id) == self.cx.focused && hit.id < SETTINGS)
        {
            self.cx.point = hit.area.center();
            self.click(hit.id, false, true, false);
        } else if key == VK_TAB.0
            && !self.cx.ctrl
            && !self.hits.is_empty()
            && !(self.tool.accepts_tab() && self.cx.focused.is_none())
        {
            let len = self.hits.len();
            let current = self.hits.iter().position(|h| self.cx.focused == Some(h.id));
            let index = if self.cx.shift { (current.unwrap_or(0) + len - 1) % len } else { current.map_or(0, |i| (i + 1) % len) };
            self.focus(self.hits[index].id);
        } else if !self.field_key(key, self.cx.ctrl) {
            if (key == VK_SPACE.0 || key == VK_RETURN.0)
                && !self.cx.ctrl
                && let Some(id) = self.cx.focused
                && self.hits.iter().any(|h| h.id == id && matches!(h.role, Role::Button | Role::Tab))
            {
                self.consumed_space = key == VK_SPACE.0;
                self.click(id, false, false, false);
            } else {
                self.dispatch(Event::Key(key));
            }
        }
    }

    fn character(&mut self, unit: u16) {
        if std::mem::take(&mut self.consumed_space) && unit == VK_SPACE.0 {
            return;
        }
        if (0xd800..0xdc00).contains(&unit) {
            self.half = Some(unit);
            return;
        }
        let Some(ch) = char::decode_utf16(self.half.take().into_iter().chain([unit])).next().and_then(|c| c.ok()) else { return };
        if ch.is_control() {
            return;
        }
        if let Some((id, editor)) = &mut self.editing
            && self.cx.focused == Some(*id)
        {
            editor.insert(&ch.to_string());
            let event = Event::Input(*id, editor.text().to_owned());
            self.dispatch(event);
        } else {
            self.dispatch(Event::Text(ch.to_string()));
        }
    }

    fn place_ime(&self) {
        let Some(caret) = self.caret else { return };
        let scale = self.cx.scale;
        let at = POINT { x: (caret.x * scale) as i32, y: (caret.y * scale) as i32 };
        let line = RECT { left: at.x, right: at.x + 2, top: at.y, bottom: (caret.bottom() * scale) as i32 };
        unsafe {
            let input = ImmGetContext(self.cx.hwnd);
            let _ = ImmSetCompositionWindow(input, &COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: at, rcArea: line });
            let _ =
                ImmSetCandidateWindow(input, &CANDIDATEFORM { dwIndex: 0, dwStyle: CFS_EXCLUDE, ptCurrentPos: at, rcArea: line });
            let _ = ImmReleaseContext(self.cx.hwnd, input);
        }
    }

    fn set_point(&mut self, lp: LPARAM, screen: bool) {
        let mut p = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
        if screen {
            unsafe {
                let _ = ScreenToClient(self.cx.hwnd, &mut p);
            }
        }
        self.cx.point = Point { x: p.x as f32 / self.cx.scale, y: p.y as f32 / self.cx.scale };
    }

    fn resized(&mut self) {
        let hwnd = self.cx.hwnd;
        unsafe {
            let dpi = GetDpiForWindow(hwnd);
            if dpi == 0 {
                return;
            }
            let scale = dpi as f32 / 96.;
            let same_scale = self.cx.scale == scale;
            self.cx.scale = scale;
            if IsIconic(hwnd).as_bool() {
                self.dispatch(Event::Visibility(false));
                self.first_picture = false;
                self.surface.release();
                self.canvas.cool();
                return;
            }
            self.dispatch(Event::Visibility(IsWindowVisible(hwnd).as_bool()));
            if self.first_picture && same_scale && self.surface.size() == pixels(hwnd) {
                return;
            }
            self.cx.area = body(hwnd, scale);
            self.dispatch(Event::Resize);
            self.first_picture = false;
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    fn message(&mut self, message: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let hwnd = self.cx.hwnd;
        // A shortcut can put the focus on a newly opened search field.
        // Materialize it before the first queued paste or character.
        if matches!(message, WM_KEYDOWN | WM_CHAR | WM_IME_STARTCOMPOSITION)
            && self.cx.focused.is_some_and(|id| !self.hits.iter().any(|hit| hit.id == id))
        {
            self.redraw();
        }
        unsafe {
            self.cx.ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            self.cx.shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            self.cx.alt = GetKeyState(VK_MENU.0 as i32) < 0;
            match message {
                activation::REOPEN => self.dispatch(Event::Reopen(wp.0)),
                WM_PAINT => {
                    let mut paint = PAINTSTRUCT::default();
                    let _ = BeginPaint(hwnd, &mut paint);
                    // ShowWindow can request the same picture we just submitted.
                    if !std::mem::take(&mut self.first_picture) || self.surface.size() != pixels(hwnd) {
                        self.redraw();
                    }
                    let _ = EndPaint(hwnd, &paint);
                    return Some(LRESULT(0));
                }
                WM_SHOWWINDOW => {
                    self.dispatch(Event::Visibility(wp.0 != 0 && !IsIconic(hwnd).as_bool()));
                    return None;
                }
                WM_GETMINMAXINFO => {
                    let info = &mut *(lp.0 as *mut MINMAXINFO);
                    info.ptMinTrackSize = POINT { x: (370. * self.cx.scale) as i32, y: (235. * self.cx.scale) as i32 };
                    return Some(LRESULT(0));
                }
                WM_SETTINGCHANGE | WM_THEMECHANGED => self.look(),
                WM_NCHITTEST => {
                    let original = self.cx.point;
                    self.set_point(lp, true);
                    let (w, h) = pixels(hwnd);
                    let p = self.cx.point;
                    self.cx.point = original;
                    let right = w as f32 / self.cx.scale - p.x;
                    let bottom = h as f32 / self.cx.scale - p.y;
                    let edge = if IsZoomed(hwnd).as_bool() { 0. } else { 5. };
                    let part = match (p.x < edge, right < edge, p.y < edge, bottom < edge) {
                        (true, _, true, _) => HTTOPLEFT,
                        (_, true, true, _) => HTTOPRIGHT,
                        (true, _, _, true) => HTBOTTOMLEFT,
                        (_, true, _, true) => HTBOTTOMRIGHT,
                        (true, _, _, _) => HTLEFT,
                        (_, true, _, _) => HTRIGHT,
                        (_, _, true, _) => HTTOP,
                        (_, _, _, true) => HTBOTTOM,
                        _ if p.y < BAR && right > 4. * BUTTON => HTCAPTION,
                        _ => HTCLIENT,
                    };
                    return Some(LRESULT(part as isize));
                }
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONUP => {
                    self.set_point(lp, false);
                    let _ = SetFocus(Some(hwnd));
                    if let Some(hit) = self.at() {
                        let id = hit.id;
                        if message == WM_LBUTTONDOWN {
                            self.held = Some(id);
                            SetCapture(hwnd);
                        }
                        if id < SETTINGS {
                            self.click(id, message == WM_LBUTTONDBLCLK, message == WM_RBUTTONUP, true);
                        }
                        if GetCapture() != hwnd {
                            self.held = None;
                        }
                    } else {
                        self.cx.blur();
                    }
                }
                WM_LBUTTONUP => {
                    self.set_point(lp, false);
                    let held = self.held.take();
                    let _ = ReleaseCapture();
                    if let Some(id) = held {
                        if id < SETTINGS {
                            self.dispatch(Event::Release(id));
                        } else if self.at().is_some_and(|hit| hit.id == id) {
                            self.click(id, false, false, true);
                        }
                    }
                }
                WM_CAPTURECHANGED => self.held = None,
                WM_MOUSEMOVE => {
                    let previous = self.at().map(|hit| hit.id);
                    self.set_point(lp, false);
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        ..Default::default()
                    };
                    let _ = TrackMouseEvent(&mut track);
                    if let Some(id) = self.held.filter(|id| *id < SETTINGS) {
                        if let Some((field, edit)) = &mut self.editing
                            && *field == id
                        {
                            edit.press(self.cx.point.x, true);
                        } else if !self.scroll(id) {
                            self.dispatch(Event::Drag(id));
                        }
                    } else if previous == self.at().map(|hit| hit.id) {
                        return Some(LRESULT(0));
                    }
                }
                WM_SETCURSOR if lp.0 as u16 == HTCLIENT as u16 => {
                    let cursor = if self.at().is_some_and(|h| matches!(h.role, Role::Field(_))) { IDC_IBEAM } else { IDC_ARROW };
                    SetCursor(LoadCursorW(None, cursor).ok());
                    return Some(LRESULT(1));
                }
                WM_MOUSELEAVE => self.cx.point = Point { x: -1., y: -1. },
                WM_MOUSEWHEEL => {
                    self.set_point(lp, true);
                    self.wheel += (wp.0 >> 16) as i16 as i32;
                    let steps = self.wheel / WHEEL_DELTA as i32;
                    self.wheel %= WHEEL_DELTA as i32;
                    if steps != 0 {
                        self.dispatch(Event::Wheel(steps));
                    }
                }
                WM_KEYDOWN => self.key(wp.0 as u16),
                WM_CHAR => self.character(wp.0 as u16),
                WM_IME_STARTCOMPOSITION | WM_IME_COMPOSITION => {
                    self.place_ime();
                    return None;
                }
                WM_DROPFILES => {
                    let drop = HDROP(wp.0 as _);
                    let count = DragQueryFileW(drop, u32::MAX, None);
                    let files = (0..count)
                        .map(|i| {
                            let mut wide = vec![0; DragQueryFileW(drop, i, None) as usize + 1];
                            let n = DragQueryFileW(drop, i, Some(&mut wide));
                            PathBuf::from(OsString::from_wide(&wide[..n as usize]))
                        })
                        .collect();
                    DragFinish(drop);
                    self.dispatch(Event::Drop(files));
                }
                CARD => {}
                WAKE | WM_TIMER | SET_VALUE => {
                    if let Some(page) = &self.accessible {
                        for (id, text) in page.edits() {
                            if self.hits.iter().any(|h| h.id == id && matches!(h.role, Role::Field(_))) {
                                if let Some((active, editor)) = &mut self.editing
                                    && *active == id
                                {
                                    *editor = TextField::new(&text);
                                }
                                self.dispatch(Event::Input(id, text));
                            }
                        }
                    }
                    if message != SET_VALUE {
                        self.dispatch(Event::Tick);
                    }
                }
                WM_GETOBJECT => {
                    let page = self.accessible.get_or_insert_with(|| aloud::Page::new(WindowId(hwnd.0 as isize)));
                    page.write(self.hits.clone(), self.cx.scale, self.cx.focused);
                    return aloud::answer(page, wp, lp);
                }
                PRESS | FOCUS => {
                    let id = wp.0 as u64 | ((lp.0 as u64) << 32);
                    if let Some(hit) = self.hits.iter().find(|h| h.id == id) {
                        self.cx.point = hit.area.center();
                        if message == PRESS {
                            self.click(id, false, false, false);
                        } else {
                            self.focus(id);
                        }
                    }
                }
                WM_CLOSE | WM_QUERYENDSESSION => {
                    let close = self.tool.can_close(&mut self.cx);
                    if message == WM_QUERYENDSESSION {
                        return Some(LRESULT(close as isize));
                    }
                    if close {
                        let _ = DestroyWindow(hwnd);
                    }
                    return Some(LRESULT(0));
                }
                _ => return None,
            }
            self.first_picture = false;
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        Some(LRESULT(0))
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_NCCALCSIZE if wp.0 != 0 => {
                if IsZoomed(hwnd).as_bool() {
                    let area = &mut (*(lp.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
                    let monitor = MonitorFromRect(area, MONITOR_DEFAULTTONEAREST);
                    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                    if GetMonitorInfoW(monitor, &mut info).as_bool() {
                        *area = info.rcWork;
                    }
                }
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            activation::REOPEN => {
                activation::restore(hwnd);
                if wp.0 == 0 {
                    return LRESULT(0);
                }
            }
            WM_DESTROY => {
                activation::forget(hwnd);
                if let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd) {
                    let _ = store.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::default());
                }
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        if let Some(window) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Window).as_ref() {
            // Dialogs and UI Automation both dispatch messages while a tool is handling an event.
            let state = window.state.try_borrow_mut();
            let resizing = matches!(message, WM_SIZE | WM_DPICHANGED);
            if resizing {
                window.resized.set(true);
                if message == WM_DPICHANGED {
                    // Apply the borrowed rectangle now. The resulting WM_SIZE shares our pending resize.
                    let pos = *(lp.0 as *const RECT);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        pos.left,
                        pos.top,
                        pos.right - pos.left,
                        pos.bottom - pos.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            if let Ok(mut state) = state {
                let result = if resizing { Some(LRESULT(0)) } else { state.message(message, wp, lp) };
                if let Some(page) = window.page.take() {
                    state.dispatch(Event::Reopen(page));
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                if window.resized.take() {
                    state.resized();
                }
                if window.pending.replace(false) {
                    super::wake(hwnd.0 as isize);
                }
                drop(state);
                if let Some(result) = result {
                    return result;
                }
            } else if message == activation::REOPEN {
                // A modal prompt has already been brought forward. Switch
                // pages only when the interrupted command has returned.
                window.page.set(Some(wp.0));
                return LRESULT(0);
            } else if matches!(message, WAKE | SET_VALUE) {
                window.pending.set(true);
                return LRESULT(0);
            } else if resizing || message == WM_CLOSE {
                return LRESULT(0);
            }
        }
        DefWindowProcW(hwnd, message, wp, lp)
    }
}

fn decorate(ui: &mut Ui<'_>, title: &str, glass: bool, badge: Option<Badge>) {
    let area = ui.area;
    let t = ui.theme;
    ui.canvas.fill(area, if glass { t.ground.alpha(0.74) } else { t.ground });
    ui.canvas.glow(area, Point { x: area.w * 0.15, y: 0. }, Point { x: area.w * 0.6, y: 210. }, t.sky.alpha(0.27));
    ui.canvas.glow(area, Point { x: area.w * 0.85, y: 0. }, Point { x: area.w * 0.42, y: 190. }, t.sun.alpha(0.23));
    ui.canvas.round(Rect::new(5., BAR - 3., area.w - 10., area.h - BAR - 2.), 9., t.sheet);
    let changed = title.strip_prefix("● ");
    if let Some(badge) = badge {
        ui.canvas.emblem(Emblem::Badge(badge, badge.tone()), Rect::new(8., BAR / 2. - 10., 20., 20.), 1.);
    } else {
        ui.canvas.circle(Point { x: 18., y: BAR / 2. }, 5., t.accent);
    }
    if changed.is_some() {
        let point = Point { x: 25., y: BAR / 2. + 6. };
        ui.canvas.circle(point, 5., t.sheet);
        ui.canvas.circle(point, 3.8, t.danger);
    }
    let title = changed.unwrap_or(title);
    ui.canvas.text(title, Rect::new(31., 0., area.w - 4. * BUTTON - 40., BAR), Style::new(13., Weight::Semibold), t.ink);
    let maximized = !ui.hwnd.0.is_null() && unsafe { IsZoomed(ui.hwnd) }.as_bool();
    let middle = if maximized { Icon::Restore } else { Icon::Maximize };
    for (i, (id, label, icon)) in [
        (CLOSE, tr("닫기", "Close"), Icon::Close),
        (MAXIMIZE, if maximized { tr("복원", "Restore") } else { tr("최대화", "Maximize") }, middle),
        (MINIMIZE, tr("최소화", "Minimize"), Icon::Minimize),
        (SETTINGS, tr("설정", "Settings"), Icon::Gear),
    ]
    .into_iter()
    .enumerate()
    {
        let area = Rect::new(area.w - (i + 1) as f32 * BUTTON, 2., BUTTON - 2., BAR - 4.);
        ui.hit(area, id, label);
        let hot = area.contains(ui.point) || ui.focused == Some(id);
        if hot {
            ui.canvas.round(area, 6., if id == CLOSE { t.danger } else { t.hover });
        }
        let (side, stroke) = if id == SETTINGS { (20., 1.5) } else { (18., 1.3) };
        ui.canvas.icon(icon, area.centered(side, side), stroke, if hot && id == CLOSE { t.ground } else { t.ink });
    }
}

#[cfg(test)]
pub fn snapshot(tool: &mut dyn Tool, width: u32, height: u32, scale: f32, dark: bool) -> Result<Vec<u8>> {
    let mut canvas = Canvas::new(Device::quick()?)?;
    let frame = Rect::new(0., 0., width as f32 / scale, height as f32 / scale);
    let image = canvas.picture_of((width, height), scale, |canvas| {
        let mut ui = Ui {
            canvas,
            theme: if dark { DARK } else { LIGHT },
            area: frame,
            hwnd: HWND::default(),
            scale,
            point: Point { x: -1., y: -1. },
            focused: None,
            hits: &mut Vec::new(),
            editing: &mut None,
            caret: &mut None,
            layers: None,
        };
        decorate(&mut ui, &tool.title(), false, tool.identity().map(badge));
        ui.area = Rect::new(8., BAR, (frame.w - 16.).max(0.), (frame.h - BAR - 8.).max(0.));
        tool.draw(&mut ui);
    })?;
    Ok(image.pixels)
}
