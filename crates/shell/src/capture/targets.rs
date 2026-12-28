//! Pick from what was visible before the overlay opened. No target is raised,
//! asked to redraw itself or read through a private window surface.

use super::{Mode, selection};
use crate::windows::{seen_frame, top_windows};
use crate::{Monitor, Rect};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Default)]
pub(super) struct Targets {
    pub bounds: Rect,
    pub screens: Vec<Monitor>,
    windows: Vec<Visible>,
}

struct Visible {
    area: Rect,
    protected: bool,
}

impl Targets {
    pub fn new(bounds: Rect) -> Self {
        let shell = unsafe { GetShellWindow() };
        let windows = top_windows()
            .into_iter()
            .filter(|&w| w != shell)
            .filter_map(visible)
            .collect();
        Self {
            bounds,
            screens: crate::monitors(),
            windows,
        }
    }

    pub fn selected(&self, mode: Mode, down: Option<POINT>, at: POINT) -> Option<Rect> {
        if mode == Mode::Area {
            return selection(self.bounds, down?, at);
        }
        let area = self.hit(mode, at)?;
        // A click dragged off a window or onto the next display never confirms
        // the new target. Neither keyboard switching nor hovering can commit.
        if let Some(down) = down
            && self.hit(mode, down) != Some(area)
        {
            return None;
        }
        let part = area.shared(&self.bounds);
        (!part.is_empty()).then(|| part.moved(-self.bounds.left, -self.bounds.top))
    }

    fn hit(&self, mode: Mode, at: POINT) -> Option<Rect> {
        let point = Rect::new(at.x, at.y, 1, 1);
        if !self.bounds.contains(&point) {
            return None;
        }
        match mode {
            Mode::Window => self
                .windows
                .iter()
                .find(|w| w.area.contains(&point))
                .filter(|w| !w.protected)
                .map(|w| w.area),
            Mode::Screen => self
                .screens
                .iter()
                .find(|s| s.area.contains(&point))
                .map(|s| s.area),
            Mode::Area => None,
        }
    }
}

fn visible(handle: HWND) -> Option<Visible> {
    unsafe {
        if !IsWindowVisible(handle).as_bool() || IsIconic(handle).as_bool() {
            return None;
        }
        let style = WINDOW_EX_STYLE(GetWindowLongPtrW(handle, GWL_EXSTYLE) as u32);
        if style.contains(WS_EX_TRANSPARENT) || style.contains(WS_EX_NOACTIVATE) {
            return None;
        }
        let mut cloak = 0u32;
        let _ = DwmGetWindowAttribute(handle, DWMWA_CLOAKED, (&raw mut cloak).cast(), 4);
        if cloak != 0 {
            return None;
        }
        let mut class = [0; 32];
        GetClassNameW(handle, &mut class);
        if matches!(
            crate::text::until_end(&class).as_str(),
            "Progman" | "WorkerW"
        ) {
            return None;
        }
        let area = seen_frame(handle)
            .filter(|area| !area.is_empty())
            .or_else(|| {
                let mut rect = RECT::default();
                GetWindowRect(handle, &mut rect).ok()?;
                Some(rect.into())
            })?;
        let mut affinity = 0;
        let protected = GetWindowDisplayAffinity(handle, &mut affinity).is_ok() && affinity != 0;
        (!area.is_empty()).then_some(Visible { area, protected })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Targets {
        let screen = |left| Monitor {
            handle: 0,
            name: String::new(),
            area: Rect::new(left, -20, 200, 120),
            work: Rect::new(left, -20, 200, 105),
            dpi: if left == 0 { 96 } else { 192 },
            primary: left == 0,
        };
        Targets {
            bounds: Rect::new(-200, -20, 400, 120),
            screens: vec![screen(-200), screen(0)],
            windows: vec![
                Visible {
                    area: Rect::new(-30, 4, 64, 10),
                    protected: true,
                },
                Visible {
                    area: Rect::new(-205, -8, 230, 78),
                    protected: false,
                },
                Visible {
                    area: Rect::new(-50, 4, 192, 70),
                    protected: false,
                },
            ],
        }
    }

    #[test]
    fn a_window_click_uses_the_top_frame_clipped_at_the_desktop_boundary() {
        let targets = sample();
        let at = POINT { x: -15, y: 45 };
        let part = Rect::new(0, 12, 225, 78);
        assert_eq!(targets.selected(Mode::Window, None, at), Some(part));
        assert_eq!(targets.selected(Mode::Window, Some(at), at), Some(part));
        assert_eq!(
            targets.selected(Mode::Window, Some(at), POINT { x: 67, y: 45 }),
            None
        );
        assert_eq!(
            targets.selected(Mode::Window, None, POINT { x: 0, y: 7 }),
            None
        );
        assert_eq!(
            targets.selected(Mode::Window, None, POINT { x: 180, y: 80 }),
            None
        );
    }

    #[test]
    fn a_display_click_includes_the_taskbar_but_not_other_displays() {
        let targets = sample();
        let left = POINT { x: -1, y: 97 };
        let right = POINT { x: 0, y: 97 };
        assert_eq!(
            targets.selected(Mode::Screen, Some(left), left),
            Some(Rect::new(0, 0, 200, 120))
        );
        assert_eq!(
            targets.selected(Mode::Screen, Some(right), right),
            Some(Rect::new(200, 0, 200, 120))
        );
        assert_eq!(targets.selected(Mode::Screen, Some(left), right), None);
        assert_eq!(targets.selected(Mode::Area, None, left), None);
    }
}
