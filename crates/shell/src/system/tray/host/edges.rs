//! The shell owns ABM reservations. Keep geometry and notification callbacks,
//! never foreign pointers, and call Windows only after dropping the lock.
use crate::pump::lock;
use crate::windows::process_of;
use crate::{Rect, WindowId, monitors};
use std::sync::Mutex;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy)]
struct Bar {
    id: WindowId,
    pid: u32,
    callback: u32,
    edge: u32,
    rect: Rect,
    monitor: Rect,
    auto: bool,
}

static BARS: Mutex<Vec<Bar>> = Mutex::new(Vec::new());

fn room(screen: Rect, bars: &[Bar], until: WindowId) -> Rect {
    let mut work = screen;
    // Older bars own their edge first. On ABN_POSCHANGED they must not
    // move behind the new bar, or the pair can push each other off screen.
    for bar in bars
        .iter()
        .take_while(|b| b.id != until)
        .filter(|b| b.monitor == screen && !b.auto && !b.rect.is_empty())
    {
        match bar.edge {
            ABE_TOP => work.top = work.top.max(bar.rect.bottom),
            ABE_LEFT => work.left = work.left.max(bar.rect.right),
            ABE_RIGHT => work.right = work.right.min(bar.rect.left),
            ABE_BOTTOM => work.bottom = work.bottom.min(bar.rect.top),
            _ => {}
        }
    }
    work
}

fn place(edge: u32, rect: Rect, work: Rect) -> Option<Rect> {
    if work.is_empty() {
        return None;
    }
    let width = rect
        .right
        .saturating_sub(rect.left)
        .clamp(0, work.width() - 1);
    let height = rect
        .bottom
        .saturating_sub(rect.top)
        .clamp(0, work.height() - 1);
    let mut area = work;
    match edge {
        ABE_LEFT => area.right = work.left + width,
        ABE_TOP => area.bottom = work.top + height,
        ABE_RIGHT => area.left = work.right - width,
        ABE_BOTTOM => area.top = work.bottom - height,
        _ => return None,
    }
    Some(area)
}

pub(super) fn primary() -> Option<Rect> {
    let screen = monitors().into_iter().find(|s| s.primary)?.area;
    lock(&BARS)
        .iter()
        .find(|b| b.pid == std::process::id() && b.monitor == screen && !b.rect.is_empty())
        .map(|b| b.rect)
}

fn set_work(work: Rect) {
    if !work.is_empty() {
        let mut work: RECT = work.into();
        unsafe {
            // Transient only. Never persist a shell reservation in the profile.
            if SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some((&raw mut work).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_err()
            {
                return;
            }
            crate::desktop::work_changed();
            let _ = PostMessageW(
                Some(HWND_BROADCAST),
                WM_SETTINGCHANGE,
                WPARAM(SPI_SETWORKAREA.0 as usize),
                LPARAM(0),
            );
        }
    }
}

// On resume Windows can forget a transient work area while the appbars
// still own the same rectangles. Don't expand another program's inset.
fn missing_work(screen: Rect, current: Rect, bars: &[Bar]) -> Option<Rect> {
    let expected = room(screen, bars, WindowId(0)).shared(&current);
    (!expected.is_empty() && expected != current).then_some(expected)
}

pub(crate) fn recover_work() {
    let screens = monitors();
    let mut bars = lock(&BARS).clone();
    bars.retain(|b| process_of(b.id.handle()) == b.pid);
    for screen in screens {
        if bars.iter().any(|bar| {
            bar.pid == std::process::id() && bar.monitor == screen.area && !bar.rect.is_empty()
        }) && let Some(area) = missing_work(screen.area, screen.work, &bars)
        {
            set_work(area);
        }
    }
}

fn changed(screen: Rect, exclude: WindowId, bars: &[Bar]) {
    if screen.is_empty() {
        return;
    }
    set_work(room(screen, bars, WindowId(0)));
    for bar in bars {
        if bar.id != exclude
            && bar.monitor == screen
            && bar.callback != 0
            && process_of(bar.id.handle()) == bar.pid
        {
            let _ = unsafe {
                PostMessageW(
                    Some(bar.id.handle()),
                    bar.callback,
                    WPARAM(ABN_POSCHANGED as usize),
                    LPARAM(0),
                )
            };
        }
    }
}

pub(super) fn request(message: u32, data: &mut APPBARDATA) -> usize {
    match message {
        ABM_GETSTATE => return ABS_ALWAYSONTOP as usize,
        ABM_GETTASKBARPOS => {
            let Some(area) = primary() else { return 0 };
            data.uEdge = ABE_TOP;
            data.rc = area.into();
            return 1;
        }
        _ => {}
    }
    let area = Rect::from(data.rc);
    let id = WindowId::from(data.hWnd);
    let pid = process_of(id.handle());
    let screens = monitors();
    let screen = screens
        .iter()
        .max_by_key(|s| {
            let common = s.area.shared(&area);
            if common.is_empty() {
                i64::from(s.primary)
            } else {
                i64::from(common.width()) * i64::from(common.height()) + 1
            }
        })
        .map(|s| s.area)
        .unwrap_or_default();
    let mut bars = lock(&BARS);
    bars.retain(|b| process_of(b.id.handle()) == b.pid);
    let edge = data.uEdge;
    let auto = bars
        .iter()
        .find(|b| b.monitor == screen && b.edge == edge && b.auto)
        .map(|b| b.id);
    if matches!(message, ABM_GETAUTOHIDEBAR | ABM_GETAUTOHIDEBAREX) {
        return auto.map_or(0, |id| id.0 as usize);
    }
    if pid == 0 {
        return 0;
    }
    let found = bars.iter().position(|b| b.id == id && b.pid == pid);
    if message == ABM_NEW {
        if found.is_some() {
            return 0;
        }
        let callback = data.uCallbackMessage;
        if callback != 0 && !(WM_USER..=0xffff).contains(&callback) {
            return 0;
        }
        bars.push(Bar {
            id,
            pid,
            callback,
            edge,
            rect: Rect::default(),
            monitor: screen,
            auto: false,
        });
        return 1;
    }
    let Some(index) = found else { return 0 };
    let old = bars[index];
    match message {
        ABM_REMOVE => {
            bars.remove(index);
        }
        ABM_ACTIVATE | ABM_WINDOWPOSCHANGED => return 1,
        ABM_QUERYPOS | ABM_SETPOS => {
            let Some(rect) = place(edge, area, room(screen, &bars, id)) else {
                return 0;
            };
            data.rc = rect.into();
            if message == ABM_QUERYPOS
                || rect == old.rect && old.edge == edge && screen == old.monitor
            {
                return 1;
            }
            bars[index] = Bar {
                rect,
                monitor: screen,
                edge,
                ..old
            };
        }
        ABM_SETAUTOHIDEBAR | ABM_SETAUTOHIDEBAREX => {
            let enable = data.lParam.0 != 0;
            if enable && auto.is_some_and(|owner| owner != id) {
                return 0;
            }
            bars[index] = Bar {
                auto: enable,
                monitor: screen,
                edge,
                ..old
            };
        }
        _ => return 0,
    }
    let snapshot = bars.clone();
    drop(bars);
    if old.monitor != screen && screens.iter().any(|s| s.area == old.monitor) {
        changed(old.monitor, id, &snapshot);
    }
    if message != ABM_REMOVE || screen == old.monitor {
        changed(screen, id, &snapshot);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservations_stack_without_crossing_monitors_or_counting_twice() {
        let screen = Rect::new(-1920, 0, 1920, 1080);
        let bar = Bar {
            id: WindowId(1),
            pid: 1,
            callback: 0,
            edge: ABE_TOP,
            rect: Rect::new(-1920, 0, 1920, 48),
            monitor: screen,
            auto: false,
        };
        let free = room(screen, &[bar], WindowId(2));
        assert_eq!(free, Rect::new(-1920, 48, 1920, 1032));
        assert_eq!(room(screen, &[bar], bar.id), screen);
        let client = Bar {
            id: WindowId(2),
            rect: Rect::new(-1920, 48, 1920, 48),
            ..bar
        };
        let both = [bar, client];
        assert_eq!(room(screen, &both, bar.id), screen);
        assert_eq!(room(screen, &both, client.id), free);
        assert_eq!(room(screen, &both, WindowId(0)).top, 96);
        let mut reset = screen;
        reset.right -= 40;
        let fixed = missing_work(screen, reset, &both).unwrap();
        assert_eq!(fixed, Rect::new(-1920, 96, 1880, 984));
        assert_eq!(missing_work(screen, fixed, &both), None);
        assert_eq!(missing_work(screen, reset, &[]), None);
        assert_eq!(room(screen, &[client], client.id), screen);
        assert_eq!(
            place(ABE_TOP, bar.rect, free),
            Some(Rect::new(-1920, 48, 1920, 48))
        );
        let other = screen.moved(1920, 0);
        assert_eq!(room(other, &[bar], WindowId(0)), other);
        assert_eq!(
            place(ABE_LEFT, Rect::new(0, 0, 20, 1080), free),
            Some(Rect::new(-1920, 48, 20, 1032))
        );
    }
}
