use super::{Preview, text};
use serde::{Deserialize, Serialize};
use std::io;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{EDD_GET_DEVICE_INTERFACE_NAME, GetSystemMetrics, SM_REMOTESESSION};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

impl Mode {
    pub fn label(&self) -> String {
        let size = format!("{} × {}", self.width, self.height);
        if self.hz > 1 { format!("{size} · {} Hz", self.hz) } else { size }
    }

    fn of(mode: &DEVMODEW) -> Self {
        Self { width: mode.dmPelsWidth, height: mode.dmPelsHeight, hz: mode.dmDisplayFrequency }
    }

    fn selectable(self) -> bool {
        self.width != 0 && self.height != 0 && self.hz > 1
    }
}

#[derive(Clone, Debug)]
pub struct Display {
    pub name: String,
    pub current: Mode,
    pub modes: Vec<Mode>,
    source: Option<Source>,
}

// The same DISPLAY number can be assigned to a different monitor after a hotplug.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    adapter: String,
    monitor: String,
    orientation: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    source: Source,
    from: Mode,
    to: Mode,
}

impl Display {
    pub(super) fn sample(name: &str) -> Self {
        let current = Mode { width: 2560, height: 1440, hz: 120 };
        let modes = vec![current, Mode { hz: 60, ..current }, Mode { width: 1920, height: 1080, hz: 60 }];
        Self { name: name.into(), current, modes, source: None }
    }

    pub fn try_mode(&self, mode: Mode) -> io::Result<Preview> {
        let source = self.source.clone().ok_or(io::ErrorKind::Unsupported)?;
        if mode == self.current || !self.modes.contains(&mode) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Preview::start(Change { source, from: self.current, to: mode })
    }
}

fn devices(parent: Option<&[u16; 32]>) -> impl Iterator<Item = DISPLAY_DEVICEW> {
    (0..).map_while(move |index| {
        let mut device = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        let (parent, flags) = match parent {
            None => (PCWSTR::null(), 0),
            Some(name) => (PCWSTR(name.as_ptr()), EDD_GET_DEVICE_INTERFACE_NAME),
        };
        unsafe { EnumDisplayDevicesW(parent, index, &mut device, flags) }.as_bool().then_some(device)
    })
}

fn setting(adapter: PCWSTR, index: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe { EnumDisplaySettingsW(adapter, index, &mut mode) }.as_bool().then_some(mode)
}

fn supported(mode: &DEVMODEW) -> bool {
    mode.dmBitsPerPel == 32 && unsafe { mode.Anonymous2.dmDisplayFlags } == 0 && Mode::of(mode).selectable()
}

fn inspect(device: &DISPLAY_DEVICEW, korean: bool, list: bool) -> Option<Display> {
    let flags = device.StateFlags;
    if !flags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP)
        || flags.contains(DISPLAY_DEVICE_MIRRORING_DRIVER)
        || device.DeviceName[0] == 0
        || !device.DeviceName.contains(&0)
    {
        return None;
    }
    let adapter = PCWSTR(device.DeviceName.as_ptr());
    let raw = setting(adapter, ENUM_CURRENT_SETTINGS)?;
    let current = Mode::of(&raw);
    let number = text(&device.DeviceName);
    let suffix = number.strip_prefix(r"\\.\DISPLAY").unwrap_or(&number);
    let title = if korean { "디스플레이" } else { "Display" };
    let mut name = format!("{title} {suffix}");
    let mut monitors = devices(Some(&device.DeviceName)).filter(|d| d.StateFlags.contains(DISPLAY_DEVICE_ACTIVE));
    let monitor = monitors.next();
    if let Some(label) = monitor.map(|d| text(&d.DeviceString)).filter(|s| !s.is_empty()) {
        name.push_str(&format!(" · {label}"));
    }
    // Cloned outputs, remoting and drivers without a stable ID stay read-only.
    let id = monitor.filter(|d| d.DeviceID.contains(&0)).map(|d| text(&d.DeviceID)).unwrap_or_default();
    let identified = !id.is_empty()
        && monitors.next().is_none()
        && !flags.contains(DISPLAY_DEVICE_REMOTE)
        && !flags.contains(DISPLAY_DEVICE_RDPUDD)
        && unsafe { GetSystemMetrics(SM_REMOTESESSION) } == 0;
    let layout = unsafe { raw.Anonymous1.Anonymous2 };
    let source = identified.then_some(Source { adapter: number, monitor: id, orientation: layout.dmDisplayOrientation.0 });
    let mut modes = vec![current];
    if identified && supported(&raw) && list {
        for mode in (0..).map_while(|index| setting(adapter, ENUM_DISPLAY_SETTINGS_MODE(index))) {
            if supported(&mode) {
                modes.push(Mode::of(&mode));
            }
        }
        modes.sort_unstable_by(|a, b| b.cmp(a));
        modes.dedup();
    }
    Some(Display { name, current, modes, source })
}

pub(super) fn displays(korean: bool) -> Vec<Display> {
    devices(None).filter_map(|d| inspect(&d, korean, true)).collect()
}

trait Screen {
    fn live(&self, list: bool) -> Option<Display>;
    fn set(&self, mode: Mode, flags: CDS_TYPE) -> bool;
}

impl Screen for Source {
    fn live(&self, list: bool) -> Option<Display> {
        let device = devices(None).find(|d| text(&d.DeviceName) == self.adapter)?;
        inspect(&device, false, list)
    }

    fn set(&self, mode: Mode, flags: CDS_TYPE) -> bool {
        // Never alter position, rotation, colour depth, the primary monitor or the registry.
        let request = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            dmFields: DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY,
            dmPelsWidth: mode.width,
            dmPelsHeight: mode.height,
            dmDisplayFrequency: mode.hz,
            ..Default::default()
        };
        let wide: Vec<_> = self.adapter.encode_utf16().chain([0]).collect();
        let result = unsafe { ChangeDisplaySettingsExW(PCWSTR(wide.as_ptr()), Some(&request), None, flags, None) };
        result == DISP_CHANGE_SUCCESSFUL
    }
}

impl Change {
    pub(super) fn preview(&self, decide: impl FnOnce() -> bool) -> io::Result<bool> {
        self.run(&self.source, decide)
    }

    fn current(&self, screen: &dyn Screen) -> Option<Mode> {
        screen.live(false).filter(|d| d.source.as_ref() == Some(&self.source)).map(|d| d.current)
    }

    fn run(&self, screen: &dyn Screen, decide: impl FnOnce() -> bool) -> io::Result<bool> {
        let display = screen.live(true).ok_or(io::ErrorKind::NotFound)?;
        if !self.matches(&display) || !screen.set(self.from, CDS_TEST) || !screen.set(self.to, CDS_TEST) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if self.current(screen) != Some(self.from) {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut restore = Restore { change: self, screen, applied: Some(self.to) };
        if !screen.set(self.to, CDS_TYPE(0)) {
            return Err(io::Error::other("Could not switch display mode"));
        }
        let observed = self.current(screen).ok_or(io::ErrorKind::NotFound)?;
        if observed != self.to {
            // Some drivers round the refresh rate. Undo the actual result, not just the request.
            restore.applied = Some(observed);
            return Err(io::Error::other("The driver did not select the requested mode"));
        }
        if decide() && self.current(screen) == Some(self.to) {
            restore.applied = None;
            return Ok(true);
        }
        restore.undo()?;
        Ok(false)
    }

    fn matches(&self, display: &Display) -> bool {
        display.source.as_ref() == Some(&self.source)
            && display.current == self.from
            && self.from != self.to
            && self.to.selectable()
            && display.modes.contains(&self.to)
    }
}

struct Restore<'a> {
    change: &'a Change,
    screen: &'a dyn Screen,
    applied: Option<Mode>,
}

impl Restore<'_> {
    fn undo(&mut self) -> io::Result<()> {
        let Some(applied) = self.applied else { return Ok(()) };
        let change = self.change;
        let current = || change.current(self.screen);
        match current() {
            Some(mode) if mode == change.from => (),
            Some(mode) if mode == applied => {
                if !self.screen.set(change.from, CDS_TYPE(0)) || current() != Some(change.from) {
                    return Err(io::Error::other("Could not restore the previous mode"));
                }
            }
            // A new monitor or a later choice made outside Tsuta takes precedence.
            _ => return Err(io::ErrorKind::NotFound.into()),
        }
        self.applied = None;
        Ok(())
    }
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let _ = self.undo();
    }
}

#[cfg(test)]
mod tests;
