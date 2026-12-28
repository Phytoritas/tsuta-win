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

/// A maximized file picker keeps WS_VISIBLE while Trellis is in front.
/// It must not make a monitor look like it is running a full-screen app.
pub(crate) fn covered(w: HWND) -> bool {
    OWNER
        .get()
        .is_some_and(|&tag| marked(w, tag) && (empty(w) || transparent(w, tag)))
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

// DWM can paint the original window frame even when the empty region excludes
// all input. Use opacity as a second guard on newly identified file windows.
// Record ownership before the change so the independent watcher can undo it too.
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

// A reset of a layered window may replace the empty region with a complex
// one. Do not overwrite that shape. Only our own, still fully transparent
// layer also covers the window, independently of its region.
fn transparent(w: HWND, tag: usize) -> bool {
    let (mut alpha, mut flags) = (255, LWA_ALPHA);
    unsafe {
        GetPropW(w, LAYER).0 as usize == tag
            && GetWindowLongW(w, GWL_EXSTYLE) as u32 & WS_EX_LAYERED.0 != 0
            && GetLayeredWindowAttributes(w, None, Some(&mut alpha), Some(&mut flags)).is_ok()
            && flags == LWA_ALPHA
            && alpha == 0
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
    pub fn new(id: WindowId) -> Option<Self> {
        if !crate::desktop::active() && !crate::bars::taskbar::watcher_alive() {
            return None;
        }
        Self::claim(id, *OWNER.get()?, true)
    }

    fn claim(id: WindowId, tag: usize, opacity: bool) -> Option<Self> {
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
            clip.apply(opacity).then_some(clip)
        }
    }

    /// Windows can reset its frame to the default region during its
    /// initial layout. Repair only a default frame on our marked HWND,
    /// never another app's shape or a reused window.
    pub fn ensure(&self) -> bool {
        self.apply(false)
    }

    fn apply(&self, opacity: bool) -> bool {
        let w = self.id.handle();
        let tag = self.tag;
        if !marked(w, tag) {
            return false;
        }
        match region(w) {
            Some(NULLREGION) => return true,
            // Repair a reset even if opacity still guards the pixels. A
            // subsequent style reset must not expose a clickable frame.
            Some(RGN_ERROR) => {}
            _ => return transparent(w, tag),
        }
        unsafe {
            let rgn = CreateRectRgn(0, 0, 0, 0);
            if rgn.is_invalid() {
                return transparent(w, tag);
            }
            if !marked(w, tag) || SetWindowRgn(w, Some(rgn), IsWindowVisible(w).as_bool()) == 0 {
                let _ = DeleteObject(rgn.into());
                return marked(w, tag) && transparent(w, tag);
            }
            // The target may not process the queued region until after its
            // first paint. Guard that interval, not just later repaints.
            if opacity {
                soften(w, tag);
            }
            if !settled(w, tag, true) {
                // Undo a still-queued request as well.
                if marked(w, tag) && region(w) == Some(RGN_ERROR) {
                    SetWindowRgn(w, None, IsWindowVisible(w).as_bool());
                }
                return marked(w, tag) && transparent(w, tag);
            }
            true
        }
    }

    /// Before presenting a second dialog the original must have stopped
    /// accepting pointer input, not just painting. Fail back to the original
    /// if it has acquired its own shape in the meantime.
    pub fn ready_for_picker(&self) -> bool {
        let w = self.id.handle();
        self.ensure() && marked(w, self.tag) && empty(w)
    }

    pub fn active(&self) -> bool {
        let w = self.id.handle();
        marked(w, self.tag) && (empty(w) || transparent(w, self.tag))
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

    #[test]
    fn file_window_opacity_follows_the_same_recovery_token_as_the_region() {
        let window = TestWindow::unframed("temporary frame");
        let w = window.id.handle();
        let initial = unsafe { GetWindowLongW(w, GWL_EXSTYLE) };
        let clip = Clip::claim(window.id, 70, true).unwrap();
        restore(w, 69);
        let mut alpha = 255;
        unsafe { GetLayeredWindowAttributes(w, None, Some(&mut alpha), None) }.unwrap();
        assert_eq!(alpha, 0);
        // A frame reset must not show a native file dialog behind Trellis.
        window.reset_frame();
        assert_eq!(region(w), Some(RGN_ERROR));
        alpha = 255;
        unsafe { GetLayeredWindowAttributes(w, None, Some(&mut alpha), None) }.unwrap();
        assert_eq!(alpha, 0);
        assert!(clip.ensure());
        assert!(clip.active());
        assert!(clip.ready_for_picker());
        assert!(empty(w));
        assert!(transparent(w, 70));
        assert!(!transparent(w, 69));
        restore(w, 70);
        assert_eq!(unsafe { GetWindowLongW(w, GWL_EXSTYLE) }, initial);
        assert!(unsafe { GetPropW(w, LAYER) }.is_invalid());
        assert!(!clip.active());
    }

    #[test]
    fn a_layer_changed_by_the_owner_no_longer_covers_the_window() {
        let window = TestWindow::unframed("owner took the layer");
        let w = window.id.handle();
        let clip = Clip::claim(window.id, 74, true).unwrap();
        window.reset_frame();
        unsafe { SetLayeredWindowAttributes(w, Default::default(), 178, LWA_ALPHA) }.unwrap();
        assert!(!transparent(w, 74));
        assert!(!clip.active());
        drop(clip);
        let mut alpha = 0;
        unsafe { GetLayeredWindowAttributes(w, None, Some(&mut alpha), None) }.unwrap();
        assert_eq!(alpha, 178);
    }

    #[test]
    fn preexisting_opacity_is_preserved() {
        let window = TestWindow::unframed("owner opacity");
        let w = window.id.handle();
        unsafe {
            let style = GetWindowLongW(w, GWL_EXSTYLE);
            SetWindowLongW(w, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as i32);
            SetLayeredWindowAttributes(w, Default::default(), 178, LWA_ALPHA).unwrap();
        }
        let clip = Clip::claim(window.id, 73, true).unwrap();
        drop(clip);
        let mut alpha = 0;
        unsafe { GetLayeredWindowAttributes(w, None, Some(&mut alpha), None) }.unwrap();
        assert_eq!(alpha, 178);
    }

    #[test]
    fn clip_keeps_the_owner_visible_and_is_reversible_only_by_its_owner() {
        let window = TestWindow::unframed("clip lifetime");
        let w = window.id.handle();
        let clip = Clip::claim(window.id, 71, false).unwrap();
        assert!(unsafe { IsWindowVisible(w) }.as_bool());
        assert!(Clip::claim(window.id, 72, false).is_none());
        restore(w, 72);
        assert!(clip.active());
        drop(clip);
        assert_eq!(region(w), Some(RGN_ERROR));
        assert!(!marked(w, 71));
    }

    #[test]
    fn initial_frame_reset_is_repaired_only_while_marked() {
        let window = TestWindow::unframed("clip frame reset");
        let w = window.id.handle();
        let tag = token(72, 17);
        let clip = Clip::claim(window.id, tag, false).unwrap();
        window.reset_frame();
        assert_eq!(region(w), Some(RGN_ERROR));
        assert!(clip.ensure());
        assert!(clip.active());
        restore(w, tag);
        assert!(!clip.ensure());
        assert_eq!(region(w), Some(RGN_ERROR));
    }

    #[test]
    fn a_new_frame_shape_survives_our_opacity_guard_and_recovery() {
        let window = TestWindow::unframed("changing frame");
        let w = window.id.handle();
        let tag = token(73, 12);
        let clip = Clip::claim(window.id, tag, true).unwrap();
        // Simulate a non-rectangular frame installed after the first paint.
        unsafe {
            assert_ne!(
                SetWindowRgn(w, Some(CreateRoundRectRgn(0, 0, 80, 80, 16, 16)), true),
                0
            );
        }
        assert!(settled(w, tag, false));
        assert_eq!(region(w), Some(COMPLEXREGION));
        assert!(clip.ensure() && clip.active());
        assert!(!clip.ready_for_picker());
        assert_eq!(region(w), Some(COMPLEXREGION));
        drop(clip);
        assert_eq!(region(w), Some(COMPLEXREGION));
        assert!(!transparent(w, tag));
        assert!(!marked(w, tag));
    }

    #[test]
    fn an_app_custom_region_is_not_overwritten_even_on_recovery() {
        let window = TestWindow::unframed("clip custom");
        let w = window.id.handle();
        let tag = token(72, 16);
        let clip = Clip::claim(window.id, tag, false).unwrap();
        unsafe {
            assert_ne!(SetWindowRgn(w, Some(CreateRectRgn(0, 0, 55, 55)), true), 0);
        }
        assert!(settled(w, tag, false));
        assert!(!clip.ensure());
        restore(w, tag);
        drop(clip);
        assert!(Clip::claim(window.id, tag, true).is_none());
        assert_eq!(region(w), Some(SIMPLEREGION));
    }
}
