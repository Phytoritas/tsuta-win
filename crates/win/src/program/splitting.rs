//! The shell reports only changes of target. Moving from one zone to another keeps both windows and the plate alive.
use super::*;
use crate::screens::snap::{Mode, Split};
use tsuta_shell::snap::SnapChange;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

impl<F: Frames> Program<F> {
    pub(super) fn stop_splitting(&mut self) {
        if self.state.split.take().is_some() {
            self.close(Screen::Snap);
            self.close(Screen::SnapPlate);
            self.close(Screen::SnapPicker);
        }
    }

    pub(super) fn snap(&mut self, change: SnapChange) {
        if self.locked || self.trouble || !self.state.settings.instead || !self.state.settings.snap {
            self.stop_splitting();
            return;
        }
        let previous = self.state.split.as_ref();
        let split = match change {
            SnapChange::HoverEnded | SnapChange::DragEnded => {
                // A late goodbye from the button must not dismiss Win+Z or the picker.
                if matches!(
                    (previous.map(|s| &s.mode), change),
                    (Some(Mode::Hover(_)), SnapChange::HoverEnded) | (Some(Mode::Drag { .. }), SnapChange::DragEnded)
                ) {
                    self.stop_splitting();
                }
                return;
            }
            SnapChange::HoverMaximize { window, monitor, button } => {
                if previous.is_some_and(|split| !matches!(split.mode, Mode::Hover(_))) {
                    return;
                }
                Split { window, monitor, mode: Mode::Hover(button) }
            }
            SnapChange::Ask { window, monitor } => {
                let mut area = RECT::default();
                let anchor = if window.0 != 0 && unsafe { GetWindowRect(window.handle(), &mut area) }.is_ok() {
                    Pixels::from(area)
                } else {
                    monitor.work
                };
                Split { window, monitor, mode: Mode::Keys(anchor) }
            }
            SnapChange::Drag { window, monitor, pane, target, over, .. } => {
                let continuing =
                    previous.is_some_and(|split| split.dragging() && split.window == window && split.monitor == monitor);
                if !continuing {
                    self.stop_splitting();
                    self.close(Screen::Preview);
                }
                self.state.split = Some(Split { window, monitor, mode: Mode::Drag { target, over } });
                let mut moved = false;
                for (screen, wanted) in [(Screen::Snap, pane), (Screen::SnapPlate, target.is_some())] {
                    match (self.state.is_open(screen), wanted) {
                        (false, true) => self.open(screen, Part::Usual, None),
                        (true, false) => self.close(screen),
                        (true, true) => moved = true,
                        _ => {}
                    }
                }
                if moved {
                    self.tell(What::Snap);
                }
                return;
            }
            SnapChange::Placed { window, monitor, plan, free, occupied, .. } => {
                let Some((zone, space)) = free.first().copied() else {
                    self.stop_splitting();
                    return;
                };
                Split { window, monitor, mode: Mode::Fill { plan, zone, space, occupied } }
            }
        };
        self.stop_splitting();
        let next = if matches!(split.mode, Mode::Fill { .. }) {
            if !split.has_windows(&self.state) {
                return;
            }
            Screen::SnapPicker
        } else {
            Screen::Snap
        };
        self.close(Screen::Preview);
        self.state.split = Some(split);
        self.open(next, Part::Usual, None);
        if !self.state.is_open(next) {
            self.state.split = None;
        }
    }
}
