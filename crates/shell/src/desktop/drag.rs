//! A hosted DefView may accept file drops but ignore rearrangements of
//! its own items. Let it finish first, and handle only an empty desktop.
use super::icons;
use crate::{Monitor, Rect};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::CoTaskMemFree;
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
            && unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) } >= 0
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
            if flags & FWF_SNAPTOGRID.0 as u32 != 0 {
                let mut grid = POINT::default();
                view.GetSpacing(&mut grid).ok()?;
                delta.x = step(delta.x, grid.x);
                delta.y = step(delta.y, grid.y);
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
            for (index, before, to) in targets {
                let item = view.Item(index).ok()?;
                let move_only = (SVSI_POSITIONITEM.0 | SVSI_NOTAKEFOCUS.0 | SVSI_SELECT.0) as u32;
                let _ = view.SelectAndPositionItems(1, &item.cast_const(), Some(&to), move_only);
                CoTaskMemFree(Some(item.cast()));
                if position(list, index)? == before {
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
