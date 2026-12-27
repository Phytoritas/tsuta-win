//! The lifetime of the Settings window, not that of the service or the shared frame host.
use super::{Process, process_of};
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
        let pid = process_of(window);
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

pub struct SettingsVisit {
    images: Option<Images>,
    frame: Option<Frame>,
}

impl SettingsVisit {
    /// Take the baseline immediately before dispatch. A reused or ambiguous
    /// window belongs to the user, even if activation navigated it to a new page.
    pub fn open(uri: &str, current: impl Fn() -> bool) -> io::Result<Self> {
        let mut visit = Self {
            images: Images::system(),
            frame: None,
        };
        let before = visit.images.as_ref().and_then(|images| {
            let roots = windows()?;
            images.frames(&roots).is_empty().then_some(roots)
        });
        if !current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        tsuta_takeover::settings::launch(uri)?;
        if let (Some(images), Some(before)) = (&visit.images, before) {
            let started = Instant::now();
            let mut candidate = None;
            while current() && started.elapsed() < Duration::from_secs(8) {
                if let Some(roots) = windows() {
                    let frames = images.frames(&roots);
                    let next = new_frame(&before, &frames);
                    // A CoreWindow may still be moving into its host on launch.
                    if !frames.is_empty() && (next.is_none() || next == candidate) {
                        visit.frame = next;
                        break;
                    }
                    candidate = next;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        Ok(visit)
    }

    pub fn tracked(&self) -> bool {
        self.frame.is_some()
    }

    /// Even if the app detached, its host frame can still be on screen.
    pub fn disappeared(&self) -> bool {
        self.frame.is_some_and(|frame| !visible(frame.window))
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
        let window = frame.window;
        // Pin both PIDs across the last identity check and the post.
        let (Some(_host), Some(_app)) = (
            Process::open(frame.owner.pid),
            Process::open(frame.settings.pid),
        ) else {
            return false;
        };
        if images.frame(window) != Some(frame)
            || !visible(window)
            || !unsafe { IsWindowEnabled(window) }.as_bool()
            || unsafe { GetAncestor(window, GA_ROOT) } != window
            || unsafe { GetWindow(window, GW_OWNER) }.is_ok()
            || process_of(frame.content) != frame.settings.pid
            || process_of(window) != frame.owner.pid
        {
            return false;
        }
        unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok()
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
}
