//! A hosted DefView can pick a 96-DPI grid for a per-monitor list. Its
//! two-line labels then cover the first pixels of the next icon. Ask the
//! list for its own default, including the current image-list dimensions.
//! This never changes WindowMetrics or the user's chosen icon size.
use crate::Rect;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{FWF_AUTOARRANGE, FWF_SNAPTOGRID, IFolderView2};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy)]
pub(super) struct Correction {
    before: POINT,
    pub step: POINT,
    image: i32,
}

fn spacing(list: HWND) -> POINT {
    let bits = unsafe { SendMessageW(list, LVM_GETITEMSPACING, None, None) }.0 as u32;
    POINT {
        x: (bits & 0xffff) as i32,
        y: (bits >> 16) as i32,
    }
}

fn compressed(before: POINT, logical: POINT, physical: POINT) -> bool {
    before.x > 1
        && before.y > 1
        && before.x.abs_diff(logical.x) <= 1
        && before.x < physical.x
        && before.y < physical.y
}

pub(super) fn repair(list: HWND, view: &IFolderView2) -> Option<Correction> {
    let dpi = unsafe { GetDpiForWindow(list) };
    if dpi <= 96 {
        return None;
    }
    let before = spacing(list);
    let metrics = |dpi| unsafe {
        POINT {
            x: GetSystemMetricsForDpi(SM_CXICONSPACING, dpi),
            y: GetSystemMetricsForDpi(SM_CYICONSPACING, dpi),
        }
    };
    if !compressed(before, metrics(96), metrics(dpi)) {
        return None;
    }
    let flags = unsafe { view.GetCurrentFolderFlags().ok()? };
    if flags & (FWF_SNAPTOGRID | FWF_AUTOARRANGE).0 as u32 == 0 {
        return None;
    }
    let images = HIMAGELIST(unsafe { SendMessageW(list, LVM_GETIMAGELIST, None, None) }.0);
    let (mut image, mut height) = (0, 0);
    if images.0 == 0
        || !unsafe { ImageList_GetIconSize(images, Some(&mut image), Some(&mut height)) }.as_bool()
        || image < 1
        || height < 1
    {
        return None;
    }
    let set = |value| unsafe {
        SendMessageW(list, LVM_SETICONSPACING, None, Some(LPARAM(value)));
    };
    set(-1);
    let step = spacing(list);
    if step.x <= before.x || step.y < before.y {
        if step != before {
            set(((before.y << 16) | before.x) as isize);
        }
        return None;
    }
    Some(Correction {
        before,
        step,
        image,
    })
}

impl Correction {
    // Translate only cells on the old grid. Keep their top-to-bottom
    // order, including gaps. Never wrap a column onto another monitor.
    pub(super) fn project(self, area: Rect, p: POINT) -> POINT {
        let (old, new) = (self.before, self.step);
        let x = p.x - area.left;
        let y = p.y - area.top;
        if x < 0
            || y < 0
            || x % old.x != (old.x - self.image) / 2
            || x % new.x == (new.x - self.image) / 2
            || y % old.y >= old.y / 2
        {
            return p;
        }
        let rows = area.height() / new.y;
        let columns = area.width() / new.x;
        if rows < 1 || columns < 1 {
            return p;
        }
        let slot = i64::from(x / old.x) * i64::from(area.height() / old.y) + i64::from(y / old.y);
        let col = slot / i64::from(rows);
        if col >= i64::from(columns) {
            return p;
        }
        POINT {
            x: area.left + col as i32 * new.x + (new.x - self.image) / 2,
            y: area.top + (slot % i64::from(rows)) as i32 * new.y + y % old.y,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unscaled_pitch_qualifies_for_repair() {
        let logical = POINT { x: 76, y: 76 };
        let physical = POINT { x: 151, y: 151 };
        assert!(compressed(POINT { x: 76, y: 110 }, logical, physical));
        for current in [
            POINT { x: 145, y: 145 },
            POINT { x: 76, y: 152 },
            POINT::default(),
        ] {
            assert!(!compressed(current, logical, physical));
        }
        assert!(!compressed(logical, logical, logical));
    }

    #[test]
    fn two_line_names_leave_the_next_icon_clickable_after_a_dense_restore() {
        let correction = Correction {
            before: POINT { x: 76, y: 110 },
            step: POINT { x: 145, y: 145 },
            image: 58,
        };
        let work = Rect::new(3840, 0, 3840, 2084);
        let mut seen: Vec<POINT> = Vec::new();
        for i in 0..35 {
            let point = POINT {
                x: work.left + 9 + (i / 18) * 76,
                y: 2 + (i % 18) * 110,
            };
            let at = correction.project(work, point);
            assert_eq!(at.x, work.left + 43 + i / 14 * 145);
            assert_eq!(at.y, 2 + i % 14 * 145);
            assert!(at.x + 58 < work.right && at.y + 129 < work.bottom);
            assert_eq!(correction.project(work, at), at);
            for prior in &seen {
                assert!(prior.x.abs_diff(at.x) >= 144 || prior.y.abs_diff(at.y) >= 129);
            }
            seen.push(at);
        }
        let custom = POINT {
            x: work.left + 300,
            y: 65,
        };
        assert_eq!(correction.project(work, custom), custom);
    }
}
