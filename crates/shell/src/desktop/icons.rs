//! Coordinates of manually placed icons belong to the monitor they were on.
//! The view may enumerate items after it returns from CreateViewWindow.
use crate::{Monitor, Rect, store, text::taken};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::*;
use windows::core::Result;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Slot {
    monitor: String,
    offset: (i32, i32),
    dpi: u32,
}

impl Slot {
    fn from(at: POINT, area: Rect, screens: &[Monitor]) -> Option<Self> {
        let x = area.left.checked_add(at.x)?;
        let y = area.top.checked_add(at.y)?;
        let point = Rect {
            left: x,
            top: y,
            right: x.checked_add(1)?,
            bottom: y.checked_add(1)?,
        };
        let screen = screens.iter().find(|s| s.area.contains(&point))?;
        Some(Self {
            monitor: screen.name.clone(),
            offset: (point.left - screen.area.left, point.top - screen.area.top),
            dpi: screen.dpi,
        })
    }

    fn at(&self, area: Rect, screens: &[Monitor]) -> Option<POINT> {
        let screen = screens.iter().find(|s| s.name == self.monitor)?;
        let scale = |v| {
            i32::try_from(i64::from(v) * i64::from(screen.dpi) / i64::from(self.dpi.max(1))).ok()
        };
        let x = screen.area.left.checked_add(scale(self.offset.0)?)?;
        let y = screen.area.top.checked_add(scale(self.offset.1)?)?;
        if x < screen.work.left
            || y < screen.work.top
            || x >= screen.work.right
            || y >= screen.work.bottom
        {
            return None;
        }
        Some(POINT {
            x: x - area.left,
            y: y - area.top,
        })
    }
}

#[derive(Serialize, Deserialize, Default)]
pub(super) struct Layout {
    slots: BTreeMap<String, Slot>,
}

fn name(view: &IFolderView2, index: i32) -> Option<String> {
    unsafe {
        let item: IShellItem = view.GetItem(index).ok()?;
        taken(item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING).ok()?)
    }
}

fn manual(view: &IFolderView2) -> Result<bool> {
    Ok(unsafe { view.GetCurrentFolderFlags()? } & FWF_AUTOARRANGE.0 as u32 == 0)
}

impl Layout {
    pub fn read(file: &Path) -> Self {
        store::load(file).unwrap_or_default()
    }

    pub fn restore(
        &mut self,
        view: &IFolderView2,
        area: Rect,
        screens: &[Monitor],
    ) -> Result<bool> {
        if self.slots.is_empty() || !manual(view)? {
            return Ok(true);
        }
        let count = unsafe { view.ItemCount(SVGIO_ALLVIEW)? };
        for index in 0..count {
            let Some(key) = name(view, index) else {
                continue;
            };
            let Some(slot) = self.slots.get(&key) else {
                continue;
            };
            let Some(at) = slot.at(area, screens) else {
                continue;
            };
            unsafe {
                let item = view.Item(index)?;
                let flags = (SVSI_POSITIONITEM.0 | SVSI_NOTAKEFOCUS.0) as u32;
                let result = view.SelectAndPositionItems(1, &item.cast_const(), Some(&at), flags);
                CoTaskMemFree(Some(item.cast()));
                if result.is_ok() {
                    self.slots.remove(&key);
                }
            }
        }
        Ok(self.slots.is_empty())
    }

    pub fn save(
        &self,
        file: &Path,
        view: &IFolderView2,
        area: Rect,
        screens: &[Monitor],
    ) -> Result<()> {
        if !manual(view)? {
            return Ok(());
        }
        let count = unsafe { view.ItemCount(SVGIO_ALLVIEW)? };
        let mut slots = BTreeMap::new();
        for index in 0..count {
            let Some(key) = name(view, index) else {
                continue;
            };
            // A missing monitor can return later. Do not replace its saved
            // offsets with the temporary fallback positions.
            if let Some(original) = self.slots.get(&key)
                && !screens.iter().any(|screen| screen.name == original.monitor)
            {
                slots.insert(key, original.clone());
                continue;
            }
            let point = unsafe {
                let item = view.Item(index)?;
                let at = view.GetItemPosition(item);
                CoTaskMemFree(Some(item.cast()));
                at?
            };
            if let Some(slot) = Slot::from(point, area, screens) {
                slots.insert(key, slot);
            }
        }
        if !slots.is_empty() {
            store::save(file, &Self { slots })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn position_follows_a_monitor_even_from_negative_coordinates_and_never_sits_under_a_bar() {
        let area = Rect::new(-1920, 0, 3840, 1080);
        let mut screen = Monitor {
            name: "auxiliary".into(),
            primary: false,
            handle: 0,
            dpi: 96,
            area: Rect::new(-1920, 0, 1920, 1080),
            work: Rect::new(-1920, 50, 1920, 1030),
        };
        let slot = Slot::from(
            POINT { x: 200, y: 100 },
            area,
            std::slice::from_ref(&screen),
        )
        .unwrap();
        assert!(slot.at(area, &[]).is_none());
        screen.area = Rect::new(1920, 0, 1920, 1080);
        screen.work = screen.area;
        screen.dpi = 144;
        let area = Rect::new(0, 0, 3840, 1080);
        let at = slot.at(area, std::slice::from_ref(&screen)).unwrap();
        assert_eq!((at.x, at.y), (2220, 150));
        screen.work.top = 200;
        assert!(slot.at(area, &[screen]).is_none());
    }
}
