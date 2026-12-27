//! Coordinates of manually placed icons belong to the monitor they were on.
//! The view may enumerate items after it returns from CreateViewWindow.
use crate::{Monitor, Rect, store, text::taken};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result, w};

pub(crate) fn explorer_view() -> Result<IShellView> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let desktop = windows.FindWindowSW(
            &VARIANT::from(CSIDL_DESKTOP as i32),
            &VARIANT::default(),
            SWC_DESKTOP,
            &mut 0,
            SWFO_NEEDDISPATCH,
        )?;
        let browser: IShellBrowser = desktop
            .cast::<IServiceProvider>()?
            .QueryService(&SID_STopLevelBrowser)?;
        browser.QueryActiveShellView()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Slot {
    monitor: String,
    offset: (i32, i32),
    dpi: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<(i32, i32)>,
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
            origin: Some((
                screen.work.left - screen.area.left,
                screen.work.top - screen.area.top,
            )),
        })
    }

    fn at(&self, area: Rect, screens: &[Monitor]) -> Option<POINT> {
        let screen = screens.iter().find(|s| s.name == self.monitor)?;
        let scale = |v| {
            i32::try_from(i64::from(v) * i64::from(screen.dpi) / i64::from(self.dpi.max(1))).ok()
        };
        let (left, top) = self.origin.unwrap_or_default();
        let (mut x, mut y) = (screen.area.left, screen.area.top);
        if self.origin.is_some() {
            x = screen.work.left.checked_sub(scale(left)?)?;
            y = screen.work.top.checked_sub(scale(top)?)?;
        }
        let x = x.checked_add(scale(self.offset.0)?)?;
        let y = y.checked_add(scale(self.offset.1)?)?;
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
#[serde(default)]
pub(super) struct Layout {
    slots: BTreeMap<String, Slot>,
    imported: bool,
    size: Option<i32>,
    arrange: Option<u32>,
}

fn icon_size(view: &IFolderView2) -> Option<i32> {
    let mut size = 0;
    let mut mode = FVM_AUTO;
    unsafe { view.GetViewModeAndIconSize(&mut mode, &mut size) }.ok()?;
    (size > 0).then_some(size)
}

fn arrangement() -> u32 {
    (FWF_AUTOARRANGE | FWF_SNAPTOGRID).0 as u32
}

pub(super) fn name(view: &IFolderView2, index: i32) -> Option<String> {
    unsafe {
        let item: IShellItem = view.GetItem(index).ok()?;
        taken(item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING).ok()?)
    }
}

fn manual(view: &IFolderView2) -> Result<bool> {
    Ok(unsafe { view.GetCurrentFolderFlags()? } & FWF_AUTOARRANGE.0 as u32 == 0)
}

impl Layout {
    fn explorer() -> Result<Self> {
        let _pixels = crate::monitors::TruePixels::new();
        let _com = crate::pump::Apartment::single();
        let shell = explorer_view()?;
        let view: IFolderView2 = shell.cast()?;
        let mut area = RECT::default();
        unsafe {
            let list = FindWindowExW(Some(shell.GetWindow()?), None, w!("SysListView32"), None)?;
            GetWindowRect(list, &mut area)?;
        }
        let screens = crate::monitors();
        Self::default().positions(&view, area.into(), &screens)
    }

    pub fn take_over(home: &Path) {
        let file = home.join("desktop-icons.json");
        let previous = Self::read(&file);
        if previous.imported {
            return;
        }
        // A stalled Explorer extension must not hold up the desktop forever.
        // A late worker owns no file and cannot overwrite the new layout.
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("Explorer icons".into())
            .spawn(move || {
                let _ = send.send(Self::explorer());
            })
            .is_err()
        {
            return;
        }
        let Ok(Ok(layout)) = receive.recv_timeout(std::time::Duration::from_secs(12)) else {
            super::note("Explorer icon positions unavailable");
            return;
        };
        if layout.slots.is_empty() && !previous.slots.is_empty() {
            return;
        }
        super::note(format_args!(
            "importing {} Explorer icon positions, size {:?}",
            layout.slots.len(),
            layout.size
        ));
        let _ = layout.write(&file);
    }

    fn write(&self, file: &Path) -> std::io::Result<()> {
        // The first release included virtual objects that were never on the
        // user's desktop. Retain the original file before replacing it.
        let backup = file.with_file_name("desktop-icons.0.3.0.json");
        if !backup.exists() && file.is_file() && Self::read(file).size.is_none() {
            std::fs::copy(file, backup)?;
        }
        store::save(file, self)
    }

    pub fn apply(&self, view: &IFolderView2) {
        unsafe {
            if let Some(size) = self.size
                && icon_size(view) != Some(size)
            {
                let _ = view.SetViewModeAndIconSize(FVM_ICON, size);
            }
            if let Some(flags) = self.arrange {
                let _ = view.SetCurrentFolderFlags(arrangement(), flags & arrangement());
            }
        }
    }

    pub fn read(file: &Path) -> Self {
        store::load(file).unwrap_or_default()
    }

    fn align_legacy(&mut self, screens: &[Monitor]) {
        // 0.3.0 saved coordinates from the full screen. If the first row
        // would land under the bar, carry the whole group down together.
        for screen in screens {
            let top = screen.work.top - screen.area.top;
            if top > 0
                && self.slots.values().any(|slot| {
                    slot.origin.is_none()
                        && slot.monitor == screen.name
                        && i64::from(slot.offset.1) * i64::from(screen.dpi)
                            < i64::from(top) * i64::from(slot.dpi)
                })
            {
                for slot in self.slots.values_mut() {
                    if slot.monitor == screen.name && slot.origin.is_none() {
                        slot.origin = Some((0, 0));
                    }
                }
            }
        }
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
        self.align_legacy(screens);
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
        let next = self.positions(view, area, screens)?;
        if !next.slots.is_empty() {
            next.write(file)?;
        }
        Ok(())
    }

    fn positions(&self, view: &IFolderView2, area: Rect, screens: &[Monitor]) -> Result<Self> {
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
                let Ok(item) = view.Item(index) else { continue };
                let at = view.GetItemPosition(item);
                CoTaskMemFree(Some(item.cast()));
                let Ok(at) = at else { continue };
                at
            };
            if let Some(slot) = Slot::from(point, area, screens) {
                slots.insert(key, slot);
            }
        }
        Ok(Self {
            slots,
            // A layout first saved after signing in without Explorer belongs
            // to this desktop too. A later live switch must not replace it.
            imported: true,
            size: icon_size(view),
            arrange: unsafe { view.GetCurrentFolderFlags() }
                .ok()
                .map(|flags| flags & arrangement()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_switch_preserves_legacy_positions_and_applies_the_new_work_area() {
        let original = r#"{"slots":{"example":{"offset":[12,10],"monitor":"primary","dpi":96}}}"#;
        let mut layout = serde_json::from_str::<Layout>(original).unwrap();
        assert!(!layout.imported);
        assert!(layout.size.is_none());
        let screen = Monitor {
            name: "primary".into(),
            primary: true,
            handle: 0,
            dpi: 192,
            area: Rect::new(0, 0, 3840, 2160),
            work: Rect::new(0, 90, 3840, 2070),
        };
        let mut next_row = layout.slots["example"].clone();
        next_row.offset.1 += 85;
        layout.slots.insert("next".into(), next_row);
        layout.align_legacy(std::slice::from_ref(&screen));
        let below = layout.slots["next"]
            .at(
                Rect::new(-3840, 90, 11520, 2070),
                std::slice::from_ref(&screen),
            )
            .unwrap();
        assert_eq!((below.x, below.y), (3864, 190));
        let at = layout.slots["example"]
            .at(Rect::new(-3840, 0, 11520, 2160), &[screen])
            .unwrap();
        assert_eq!((at.x, at.y), (3864, 110));
    }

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
        assert_eq!((at.x, at.y), (2220, 75));
        screen.work.top = 200;
        assert_eq!(slot.at(area, std::slice::from_ref(&screen)).unwrap().y, 275);
        let slot = Slot {
            origin: None,
            ..slot
        };
        assert!(slot.at(area, &[screen]).is_none());
    }
}
