//! A living small picture of a window, drawn by Windows into a window of our own.

use super::{Cloak, Facts, process_of, seen_frame};
use crate::{Monitor, Rect, WindowId};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, IsIconic, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
};
use windows::core::Result;

/// The picture disappears when this is dropped. Belongs to the thread of the window that shows it.
#[derive(Debug)]
pub struct Thumbnail(isize);

impl Thumbnail {
    /// The current monitor, visible frame in desktop pixels and minimized state.
    /// Never restore or raise a window to find out where it belongs.
    pub fn location(
        of: WindowId,
        process: u32,
        screens: &[Monitor],
    ) -> Option<(isize, Rect, bool)> {
        let window = of.handle();
        if process == 0 || process_of(window) != process {
            return None;
        }
        let facts = Facts::read(window, |_| false);
        if !facts.counts() || facts.cloak != Cloak::None {
            return None;
        }
        let handle = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }.0 as isize;
        let screen = screens.iter().find(|m| m.handle == handle)?;
        let minimized = unsafe { IsIconic(window) }.as_bool();
        let frame = if minimized {
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            unsafe { GetWindowPlacement(window, &mut placement) }.ok()?;
            if placement.flags.contains(WPF_RESTORETOMAXIMIZED) {
                screen.work
            } else {
                crate::tidy::normal(of, screen)?
            }
        } else {
            seen_frame(window)?
        };
        (!frame.shared(&screen.work).is_empty()).then_some((handle, frame, minimized))
    }

    /// The window that shows the picture has to be a window of this program without a parent.
    pub fn new(shown_in: WindowId, of: WindowId) -> Result<Thumbnail> {
        unsafe { DwmRegisterThumbnail(shown_in.handle(), of.handle()) }.map(Thumbnail)
    }

    /// Width and height of the window itself.
    pub fn size(&self) -> Result<(i32, i32)> {
        unsafe { DwmQueryThumbnailSourceSize(self.0) }.map(|size| (size.cx, size.cy))
    }

    /// Places the picture in pixels of the window that shows it. The opacity goes from 0 to 1.
    pub fn place(&self, area: Rect, opacity: f32) -> Result<()> {
        let about = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_OPACITY | DWM_TNP_VISIBLE,
            rcDestination: area.into(),
            opacity: (opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
            fVisible: true.into(),
            ..Default::default()
        };
        unsafe { DwmUpdateThumbnailProperties(self.0, &about) }
    }

    /// The same with only a part of the window, given in its own pixels.
    pub fn place_part(&self, area: Rect, part: Rect, opacity: f32) -> Result<()> {
        let about = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTSOURCE,
            rcSource: part.into(),
            ..Default::default()
        };
        unsafe { DwmUpdateThumbnailProperties(self.0, &about) }?;
        self.place(area, opacity)
    }

    pub fn hide(&self) -> Result<()> {
        let about = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_VISIBLE,
            ..Default::default()
        };
        unsafe { DwmUpdateThumbnailProperties(self.0, &about) }
    }

    /// The largest place inside the area that keeps the shape of a window with this size.
    pub fn fitted(size: (i32, i32), area: Rect) -> Rect {
        let (width, height) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
        let scale = (f64::from(area.width()) / width)
            .min(f64::from(area.height()) / height)
            .min(1.0);
        let (width, height) = (
            (width * scale).round() as i32,
            (height * scale).round() as i32,
        );
        let left = area.left + (area.width() - width) / 2;
        Rect::new(left, area.top + (area.height() - height) / 2, width, height)
    }
}

impl Drop for Thumbnail {
    fn drop(&mut self) {
        let _ = unsafe { DwmUnregisterThumbnail(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_keeps_its_shape() {
        let area = Rect::new(10, 10, 200, 100);
        assert_eq!(Thumbnail::fitted((1600, 800), area), area);
        assert_eq!(
            Thumbnail::fitted((800, 800), area),
            Rect::new(60, 10, 100, 100)
        );
        assert_eq!(Thumbnail::fitted((50, 40), area), Rect::new(85, 40, 50, 40));
    }
}
