//! Temporarily clip a verified file window, without hiding it from the
//! browser, changing modality, moving it or disturbing its maximized state.
//! The system owns a successful region. A custom region is never replaced.
use crate::WindowId;
use crate::windows::{Process, top_windows};
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const MARK: PCWSTR = w!("Tsuta.Win.FileWindow");
const LAYER: PCWSTR = w!("Tsuta.Win.FileWindow.Layer");
static OWNER: OnceLock<usize> = OnceLock::new();

// Window properties disappear with the HWND. Include the shell's lifetime
// so a retiring watcher cannot reveal a new instance's picker.
fn token(pid: u32, started: u64) -> usize {
    ((started.rotate_left(19) ^ u64::from(pid)) as usize).clamp(1, usize::MAX - 1)
}

/// Never leave a window clipped without an independent process able to
/// restore it. Reuse the desktop / taskbar watcher when already running.
pub(crate) fn prepare(home: &Path) -> bool {
    let pid = std::process::id();
    let Some(started) = Process::open(pid).and_then(|p| p.started()) else {
        return false;
    };
    if !crate::desktop::active()
        && (!std::env::current_exe().is_ok_and(|p| {
            p.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("tsuta-win.exe"))
        }) || crate::bars::taskbar::watch(home, pid, started).is_err())
    {
        return false;
    }
    OWNER.get_or_init(|| token(pid, started));
    true
}

fn marked(w: HWND, tag: usize) -> bool {
    unsafe { GetPropW(w, MARK).0 as usize == tag }
}

fn region(w: HWND) -> Option<GDI_REGION_TYPE> {
    unsafe {
        let rgn = CreateRectRgn(0, 0, 0, 0);
        if rgn.is_invalid() {
            return None;
        }
        let kind = GetWindowRgn(w, rgn);
        let _ = DeleteObject(rgn.into());
        Some(kind)
    }
}

fn empty(w: HWND) -> bool {
    region(w) == Some(NULLREGION)
}

// Across input queues SetWindowRgn can return before the receiving
// thread has applied the change. Wait only on the handoff worker.
fn settled(w: HWND, tag: usize, clipped: bool) -> bool {
    let end = Instant::now() + Duration::from_millis(180);
    while marked(w, tag) {
        if empty(w) == clipped {
            return true;
        }
        if Instant::now() >= end {
            break;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    false
}

// Explorer can paint a solid frame even while the empty region excludes all
// input. Use opacity as a second guard on new Explorer windows only. Record
// ownership before the change so the independent watcher can undo it too.
fn soften(w: HWND, tag: usize) {
    unsafe {
        let style = GetWindowLongW(w, GWL_EXSTYLE) as u32;
        if style & WS_EX_LAYERED.0 != 0
            || GetClassLongW(w, GCL_STYLE) & (CS_OWNDC | CS_CLASSDC).0 != 0
            || !marked(w, tag)
            || !GetPropW(w, LAYER).is_invalid()
            || SetPropW(w, LAYER, Some(HANDLE(tag as *mut _))).is_err()
        {
            return;
        }
        SetWindowLongW(w, GWL_EXSTYLE, (style | WS_EX_LAYERED.0) as i32);
        if marked(w, tag)
            && GetPropW(w, LAYER).0 as usize == tag
            && SetLayeredWindowAttributes(w, Default::default(), 0, LWA_ALPHA).is_err()
        {
            restore_layer(w, tag);
        }
    }
}

fn restore_layer(w: HWND, tag: usize) {
    unsafe {
        if !marked(w, tag) || GetPropW(w, LAYER).0 as usize != tag {
            return;
        }
        // Keep unrelated style changes and never clear opacity set by the owner.
        let style = GetWindowLongW(w, GWL_EXSTYLE) as u32;
        let (mut alpha, mut flags) = (0, LWA_ALPHA);
        if style & WS_EX_LAYERED.0 != 0
            && (GetLayeredWindowAttributes(w, None, Some(&mut alpha), Some(&mut flags)).is_err()
                || (flags == LWA_ALPHA && alpha == 0))
            && marked(w, tag)
        {
            SetWindowLongW(w, GWL_EXSTYLE, (style & !WS_EX_LAYERED.0) as i32);
            if GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0 != 0 && marked(w, tag) {
                let _ = SetLayeredWindowAttributes(w, Default::default(), 255, LWA_ALPHA);
            }
        }
        if marked(w, tag) {
            let _ = RemovePropW(w, LAYER);
        }
    }
}

fn restore(w: HWND, tag: usize) {
    unsafe {
        if !marked(w, tag) {
            return;
        }
        restore_layer(w, tag);
        // A decoration change on first show can race the first reset. Retry
        // only while both the marker and our exact empty region survive.
        for _ in 0..3 {
            if !marked(w, tag) {
                return;
            }
            if !empty(w)
                || (SetWindowRgn(w, None, IsWindowVisible(w).as_bool()) != 0
                    && settled(w, tag, false))
            {
                if marked(w, tag) {
                    let _ = RemovePropW(w, MARK);
                }
                return;
            }
        }
    }
}

/// Runs after the watched process exits, including during a crash.
pub(crate) fn recover(pid: u32, started: u64) {
    let tag = token(pid, started);
    for w in top_windows() {
        restore(w, tag);
    }
}

pub(crate) struct Clip {
    id: WindowId,
    tag: usize,
}

impl Clip {
    pub fn folder(id: WindowId) -> Option<Self> {
        let clip = Self::new(id)?;
        soften(id.handle(), clip.tag);
        Some(clip)
    }

    pub fn new(id: WindowId) -> Option<Self> {
        if !crate::desktop::active() && !crate::bars::taskbar::watcher_alive() {
            return None;
        }
        Self::claim(id, *OWNER.get()?)
    }

    fn claim(id: WindowId, tag: usize) -> Option<Self> {
        let w = id.handle();
        unsafe {
            if GetAncestor(w, GA_ROOT) != w
                || IsHungAppWindow(w).as_bool()
                || !GetPropW(w, MARK).is_invalid()
                || region(w) != Some(RGN_ERROR)
            {
                return None;
            }
            SetPropW(w, MARK, Some(HANDLE(tag as *mut _))).ok()?;
            let clip = Self { id, tag };
            clip.ensure().then_some(clip)
        }
    }

    /// Explorer can reset its frame to the default region during its
    /// initial layout. Repair only a default frame on our marked HWND,
    /// never another app's shape or a reused window.
    pub fn ensure(&self) -> bool {
        let w = self.id.handle();
        let tag = self.tag;
        if !marked(w, tag) {
            return false;
        }
        match region(w) {
            Some(NULLREGION) => return true,
            Some(RGN_ERROR) => {}
            _ => return false,
        }
        unsafe {
            let rgn = CreateRectRgn(0, 0, 0, 0);
            if rgn.is_invalid() {
                return false;
            }
            if !marked(w, tag) || SetWindowRgn(w, Some(rgn), IsWindowVisible(w).as_bool()) == 0 {
                let _ = DeleteObject(rgn.into());
                return false;
            }
            if !settled(w, tag, true) {
                // Undo a still-queued request as well.
                if marked(w, tag) && region(w) == Some(RGN_ERROR) {
                    SetWindowRgn(w, None, IsWindowVisible(w).as_bool());
                }
                return false;
            }
            true
        }
    }

    pub fn active(&self) -> bool {
        marked(self.id.handle(), self.tag) && empty(self.id.handle())
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        restore(self.id.handle(), self.tag);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::tests::TestWindow;

    fn ready(title: &str) -> TestWindow {
        let window = TestWindow::new(title);
        // The fixture signals creation just before its message loop starts.
        unsafe {
            SendMessageW(window.id.handle(), WM_NULL, None, None);
        }
        window
    }

    #[test]
    fn explorer_opacity_follows_the_same_recovery_token_as_the_region() {
        let window = ready("temporary frame");
        let w = window.id.handle();
        let initial = unsafe { GetWindowLongW(w, GWL_EXSTYLE) };
        let clip = Clip::claim(window.id, 70).unwrap();
        soften(w, 70);
        restore(w, 69);
        let mut alpha = 255;
        unsafe { GetLayeredWindowAttributes(w, None, Some(&mut alpha), None) }.unwrap();
        assert_eq!(alpha, 0);
        restore(w, 70);
        assert_eq!(unsafe { GetWindowLongW(w, GWL_EXSTYLE) }, initial);
        assert!(unsafe { GetPropW(w, LAYER) }.is_invalid());
        assert!(!clip.active());
    }

    #[test]
    fn preexisting_opacity_is_preserved() {
        let window = ready("owner opacity");
        let w = window.id.handle();
        unsafe {
            let style = GetWindowLongW(w, GWL_EXSTYLE);
            SetWindowLongW(w, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as i32);
            SetLayeredWindowAttributes(w, Default::default(), 178, LWA_ALPHA).unwrap();
        }
        let clip = Clip::claim(window.id, 73).unwrap();
        soften(w, 73);
        drop(clip);
        let mut alpha = 0;
        unsafe { GetLayeredWindowAttributes(w, None, Some(&mut alpha), None) }.unwrap();
        assert_eq!(alpha, 178);
    }

    #[test]
    fn clip_keeps_the_owner_visible_and_is_reversible_only_by_its_owner() {
        let window = ready("clip lifetime");
        let w = window.id.handle();
        let clip = Clip::claim(window.id, 71).unwrap();
        assert!(unsafe { IsWindowVisible(w) }.as_bool());
        assert!(Clip::claim(window.id, 72).is_none());
        restore(w, 72);
        assert!(clip.active());
        drop(clip);
        assert_eq!(region(w), Some(RGN_ERROR));
        assert!(!marked(w, 71));
    }

    #[test]
    fn initial_frame_reset_is_repaired_only_while_marked() {
        let window = ready("clip frame reset");
        let w = window.id.handle();
        let tag = token(72, 17);
        let clip = Clip::claim(window.id, tag).unwrap();
        assert_ne!(unsafe { SetWindowRgn(w, None, true) }, 0);
        assert!(settled(w, tag, false));
        assert!(clip.ensure());
        assert!(clip.active());
        restore(w, tag);
        assert!(!clip.ensure());
        assert_eq!(region(w), Some(RGN_ERROR));
    }

    #[test]
    fn an_app_custom_region_is_not_overwritten_even_on_recovery() {
        let window = ready("clip custom");
        let w = window.id.handle();
        let tag = token(72, 16);
        let clip = Clip::claim(window.id, tag).unwrap();
        unsafe {
            assert_ne!(SetWindowRgn(w, Some(CreateRectRgn(0, 0, 55, 55)), true), 0);
        }
        assert!(settled(w, tag, false));
        assert!(!clip.ensure());
        restore(w, tag);
        drop(clip);
        assert!(Clip::claim(window.id, tag).is_none());
        assert_eq!(region(w), Some(SIMPLEREGION));
    }
}
