//! The lifetime of the Settings window, not that of the service or the shared frame host.
use super::{Process, process_of};
use crate::desktop::note;
use crate::system::programs::Id;
use crate::workspace::link::Identity;
use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWM_CLOAKED_APP, DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frame {
    window: HWND,
    owner: Id,
    content: HWND,
    settings: Id,
}

impl Frame {
    // A hosted view can recreate its child windows while loading a page. The
    // top-level frame and both process lifetimes, not the child HWND, own it.
    fn same_window(self, other: Self) -> bool {
        self.window == other.window && self.owner == other.owner && self.settings == other.settings
    }

    // SystemSettings can spend longer than the arrival interval as a top-level
    // window. Follow that exact client into its new frame, never a replacement
    // client, another settings process, or a frame visible before activation.
    fn reparented(self, before: &[HWND], roots: &[Frame]) -> Option<Self> {
        let host = new_frame(before, roots)?;
        (self.owner == self.settings
            && self.window == self.content
            && host.owner != self.owner
            && host.settings == self.settings
            && host.content == self.content
            && host.window != self.window)
            .then_some(host)
    }
}

fn visible(window: HWND) -> bool {
    if !unsafe { IsWindowVisible(window) }.as_bool() {
        return false;
    }
    if unsafe { IsIconic(window) }.as_bool() {
        return true;
    }
    let mut cloak = 0u32;
    let _ = unsafe { DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloak).cast(), 4) };
    // A suspended package may keep WS_VISIBLE. Minimizing or changing
    // virtual desktops, on the other hand, must not end the visit.
    cloak & DWM_CLOAKED_APP == 0
}

fn windows() -> Option<Vec<HWND>> {
    // EnumWindows is limited to desktop apps on Windows 8 and later.
    let mut seen = HashSet::new();
    let mut after = None;
    let mut found = Vec::new();
    while let Ok(window) = unsafe { FindWindowExW(None, after, None, None) } {
        if !seen.insert(window.0) {
            // The Z order changed under us. This is not a safe baseline.
            return None;
        }
        after = Some(window);
        if visible(window) && unsafe { GetWindow(window, GW_OWNER) }.is_err() {
            found.push(window);
        }
    }
    (!seen.is_empty()).then_some(found)
}

fn class(window: HWND, name: &str) -> bool {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(window, &mut buf) } as usize;
    buf[..n].iter().copied().eq(name.encode_utf16())
}

// FrameHost supplies the border and input windows. Only one other process
// may own visible content. Its image and creation time are checked below.
fn client(host: u32, children: &[(HWND, u32)]) -> Option<HWND> {
    let mut foreign = children.iter().copied().filter(|&(_, pid)| pid != host);
    let (window, app) = foreign.next()?;
    (app != 0 && foreign.all(|(_, pid)| pid == app)).then_some(window)
}

fn hosted(window: HWND, host: u32) -> Option<HWND> {
    unsafe extern "system" fn collect(child: HWND, data: LPARAM) -> BOOL {
        if unsafe { IsWindowVisible(child) }.as_bool() {
            // EnumChildWindows visits descendants synchronously.
            unsafe { (*(data.0 as *mut Vec<(HWND, u32)>)).push((child, process_of(child))) };
        }
        true.into()
    }
    let mut children = Vec::<(HWND, u32)>::new();
    let _ = unsafe {
        EnumChildWindows(
            Some(window),
            Some(collect),
            LPARAM(&raw mut children as isize),
        )
    };
    let child = client(host, &children)?;
    (unsafe { GetAncestor(child, GA_ROOT) } == window).then_some(child)
}

fn session(pid: u32) -> Option<u32> {
    let mut number = 0;
    unsafe { ProcessIdToSessionId(pid, &mut number) }.ok()?;
    (number != 0).then_some(number)
}

struct Images {
    settings: PathBuf,
    host: PathBuf,
    user: String,
    session: u32,
}

impl Images {
    fn system() -> Option<Self> {
        let explorer = crate::explorer::explorer()?;
        let directory = explorer.parent()?;
        Some(Self {
            settings: directory.join(r"ImmersiveControlPanel\SystemSettings.exe"),
            host: directory.join(r"System32\ApplicationFrameHost.exe"),
            user: Identity::own().ok()?.user,
            session: session(std::process::id())?,
        })
    }

    fn id(&self, window: HWND, path: &std::path::Path) -> Option<Id> {
        self.process_id(process_of(window), path)
    }

    fn process_id(&self, pid: u32, path: &std::path::Path) -> Option<Id> {
        let process = Process::open(pid)?;
        if !process
            .path()?
            .as_os_str()
            .eq_ignore_ascii_case(path.as_os_str())
            || session(pid) != Some(self.session)
            || self.user.is_empty()
            || Identity::of(process.0).ok()?.user != self.user
        {
            return None;
        }
        Some(Id {
            pid,
            started: process.started()?,
        })
    }

    fn frame(&self, window: HWND) -> Option<Frame> {
        if let Some(settings) = self.id(window, &self.settings) {
            return Some(Frame {
                window,
                owner: settings,
                content: window,
                settings,
            });
        }
        if !class(window, "ApplicationFrameWindow") {
            return None;
        }
        let owner = self.id(window, &self.host)?;
        let content = hosted(window, owner.pid)?;
        let settings = self.id(content, &self.settings)?;
        Some(Frame {
            window,
            owner,
            content,
            settings,
        })
    }

    fn frames(&self, windows: &[HWND]) -> Vec<Frame> {
        windows
            .iter()
            .filter_map(|&window| self.frame(window))
            .collect()
    }
}

fn new_frame(before: &[HWND], frames: &[Frame]) -> Option<Frame> {
    let [frame] = frames else { return None };
    (!before.contains(&frame.window)).then_some(*frame)
}

#[derive(Default)]
struct Arrival {
    app: Option<Id>,
    candidate: Option<(Frame, Instant)>,
}

impl Arrival {
    fn observe(
        &mut self,
        before: &[HWND],
        frames: &[Frame],
        now: Instant,
    ) -> Result<Option<Frame>, ()> {
        for frame in frames {
            if before.contains(&frame.window) || self.app.is_some_and(|id| id != frame.settings) {
                // A pre-existing frame or two different app instances make
                // the visit ambiguous. Never adopt one after the other goes.
                return Err(());
            }
            self.app = Some(frame.settings);
        }
        let Some(next) = new_frame(before, frames) else {
            // During activation a CoreWindow and its frame can both be
            // top-level. Wait until only one stable root remains.
            self.candidate = None;
            return Ok(None);
        };
        if let Some((old, when)) = self.candidate
            && old.same_window(next)
        {
            return Ok((now.duration_since(when) >= Duration::from_millis(300)).then_some(next));
        }
        self.candidate = Some((next, now));
        Ok(None)
    }
}

pub struct SettingsVisit {
    images: Option<Images>,
    frame: Option<Frame>,
    before: Vec<HWND>,
}

impl SettingsVisit {
    /// Only a new Settings server belonging to the desktop user counts.
    /// Do not confuse a server that is waiting for Explorer with a shown page.
    pub(crate) fn pending(pid: u32, since: u64) -> Option<Id> {
        let images = Images::system()?;
        let app = images.process_id(pid, &images.settings)?;
        (app.started >= since && images.frames(&windows()?).is_empty()).then_some(app)
    }

    /// Take the baseline immediately before dispatch. A reused or ambiguous
    /// window belongs to the user, even if activation navigated it to a new page.
    pub fn open(uri: &str, current: impl Fn() -> bool) -> io::Result<Self> {
        let mut visit = Self {
            images: Images::system(),
            frame: None,
            before: Vec::new(),
        };
        let before = visit.images.as_ref().and_then(|images| {
            // The companion bar and Explorer can reorder windows while a
            // snapshot is in progress. Retry only incomplete pre-launch scans.
            for _ in 0..5 {
                if let Some(roots) = windows() {
                    return images.frames(&roots).is_empty().then_some(roots);
                }
                std::thread::sleep(Duration::from_millis(35));
            }
            None
        });
        note(format_args!(
            "Settings baseline available={}",
            before.is_some()
        ));
        if !current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        tsuta_takeover::settings::launch(uri)?;
        if let (Some(images), Some(before)) = (&visit.images, before) {
            let started = Instant::now();
            let mut arrival = Arrival::default();
            while current() && started.elapsed() < Duration::from_secs(8) {
                if let Some(roots) = windows() {
                    let frames = images.frames(&roots);
                    match arrival.observe(&before, &frames, Instant::now()) {
                        Ok(Some(frame)) => {
                            visit.frame = Some(frame);
                            visit.before = before;
                            break;
                        }
                        Ok(None) => {}
                        Err(()) => {
                            note(
                                "Settings activation reused a window or involved multiple processes",
                            );
                            break;
                        }
                    }
                } else {
                    arrival.candidate = None;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        note(format_args!("Settings tracked {:?}", visit.frame));
        Ok(visit)
    }

    pub fn tracked(&self) -> bool {
        self.frame.is_some()
    }

    /// Even if the app detached, its host frame can still be on screen.
    pub fn disappeared(&self) -> bool {
        self.frame.is_some_and(|frame| {
            !visible(frame.window)
                || (frame.owner == frame.settings
                    && !visible(unsafe { GetAncestor(frame.window, GA_ROOT) }))
        })
    }

    pub fn clear(&self) -> bool {
        (!self.tracked() || self.disappeared())
            && self.images.as_ref().is_none_or(|images| {
                windows().is_some_and(|roots| images.frames(&roots).is_empty())
            })
    }

    /// Revalidate both processes and their windows just before the request.
    /// Leave a disabled frame alone while a modal question is being answered.
    pub fn request_close(&self) -> bool {
        let (Some(images), Some(frame)) = (&self.images, self.frame) else {
            return false;
        };
        let reparented = unsafe { GetAncestor(frame.window, GA_ROOT) } != frame.window;
        let frame = if reparented {
            let Some(roots) = windows() else { return false };
            let Some(host) = frame.reparented(&self.before, &images.frames(&roots)) else {
                return false;
            };
            host
        } else {
            frame
        };
        let window = frame.window;
        // Pin both PIDs across the last identity check and the post.
        let (Some(_host), Some(_app)) = (
            Process::open(frame.owner.pid),
            Process::open(frame.settings.pid),
        ) else {
            return false;
        };
        let current = images.frame(window);
        let Some(live) = current.filter(|live| {
            frame.same_window(*live) && (!reparented || live.content == frame.content)
        }) else {
            note(format_args!("Settings frame changed {current:?}"));
            return false;
        };
        if !visible(window)
            || !unsafe { IsWindowEnabled(window) }.as_bool()
            || unsafe { GetAncestor(window, GA_ROOT) } != window
            || unsafe { GetWindow(window, GW_OWNER) }.is_ok()
            || process_of(live.content) != frame.settings.pid
            || unsafe { GetAncestor(live.content, GA_ROOT) } != window
            || process_of(window) != frame.owner.pid
        {
            note("Settings close skipped: window not ready or no longer the root");
            return false;
        }
        let sent = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok();
        note(format_args!("Settings close posted={sent}"));
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_host_with_no_app_or_several_apps_is_not_a_target() {
        let border = (HWND(1usize as _), 20);
        let content = (HWND(2usize as _), 21);
        let nested = (HWND(3usize as _), 21);
        let other = (HWND(4usize as _), 22);
        assert_eq!(client(20, &[border]), None);
        assert_eq!(client(20, &[border, content, nested]), Some(content.0));
        assert_eq!(client(20, &[content, other]), None);
        assert_eq!(client(20, &[(content.0, 0)]), None);
    }

    #[test]
    fn only_one_new_settings_frame_can_belong_to_a_visit() {
        let frame = Frame {
            window: HWND(4usize as _),
            owner: Id {
                pid: 11,
                started: 100,
            },
            content: HWND(5usize as _),
            settings: Id {
                pid: 12,
                started: 101,
            },
        };
        let other = Frame {
            window: HWND(7usize as _),
            ..frame
        };
        assert_eq!(new_frame(&[], &[]), None);
        assert_eq!(new_frame(&[frame.window], &[frame]), None);
        assert_eq!(new_frame(&[], &[frame, other]), None);
        assert_eq!(new_frame(&[other.window], &[frame]), Some(frame));
    }

    #[test]
    fn wait_for_one_host_after_reparenting_and_recheck_the_live_client() {
        let start = Instant::now();
        let app = Id {
            pid: 71,
            started: 80,
        };
        let core = Frame {
            window: HWND(1usize as _),
            owner: app,
            content: HWND(1usize as _),
            settings: app,
        };
        let host = Frame {
            window: HWND(2usize as _),
            owner: Id {
                pid: 42,
                started: 66,
            },
            ..core
        };
        let refreshed = Frame {
            content: HWND(3usize as _),
            ..host
        };
        assert_eq!(core.reparented(&[], &[host]), Some(host));
        assert_eq!(core.reparented(&[host.window], &[host]), None);
        assert_eq!(core.reparented(&[], &[host, core]), None);
        assert_eq!(core.reparented(&[], &[refreshed]), None);
        assert_eq!(host.reparented(&[], &[core]), None);
        let reused = Frame {
            settings: Id { started: 81, ..app },
            ..host
        };
        assert_eq!(core.reparented(&[], &[reused]), None);
        let mut seen = Arrival::default();
        for (ms, current) in [
            (0, &[core][..]),
            (100, &[host, core]),
            (200, &[host]),
            (430, &[refreshed]),
        ] {
            assert_eq!(
                seen.observe(&[], current, start + Duration::from_millis(ms)),
                Ok(None)
            );
        }
        assert_eq!(
            seen.observe(&[], &[refreshed], start + Duration::from_millis(530)),
            Ok(Some(refreshed))
        );
        assert!(host.same_window(refreshed));
        for changed in [
            core,
            Frame {
                owner: Id {
                    started: 77,
                    ..host.owner
                },
                ..host
            },
            Frame {
                settings: Id { started: 85, ..app },
                ..host
            },
        ] {
            assert!(!host.same_window(changed));
        }
        assert!(seen.observe(&[host.window], &[host], start).is_err());
        let other = Frame {
            settings: Id {
                pid: 100,
                started: 90,
            },
            ..host
        };
        assert!(seen.observe(&[], &[other], start).is_err());
    }
}
