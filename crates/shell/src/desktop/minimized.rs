//! Only the shell owns the placement of minimized top-level windows.
use windows::Win32::UI::WindowsAndMessaging::*;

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
}

impl Minimized {
    pub fn hide() -> Self {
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
        Self { added }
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
    }
}
