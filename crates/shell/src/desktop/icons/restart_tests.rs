use super::*;

const STEP: POINT = POINT { x: 76, y: 110 };
const VIEW: Rect = Rect::new(-3840, 76, 11520, 2084);

fn displays() -> [Monitor; 3] {
    [0, -3840, 3840].map(|left| Monitor {
        handle: 0,
        name: left.to_string(),
        area: Rect::new(left, 0, 3840, 2160),
        work: Rect::new(left, 76, 3840, 2084),
        dpi: 192,
        primary: left == 0,
    })
}

fn point(index: i32) -> POINT {
    POINT {
        x: 3840 + 9 + index / 18 * STEP.x,
        y: 2 + index % 18 * STEP.y,
    }
}

fn snapshot(count: i32) -> Snapshot {
    let mut slots = BTreeMap::new();
    for index in 0..count {
        let at = point(index);
        slots.insert(
            index.to_string(),
            Slot {
                monitor: "0".into(),
                offset: (at.x - 3840, at.y),
                dpi: 192,
                origin: Some((0, 0)),
            },
        );
    }
    Snapshot {
        slots,
        imported: true,
        size: Some(29),
        arrange: Some(FWF_SNAPTOGRID.0 as u32),
    }
}

fn named(index: i32) -> (i32, Option<String>) {
    (index, Some(index.to_string()))
}

fn observed(at: POINT, screen: &Monitor) -> Snapshot {
    let mut next = snapshot(1);
    let slot = Slot::from(at, screen.work, std::slice::from_ref(screen)).unwrap();
    next.slots.insert("0".into(), slot);
    next
}

#[test]
fn repeated_dpi_changes_keep_the_original_units_until_an_actual_move() {
    let full = displays()[0].clone();
    let mut scaled = full.clone();
    scaled.dpi = 144;
    scaled.work = Rect::new(0, 57, 3840, 2103);
    let screens = std::slice::from_ref(&scaled);
    let point = POINT { x: 9, y: 2 };
    let mut layout = Layout::from_snapshot(observed(point, &full));
    layout.pending.clear();
    for _ in 0..4 {
        let projected = layout.saved.slots["0"].at(scaled.work, screens).unwrap();
        assert_eq!(projected, POINT { x: 6, y: 1 });
        let mut next = observed(projected, &scaled);
        layout.keep_placements(&mut next, scaled.work, screens);
        assert_eq!(
            next.slots["0"].at(full.work, std::slice::from_ref(&full)),
            Some(point)
        );
        layout.saved = next;
    }
    let moved = POINT { x: 7, y: 1 };
    let mut next = observed(moved, &scaled);
    layout.keep_placements(&mut next, scaled.work, screens);
    assert_eq!(next.slots["0"].dpi, 144);
    assert_eq!(next.slots["0"].at(scaled.work, screens), Some(moved));
}

#[test]
fn a_smaller_mode_parks_icons_until_the_display_returns_or_the_user_moves_them() {
    let folder = store::TestFolder::new("desktop-smaller-mode");
    let file = folder.0.join("desktop-icons.json");
    let full = displays()[0].clone();
    let mut small = full.clone();
    small.area = Rect::new(0, 0, 1920, 1080);
    small.work = Rect::new(0, 76, 1920, 1004);
    let screens = std::slice::from_ref(&small);
    let home = POINT { x: 9, y: 1872 };
    let parked = POINT { x: 9, y: 2 };
    observed(home, &full).write(&file).unwrap();
    let mut layout = Layout::read(&file);
    let plan = |layout: &mut Layout| {
        layout.plan(
            small.work,
            screens,
            Some(STEP),
            [named(0)].into_iter(),
            |_| Some(parked),
        )
    };
    assert!(plan(&mut layout).is_empty());
    let mut next = observed(parked, &small);
    next.size = Some(48);
    layout.keep_placements(&mut next, small.work, screens);
    assert!(layout.save_snapshot(&file, next).unwrap());
    layout.reload(&file);
    assert_eq!(layout.saved.size, Some(48));
    let moves = layout.plan(
        full.work,
        std::slice::from_ref(&full),
        Some(STEP),
        [named(0)].into_iter(),
        |_| unreachable!(),
    );
    assert_eq!(moves, vec![(0, "0".to_string(), home)]);

    // An early enumeration can know the item name before its position.
    layout.reload(&file);
    assert!(
        layout
            .plan(small.work, screens, None, [named(0)].into_iter(), |_| None)
            .is_empty()
    );
    let mut late = observed(parked, &small);
    late.size = layout.saved.size;
    layout.keep_placements(&mut late, small.work, screens);
    assert!(!layout.save_snapshot(&file, late).unwrap());
    assert_eq!(layout.parked["0"], parked);

    layout.reload(&file);
    assert!(plan(&mut layout).is_empty());
    let moved = POINT { x: 85, y: 2 };
    let manual = |layout: &mut Layout| {
        let mut next = observed(moved, &small);
        next.size = layout.saved.size;
        layout.keep_placements(&mut next, small.work, screens);
        next
    };
    let next = manual(&mut layout);
    assert!(layout.save_snapshot(&file.join("blocked"), next).is_err());
    assert!(layout.pending.contains_key("0"));
    let next = manual(&mut layout);
    assert!(layout.save_snapshot(&file, next).unwrap());
    assert!(layout.pending.is_empty());
    assert!(layout.parked.is_empty());
    assert_eq!(layout.saved.size, Some(48));
    assert_eq!(
        Layout::read(&file).saved.slots["0"].at(small.work, screens),
        Some(moved)
    );
}

#[test]
fn only_an_exact_first_batch_can_use_the_early_grid() {
    let layout = Layout::from_snapshot(snapshot(3));
    assert!(!layout.complete(&[named(0), named(1)]));
    assert!(!layout.complete(&[named(0), named(1), named(3)]));
    assert!(!layout.complete(&[named(0), named(1), named(1)]));
    assert!(!layout.complete(&[named(0), named(1), (2, None)]));
    assert!(layout.complete(&[named(2), named(0), named(1)]));
    assert!(layout.first_batch);
    assert_eq!(layout.pending.len(), 3);
}

#[test]
fn a_new_login_icon_yields_to_the_saved_grid_only_on_the_first_batch() {
    let mut layout = Layout::from_snapshot(snapshot(35));
    let screens = displays();
    let items = || {
        std::iter::once(35)
            .chain((0..35).filter(|i| *i != 33))
            .map(named)
    };
    // An empty early callback must not consume the first enumeration.
    assert!(
        layout
            .plan(
                VIEW,
                &screens,
                Some(STEP),
                std::iter::empty(),
                |_| unreachable!()
            )
            .is_empty()
    );
    let moves = layout.plan(VIEW, &screens, Some(STEP), items(), |i| {
        assert_eq!(i, 35);
        Some(point(34))
    });
    assert_eq!(moves.len(), 35);
    for (index, key, to) in moves {
        if index == 35 {
            assert_eq!(
                to,
                POINT {
                    x: 3840 + 161,
                    y: 1762
                }
            );
        } else {
            assert_eq!(to, point(index));
        }
        layout.pending.remove(&key);
    }
    assert_eq!(layout.pending.len(), 1);
    // A reorder with only an absent name pending needs no position lookups.
    assert!(
        layout
            .plan(VIEW, &screens, Some(STEP), items(), |_| unreachable!())
            .is_empty()
    );
    // The user has moved 35 in the meantime. The late arrival must yield.
    let late = layout.plan(
        VIEW,
        &screens,
        Some(STEP),
        [named(33), named(35)].into_iter(),
        |i| {
            assert_eq!(i, 35);
            Some(point(33))
        },
    );
    assert_eq!(late.len(), 1);
    assert_eq!(late[0].0, 33);
    assert_ne!(late[0].2, point(33));
}

#[test]
fn full_display_unknown_items_and_disconnected_screens_are_not_displaced() {
    let mut screens = displays();
    screens[0].work = Rect::new(0, 76, STEP.x, STEP.y);
    for other in [named(1), named(2), (3, None)] {
        let mut saved = snapshot(2);
        saved.slots.get_mut("1").unwrap().monitor = "unplugged".into();
        let mut layout = Layout::from_snapshot(saved);
        let items = [named(0), other].into_iter();
        let moves = layout.plan(VIEW, &screens, Some(STEP), items, |_| Some(point(0)));
        assert!(moves.is_empty());
        assert_eq!(layout.pending.len(), 2);
    }
    let mut layout = Layout::from_snapshot(snapshot(1));
    let items = [named(0), named(1)].into_iter();
    let moves = layout.plan(VIEW, &screens, None, items, |_| unreachable!());
    assert_eq!(moves, vec![(0, "0".to_string(), point(0))]);
}

#[test]
fn reload_keeps_the_latest_good_layout_and_writes_only_changes() {
    let folder = store::TestFolder::new("desktop-icon-reload");
    let file = folder.0.join("desktop-icons.json");
    let mut layout = Layout::read(&file);
    assert!(layout.save_snapshot(&file, snapshot(1)).unwrap());
    layout.reload(&file);
    assert!(layout.first_batch);
    for _ in 0..100 {
        assert!(!layout.save_snapshot(&file, snapshot(1)).unwrap());
    }
    let changed = || {
        let mut next = snapshot(1);
        next.slots.get_mut("0").unwrap().offset.0 += STEP.x;
        next
    };
    let blocked = file.join("unavailable");
    assert!(layout.save_snapshot(&blocked, changed()).is_err());
    assert!(layout.save_snapshot(&file, changed()).unwrap());
    layout.first_batch = false;
    layout.pending.clear();
    layout.reload(&blocked);
    assert!(!layout.first_batch);
    assert_eq!(layout.pending, changed().slots);
    let mut renamed = changed();
    let slot = renamed.slots.remove("0").unwrap();
    renamed.slots.insert("renamed".into(), slot);
    assert!(layout.save_snapshot(&file, renamed).unwrap());
    assert!(Layout::read(&file).pending.contains_key("renamed"));
}
