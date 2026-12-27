//! Only the shell owns the placement of minimized top-level windows.
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, s, w};

type TaskWindow = unsafe extern "system" fn() -> HWND;
type Register = unsafe extern "system" fn(HWND) -> BOOL;

// USER32 honours ARW_HIDE only while the desktop has a task window. Keep
// it separate from the shell hook that handles commands for the bar.
fn register() -> Option<HWND> {
    unsafe {
        let user = GetModuleHandleW(w!("user32.dll")).ok()?;
        let current = GetProcAddress(user, s!("GetTaskmanWindow"))?;
        let current =
            std::mem::transmute::<unsafe extern "system" fn() -> isize, TaskWindow>(current);
        if !current().is_invalid() {
            super::note("task window already registered");
            return None;
        }
        let set = GetProcAddress(user, s!("SetTaskmanWindow"))?;
        let set = std::mem::transmute::<unsafe extern "system" fn() -> isize, Register>(set);
        let task = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .ok()?;
        if current().is_invalid() {
            let _ = set(task);
            if current() == task {
                super::note("task window registered");
                return Some(task);
            }
        }
        let _ = DestroyWindow(task);
        super::note("task window registration refused");
    }
    None
}

fn metrics(action: SYSTEM_PARAMETERS_INFO_ACTION, values: &mut MINIMIZEDMETRICS) -> bool {
    values.cbSize = size_of::<MINIMIZEDMETRICS>() as u32;
    unsafe {
        SystemParametersInfoW(
            action,
            values.cbSize,
            Some(std::ptr::from_mut(values).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    }
}

pub(super) struct Minimized {
    added: bool,
    task: Option<HWND>,
}

impl Minimized {
    pub fn hide() -> Self {
        let task = register();
        let mut values = MINIMIZEDMETRICS::default();
        let mut added = false;
        if metrics(SPI_GETMINIMIZEDMETRICS, &mut values) {
            if values.iArrange.0 & ARW_HIDE == 0 {
                values.iArrange.0 |= ARW_HIDE;
                added = metrics(SPI_SETMINIMIZEDMETRICS, &mut values);
            }
            // Existing minimized windows still have their old positions.
            unsafe {
                ArrangeIconicWindows(GetDesktopWindow());
            }
        }
        Self { added, task }
    }
}

impl Drop for Minimized {
    fn drop(&mut self) {
        let mut values = MINIMIZEDMETRICS::default();
        if self.added
            && metrics(SPI_GETMINIMIZEDMETRICS, &mut values)
            && values.iArrange.0 & ARW_HIDE != 0
        {
            values.iArrange.0 &= !ARW_HIDE;
            metrics(SPI_SETMINIMIZEDMETRICS, &mut values);
        }
        if let Some(task) = self.task {
            let _ = unsafe { DestroyWindow(task) };
        }
    }
}
