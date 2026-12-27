//! DefView can run a nested loop for marquee selection or OLE and consume
//! button-up. Keep a screen-space damage rectangle on the desktop thread.
//! Only the outer loop repaints, after the native operation has returned.
use crate::Rect;
use std::cell::Cell;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Controls::LVM_GETITEMSPACING;
use windows::Win32::UI::WindowsAndMessaging::*;

thread_local! {
    static DAMAGE: Cell<Option<Rect>> = const { Cell::new(None) };
}

fn include(area: Option<Rect>, at: POINT) -> Rect {
    let point = Rect::new(at.x, at.y, 1, 1);
    let Some(old) = area else { return point };
    Rect {
        left: old.left.min(point.left),
        top: old.top.min(point.top),
        right: old.right.max(point.right),
        bottom: old.bottom.max(point.bottom),
    }
}

fn sample() {
    let mut at = POINT::default();
    if unsafe { GetCursorPos(&mut at) }.is_ok() {
        DAMAGE.set(Some(include(DAMAGE.get(), at)));
    }
}

pub(super) fn observe(list: HWND, message: u32, l: LPARAM) {
    if message == WM_LBUTTONDOWN || (message == WM_MOUSEMOVE && DAMAGE.get().is_some()) {
        let mut at = POINT {
            x: l.0 as i16 as i32,
            y: (l.0 >> 16) as i16 as i32,
        };
        if unsafe { ClientToScreen(list, &mut at) }.as_bool() {
            DAMAGE.set(Some(include(DAMAGE.get(), at)));
        }
        if message == WM_LBUTTONDOWN {
            super::monitor::repair_after_drag(unsafe { GetAncestor(list, GA_ROOT) });
        }
    } else if matches!(message, WM_LBUTTONUP | WM_CAPTURECHANGED | WM_CANCELMODE)
        && DAMAGE.get().is_some()
    {
        sample();
    }
}

fn clip(path: Rect, screen: Rect, width: i32, height: i32) -> Option<Rect> {
    let area = Rect {
        left: path.left - width,
        top: path.top - height,
        right: path.right + width,
        bottom: path.bottom + height,
    }
    .shared(&screen);
    (!area.is_empty()).then(|| area.moved(-screen.left, -screen.top))
}

pub(super) fn finish(window: HWND, list: HWND, screen: Rect) -> Option<Rect> {
    DAMAGE.get()?;
    if super::drag::primary_pressed() {
        sample();
        super::monitor::repair_after_drag(window);
        return None;
    }
    let path = DAMAGE.take()?;
    // Include the complete labels and shadows next to the selection.
    let spacing = unsafe { SendMessageW(list, LVM_GETITEMSPACING, None, None) }.0;
    let width = (spacing as u16 as i32).max(96);
    let height = ((spacing >> 16) as u16 as i32).max(96);
    clip(path, screen, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reverse_marquee_covers_the_farthest_corner_but_not_every_display() {
        let screen = Rect::new(-3840, 0, 11520, 2160);
        let mut path = include(None, POINT { x: 20, y: 155 });
        path = include(Some(path), POINT { x: -520, y: 566 });
        path = include(Some(path), POINT { x: -124, y: 300 });
        let dirty = clip(path, screen, 150, 110).unwrap();
        assert_eq!(dirty, Rect::new(3170, 45, 841, 632));
        assert!(clip(Rect::new(-5000, 80, 10, 10), screen, 150, 110).is_none());
        assert_eq!(
            clip(Rect::new(-3840, 0, 1, 1), screen, 150, 110),
            Some(Rect::new(0, 0, 151, 111))
        );
    }
}
