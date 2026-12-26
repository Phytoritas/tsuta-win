//! Screen splitting. All positions are in physical screen pixels.

use crate::{Monitor, Rect, WindowId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Halves,
    TwoThirds,
    Thirds,
    HalfAndQuarters,
    Quarters,
    WideMiddle,
}

/// In the order shown. Number keys start at one, vector indices at zero.
pub fn plans(_monitor: &Monitor) -> Vec<Plan> {
    Vec::new()
}

/// Visible window rectangles, with the margins of Tidy. Zone indices start at zero.
pub fn zones(_monitor: &Monitor, _plan: Plan) -> Vec<Rect> {
    Vec::new()
}

/// A miniature zone and its hit rectangle in the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub plan: Plan,
    pub zone: usize,
    pub rect: Rect,
}

#[derive(Clone, Debug)]
pub enum SnapChange {
    HoverMaximize {
        window: WindowId,
        button: Rect,
        monitor: Monitor,
    },
    HoverEnded,
    /// Win+Z. Give the pane focus for its navigation keys.
    Ask {
        window: WindowId,
        monitor: Monitor,
    },
    /// Only on a change of screen, pane visibility or target.
    Drag {
        window: WindowId,
        monitor: Monitor,
        at: (i32, i32),
        /// Show the pane, without activation.
        pane: bool,
        /// Where to draw the glass plate. Includes edge and maximize gestures.
        target: Option<Rect>,
        /// Which miniature zone to light up when over the pane.
        over: Option<(Plan, usize)>,
    },
    DragEnded,
    /// Also sent after a fill. Stop offering windows when free is empty.
    Placed {
        window: WindowId,
        monitor: Monitor,
        plan: Plan,
        zone: usize,
        free: Vec<(usize, Rect)>,
        occupied: Vec<WindowId>,
    },
}

pub struct Snap;

impl Snap {
    /// Place a window from the pane. The monitor is Monitor::handle.
    pub fn choose(&self, _window: WindowId, _monitor: isize, _plan: Plan, _zone: usize) {}

    /// Fill a free zone with a window from the picker.
    pub fn fill(&self, _window: WindowId, _monitor: isize, _plan: Plan, _zone: usize) {}

    /// Update on open or layout change. Send None and an empty vector on close.
    pub fn pane(&self, _rect: Option<Rect>, _hits: Vec<Hit>) {}
}
