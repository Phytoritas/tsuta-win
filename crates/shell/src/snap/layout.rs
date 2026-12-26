use crate::{Monitor, Rect, pixels, tidy};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Halves,
    TwoThirds,
    Thirds,
    HalfAndQuarters,
    Quarters,
    WideMiddle,
    /// Left and right edges stay left and right even on portrait screens.
    Sides,
}

/// In the order shown. Number keys start at one, vector indices at zero.
pub fn plans(monitor: &Monitor) -> Vec<Plan> {
    use Plan::*;
    // Count the gap as part of the share. A 1920 DIP screen just fits four across.
    let least = pixels(480, monitor.dpi);
    let work = monitor.work;
    let long = work.width().max(work.height());
    [
        Halves,
        TwoThirds,
        Thirds,
        HalfAndQuarters,
        Quarters,
        WideMiddle,
    ]
    .into_iter()
    .filter(|plan| match plan {
        Halves => true,
        Thirds | TwoThirds => long >= 3 * least,
        WideMiddle => long >= 4 * least,
        _ => work.width() >= 2 * least,
    })
    .collect()
}

/// Visible window rectangles, with the margins of Tidy. Zone indices start at zero.
pub fn zones(monitor: &Monitor, plan: Plan) -> Vec<Rect> {
    use Plan::*;
    let gap = pixels(tidy::GAP, monitor.dpi);
    let work = monitor.work;
    let tall = work.height() > work.width() && plan != Sides;
    let turn = |rect: Rect| {
        if tall {
            Rect::new(rect.top, rect.left, rect.height(), rect.width())
        } else {
            rect
        }
    };
    let area = turn(work).inset(gap);
    if area.width() < 2 * gap + 3 || area.height() < gap + 2 {
        return Vec::new();
    }
    // The cuts are shared by adjoining cells. Only round after adding their shares.
    let cells = |n: i32, from: i32, to: i32, row: i32, rows: i32| {
        let x = |edge| area.left + ((area.width() + gap) * edge + n / 2) / n;
        let y = |edge| area.top + ((area.height() + gap) * edge + rows / 2) / rows;
        turn(Rect {
            left: x(from),
            right: x(to) - gap,
            top: y(row),
            bottom: y(row + 1) - gap,
        })
    };
    let left = || cells(2, 0, 1, 0, 1);
    let quarter = |col, row| cells(2, col, col + 1, row, 2);
    match plan {
        Halves | Sides => vec![left(), cells(2, 1, 2, 0, 1)],
        TwoThirds => vec![cells(3, 0, 2, 0, 1), cells(3, 2, 3, 0, 1)],
        Thirds => (0..3).map(|i| cells(3, i, i + 1, 0, 1)).collect(),
        HalfAndQuarters => vec![left(), quarter(1, 0), quarter(1, 1)],
        Quarters => vec![quarter(0, 0), quarter(1, 0), quarter(0, 1), quarter(1, 1)],
        WideMiddle => vec![
            cells(4, 0, 1, 0, 1),
            cells(4, 1, 3, 0, 1),
            cells(4, 3, 4, 0, 1),
        ],
    }
}

#[cfg(test)]
pub(super) fn screen(work: Rect, dpi: u32) -> Monitor {
    Monitor {
        name: String::new(),
        handle: 1,
        work,
        area: work,
        dpi,
        primary: true,
    }
}

#[test]
fn margins_and_neighbours_agree_at_fractional_scale() {
    let work = Rect::new(-2501, 37, 2501, 1263);
    let monitor = screen(work, 120);
    assert_eq!(plans(&monitor).len(), 6);
    for plan in plans(&monitor) {
        let zones = zones(&monitor, plan);
        for (i, zone) in zones.iter().enumerate() {
            assert!(work.inset(15).contains(zone));
            for other in &zones[..i] {
                assert!(zone.inset(-15).shared(other).is_empty());
            }
        }
    }
    let halves = zones(&monitor, Plan::Halves);
    let quarters = zones(&monitor, Plan::Quarters);
    assert_eq!(halves[0].right + 15, quarters[3].left);
    assert_eq!(quarters[0].bottom + 15, quarters[2].top);
    assert_eq!(quarters[3].right, work.right - 15);
}

#[test]
fn narrow_and_portrait_screens_keep_usable_zones() {
    use Plan::*;
    let monitor = screen(Rect::new(0, 0, 1600, 940), 120);
    assert_eq!(plans(&monitor), [Halves, HalfAndQuarters, Quarters]);
    let tall = screen(Rect::new(0, 0, 940, 1600), 96);
    assert_eq!(plans(&tall), [Halves, TwoThirds, Thirds]);
    assert_eq!(zones(&tall, Halves)[0].right, 928);
    assert_eq!(zones(&tall, Sides)[0].bottom, 1588);
}
