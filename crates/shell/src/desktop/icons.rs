//! Coordinates of manually placed icons belong to the monitor they were on.
//! The view may enumerate items after it returns from CreateViewWindow.
use crate::{Monitor, Rect, store, text::taken};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet, btree_map::Entry};
use std::path::Path;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result, w};

mod grid;
#[cfg(test)]
mod restart_tests;
mod spacing;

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

#[derive(Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
struct Snapshot {
    slots: BTreeMap<String, Slot>,
    imported: bool,
    size: Option<i32>,
    arrange: Option<u32>,
}

pub(super) struct Layout {
    saved: Snapshot,
    // Only unmatched slots are eligible on subsequent enumeration events.
    pending: BTreeMap<String, Slot>,
    // DefView parks out-of-bounds items on a temporarily smaller desktop.
    // Remember that placement only until the next layout change or user move.
    parked: BTreeMap<String, POINT>,
    first_batch: bool,
    correction: Option<spacing::Correction>,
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

impl Snapshot {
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

    fn write(&self, file: &Path) -> std::io::Result<()> {
        // The first release included virtual objects that were never on the
        // user's desktop. Retain the original file before replacing it.
        let backup = file.with_file_name("desktop-icons.0.3.0.json");
        if !backup.exists()
            && file.is_file()
            && store::load::<Self>(file).is_none_or(|layout| layout.size.is_none())
        {
            std::fs::copy(file, backup)?;
        }
        store::save(file, self)
    }
}

impl Layout {
    pub fn take_over(home: &Path) {
        let file = home.join("desktop-icons.json");
        let previous = store::load::<Snapshot>(&file).unwrap_or_default();
        if previous.imported {
            return;
        }
        // A stalled Explorer extension must not hold up the desktop forever.
        // A late worker owns no file and cannot overwrite the new layout.
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("Explorer icons".into())
            .spawn(move || {
                let _ = send.send(Snapshot::explorer());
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

    pub fn apply(&self, view: &IFolderView2) {
        unsafe {
            if let Some(size) = self.saved.size
                && icon_size(view) != Some(size)
            {
                let _ = view.SetViewModeAndIconSize(FVM_ICON, size);
            }
            if let Some(flags) = self.saved.arrange {
                let _ = view.SetCurrentFolderFlags(arrangement(), flags & arrangement());
            }
        }
    }

    pub fn read(file: &Path) -> Self {
        let saved = store::load::<Snapshot>(file).unwrap_or_default();
        Self::from_snapshot(saved)
    }

    fn from_snapshot(saved: Snapshot) -> Self {
        Self {
            pending: saved.slots.clone(),
            parked: BTreeMap::new(),
            saved,
            first_batch: true,
            correction: None,
        }
    }

    pub fn reload(&mut self, file: &Path) {
        // A work-area change can arrive before the first enumeration. A
        // later refresh must not turn established neighbours into new ones.
        if let Some(saved) = store::load(file) {
            self.saved = saved;
        }
        self.pending.clone_from(&self.saved.slots);
        self.parked.clear();
    }

    fn align_legacy(&mut self, screens: &[Monitor]) {
        // 0.3.0 saved coordinates from the full screen. If the first row
        // would land under the bar, carry the whole group down together.
        for screen in screens {
            let top = screen.work.top - screen.area.top;
            if top > 0
                && self.pending.values().any(|slot| {
                    slot.origin.is_none()
                        && slot.monitor == screen.name
                        && i64::from(slot.offset.1) * i64::from(screen.dpi)
                            < i64::from(top) * i64::from(slot.dpi)
                })
            {
                for slot in self.pending.values_mut() {
                    if slot.monitor == screen.name && slot.origin.is_none() {
                        slot.origin = Some((0, 0));
                    }
                }
            }
        }
    }

    // Counts alone can't distinguish a returning item from a new one. Leave
    // an incomplete first batch untouched until DefView finishes enumerating.
    fn complete(&self, items: &[(i32, Option<String>)]) -> bool {
        if items.len() != self.pending.len() || items.is_empty() {
            return false;
        }
        let mut seen = HashSet::with_capacity(items.len());
        items.iter().all(|(_, name)| {
            name.as_ref()
                .is_some_and(|key| self.pending.contains_key(key) && seen.insert(key))
        })
    }

    pub fn restore(
        &mut self,
        view: &IFolderView2,
        list: HWND,
        area: Rect,
        screens: &[Monitor],
        early: bool,
    ) -> Result<bool> {
        // Return whether a visible item was positioned. DefView can add
        // another batch of items well after the first restore timer.
        if early && !self.first_batch {
            return Ok(false);
        }
        if let Some(grid) = spacing::repair(list, view) {
            self.correction = Some(grid);
            if self.pending.is_empty() {
                self.pending.clone_from(&self.saved.slots);
            }
        }
        if self.pending.is_empty() {
            self.first_batch = false;
            return Ok(false);
        }
        let flags = unsafe { view.GetCurrentFolderFlags()? };
        if flags & FWF_AUTOARRANGE.0 as u32 != 0 {
            self.first_batch = false;
            return Ok(false);
        }
        let count = unsafe { view.ItemCount(SVGIO_ALLVIEW)? };
        if early && count as usize != self.pending.len() {
            return Ok(false);
        }
        let items = (0..count).map(|index| (index, name(view, index)));
        self.align_legacy(screens);
        let mut spacing = POINT::default();
        let snap = flags & FWF_SNAPTOGRID.0 as u32 != 0
            && unsafe { view.GetSpacing(&mut spacing) }.is_ok()
            && spacing.x > 1
            && spacing.y > 1;
        let step = snap.then_some(spacing);
        let locate = |index| position(view, index);
        let moves = if early {
            let items: Vec<_> = items.collect();
            if !self.complete(&items) {
                return Ok(false);
            }
            self.plan(area, screens, step, items.into_iter(), locate)
        } else {
            self.plan(area, screens, step, items, locate)
        };
        // Submit a single move, including swaps. Moving items one by one
        // allows the list to snap onto a cell its old occupant hasn't left.
        if moves.is_empty() {
            return Ok(false);
        }
        move_batch(view, &moves, Motion::Restore)?;
        super::note(format_args!(
            "restored {} desktop icons, grid {spacing:?}",
            moves.len()
        ));
        for (_, key, _) in moves {
            self.pending.remove(&key);
            self.parked.remove(&key);
        }
        Ok(true)
    }

    fn plan(
        &mut self,
        area: Rect,
        screens: &[Monitor],
        spacing: Option<POINT>,
        items: impl Iterator<Item = (i32, Option<String>)>,
        mut position: impl FnMut(i32) -> Option<POINT>,
    ) -> Vec<(i32, String, POINT)> {
        let first = self.first_batch;
        let mut targets = Vec::new();
        let mut others = Vec::new();
        for (index, key) in items {
            self.first_batch = false;
            let mut newcomer = None;
            let mut located = None;
            if let Some(key) = key {
                if let Some(slot) = self.pending.get(&key) {
                    if let Some(mut at) = slot.at(area, screens) {
                        if let Some(grid) = self.correction
                            && spacing == Some(grid.step)
                            && let Some(screen) = screens.iter().find(|s| s.name == slot.monitor)
                        {
                            at = grid.project(screen.work.moved(-area.left, -area.top), at);
                        }
                        targets.push((index, key, at));
                        continue;
                    }
                    if slot.origin.is_some()
                        && screens.iter().any(|s| s.name == slot.monitor)
                        && let Entry::Vacant(parked) = self.parked.entry(key)
                        && let Some(at) = position(index)
                        && Slot::from(at, area, screens)
                            .is_some_and(|s| s.at(area, screens) == Some(at))
                    {
                        parked.insert(at);
                        located = Some(at);
                    }
                } else if first {
                    newcomer = Some(key);
                }
            }
            if spacing.is_some() {
                others.push((index, newcomer, located));
            }
        }
        let Some(step) = spacing else { return targets };
        // An absent slot can stay pending throughout the session. Avoid
        // resolving every other PIDL on each reorder when it hasn't arrived.
        if targets.is_empty() {
            return targets;
        }
        let mut points: Vec<_> = targets.iter().map(|t| Some(t.2)).collect();
        let mut fixed = Vec::new();
        let mut incoming = Vec::new();
        // A new icon may have been auto-placed exactly on a returning
        // icon's saved location. Only that first-batch tie is provisional.
        let occupied = others.iter().any(|(_, key, _)| key.is_some()).then(|| {
            targets
                .iter()
                .map(|t| (t.2.x, t.2.y))
                .collect::<HashSet<_>>()
        });
        for (index, newcomer, located) in others {
            let Some(at) = located.or_else(|| position(index)) else {
                continue;
            };
            if let Some(key) = newcomer
                && occupied
                    .as_ref()
                    .is_some_and(|cells| cells.contains(&(at.x, at.y)))
            {
                incoming.push((index, key, at));
            } else {
                fixed.push(at);
            }
        }
        let separate = |fixed: &[POINT], points: &mut [Option<POINT>]| {
            for screen in screens {
                let work = screen.work.moved(-area.left, -area.top);
                grid::separate(work, step, fixed, points);
            }
        };
        let mut moves = Vec::with_capacity(targets.len() + incoming.len());
        if !incoming.is_empty() {
            let mut free: Vec<_> = incoming.iter().map(|t| Some(t.2)).collect();
            let established = fixed.len();
            fixed.extend(targets.iter().map(|t| t.2));
            separate(&fixed, &mut free);
            fixed.truncate(established);
            for ((index, key, old), point) in incoming.into_iter().zip(free) {
                // If the display is full, leave its occupant fixed and let
                // the usual restore rule try the returning icon instead.
                let to = point.unwrap_or(old);
                fixed.push(to);
                if to != old {
                    moves.push((index, key, to));
                }
            }
        }
        separate(&fixed, &mut points);
        moves.extend(
            targets
                .into_iter()
                .zip(points)
                .filter_map(|((index, key, _), point)| Some((index, key, point?))),
        );
        moves
    }

    pub fn save(
        &mut self,
        file: &Path,
        view: &IFolderView2,
        area: Rect,
        screens: &[Monitor],
    ) -> Result<()> {
        let mut next = self.saved.positions(view, area, screens)?;
        self.keep_placements(&mut next, area, screens);
        self.save_snapshot(file, next)?;
        Ok(())
    }

    fn keep_placements(&mut self, next: &mut Snapshot, area: Rect, screens: &[Monitor]) {
        for (key, current) in &mut next.slots {
            let Some(original) = self.saved.slots.get(key) else {
                continue;
            };
            if *original == *current || original.origin.is_none() {
                continue;
            }
            let observed = current.at(area, screens);
            let keep = match original.at(area, screens) {
                // A projected pixel may have lost precision at a lower DPI.
                // Keep its original units when the user has not moved it.
                Some(at) => observed == Some(at),
                None if self.pending.contains_key(key) => observed.is_none_or(|at| {
                    // Enumeration may not have supplied a position at restore.
                    *self.parked.entry(key.clone()).or_insert(at) == at
                }),
                None => false,
            };
            if keep {
                current.clone_from(original);
            }
        }
    }

    fn save_snapshot(&mut self, file: &Path, next: Snapshot) -> std::io::Result<bool> {
        // Selection and focus events can schedule a save without changing
        // the layout. Compare names and preferences too, not just coordinates.
        if next.slots.is_empty() || (next == self.saved && file.is_file()) {
            return Ok(false);
        }
        next.write(file)?;
        // Only retire a pending fallback after its replacement is durable.
        self.parked.retain(|key, _| {
            if next
                .slots
                .get(key)
                .is_some_and(|slot| self.saved.slots.get(key) != Some(slot))
            {
                self.pending.remove(key);
                return false;
            }
            true
        });
        self.saved = next;
        Ok(true)
    }
}

impl Snapshot {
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
            if let Some(slot) = position(view, index)
                .and_then(|point| Slot::from(point, area, screens))
                .or_else(|| self.slots.get(&key).cloned())
            {
                slots.insert(key, slot);
            }
        }
        Ok(Self {
            slots,
            // A layout first saved after signing in without Explorer belongs
            // to this desktop too. A later live switch must not replace it.
            imported: true,
            size: icon_size(view).or(self.size),
            arrange: unsafe { view.GetCurrentFolderFlags() }
                .ok()
                .map(|flags| flags & arrangement())
                .or(self.arrange),
        })
    }
}

pub(super) enum Motion {
    Restore,
    Drop,
}

// The middle element belongs to the caller (a name on restore, the
// old location on drop). Free every PIDL even if an item vanished.
pub(super) fn move_batch<T>(
    view: &IFolderView2,
    moves: &[(i32, T, POINT)],
    motion: Motion,
) -> Result<()> {
    let mut items = Vec::with_capacity(moves.len());
    let mut locations = Vec::with_capacity(moves.len());
    let result = (|| unsafe {
        for (index, _, at) in moves {
            items.push(view.Item(*index)?.cast_const());
            locations.push(*at);
        }
        let mut flags = SVSI_POSITIONITEM.0 | SVSI_NOTAKEFOCUS.0;
        if matches!(motion, Motion::Drop) {
            flags |= SVSI_SELECT.0;
        }
        let positioned = view.SelectAndPositionItems(
            items.len() as u32,
            items.as_ptr(),
            Some(locations.as_ptr()),
            flags as u32,
        );
        // Some hosts refuse the method for their own drops. Only after
        // every PIDL was resolved may drag.rs try the list directly.
        match motion {
            Motion::Restore => positioned,
            Motion::Drop => Ok(()),
        }
    })();
    for item in items {
        unsafe { CoTaskMemFree(Some(item.cast())) };
    }
    result
}

pub(super) use grid::room_for_drop;

fn position(view: &IFolderView2, index: i32) -> Option<POINT> {
    unsafe {
        let item = view.Item(index).ok()?;
        let at = view.GetItemPosition(item);
        CoTaskMemFree(Some(item.cast()));
        at.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_switch_preserves_legacy_positions_and_applies_the_new_work_area() {
        let original = r#"{"slots":{"example":{"offset":[12,10],"monitor":"primary","dpi":96}}}"#;
        let mut layout = Layout::from_snapshot(serde_json::from_str(original).unwrap());
        assert!(!layout.saved.imported);
        assert!(layout.saved.size.is_none());
        let screen = Monitor {
            name: "primary".into(),
            primary: true,
            handle: 0,
            dpi: 192,
            area: Rect::new(0, 0, 3840, 2160),
            work: Rect::new(0, 90, 3840, 2070),
        };
        let mut next_row = layout.pending["example"].clone();
        next_row.offset.1 += 85;
        layout.pending.insert("next".into(), next_row);
        layout.align_legacy(std::slice::from_ref(&screen));
        let below = layout.pending["next"]
            .at(
                Rect::new(-3840, 90, 11520, 2070),
                std::slice::from_ref(&screen),
            )
            .unwrap();
        assert_eq!((below.x, below.y), (3864, 190));
        let at = layout.pending["example"]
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
