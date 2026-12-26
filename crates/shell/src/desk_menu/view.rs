//! Explorer owns both the layout and the selection. All calls here are on one STA.

use super::{Action, Item, Menu, Size, Sort, View};
use crate::text::wide;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_DateModified, PKEY_ItemNameDisplay, PKEY_ItemTypeText, PKEY_Size,
};
use windows::Win32::System::Com::*;
use windows::Win32::System::SystemServices::{SFGAO_FILESYSTEM, SFGAO_FOLDER, SFGAO_LINK};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PWSTR, Result, w};

impl Sort {
    fn key(self) -> PROPERTYKEY {
        match self {
            Self::Name => PKEY_ItemNameDisplay,
            Self::Size => PKEY_Size,
            Self::Type => PKEY_ItemTypeText,
            Self::Date => PKEY_DateModified,
        }
    }

    fn of(key: PROPERTYKEY) -> Self {
        [Self::Size, Self::Type, Self::Date]
            .into_iter()
            .find(|sort| sort.key() == key)
            .unwrap_or(Self::Name)
    }
}

impl Size {
    fn pixels(self) -> i32 {
        match self {
            Self::Small => 32,
            Self::Medium => 48,
            Self::Large => 96,
        }
    }

    // Ctrl+wheel also allows sizes in between.
    fn of(pixels: i32) -> Self {
        match pixels {
            ..40 => Self::Small,
            40..72 => Self::Medium,
            _ => Self::Large,
        }
    }
}

fn path(letters: PWSTR) -> Result<PathBuf> {
    if letters.is_null() {
        return Err(E_FAIL.into());
    }
    unsafe {
        let value = OsString::from_wide(letters.as_wide());
        CoTaskMemFree(Some(letters.0.cast()));
        Ok(value.into())
    }
}

fn item(shell: IShellItem) -> Result<Item> {
    unsafe {
        let flags = shell.GetAttributes(SFGAO_FOLDER | SFGAO_FILESYSTEM | SFGAO_LINK)?;
        let virtual_item = !flags.contains(SFGAO_FILESYSTEM);
        let kind = if virtual_item {
            SIGDN_DESKTOPABSOLUTEPARSING
        } else {
            SIGDN_FILESYSPATH
        };
        Ok(Item {
            path: path(shell.GetDisplayName(kind)?)?,
            folder: flags.contains(SFGAO_FOLDER) && !flags.contains(SFGAO_LINK),
            virtual_item,
        })
    }
}

fn accessible(list: HWND) -> Result<IAccessible> {
    unsafe {
        let mut raw = std::ptr::null_mut();
        AccessibleObjectFromWindow(list, OBJID_CLIENT.0 as u32, &IAccessible::IID, &mut raw)?;
        if raw.is_null() {
            return Err(E_FAIL.into());
        }
        Ok(IAccessible::from_raw(raw))
    }
}

/// The list knows the outline of each icon and its wrapped label. Its child IDs need not be folder indices.
fn hit(list: &IAccessible, (x, y): (i32, i32), until: Instant) -> Result<bool> {
    unsafe {
        let child = list.accHitTest(x, y)?;
        let (object, child) = match IDispatch::try_from(&child) {
            Ok(dispatch) => (dispatch.cast::<IAccessible>()?, VARIANT::from(0i32)),
            Err(_) => (list.clone(), child),
        };
        let role = i32::try_from(&object.get_accRole(&child)?)? as u32;
        if role == ROLE_SYSTEM_LIST {
            return Ok(false);
        }
        if role != ROLE_SYSTEM_LISTITEM {
            return Err(E_FAIL.into());
        }
        let selected = || -> Result<bool> {
            let flags = i32::try_from(&object.get_accState(&child)?)? as u32;
            Ok(flags & STATE_SYSTEM_SELECTED != 0)
        };
        if !selected()? {
            in_time(until)?;
            object.accSelect(SELFLAG_TAKESELECTION as i32, &child)?;
            if !selected()? {
                return Err(E_FAIL.into());
            }
        }
        Ok(true)
    }
}

fn in_time(until: Instant) -> Result<()> {
    if Instant::now() >= until {
        return Err(E_ABORT.into());
    }
    Ok(())
}

struct Search {
    until: Instant,
    interrupted: Receiver<()>,
}

impl Search {
    fn check(&self) -> Result<()> {
        if self.interrupted.try_recv() == Err(TryRecvError::Empty) {
            in_time(self.until)
        } else {
            Err(E_ABORT.into())
        }
    }

    fn pause(&self, delay: Duration) -> Result<()> {
        let left = self.until.saturating_duration_since(Instant::now());
        match self.interrupted.recv_timeout(delay.min(left)) {
            Err(RecvTimeoutError::Timeout) => self.check(),
            _ => Err(E_ABORT.into()),
        }
    }
}

fn still_wanted(before: &[Item], now: &[Item], wanted: &Path) -> bool {
    now == before || matches!(now, [one] if one.path == wanted)
}

fn announce(wanted: &Path) -> Result<()> {
    let about = wanted.metadata().map_err(|_| E_ABORT)?;
    let event = if about.is_dir() {
        SHCNE_MKDIR
    } else {
        SHCNE_CREATE
    };
    let name = wide(wanted);
    unsafe {
        SHChangeNotify(
            event,
            SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
            Some(name.as_ptr().cast()),
            None,
        )
    };
    Ok(())
}

pub(super) struct Desktop {
    shell: IShellView,
    view: IFolderView2,
    folder: PathBuf,
    list: HWND,
    icons: Option<IAccessible>,
}

impl Desktop {
    pub fn open() -> Result<Self> {
        unsafe {
            let shell = if crate::desktop::active() {
                crate::desktop::current()?
            } else {
                let windows: IShellWindows =
                    CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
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
                browser.QueryActiveShellView()?
            };
            let list = FindWindowExW(Some(shell.GetWindow()?), None, w!("SysListView32"), None)?;
            let folder = path(SHGetKnownFolderPath(
                &FOLDERID_Desktop,
                KF_FLAG_DONT_VERIFY,
                None,
            )?)?;
            Ok(Self {
                view: shell.cast()?,
                shell,
                folder,
                list,
                icons: accessible(list).ok(),
            })
        }
    }

    pub fn alive(&self) -> bool {
        unsafe { IsWindow(Some(self.list)).as_bool() }
    }

    fn settings(&self) -> Result<View> {
        unsafe {
            let flags = self.view.GetCurrentFolderFlags()?;
            let mut size = 0;
            let mut mode = FVM_AUTO;
            self.view.GetViewModeAndIconSize(&mut mode, &mut size)?;
            let mut column = SORTCOLUMN::default();
            let _ = self.view.GetSortColumns(std::slice::from_mut(&mut column));
            Ok(View {
                size: Size::of(size),
                sort: Sort::of(column.propkey),
                descending: column.direction == SORT_DESCENDING,
                auto_arrange: flags & FWF_AUTOARRANGE.0 as u32 != 0,
                align: flags & FWF_SNAPTOGRID.0 as u32 != 0,
                icons: flags & FWF_NOICONS.0 as u32 == 0 && IsWindowVisible(self.list).as_bool(),
            })
        }
    }

    fn selection(&self, until: Instant) -> Result<Vec<Item>> {
        unsafe {
            let selected = self.view.GetSelection(false)?;
            (0..selected.GetCount()?)
                .map(|index| {
                    in_time(until)?;
                    item(selected.GetItemAt(index)?)
                })
                .collect()
        }
    }

    fn position(&self, size: Size) -> Result<(i32, i32)> {
        unsafe {
            let index = self.view.GetFocusedItem()?;
            let pidl = self.view.Item(index)?;
            let point = self.view.GetItemPosition(pidl);
            CoTaskMemFree(Some(pidl.cast()));
            let mut point = point?;
            ClientToScreen(self.list, &mut point).ok()?;
            Ok((point.x + size.pixels() / 2, point.y + size.pixels() / 2))
        }
    }

    fn clear(&self, until: Instant) -> Result<()> {
        unsafe {
            in_time(until)?;
            let _ = self
                .shell
                .SelectItem(std::ptr::null(), SVSI_DESELECTOTHERS.0 as u32);
            // Older shell views can reject a null item across process boundaries.
            let count = self.view.ItemCount(SVGIO_SELECTION)?;
            for _ in 0..count {
                let index = self.view.GetSelectedItem(-1)?;
                if index < 0 {
                    break;
                }
                in_time(until)?;
                self.view.SelectItem(index, SVSI_DESELECT.0 as u32)?;
            }
            Ok(())
        }
    }

    pub fn read(&self, mut at: (i32, i32), keyboard: bool, until: Instant) -> Result<Menu> {
        let view = self.settings()?;
        let selected = || unsafe { self.view.ItemCount(SVGIO_SELECTION).map(|count| count > 0) };
        let items = if keyboard {
            if view.icons && selected()? {
                at = self.position(view.size).unwrap_or(at);
                self.selection(until)?
            } else {
                Vec::new()
            }
        } else if view.icons && hit(self.icons.as_ref().ok_or(E_FAIL)?, at, until)? {
            let items = self.selection(until)?;
            if items.is_empty() {
                return Err(E_FAIL.into());
            }
            items
        } else {
            if selected()? {
                self.clear(until)?;
            }
            Vec::new()
        };
        Ok(Menu {
            at,
            keyboard,
            folder: self.folder.clone(),
            items,
            view,
        })
    }

    fn flag(&self, flag: FOLDERFLAGS, on: bool) -> Result<()> {
        let mask = flag.0 as u32;
        unsafe {
            self.view
                .SetCurrentFolderFlags(mask, if on { mask } else { 0 })
        }
    }

    fn matches(&self, index: i32, wanted: &Path) -> bool {
        index >= 0
            && unsafe {
                self.view
                    .GetItem::<IShellItem>(index)
                    .and_then(|item| item.GetDisplayName(SIGDN_FILESYSPATH))
                    .and_then(path)
                    .is_ok_and(|name| name == wanted)
            }
    }

    fn current(&self, until: Instant) -> Result<Vec<Item>> {
        if unsafe { self.view.ItemCount(SVGIO_SELECTION)? } == 0 {
            Ok(Vec::new())
        } else {
            self.selection(until)
        }
    }

    fn find(&self, wanted: &Path, search: &Search, before: &[Item]) -> Result<i32> {
        search.check()?;
        unsafe {
            if let Ok(index) = self.view.GetSelectedItem(-1)
                && self.matches(index, wanted)
            {
                return Ok(index);
            }
            let mut last = None;
            let mut rescan = Instant::now();
            let mut delay = Duration::from_millis(24);
            loop {
                let count = self.view.ItemCount(SVGIO_ALLVIEW)?;
                // An item can have a slot before its name is available, or replace a removed item.
                if last != Some(count) || Instant::now() >= rescan {
                    for index in 0..count {
                        search.check()?;
                        if self.matches(index, wanted) {
                            return Ok(index);
                        }
                    }
                    rescan = Instant::now() + Duration::from_millis(300);
                }
                if last.is_none() {
                    search.check()?;
                    announce(wanted)?;
                }
                last = Some(count);
                search.pause(delay)?;
                delay = (delay * 2).min(Duration::from_millis(150));
                if !still_wanted(before, &self.current(search.until)?, wanted) {
                    return Err(E_ABORT.into());
                }
            }
        }
    }

    /// The desktop merges several folders. Opening the parent of an absolute PIDL can open a folder window.
    pub fn rename(
        &self,
        wanted: &Path,
        window: HWND,
        until: Instant,
        interrupted: Receiver<()>,
    ) -> Result<()> {
        let search = Search { until, interrupted };
        search.check()?;
        let before = self.current(until)?;
        let index = self.find(wanted, &search, &before)?;
        let flags = SVSI_DESELECTOTHERS.0 | SVSI_FOCUSED.0 | SVSI_ENSUREVISIBLE.0;
        unsafe {
            search.check()?;
            if !still_wanted(&before, &self.current(until)?, wanted) {
                return Err(E_ABORT.into());
            }
            crate::keys::menu_focus(window);
            search.check()?;
            let _ = SetForegroundWindow(GetAncestor(self.list, GA_ROOT));
            self.view
                .SelectItem(index, (SVSI_SELECT.0 | flags) as u32)?;
            if !matches!(self.selection(until)?.as_slice(), [one] if one.path == wanted) {
                return Err(E_FAIL.into());
            }
            search.check()?;
            if self.view.DoRename().is_ok() {
                return Ok(());
            }
            if !self.matches(index, wanted) {
                return Err(E_FAIL.into());
            }
            search.check()?;
            self.view.SelectItem(index, (SVSI_EDIT.0 | flags) as u32)?;
        }
        Ok(())
    }

    pub fn act(&self, action: &Action, until: Instant) -> Result<()> {
        in_time(until)?;
        unsafe {
            match *action {
                Action::Size(size) => self.view.SetViewModeAndIconSize(FVM_ICON, size.pixels()),
                Action::Sort(sort, descending) => self.view.SetSortColumns(&[SORTCOLUMN {
                    propkey: sort.key(),
                    direction: if descending {
                        SORT_DESCENDING
                    } else {
                        SORT_ASCENDING
                    },
                }]),
                Action::AutoArrange(on) => self.flag(FWF_AUTOARRANGE, on),
                Action::Align(on) => self.flag(FWF_SNAPTOGRID, on),
                Action::Icons(on) => self.flag(FWF_NOICONS, !on),
                Action::Refresh => self.shell.Refresh(),
                Action::SelectAll => {
                    let count = self.view.ItemCount(SVGIO_ALLVIEW)?;
                    let _ = self.view.SelectItem(-1, SVSI_SELECT.0 as u32);
                    if count != self.view.ItemCount(SVGIO_SELECTION)? {
                        for index in 0..count {
                            in_time(until)?;
                            self.view.SelectItem(index, SVSI_SELECT.0 as u32)?;
                        }
                    }
                    Ok(())
                }
                Action::Rename(_) | Action::Windows(_) => unreachable!(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_command_wakes_a_search_and_another_selection_ends_it() {
        let (hold, interrupted) = std::sync::mpsc::channel();
        let waiting = Search {
            until: Instant::now() + Duration::from_secs(3),
            interrupted,
        };
        assert!(waiting.check().is_ok());
        drop(hold);
        assert_eq!(
            waiting.pause(Duration::from_secs(3)).unwrap_err().code(),
            E_ABORT
        );
        let file = |name: &str| Item {
            path: name.into(),
            virtual_item: false,
            folder: true,
        };
        let before = [file("old")];
        let wanted = Path::new("new");
        assert!(still_wanted(&before, &before, wanted));
        assert!(still_wanted(&before, &[file("new")], wanted));
        assert!(!still_wanted(&before, &[file("different")], wanted));
        assert!(!still_wanted(&[], &[file("different")], wanted));
        assert!(!still_wanted(&before, &[], wanted));
    }

    #[test]
    fn commands_read_back_under_the_same_names() {
        for size in [Size::Small, Size::Medium, Size::Large] {
            assert_eq!(size, Size::of(size.pixels()));
        }
        for sort in [Sort::Name, Sort::Size, Sort::Type, Sort::Date] {
            assert_eq!(sort, Sort::of(sort.key()));
        }
    }
}
