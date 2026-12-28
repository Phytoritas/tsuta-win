use super::*;
use SwitchAction::*;

#[derive(Default)]
struct Keys {
    press: Press,
    serial: u32,
    sent: Vec<Switch>,
}

const ALT: Modifiers = Modifiers {
    alt: true,
    ctrl: false,
    shift: false,
    win: false,
};

impl Keys {
    fn key(&mut self, key: VIRTUAL_KEY, down: bool, held: Modifiers) -> bool {
        self.press.key(
            key,
            down,
            held,
            || {
                self.serial += 1;
                self.serial
            },
            |signal| {
                self.sent.push(signal);
                true
            },
        )
    }
}

#[test]
fn a_switched_window_does_not_release_the_keys_it_took_to_the_next_app() {
    let mut keys = Keys::default();
    assert!(!keys.press.watches(VK_A));
    assert!(keys.key(VK_TAB, true, ALT));
    assert!(keys.press.watches(VK_A));
    assert!(keys.key(VK_2, true, ALT));
    assert!(!keys.key(VK_LMENU, false, ALT));
    assert!(!keys.press.watches(VK_A));
    assert!(keys.press.watches(VK_2));
    assert!(keys.key(VK_2, false, Modifiers::default()));
    assert!(!keys.press.watches(VK_2));
}

#[test]
fn quick_presses_cannot_end_each_other() {
    let mut keys = Keys::default();
    for id in 1..=2 {
        assert!(keys.key(VK_TAB, true, ALT));
        assert!(keys.key(VK_TAB, false, ALT));
        keys.press.end(id - 1);
        assert_eq!(keys.press.active, id);
        assert!(!keys.key(VK_LMENU, false, ALT));
        assert_eq!(
            keys.sent.last(),
            Some(&Switch {
                session: id,
                action: Choose { bring_here: false }
            })
        );
    }
    assert_eq!(keys.sent.len(), 4);
    assert_eq!(keys.press.active, 0);
}

#[test]
fn the_foreground_program_and_shortcuts_of_windows() {
    let mut keys = Keys::default();
    assert!(!keys.key(VK_TAB, true, Modifiers::default()));
    assert!(!keys.key(VK_TAB, true, Modifiers { win: true, ..ALT }));
    assert!(!keys.key(VK_OEM_3, true, Modifiers { ctrl: true, ..ALT }));
    assert!(!keys.key(VK_F4, true, ALT));
    assert!(keys.sent.is_empty());
    assert!(keys.key(VK_OEM_3, true, Modifiers { shift: true, ..ALT }));
    assert_eq!(
        keys.sent[0].action,
        Begin {
            windows: true,
            back: true,
            stay: false
        }
    );
    assert!(keys.key(VK_OEM_3, true, ALT));
    assert_eq!(keys.sent[1].action, Window(false));
    assert!(keys.key(VK_ESCAPE, true, ALT));
    assert!(!keys.key(VK_MENU, false, ALT));
    assert_eq!(keys.sent.last().unwrap().action, Cancel);
}

#[test]
fn sticky_navigation_and_single_delete() {
    let mut keys = Keys::default();
    assert!(keys.key(VK_TAB, true, Modifiers { ctrl: true, ..ALT }));
    assert!(keys.key(VK_TAB, false, ALT));
    assert!(!keys.key(VK_LMENU, false, ALT));
    let plain = Modifiers::default();
    for (key, action) in [
        (VK_RIGHT, App(false)),
        (VK_LEFT, App(true)),
        (VK_UP, Window(true)),
        (VK_DOWN, Window(false)),
        (VK_1, Number(0)),
        (VK_9, Number(8)),
        (VK_SPACE, Scope),
        (VK_DELETE, Close),
    ] {
        assert!(keys.key(key, true, plain));
        assert_eq!(keys.sent.last().unwrap().action, action);
        if key == VK_DELETE || key == VK_SPACE {
            let n = keys.sent.len();
            assert!(keys.key(key, true, plain));
            assert_eq!(keys.sent.len(), n);
        }
        assert!(keys.key(key, false, plain));
    }
    assert!(keys.key(
        VK_RETURN,
        true,
        Modifiers {
            shift: true,
            ..plain
        }
    ));
    assert_eq!(
        keys.sent.last().unwrap().action,
        Choose { bring_here: true }
    );
    assert_eq!(keys.press.active, 0);
}

#[test]
fn unready_target_and_missing_releases_do_not_eat_plain_tab() {
    let mut press = Press::default();
    assert!(!press.key(VK_TAB, true, ALT, || 0, |_| panic!()));
    assert!(!press.key(VK_TAB, true, ALT, || 5, |_| false));
    assert_eq!(press.active, 0);
    assert!(press.key(VK_TAB, true, ALT, || 6, |_| true));
    assert_eq!(press.pass(VK_TAB), 6);
    assert!(!press.key(VK_TAB, false, ALT, || 0, |_| panic!()));
    let mut keys = Keys::default();
    assert!(keys.key(VK_TAB, true, ALT));
    assert!(!keys.key(VK_TAB, true, Modifiers::default()));
    assert!(!keys.key(VK_TAB, false, Modifiers::default()));
    assert_eq!(keys.sent.last().unwrap().action, Cancel);
}

#[test]
fn control_shortcuts_stay_with_windows_and_a_lost_release_does_not_take_the_next_one() {
    let mut keys = Keys::default();
    assert!(keys.key(VK_TAB, true, Modifiers { ctrl: true, ..ALT }));
    assert!(keys.key(VK_TAB, false, ALT));
    let plain = Modifiers::default();
    for key in [VK_TAB, VK_DELETE, VK_RETURN, VK_LEFT] {
        assert!(!keys.key(
            key,
            true,
            Modifiers {
                ctrl: true,
                ..plain
            }
        ));
        assert!(!keys.key(key, false, plain));
    }
    assert_eq!(keys.sent.len(), 1);
    assert!(keys.key(VK_DELETE, true, plain));
    keys.press.end(1);
    assert!(!keys.key(VK_DELETE, true, plain));
    assert!(!keys.key(VK_DELETE, false, plain));
    assert!(keys.key(VK_TAB, true, ALT));
    assert!(!keys.key(VK_LWIN, true, ALT));
    assert_eq!(keys.sent.last().unwrap().action, Cancel);
}
