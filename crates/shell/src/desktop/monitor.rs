//! One virtual screen and one list with a work rectangle per monitor. This
//! lets the native desktop handle selection and OLE drags across displays.
use super::browser::{Browser, Shared};
use super::changes;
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
        let window = root.window;
        let browser: IShellBrowser = Browser {
            window: window.into(),
            state: home.join("desktop-view.dat"),
        }
        .into();
        let view: IShellView = unsafe { SHGetDesktopFolder()?.CreateViewObject(window)? };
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
        let shared = Shared::register(&view);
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
            keys: Keys::register(window),
            _minimized: Minimized::hide(),
            root,
            _apartment: apartment,
            _pixels: pixels,
        };
        desktop.layout.apply(&desktop.icons);
        desktop.place();
        unsafe {
            SetWindowLongPtrW(window, GWLP_USERDATA, list.0 as isize);
            let _ = desktop.view.UIActivate(SVUIA_ACTIVATE_NOFOCUS.0 as u32);
            let _ = ShowWindow(surface, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            SetTimer(Some(window), RESTORE, 250, None);
        }
        Ok(desktop)
    }

    fn place(&mut self) {
        let area = span();
        if area.is_empty() {
            return;
        }
        let displays = monitors();
        if !self.monitors.is_empty() && displays != self.monitors {
            self.layout = Layout::read(&self.file);
            unsafe {
                SetTimer(Some(self.root.window), RESTORE, 250, None);
            }
        }
        self.monitors = displays;
        self.area = area;
        self.wallpaper.load(area, &self.monitors);
        let zones: Vec<RECT> = self
            .monitors
            .iter()
            .map(|screen| screen.work.moved(-area.left, -area.top).into())
            .collect();
        unsafe {
            let _ = SetWindowPos(
                self.root.window,
                Some(HWND_BOTTOM),
                area.left,
                area.top,
                area.width(),
                area.height(),
                SWP_NOACTIVATE,
            );
            let _ = SetWindowPos(
                self.surface,
                None,
                0,
                0,
                area.width(),
                area.height(),
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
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
            let _ = RedrawWindow(
                Some(self.root.window),
                None,
                None,
                RDW_ALLCHILDREN | RDW_ERASE | RDW_INVALIDATE,
            );
        }
    }

    fn save(&mut self) {
        let _ = unsafe { self.view.SaveViewState() };
        let _ = self
            .layout
            .save(&self.file, &self.icons, self.area, &self.monitors);
    }

    fn timer(&mut self, timer: usize) {
        let window = self.root.window;
        let _ = unsafe { KillTimer(Some(window), timer) };
        match timer {
            SLIDE => self.wallpaper.load(self.area, &self.monitors),
            RESIZE => self.place(),
            RESTORE => {
                let _ = self.layout.restore(&self.icons, self.area, &self.monitors);
            }
            SAVE => self.save(),
            VOLUMES | REFRESH => {
                self.save();
                self.layout = Layout::read(&self.file);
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
        unsafe {
            let mut msg = MSG::default();
            let mut changes = changes::Changes::new(window, stop, REFRESH, SLIDE);
            while changes.wait(window) {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    if msg.hwnd == window {
                        match msg.message {
                            wallpaper::CHANGED => {
                                self.wallpaper.load(self.area, &self.monitors);
                                continue;
                            }
                            wallpaper::LOADED => {
                                if let Some(slide) = self.wallpaper.update() {
                                    let _ = KillTimer(Some(window), SLIDE);
                                    if slide != 0 {
                                        SetTimer(Some(window), SLIDE, slide, None);
                                    }
                                    let _ = RedrawWindow(
                                        Some(window),
                                        None,
                                        None,
                                        RDW_ALLCHILDREN | RDW_ERASE | RDW_INVALIDATE,
                                    );
                                }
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
                    if (WM_KEYFIRST..=WM_KEYLAST).contains(&msg.message)
                        && self.view.TranslateAccelerator(&msg) == S_OK
                    {
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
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
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED | WM_THEMECHANGED
            | WM_SYSCOLORCHANGE => {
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
