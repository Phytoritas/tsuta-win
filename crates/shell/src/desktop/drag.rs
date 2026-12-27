//! A hosted DefView may accept file drops but ignore rearrangements of
//! its own items. Let it finish first, and handle only an empty desktop.
use super::icons;
use crate::{Monitor, Rect};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn hit(list: HWND, mut pt: POINT) -> Option<i32> {
    unsafe {
        ScreenToClient(list, &mut pt).ok().ok()?;
        let mut test = LVHITTESTINFO {
            pt,
            ..Default::default()
        };
        Some(
            SendMessageW(
                list,
                LVM_HITTEST,
                None,
                Some(LPARAM(&raw mut test as isize)),
            )
            .0 as i32,
        )
    }
}

fn position(list: HWND, index: i32) -> Option<POINT> {
    let mut pt = POINT::default();
    let ok = unsafe {
        SendMessageW(
            list,
            LVM_GETITEMPOSITION,
            Some(WPARAM(index as usize)),
            Some(LPARAM(&raw mut pt as isize)),
        )
    };
    (ok.0 != 0).then_some(pt)
}

fn step(delta: i32, spacing: i32) -> i32 {
    if spacing <= 1 {
        return delta;
    }
    ((delta.abs() + spacing / 2) / spacing) * spacing * delta.signum()
}

pub(super) struct Drag {
    start: POINT,
    index: i32,
    original: POINT,
    name: String,
}

impl Drag {
    pub fn begin(msg: &MSG, list: HWND, view: &IFolderView2) -> Option<Self> {
        if msg.hwnd != list || msg.wParam.0 != MK_LBUTTON.0 as usize {
            return None;
        }
        let index = hit(list, msg.pt)?;
        if index < 0 {
            return None;
        }
        let original = position(list, index)?;
        Some(Self {
            start: msg.pt,
            original,
            index,
            name: icons::name(view, index)?,
        })
    }

    pub fn released(msg: &MSG) -> Option<POINT> {
        if msg.message == WM_LBUTTONUP {
            return Some(msg.pt);
        }
        // DoDragDrop can run a nested message loop and consume button-up.
        if matches!(msg.message, WM_LBUTTONDOWN | WM_MOUSEMOVE)
            && msg.wParam.0 & MK_LBUTTON.0 as usize != 0
            && !primary_pressed()
        {
            let mut point = POINT::default();
            unsafe { GetCursorPos(&mut point) }.ok()?;
            return Some(point);
        }
        None
    }

    pub fn finish(
        self,
        end: POINT,
        list: HWND,
        view: &IFolderView2,
        area: Rect,
        monitors: &[Monitor],
    ) -> Option<()> {
        let mut delta = POINT {
            x: end.x - self.start.x,
            y: end.y - self.start.y,
        };
        unsafe {
            if delta.x.abs() < GetSystemMetrics(SM_CXDRAG)
                && delta.y.abs() < GetSystemMetrics(SM_CYDRAG)
                || WindowFromPoint(end) != list
                || hit(list, end)? >= 0
                || [VK_CONTROL, VK_MENU, VK_SHIFT, VK_ESCAPE]
                    .into_iter()
                    .any(|k| GetAsyncKeyState(k.0.into()) < 0)
                || position(list, self.index)? != self.original
                || icons::name(view, self.index)? != self.name
            {
                return None;
            }
            let flags = view.GetCurrentFolderFlags().ok()?;
            super::note(format_args!(
                "unhandled desktop drop, view flags {flags:#x}"
            ));
            if flags & FWF_AUTOARRANGE.0 as u32 != 0 {
                return None;
            }
            let mut grid = POINT::default();
            if flags & FWF_SNAPTOGRID.0 as u32 != 0 {
                view.GetSpacing(&mut grid).ok()?;
                delta.x = step(delta.x, grid.x);
                delta.y = step(delta.y, grid.y);
            }
            if delta == POINT::default() {
                return None;
            }
            let mut targets = Vec::new();
            let mut index = -1;
            loop {
                index = SendMessageW(
                    list,
                    LVM_GETNEXTITEM,
                    Some(WPARAM(index as usize)),
                    Some(LPARAM(LVNI_SELECTED as isize)),
                )
                .0 as i32;
                if index < 0 {
                    break;
                }
                let before = position(list, index)?;
                let to = POINT {
                    x: before.x + delta.x,
                    y: before.y + delta.y,
                };
                let on_screen = Rect::new(area.left + to.x, area.top + to.y, 1, 1);
                if !monitors
                    .iter()
                    .any(|screen| screen.work.contains(&on_screen))
                {
                    return None;
                }
                targets.push((index, before, to));
            }
            if !targets.iter().any(|(index, _, _)| *index == self.index) {
                return None;
            }
            if grid.x > 1 && grid.y > 1 {
                let mut fixed = Vec::new();
                let n = SendMessageW(list, LVM_GETITEMCOUNT, None, None).0 as i32;
                // LVM_GETNEXTITEM above visits selected indices in increasing order.
                for i in 0..n {
                    if targets.binary_search_by_key(&i, |t| t.0).is_err() {
                        fixed.push(position(list, i)?);
                    }
                }
                for screen in monitors {
                    let work = screen.work.moved(-area.left, -area.top);
                    if !icons::room_for_drop(work, grid, &fixed, &targets) {
                        return None;
                    }
                }
            }
            icons::move_batch(view, &targets, icons::Motion::Drop).ok()?;
            if icons::name(view, self.index)? != self.name {
                return None;
            }
            for (index, before, to) in targets {
                if position(list, index)? == before
                    && SendMessageW(
                        list,
                        LVM_GETITEMSTATE,
                        Some(WPARAM(index as usize)),
                        Some(LPARAM(LVIS_SELECTED.0 as isize)),
                    )
                    .0 != 0
                {
                    SendMessageW(
                        list,
                        LVM_SETITEMPOSITION32,
                        Some(WPARAM(index as usize)),
                        Some(LPARAM(&raw const to as isize)),
                    );
                }
            }
            super::note(format_args!("desktop moved by {delta:?}"));
        }
        Some(())
    }
}

pub(super) fn primary_pressed() -> bool {
    let key = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } == 0 {
        VK_LBUTTON
    } else {
        VK_RBUTTON
    };
    unsafe { GetAsyncKeyState(key.0.into()) < 0 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn grid_preserves_spacing_on_either_side_of_the_origin() {
        for (dx, wanted) in [(0, 0), (36, 0), (37, 74), (82, 74), (109, 74), (121, 148)] {
            assert_eq!(super::step(dx, 74), wanted);
            assert_eq!(super::step(-dx, 74), -wanted);
            assert_eq!(super::step(dx, 0), dx);
        }
    }
}
