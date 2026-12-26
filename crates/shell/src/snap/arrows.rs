//! Directions are physical even when the pane is turned for a tall screen.

use super::place::{self, Placed};
use super::{Engine, Plan, SnapChange};
use crate::monitors::monitor_of;
use crate::tidy::{self, Before};
use crate::windows::{bring_now, process_of};
use crate::{Monitor, WindowId, monitors};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Position {
    Side(bool),
    Corner(bool, bool),
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Place(Position),
    Across(bool),
    Back,
    Show(SHOW_WINDOW_CMD),
    Stay,
}

fn action(key: VIRTUAL_KEY, position: Option<Position>, zoomed: bool) -> Action {
    use Action::*;
    use Position::*;
    match key {
        VK_LEFT | VK_RIGHT => {
            let right = key == VK_RIGHT;
            match position {
                Some(Side(side) | Corner(side, _)) if side == right => Across(right),
                Some(Side(_) | Corner(_, _)) => Back,
                _ => Place(Side(right)),
            }
        }
        VK_UP if zoomed => Stay,
        VK_DOWN if zoomed => Show(SW_RESTORE),
        VK_UP | VK_DOWN => {
            let down = key == VK_DOWN;
            match position {
                Some(Side(right)) => Place(Corner(right, down)),
                Some(Corner(right, bottom)) if down != bottom => Place(Side(right)),
                _ if !down => Show(SW_MAXIMIZE),
                Some(_) => Back,
                None => Show(SW_MINIMIZE),
            }
        }
        _ => Stay,
    }
}

fn position(place: Placed, monitor: &Monitor) -> Position {
    use Plan::*;
    let tall = monitor.work.height() > monitor.work.width();
    match place.plan {
        Halves if !tall => Position::Side(place.zone == 1),
        Sides => Position::Side(place.zone == 1),
        HalfAndQuarters if !tall && place.zone == 0 => Position::Side(false),
        HalfAndQuarters if !tall => Position::Corner(true, place.zone == 2),
        Quarters => {
            let (across, down) = (place.zone % 2 == 1, place.zone >= 2);
            if tall {
                Position::Corner(down, across)
            } else {
                Position::Corner(across, down)
            }
        }
        _ => Position::Other,
    }
}

pub(super) fn side(monitor: &Monitor, right: bool) -> (Plan, usize) {
    let tall = monitor.work.height() > monitor.work.width();
    (
        if tall { Plan::Sides } else { Plan::Halves },
        usize::from(right),
    )
}

pub(super) fn corner(monitor: &Monitor, right: bool, bottom: bool) -> (Plan, usize) {
    let (x, y) = (usize::from(right), usize::from(bottom));
    let zone = if monitor.work.height() > monitor.work.width() {
        x * 2 + y
    } else {
        y * 2 + x
    };
    (Plan::Quarters, zone)
}

/// Continue at the far edge after the last monitor, including a single monitor.
fn adjacent<'a>(all: &'a [Monitor], monitor: &Monitor, right: bool) -> &'a Monitor {
    let mut ordered: Vec<_> = all.iter().collect();
    ordered.sort_by_key(|m| (m.area.left, m.area.top));
    let at = ordered
        .iter()
        .position(|m| m.handle == monitor.handle)
        .unwrap_or_default();
    let step = if right { 1 } else { ordered.len() - 1 };
    ordered[(at + step) % ordered.len()]
}

impl Engine {
    pub(super) fn arrow(&mut self, key: VIRTUAL_KEY, mut window: WindowId) {
        let picking = process_of(window.handle()) == std::process::id();
        if picking && let Some(last) = self.last {
            window = last;
        }
        if !place::movable(window) {
            return;
        }
        if !place::resizable(window) {
            let style = unsafe { GetWindowLongPtrW(window.handle(), GWL_STYLE) } as u32;
            if key != VK_DOWN || style & WS_MINIMIZEBOX.0 == 0 {
                return;
            }
        }
        self.close_hover();
        let all = monitors();
        let current = monitor_of(window.handle());
        let Some(monitor) = all.iter().find(|m| m.handle == current) else {
            return;
        };
        if key == VK_Z {
            self.last = Some(window);
            self.tell(SnapChange::Ask {
                window,
                monitor: monitor.clone(),
            });
            return;
        }
        let previous = self.remembered(window);
        let position = previous.map(|p| position(p, monitor));
        let zoomed = unsafe { IsZoomed(window.handle()) }.as_bool();
        let Some(start) = self.start(window, monitor, &all) else {
            return;
        };
        if picking {
            let _ = bring_now(window);
        }
        let (target, (plan, zone)) = match action(key, position, zoomed) {
            Action::Place(Position::Side(right)) => (monitor, side(monitor, right)),
            Action::Place(Position::Corner(right, bottom)) => {
                (monitor, corner(monitor, right, bottom))
            }
            Action::Across(right) => {
                let target = adjacent(&all, monitor, right);
                (target, side(target, !right))
            }
            Action::Back => {
                let frame = start.original.on(monitor);
                if tidy::put(window, frame, monitor).is_ok() {
                    self.places.retain(|p| p.window != window);
                    self.record(vec![start.before], None);
                } else {
                    self.record(Vec::new(), Some(window));
                }
                return;
            }
            Action::Show(how) => {
                self.show(window, start.before, how);
                return;
            }
            _ => return,
        };
        self.place(window, target, plan, zone, start);
    }

    pub(super) fn show(&self, window: WindowId, before: Before, how: SHOW_WINDOW_CMD) {
        if before.is_same()
            && place::movable(window)
            && unsafe { ShowWindowAsync(window.handle(), how) }.as_bool()
        {
            self.record(vec![before], None);
        } else {
            self.record(Vec::new(), Some(window));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout::screen;
    use super::*;
    use crate::Rect;

    #[test]
    fn opposite_arrows_restore_and_vertical_arrows_walk_the_side() {
        use Action::*;
        use Position::*;
        assert_eq!(action(VK_LEFT, None, false), Place(Side(false)));
        assert_eq!(action(VK_RIGHT, Some(Side(false)), false), Back);
        assert_eq!(action(VK_LEFT, Some(Side(false)), false), Across(false));
        assert_eq!(
            action(VK_UP, Some(Side(false)), false),
            Place(Corner(false, false))
        );
        assert_eq!(
            action(VK_DOWN, Some(Corner(false, false)), false),
            Place(Side(false))
        );
        assert_eq!(action(VK_DOWN, None, true), Show(SW_RESTORE));
        assert_eq!(action(VK_DOWN, None, false), Show(SW_MINIMIZE));
        assert_eq!(action(VK_UP, None, false), Show(SW_MAXIMIZE));
    }

    #[test]
    fn repeated_presses_cross_to_the_next_physical_side() {
        let mut left = screen(Rect::new(-1000, 0, 1000, 1600), 96);
        left.handle = 2;
        let all = [screen(Rect::new(0, 0, 1800, 900), 96), left];
        let target = adjacent(&all, &all[0], false);
        assert_eq!(target.handle, 2);
        assert_eq!(side(target, true), (Plan::Sides, 1));
        assert_eq!(corner(target, true, false), (Plan::Quarters, 2));
        assert_eq!(adjacent(&all, target, false).handle, 1);
    }
}
