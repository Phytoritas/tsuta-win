//! One virtual screen and one list with a work rectangle per monitor. This
//! lets the native desktop handle selection and OLE drags across displays.
use super::browser::{Browser, Shared};
use super::changes;
use super::drag::Drag;
use super::icons::Layout;
use super::keys::Keys;
use super::minimized::Minimized;
use super::wallpaper;
use crate::monitors::TruePixels;
use crate::system::clipboard::drag::Apartment;
use crate::{Monitor, Rect, monitors};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Error, Interface, Owned, Result, s, w};

const RESIZE: usize = 1;
const RESTORE: usize = 2;
const SAVE: usize = 3;
const VOLUMES: usize = 4;
const SLIDE: usize = 5;
const REFRESH: usize = 6;
const REPAIR: usize = 7;
const FIRST_GRID: usize = 8;
const SETTLED: usize = 9;
const RETRY: usize = 10;
const FRAME_READY: usize = 11;
pub(super) const WORK_CHANGED: u32 = WM_APP + 108;

pub(super) fn repair_after_drag(window: HWND) {
    unsafe {
        SetTimer(Some(window), REPAIR, 40, None);
    }
}

type SetShell = unsafe extern "system" fn(HWND) -> BOOL;

struct Root {
    window: HWND,
    set: SetShell,
}

impl Root {
    fn new(area: Rect) -> Result<Self> {
        unsafe {
            let user = GetModuleHandleW(w!("user32.dll"))?;
            let export = GetProcAddress(user, s!("SetShellWindow")).ok_or(E_NOTIMPL)?;
            let set = std::mem::transmute::<unsafe extern "system" fn() -> isize, SetShell>(export);
            let class = WNDCLASSW {
                lpszClassName: w!("Progman"),
                hInstance: GetModuleHandleW(None)?.into(),
                lpfnWndProc: Some(procedure),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(Error::from_thread());
            }
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.lpszClassName,
                w!("Program Manager"),
                WS_POPUP | WS_CLIPCHILDREN,
                area.left,
                area.top,
                area.width(),
                area.height(),
                None,
                None,
                Some(class.hInstance),
                None,
            )?;
            let root = Self { window, set };
            if !(set)(window).as_bool() || GetShellWindow() != window {
                return Err(E_ACCESSDENIED.into());
            }
            let flag = Some(HANDLE(std::ptr::dangling_mut()));
            SetPropW(window, w!("Tsuta.Win.Shell"), flag)?;
            SetPropW(window, w!("NonRudeHWND"), flag)?;
            Ok(root)
        }
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        unsafe {
            let _ = RemovePropW(self.window, w!("Tsuta.Win.Shell"));
            let _ = RemovePropW(self.window, w!("NonRudeHWND"));
            if GetShellWindow() == self.window {
                let _ = (self.set)(HWND::default());
            }
            let _ = DestroyWindow(self.window);
        }
    }
}

fn span() -> Rect {
    unsafe {
        Rect::new(
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

fn bounds(rects: impl Iterator<Item = Rect>) -> Option<Rect> {
    rects.reduce(|a, b| Rect {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    })
}

// DefView can reset LVM_SETWORKAREAS as it finishes enumerating icons.
// Keep even the default grid below the bar, not just the restored items.
fn icon_area(area: Rect, monitors: &[Monitor]) -> Rect {
    bounds(
        monitors
            .iter()
            .map(|screen| screen.work.shared(&area))
            .filter(|work| !work.is_empty()),
    )
    .unwrap_or(area)
}

// During a mode switch the virtual bounds and the enumerated displays
// can belong to different frames. Don't save a grid against that mixture.
fn complete(area: Rect, screens: &[Monitor], count: i32) -> bool {
    // EnumDisplayMonitors may also include a mirror driver.
    !area.is_empty()
        && count > 0
        && screens.len() >= count as usize
        && screens.iter().any(|s| s.primary)
        && screens
            .iter()
            .all(|s| s.dpi > 0 && !s.area.shared(&s.work).is_empty())
        && bounds(screens.iter().map(|s| s.area)) == Some(area)
}

fn occupies(window: HWND, expected: Rect) -> bool {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(window, &mut rect) }.is_ok() && Rect::from(rect) == expected
}

#[test]
fn three_monitors_share_an_inset_icon_grid_but_not_a_cropped_background() {
    let screens = [0, -3840, 3840].map(|left| Monitor {
        handle: 0,
        name: left.to_string(),
        area: Rect::new(left, 0, 3840, 2160),
        work: Rect::new(left, 92, 3840, 2068),
        dpi: 192,
        primary: left == 0,
    });
    let full = Rect::new(-3840, 0, 11520, 2160);
    assert!(complete(full, &screens, 3));
    assert!(complete(full, &screens, 2));
    assert!(!complete(
        full,
        &[screens[1].clone(), screens[2].clone()],
        2
    ));
    assert!(!complete(full, &screens[1..], 3));
    assert!(!complete(full, &screens[..1], 1));
    assert!(!complete(full, &[], 0));
    assert!(complete(screens[0].area, &screens[..1], 1));
    assert_eq!(icon_area(full, &screens), Rect::new(-3840, 92, 11520, 2068));
    assert_eq!(icon_area(full, &[]), full);
}

pub(super) struct Desktop {
    shared: Option<Shared>,
    view: IShellView,
    icons: IFolderView2,
    surface: HWND,
    list: HWND,
    file: PathBuf,
    layout: Layout,
    _changes: Option<Owned<HWINEVENTHOOK>>,
    monitors: Vec<Monitor>,
    area: Rect,
    view_area: Rect,
    restoring: bool,
    retries: u8,
    wallpaper: wallpaper::Loader,
    keys: Keys,
    _minimized: Minimized,
    root: Root,
    _apartment: Apartment,
    _pixels: TruePixels,
}

impl Desktop {
    pub fn open(home: &Path) -> Result<Self> {
        let pixels = TruePixels::new();
        let apartment = Apartment::enter()?;
        let area = span();
        if area.is_empty() {
            return Err(E_FAIL.into());
        }
        let root = Root::new(area)?;
        super::root_opened();
        let window = root.window;
        let folder = unsafe { SHGetDesktopFolder()? };
        let view: IShellView = unsafe { folder.CreateViewObject(window)? };
        let browser: IShellBrowser = Browser {
            window: window.into(),
            state: home.join("desktop-view.dat"),
        }
        .into();
        let flags = FWF_DESKTOP
            | FWF_TRANSPARENT
            | FWF_NOCLIENTEDGE
            | FWF_NOSCROLL
            | FWF_ALIGNLEFT
            | FWF_SNAPTOGRID
            | FWF_NOWEBVIEW
            | FWF_NOGROUPING;
        let settings = FOLDERSETTINGS {
            ViewMode: FVM_ICON.0 as u32,
            fFlags: flags.0 as u32,
        };
        let shared = Shared::register(&view, folder);
        let client = Rect::new(0, 0, area.width(), area.height());
        let surface = unsafe { view.CreateViewWindow(None, &settings, &browser, &client.into())? };
        let icons: IFolderView2 = view.cast()?;
        let list = unsafe { FindWindowExW(Some(surface), None, w!("SysListView32"), None)? };
        unsafe {
            SetWindowSubclass(surface, Some(wallpaper::background), 1, 0).ok()?;
            SetWindowSubclass(list, Some(wallpaper::background), 2, 0).ok()?;
        }
        let changes = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_CREATE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(items_changed),
                std::process::id(),
                GetCurrentThreadId(),
                WINEVENT_OUTOFCONTEXT,
            )
        };
        let file = home.join("desktop-icons.json");
        let mut desktop = Self {
            shared: Some(shared),
            view,
            icons,
            surface,
            list,
            layout: Layout::read(&file),
            file,
            _changes: (!changes.is_invalid()).then(|| unsafe { Owned::new(changes) }),
            monitors: Vec::new(),
            wallpaper: wallpaper::Loader::new(window),
            area,
            view_area: area,
            restoring: true,
            retries: 0,
            keys: Keys::register(window),
            _minimized: Minimized::hide(),
            root,
            _apartment: apartment,
            _pixels: pixels,
        };
        desktop.layout.apply(&desktop.icons);
        desktop.place(false);
        unsafe {
            SetWindowLongPtrW(window, GWLP_USERDATA, list.0 as isize);
            let _ = desktop.view.UIActivate(SVUIA_ACTIVATE_NOFOCUS.0 as u32);
            let _ = ShowWindow(surface, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                window,
                Some(HWND_BOTTOM),
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            SetTimer(Some(window), RESTORE, 250, None);
        }
        Ok(desktop)
    }

    fn retry(&mut self) {
        if self.retries < 4 {
            unsafe {
                SetTimer(Some(self.root.window), RETRY, 100 << self.retries, None);
            }
            self.retries += 1;
        }
    }

    fn place(&mut self, repaint_unchanged: bool) {
        let area = span();
        let displays = monitors();
        if !complete(area, &displays, unsafe { GetSystemMetrics(SM_CMONITORS) }) {
            self.retry();
            return;
        }
        if displays == self.monitors
            && area == self.area
            && self.retries == 0
            && occupies(self.root.window, area)
            && occupies(self.surface, self.view_area)
        {
            if repaint_unchanged {
                self.wallpaper.load(area, &displays);
                self.repaint();
            }
            return;
        }
        self.wallpaper.load(area, &displays);
        if !self.monitors.is_empty() || self.retries != 0 {
            self.layout.reload(&self.file);
            self.restoring = true;
            unsafe {
                SetTimer(Some(self.root.window), RESTORE, 250, None);
            }
        }
        self.monitors = displays;
        self.area = area;
        let surface = icon_area(area, &self.monitors);
        self.view_area = surface;
        super::note(format_args!("desktop {area:?}, icon grid {surface:?}"));
        let zones: Vec<RECT> = self
            .monitors
            .iter()
            .map(|screen| screen.work.moved(-surface.left, -surface.top).into())
            .collect();
        unsafe {
            let root = SetWindowPos(
                self.root.window,
                Some(HWND_BOTTOM),
                area.left,
                area.top,
                area.width(),
                area.height(),
                SWP_NOACTIVATE,
            );
            let view = SetWindowPos(
                self.surface,
                None,
                surface.left - area.left,
                surface.top - area.top,
                surface.width(),
                surface.height(),
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
            if root.is_err() || view.is_err() {
                self.retry();
                return;
            }
            if self.retries != 0 {
                let _ = KillTimer(Some(self.root.window), RETRY);
                self.retries = 0;
            }
            SendMessageW(
                self.list,
                LVM_SETWORKAREAS,
                Some(WPARAM(zones.len())),
                Some(LPARAM(zones.as_ptr() as isize)),
            );
            SendMessageW(self.list, LVM_SETBKCOLOR, None, Some(LPARAM(-1)));
            SendMessageW(self.list, LVM_SETTEXTBKCOLOR, None, Some(LPARAM(-1)));
            SendMessageW(self.list, LVM_SETTEXTCOLOR, None, Some(LPARAM(0xffffff)));
            let flags =
                LVS_EX_DOUBLEBUFFER | LVS_EX_TRANSPARENTBKGND | LVS_EX_TRANSPARENTSHADOWTEXT;
            SendMessageW(
                self.list,
                LVM_SETEXTENDEDLISTVIEWSTYLE,
                Some(WPARAM(flags as usize)),
                Some(LPARAM(flags as isize)),
            );
        }
        self.repaint();
    }

    // DefView and its transparent list share the wallpaper. Do not present
    // a list-only erase between a drop and the next idle WM_PAINT.
    fn repaint(&self) {
        self.paint_region(None);
    }

    fn paint_region(&self, region: Option<Rect>) {
        let bounds = region.map(RECT::from);
        unsafe {
            let _ = RedrawWindow(
                Some(self.root.window),
                bounds.as_ref().map(std::ptr::from_ref),
                None,
                RDW_ALLCHILDREN | RDW_ERASE | RDW_INVALIDATE | RDW_UPDATENOW,
            );
        }
    }

    fn save(&mut self) {
        if self.restoring || self.retries != 0 {
            return;
        }
        let _ = unsafe { self.view.SaveViewState() };
        let _ = self
            .layout
            .save(&self.file, &self.icons, self.view_area, &self.monitors);
    }

    fn timer(&mut self, timer: usize) {
        let window = self.root.window;
        let _ = unsafe { KillTimer(Some(window), timer) };
        match timer {
            SLIDE => self.wallpaper.load(self.area, &self.monitors),
            FRAME_READY => {
                if let Some(slide) = self.wallpaper.update() {
                    let _ = unsafe { KillTimer(Some(window), SLIDE) };
                    if slide != 0 {
                        unsafe {
                            SetTimer(Some(window), SLIDE, slide, None);
                        }
                    }
                    self.repaint();
                }
            }
            RESIZE | RETRY | SETTLED => self.place(timer != SETTLED),
            REPAIR => {
                if let Some(region) = super::trail::finish(window, self.list, self.area) {
                    self.paint_region(Some(region));
                    unsafe { SetTimer(Some(window), SAVE, 1200, None) };
                }
            }
            FIRST_GRID | RESTORE => {
                if self.retries != 0 {
                    return;
                }
                let early = timer == FIRST_GRID;
                let refreshed = !early && std::mem::take(&mut self.restoring);
                let moved = self
                    .layout
                    .restore(
                        &self.icons,
                        self.list,
                        self.view_area,
                        &self.monitors,
                        early,
                    )
                    .unwrap_or(false);
                if refreshed || moved {
                    self.repaint();
                }
            }
            SAVE => self.save(),
            VOLUMES | REFRESH => {
                self.save();
                self.layout.reload(&self.file);
                self.restoring = true;
                let _ = unsafe { self.view.Refresh() };
                unsafe {
                    SetTimer(Some(window), RESTORE, 250, None);
                }
            }
            _ => {}
        }
    }

    pub fn run(&mut self, stop: HANDLE) {
        let window = self.root.window;
        let _defaults = super::defaults::Watch::start();
        unsafe {
            let mut msg = MSG::default();
            let mut drag = None;
            let mut changes = changes::Changes::new(window, stop, REFRESH, SLIDE);
            while changes.wait(window) {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    if msg.hwnd == window {
                        match msg.message {
                            WORK_CHANGED => {
                                self.place(false);
                                // Both the view and the tray are ready at sign-in.
                                // Try the saved grid on the next idle turn, without
                                // postponing or replacing the normal settled pass.
                                if self.restoring {
                                    SetTimer(Some(window), FIRST_GRID, USER_TIMER_MINIMUM, None);
                                }
                                continue;
                            }
                            wallpaper::CHANGED => {
                                self.wallpaper.load(self.area, &self.monitors);
                                continue;
                            }
                            wallpaper::LOADED => {
                                self.timer(FRAME_READY);
                                continue;
                            }
                            WM_TIMER => {
                                self.timer(msg.wParam.0);
                                continue;
                            }
                            WM_HOTKEY => {
                                self.keys.perform(msg.wParam.0);
                                continue;
                            }
                            _ => {}
                        }
                    }
                    if msg.hwnd == self.list
                        && matches!(
                            msg.message,
                            WM_LBUTTONUP | WM_LBUTTONDOWN | WM_KEYUP | WM_MOUSEWHEEL
                        )
                    {
                        SetTimer(Some(window), SAVE, 1200, None);
                    }
                    match msg.message {
                        WM_LBUTTONDOWN => drag = Drag::begin(&msg, self.list, &self.icons),
                        WM_RBUTTONDOWN | WM_CANCELMODE | WM_KEYDOWN | WM_SYSKEYDOWN => drag = None,
                        _ => {}
                    }
                    if (WM_KEYFIRST..=WM_KEYLAST).contains(&msg.message)
                        && self.view.TranslateAccelerator(&msg) == S_OK
                    {
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    if drag.is_some()
                        && let Some(end) = Drag::released(&msg)
                        && let Some(start) = drag.take()
                        && start
                            .finish(end, self.list, &self.icons, self.view_area, &self.monitors)
                            .is_some()
                    {
                        self.repaint();
                        SetTimer(Some(window), SAVE, 1200, None);
                    }
                }
            }
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self._changes.take();
        self.shared.take();
        self.save();
        unsafe {
            SetWindowLongPtrW(self.root.window, GWLP_USERDATA, 0);
            let _ = RemoveWindowSubclass(self.list, Some(wallpaper::background), 2);
            let _ = RemoveWindowSubclass(self.surface, Some(wallpaper::background), 1);
            let _ = self.view.UIActivate(SVUIA_DEACTIVATE.0 as u32);
            let _ = self.view.DestroyViewWindow();
        }
    }
}

/// Namespace enumeration can finish long after the first paint. Listen only
/// to the list on this thread and coalesce bursts of additions and OLE moves.
unsafe extern "system" fn items_changed(
    _: HWINEVENTHOOK,
    event: u32,
    list: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if list.is_invalid() || object != OBJID_CLIENT.0 {
        return;
    }
    unsafe {
        let window = GetShellWindow();
        if window.is_invalid() || GetWindowLongPtrW(window, GWLP_USERDATA) != list.0 as isize {
            return;
        }
        if matches!(
            event,
            EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW | EVENT_OBJECT_REORDER
        ) {
            SetTimer(Some(window), RESTORE, 200, None);
        }
        if matches!(event, EVENT_OBJECT_LOCATIONCHANGE | EVENT_OBJECT_REORDER) {
            SetTimer(Some(window), SAVE, 1200, None);
        }
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_COPYDATA => {
                if let Some(uri) = tsuta_takeover::settings::request(l) {
                    if super::keys::offer_settings(&uri) {
                        return LRESULT(1);
                    }
                    let started = std::env::current_exe().and_then(|exe| {
                        std::process::Command::new(exe)
                            .args(["--windows-settings", &uri])
                            .spawn()
                    });
                    return LRESULT(started.is_ok() as isize);
                }
            }
            WM_CLOSE => return LRESULT(0),
            WM_QUERYENDSESSION => return LRESULT(1),
            WM_ENDSESSION if w.0 != 0 => {
                super::session_ends();
                PostQuitMessage(0);
            }
            // A nested shell menu or drag loop can dispatch a notification
            // before Desktop::run sees it. Timers survive until it returns.
            wallpaper::LOADED => {
                SetTimer(Some(window), FRAME_READY, USER_TIMER_MINIMUM, None);
                return LRESULT(0);
            }
            wallpaper::CHANGED => {
                SetTimer(Some(window), SLIDE, USER_TIMER_MINIMUM, None);
                return LRESULT(0);
            }
            WM_SETTINGCHANGE if w.0 == SPI_SETDESKWALLPAPER.0 as usize => {
                SetTimer(Some(window), SLIDE, USER_TIMER_MINIMUM, None);
                return LRESULT(0);
            }
            WM_POWERBROADCAST
                if matches!(w.0 as u32, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) =>
            {
                SetTimer(Some(window), SETTLED, 350, None);
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                SetTimer(Some(window), RESIZE, USER_TIMER_MINIMUM, None);
                SetTimer(Some(window), SETTLED, 350, None);
            }
            WORK_CHANGED | WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
                SetTimer(Some(window), RESIZE, USER_TIMER_MINIMUM, None);
            }
            WM_DEVICECHANGE if matches!(w.0, 0x8000 | 0x8004) => {
                SetTimer(Some(window), VOLUMES, 250, None);
            }
            _ if changes::changed(message, w, l) => {
                SetTimer(Some(window), REFRESH, 75, None);
                return LRESULT(0);
            }
            WM_SETFOCUS => {
                let list = HWND(GetWindowLongPtrW(window, GWLP_USERDATA) as _);
                if !list.is_invalid() {
                    let _ = SetFocus(Some(list));
                }
            }
            WM_ERASEBKGND => {
                return LRESULT(wallpaper::paint(HDC(w.0 as _)) as isize);
            }
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(window, &mut paint);
                wallpaper::paint(dc);
                let _ = EndPaint(window, &paint);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(window, message, w, l)
    }
}
