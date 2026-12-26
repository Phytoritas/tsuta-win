//! Moves windows of other programs without waiting for them, and remembers where they were.

use super::layout::Smallest;
use crate::monitors::{Monitor, monitor_of, monitors};
use crate::windows::{process_of, seen_frame};
use crate::{Rect, WindowId};
use std::time::Duration;
use windows::Win32::Foundation::{
    CloseHandle, E_FAIL, ERROR_ACCESS_DENIED, HANDLE, HWND, LPARAM, POINT, RECT, WPARAM,
};
use windows::Win32::Security::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Result;

const HOW: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(
    SWP_NOACTIVATE.0 | SWP_NOZORDER.0 | SWP_NOOWNERZORDER.0 | SWP_ASYNCWINDOWPOS.0,
);

/// The invisible edges around a window, where the mouse can already grab it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Edges {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Edges {
    /// Those of a window that has none at the moment, because it is minimized or maximized.
    fn usual(window: HWND, dpi: u32) -> Edges {
        if is_fixed(window) {
            return Edges::default();
        }
        let size = |which| unsafe { GetSystemMetricsForDpi(which, dpi) };
        let edge = size(SM_CXSIZEFRAME) + size(SM_CXPADDEDBORDER) - size(SM_CXBORDER);
        Edges {
            left: edge,
            top: 0,
            right: edge,
            bottom: edge,
        }
    }

    pub fn between(whole: Rect, seen: Rect) -> Edges {
        let edges = Edges {
            left: seen.left - whole.left,
            top: seen.top - whole.top,
            right: whole.right - seen.right,
            bottom: whole.bottom - seen.bottom,
        };
        // A window that is just being moved can give numbers that make no sense.
        let sizes = [edges.left, edges.top, edges.right, edges.bottom];
        if sizes.iter().all(|size| (0..64).contains(size)) {
            edges
        } else {
            Edges::default()
        }
    }

    /// The edges on a monitor with another resolution.
    pub fn at(self, from: u32, to: u32) -> Edges {
        let size =
            |edge: i32| (f64::from(edge) * f64::from(to) / f64::from(from.max(1))).round() as i32;
        Edges {
            left: size(self.left),
            top: size(self.top),
            right: size(self.right),
            bottom: size(self.bottom),
        }
    }

    /// The whole window that shows this frame.
    pub fn around(self, seen: Rect) -> Rect {
        Rect {
            left: seen.left - self.left,
            top: seen.top - self.top,
            right: seen.right + self.right,
            bottom: seen.bottom + self.bottom,
        }
    }

    fn within(self, whole: Rect) -> Rect {
        Rect {
            left: whole.left + self.left,
            top: whole.top + self.top,
            right: whole.right - self.right,
            bottom: whole.bottom - self.bottom,
        }
    }
}

/// Where a window was, to bring it back there.
#[derive(Clone, Debug)]
pub(crate) struct Before {
    window: WindowId,
    process: u32,
    placement: WINDOWPLACEMENT,
    monitor: Option<Monitor>,
    whole: Rect,
    dpi: u32,
}

impl Before {
    pub fn of(window: WindowId, all: &[Monitor]) -> Option<Before> {
        let handle = window.handle();
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        unsafe { GetWindowPlacement(handle, &mut placement) }.ok()?;
        let process = process_of(handle);
        Some(Before {
            window,
            process,
            placement,
            monitor: all
                .iter()
                .find(|one| one.handle == monitor_of(handle))
                .cloned(),
            whole: whole(handle)?,
            dpi: unsafe { GetDpiForWindow(handle) },
        })
    }

    /// The number of a window can belong to another one meanwhile.
    pub fn is_same(&self) -> bool {
        process_of(self.window.handle()) == self.process
    }

    pub fn restore(&self) -> Result<()> {
        let window = self.window.handle();
        let now = monitors();
        let changed = self.monitor.as_ref().and_then(|saved| {
            let target = crate::monitors::same_monitor(&now, saved)?;
            (target.work != saved.work).then_some((saved, target))
        });
        let state = SHOW_WINDOW_CMD(self.placement.showCmd as _);
        if state != SW_SHOWNORMAL {
            let mut placement = self.placement;
            if let Some((from, to)) = changed {
                placement.rcNormalPosition =
                    carried_normal(placement.rcNormalPosition.into(), from, to).into();
            }
            placement.flags |= WPF_ASYNCWINDOWPLACEMENT;
            if state == SW_SHOWMINIMIZED {
                placement.showCmd = SW_SHOWMINNOACTIVE.0 as _;
            }
            return unsafe { SetWindowPlacement(window, &placement) };
        }
        let wanted = changed.map_or(self.whole, |(from, to)| {
            self.whole.carried(&from.work, &to.work)
        });
        unsafe { move_to(window, wanted)? };
        settle(window, |now| {
            (now != self.dpi || whole(window) != Some(wanted)).then_some(wanted)
        });
        Ok(())
    }
}

/// The frame that a minimized or maximized window will show again. Windows keeps it in workspace coordinates.
pub(crate) fn normal(window: WindowId, monitor: &Monitor) -> Option<Rect> {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(window.handle(), &mut placement) }.ok()?;
    let whole = Rect::from(placement.rcNormalPosition).moved(
        monitor.work.left - monitor.area.left,
        monitor.work.top - monitor.area.top,
    );
    Some(Edges::usual(window.handle(), monitor.dpi).within(whole))
}

/// Windows counts the normal place of a window from the corner of the free area.
fn carried_normal(normal: Rect, from: &Monitor, to: &Monitor) -> Rect {
    let edge = |monitor: &Monitor| {
        (
            monitor.work.left - monitor.area.left,
            monitor.work.top - monitor.area.top,
        )
    };
    let (before, after) = (edge(from), edge(to));
    normal
        .moved(before.0, before.1)
        .carried(&from.work, &to.work)
        .moved(-after.0, -after.1)
}

/// Restores a maximized window right here, so that it never shows up at its former place.
pub(crate) fn take_down(window: WindowId, frame: Rect, monitor: &Monitor) -> Result<()> {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(window.handle(), &mut placement) }?;
    let edge = (
        monitor.work.left - monitor.area.left,
        monitor.work.top - monitor.area.top,
    );
    let whole = Edges::usual(window.handle(), monitor.dpi).around(frame);
    placement.rcNormalPosition = whole.moved(-edge.0, -edge.1).into();
    placement.showCmd = SW_SHOWNORMAL.0 as _;
    placement.flags = WPF_ASYNCWINDOWPLACEMENT;
    unsafe { SetWindowPlacement(window.handle(), &placement) }
}

/// Follow a drag on one monitor without waiting between frames.
pub(crate) fn nudge(window: WindowId, frame: Rect) -> Result<()> {
    let handle = window.handle();
    let edges = Edges::between(
        whole(handle).ok_or(E_FAIL)?,
        seen_frame(handle).ok_or(E_FAIL)?,
    );
    unsafe { move_to(handle, edges.around(frame)) }
}

/// Puts the visible frame of a window exactly here. A window that cannot change its size stands in the middle
/// of the frame. Some programs keep their window where it is without telling anybody, and that is an error, too.
pub(crate) fn put(window: WindowId, frame: Rect, monitor: &Monitor) -> Result<()> {
    let window = window.handle();
    unsafe {
        if IsIconic(window).as_bool() || IsZoomed(window).as_bool() {
            ShowWindowAsync(window, SW_SHOWNOACTIVATE).ok()?;
            // Windows measures the edges of a restored window only when it stands.
            settle(window, |_| None);
        }
    }
    let wanted = |window: HWND| {
        let (whole, seen) = (whole(window)?, seen_frame(window)?);
        let edges = Edges::between(whole, seen).at(dpi_around(window, monitor), monitor.dpi);
        let frame = if is_fixed(window) {
            centered(seen, frame)
        } else {
            frame
        };
        Some(edges.around(frame))
    };
    let before = whole(window).ok_or(E_FAIL)?;
    let first = wanted(window).ok_or(E_FAIL)?;
    unsafe { move_to(window, first)? };
    // A program may take another size when it arrives on a monitor with another resolution.
    settle(window, |_| {
        wanted(window).filter(|wanted| whole(window) != Some(*wanted))
    });
    if first == before || moved(window, before) {
        Ok(())
    } else {
        Err(E_FAIL.into())
    }
}

/// Whether the window leaves its place. A busy program gets a moment for it.
fn moved(window: HWND, before: Rect) -> bool {
    let moved = || whole(window) != Some(before);
    (0..12).any(|turn| {
        std::thread::sleep(Duration::from_millis(if turn == 0 { 0 } else { 20 }));
        moved()
    })
}

/// The resolution where the window stands now. Windows also enlarges programs that know nothing of it.
fn dpi_around(window: HWND, target: &Monitor) -> u32 {
    let now = monitor_of(window);
    if now == target.handle {
        return target.dpi;
    }
    monitors()
        .iter()
        .find(|monitor| monitor.handle == now)
        .map_or(target.dpi, |monitor| monitor.dpi)
}

fn is_fixed(window: HWND) -> bool {
    let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32;
    style & WS_THICKFRAME.0 == 0
}

fn centered(window: Rect, frame: Rect) -> Rect {
    let left = frame.left + (frame.width() - window.width()) / 2;
    let top = frame.top + (frame.height() - window.height()) / 2;
    Rect::new(left, top, window.width(), window.height())
}

unsafe fn move_to(window: HWND, to: Rect) -> Result<()> {
    unsafe { SetWindowPos(window, None, to.left, to.top, to.width(), to.height(), HOW) }
}

/// The program moves its window when it has time. This waits a moment for it and corrects the place once.
fn settle(window: HWND, correction: impl Fn(u32) -> Option<Rect>) {
    let pause = Duration::from_millis(12);
    let mut last = whole(window);
    for _ in 0..8 {
        std::thread::sleep(pause);
        let now = whole(window);
        if now == last {
            break;
        }
        last = now;
    }
    if unsafe { IsHungAppWindow(window) }.as_bool() {
        return;
    }
    if let Some(place) = correction(unsafe { GetDpiForWindow(window) }) {
        let _ = unsafe { move_to(window, place) };
    }
}

/// Windows lets a program move only windows of programs that are not stronger than itself.
pub fn is_held(window: WindowId) -> bool {
    unsafe {
        let own = strength(GetCurrentProcess()).unwrap_or(0);
        let process = process_of(window.handle());
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else {
            return false;
        };
        let theirs = strength(process);
        let _ = CloseHandle(process);
        match theirs {
            Ok(theirs) => theirs > own,
            Err(error) => error.code() == ERROR_ACCESS_DENIED.to_hresult(),
        }
    }
}

/// The integrity level of a process.
pub(crate) unsafe fn strength(process: HANDLE) -> Result<u32> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
        // A label with its identifier takes much less than this. It has to lie on a border for pointers.
        let mut room = [0u64; 16];
        let mut size = 0;
        let asked = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(room.as_mut_ptr().cast()),
            size_of_val(&room) as u32,
            &mut size,
        );
        let _ = CloseHandle(token);
        asked?;
        let label = &*room.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let count = *GetSidSubAuthorityCount(label.Label.Sid);
        Ok(*GetSidSubAuthority(
            label.Label.Sid,
            u32::from(count.max(1)) - 1,
        ))
    }
}

pub(crate) fn whole(window: impl Into<WindowId>) -> Option<Rect> {
    let mut area = RECT::default();
    unsafe { GetWindowRect(window.into().handle(), &mut area) }.ok()?;
    Some(area.into())
}

/// Asks the program, which has a tenth of a second to answer. The size is that of the visible frame. A window that
/// cannot change its size needs the one it has.
pub fn smallest(window: WindowId) -> Smallest {
    let window = window.handle();
    if is_fixed(window) {
        let seen = seen_frame(window).unwrap_or_default();
        return Smallest {
            width: seen.width(),
            height: seen.height(),
        };
    }
    let edges = match (whole(window), seen_frame(window)) {
        (Some(whole), Some(seen)) => Edges::between(whole, seen),
        _ => Edges::default(),
    };
    // Windows fills in the usual sizes before a program sees this message, so the same is done here.
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    let usual = |which| unsafe { GetSystemMetricsForDpi(which, dpi) };
    let least = POINT {
        x: usual(SM_CXMINTRACK),
        y: usual(SM_CYMINTRACK),
    };
    let mut about = MINMAXINFO {
        ptMinTrackSize: least,
        ..Default::default()
    };
    let place = LPARAM(&raw mut about as isize);
    let how = SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT;
    unsafe { SendMessageTimeoutW(window, WM_GETMINMAXINFO, WPARAM(0), place, how, 100, None) };
    // A program that knows nothing of resolutions answers in pixels of its own.
    let around = monitors()
        .into_iter()
        .find(|monitor| monitor.handle == monitor_of(window));
    let scale = around.map_or(1.0, |monitor| f64::from(monitor.dpi) / f64::from(dpi));
    let size = |side: i32| (f64::from(side) * scale).round() as i32;
    Smallest {
        width: (size(about.ptMinTrackSize.x) - edges.left - edges.right).max(0),
        height: (size(about.ptMinTrackSize.y) - edges.top - edges.bottom).max(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_visible_frame_lands_exactly() {
        let edges = Edges::between(Rect::new(93, 100, 814, 607), Rect::new(100, 100, 800, 600));
        assert_eq!(
            edges,
            Edges {
                left: 7,
                top: 0,
                right: 7,
                bottom: 7
            }
        );
        assert_eq!(
            edges.around(Rect::new(0, 0, 500, 400)),
            Rect::new(-7, 0, 514, 407)
        );
        let larger = edges.at(96, 192);
        assert_eq!(
            larger.around(Rect::new(0, 0, 500, 400)),
            Rect::new(-14, 0, 528, 414)
        );
    }

    #[test]
    fn our_own_program_is_as_strong_as_itself() {
        let own = unsafe { strength(GetCurrentProcess()) };
        assert!(own.is_ok_and(|own| own >= 0x1000));
    }

    #[test]
    fn edges_without_sense_are_ignored() {
        let edges = Edges::between(Rect::new(0, 0, 10, 10), Rect::new(500, -20, 10, 10));
        assert_eq!(edges, Edges::default());
    }

    #[test]
    fn a_window_of_fixed_size_stands_in_the_middle() {
        let frame = Rect::new(100, 100, 400, 300);
        assert_eq!(
            centered(Rect::new(0, 0, 200, 100), frame),
            Rect::new(200, 200, 200, 100)
        );
    }
}
