use super::*;
use std::cell::{Cell, RefCell};

struct Panel {
    display: RefCell<Display>,
    calls: RefCell<Vec<(Mode, CDS_TYPE)>>,
    refuse: Cell<Option<Mode>>,
    rounded: Cell<Option<Mode>>,
}

impl Screen for Panel {
    fn live(&self, _: bool) -> Option<Display> {
        Some(self.display.borrow().clone())
    }

    fn set(&self, mode: Mode, flags: CDS_TYPE) -> bool {
        self.calls.borrow_mut().push((mode, flags));
        if flags == CDS_TEST {
            return self.refuse.get() != Some(mode);
        }
        assert_eq!(flags, CDS_TYPE(0));
        self.display.borrow_mut().current = self.rounded.take().unwrap_or(mode);
        true
    }
}

fn panel() -> (Panel, Change) {
    let source = Source { adapter: "display".into(), monitor: "screen".into(), orientation: 0 };
    let mut display = Display::sample("Screen");
    display.source = Some(source.clone());
    let change = Change { source, from: display.current, to: display.modes[1] };
    let panel = Panel { display: display.into(), calls: RefCell::default(), refuse: Cell::default(), rounded: Cell::default() };
    (panel, change)
}

#[test]
fn only_confirmation_keeps_the_temporary_mode() {
    for keep in [true, false] {
        let (screen, change) = panel();
        let result = change.run(&screen, || {
            assert_eq!(screen.display.borrow().current, change.to);
            keep
        });
        assert_eq!(result.unwrap(), keep);
        assert_eq!(screen.display.borrow().current, if keep { change.to } else { change.from });
        let mut expected = vec![(change.from, CDS_TEST), (change.to, CDS_TEST), (change.to, CDS_TYPE(0))];
        if !keep {
            expected.push((change.from, CDS_TYPE(0)));
        }
        assert_eq!(*screen.calls.borrow(), expected);
    }
}

#[test]
fn rejects_stale_or_unsupported_modes_before_applying_anything() {
    for case in 0..6 {
        let (screen, mut change) = panel();
        match case {
            0 => change.source.monitor = "replaced".into(),
            1 => change.from.hz += 1,
            2 => change.to.hz = 0,
            3 => change.to.width += 1,
            4 => screen.refuse.set(Some(change.from)),
            _ => screen.refuse.set(Some(change.to)),
        }
        assert!(change.run(&screen, || unreachable!()).is_err());
        assert!(screen.calls.borrow().iter().all(|(_, flags)| *flags == CDS_TEST));
    }
}

#[test]
fn a_replacement_or_an_external_mode_change_is_never_overwritten() {
    for unplug in [true, false] {
        let (screen, change) = panel();
        let result = change.run(&screen, || {
            let mut other = screen.display.borrow_mut();
            if unplug {
                other.source = None;
            } else {
                other.current.hz = 75;
            }
            false
        });
        assert!(result.is_err());
        assert_eq!(screen.calls.borrow().len(), 3);
    }
}

#[test]
fn unexpected_driver_rounding_is_undone_without_confirmation() {
    let (screen, change) = panel();
    screen.rounded.set(Some(Mode { hz: 59, ..change.to }));
    assert!(change.run(&screen, || unreachable!()).is_err());
    assert_eq!(screen.display.borrow().current, change.from);
}
