//! The arithmetic of the bar at the upper edge.

use crate::{Monitor, Rect, pixels};

/// The strip across the whole width of the monitor.
pub fn strip(monitor: &Monitor, height: i32) -> Rect {
    Rect::new(
        monitor.area.left,
        monitor.area.top,
        monitor.area.width(),
        pixels(height, monitor.dpi),
    )
}

/// Explorer moves the upper edge below bars of other programs. The strip keeps its height there.
pub(super) fn settled(wanted: Rect, granted: Rect) -> Rect {
    let top = granted.top.max(wanted.top);
    Rect {
        bottom: top + wanted.height(),
        top,
        ..wanted
    }
}

/// The height that a hidden taskbar still keeps at the upper edge. Windows 11 26H2 lets it stand there, but it
/// does not hide itself then, and so its part of the desktop never gets free.
pub(super) fn kept(monitor: Rect, taskbars: &[Rect]) -> i32 {
    taskbars
        .iter()
        .filter(|bar| (bar.left, bar.top, bar.right) == (monitor.left, monitor.top, monitor.right))
        .map(Rect::height)
        .max()
        .unwrap_or(0)
}

/// Where the bar stands and what has to be reserved for it, when Explorer is asked for a place. The bar lies over
/// the part that the hidden taskbar keeps and only reserves the rest, unless the bar of another program is there.
pub(super) fn place(wanted: Rect, kept: i32, ask: impl Fn(Rect) -> Rect) -> (Rect, Rect) {
    if kept > 0 {
        let top = wanted.top + kept;
        let rest = Rect {
            top,
            bottom: wanted.bottom.max(top),
            ..wanted
        };
        if ask(rest).top <= top {
            return (wanted, rest);
        }
    }
    let place = settled(wanted, ask(wanted));
    (place, place)
}

/// Whether a window fills the monitor, so that the bar should step back. The desktop and our own views fill it as well.
pub(super) fn covers(window: Rect, class: &str, monitor: Rect) -> bool {
    !matches!(
        class,
        "Progman" | "WorkerW" | "XamlExplorerHostIslandWindow" | "ForegroundStaging" | "TsutaWin"
    ) && window.contains(&monitor)
}

/// Monitors that need a new place, and the names of those that are gone.
pub(super) fn difference<'a>(
    old: &[Monitor],
    new: &'a [Monitor],
) -> (Vec<&'a Monitor>, Vec<String>) {
    let changed = new
        .iter()
        .filter(|new| !old.iter().any(|old| same_strip(old, new)))
        .collect();
    let gone = old
        .iter()
        .filter(|old| !new.iter().any(|new| new.name == old.name));
    (changed, gone.map(|monitor| monitor.name.clone()).collect())
}

/// The reservation can be reused even if the work area or the primary flag changed.
pub fn same_strip(one: &Monitor, other: &Monitor) -> bool {
    one.name == other.name
        && one.area == other.area
        && one.dpi == other.dpi
        && one.handle == other.handle
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str, area: Rect, dpi: u32) -> Monitor {
        Monitor {
            handle: 1,
            name: name.into(),
            area,
            work: area,
            dpi,
            primary: false,
        }
    }

    #[test]
    fn the_bar_spans_the_monitor_in_its_own_pixels() {
        let screen = monitor("a", Rect::new(-2560, 100, 2560, 1440), 144);
        assert_eq!(strip(&screen, 46), Rect::new(-2560, 100, 2560, 69));
    }

    #[test]
    fn the_bar_stands_below_another_one() {
        let wanted = Rect::new(0, 0, 1920, 46);
        assert_eq!(
            settled(wanted, Rect::new(0, 80, 1920, -34)),
            Rect::new(0, 80, 1920, 46)
        );
        assert_eq!(settled(wanted, wanted), wanted);
    }

    #[test]
    fn the_bar_lies_over_a_hidden_taskbar_that_keeps_its_place() {
        let screen = Rect::new(-3840, 0, 3840, 2160);
        let bars = [
            Rect::new(0, 0, 3840, 64),
            Rect::new(-3840, 0, 3840, 64),
            Rect::new(-3840, 2096, 3840, 64),
        ];
        assert_eq!((kept(screen, &bars), kept(screen, &bars[2..])), (64, 0));
        let wanted = Rect::new(-3840, 0, 3840, 80);
        // Explorer moves everything below the taskbar and below the bars of others.
        let below = |edge: i32| {
            move |asked: Rect| Rect {
                top: asked.top.max(edge),
                ..asked
            }
        };
        assert_eq!(
            place(wanted, 64, below(64)),
            (wanted, Rect::new(-3840, 64, 3840, 16))
        );
        // A high taskbar already keeps enough.
        assert_eq!(
            place(wanted, 96, below(96)),
            (wanted, Rect::new(-3840, 96, 3840, 0))
        );
        let lower = Rect::new(-3840, 94, 3840, 80);
        assert_eq!(place(wanted, 64, below(94)), (lower, lower));
        assert_eq!(place(wanted, 0, below(0)), (wanted, wanted));
    }

    #[test]
    fn only_a_window_over_everything_covers_the_bar() {
        let screen = Rect::new(0, 0, 1920, 1080);
        assert!(covers(screen, "Player", screen));
        assert!(!covers(Rect::new(0, 46, 1920, 1034), "Player", screen));
        assert!(!covers(screen, "WorkerW", screen));
    }

    #[test]
    fn only_changed_monitors_are_placed_again() {
        let area = Rect::new(0, 0, 1920, 1080);
        let old = [
            monitor("a", area, 96),
            monitor("b", area.moved(1920, 0), 96),
        ];
        assert_eq!(difference(&old, &old), (vec![], vec![]));
        let new = [monitor("a", area, 120)];
        let (changed, gone) = difference(&old, &new);
        assert_eq!((changed.len(), gone), (1, vec!["b".to_owned()]));
        // A new work area is our own doing and changes nothing.
        let mut new = old.clone();
        new[0].work.top = 46;
        assert_eq!(difference(&old, &new), (vec![], vec![]));
    }
}
