use super::*;

const ON: Take = Take {
    start: true,
    snap: false,
    panels: true,
    trellis: false,
    folders: false,
};
const OFF: Take = Take {
    panels: false,
    ..ON
};

fn releases(mut press: Press, held: &mut Vec<VIRTUAL_KEY>, letter: VIRTUAL_KEY, took: bool) {
    if held.is_empty() {
        assert_eq!(press.key(OFF, letter, true, 30, |_| false), Act::Pass);
        return;
    }
    for i in 0..held.len() {
        let key = held[i];
        let mut next = press;
        let expected = if key == letter && took {
            Act::Eat
        } else {
            Act::Pass
        };
        assert_eq!(
            next.key(OFF, key, false, 15, |k| held.contains(&k)),
            expected
        );
        held.remove(i);
        releases(next, held, letter, took);
        held.insert(i, key);
    }
}

#[test]
fn exact_modifiers_and_each_release_order_even_after_the_switch_changes() {
    use WinKey::*;
    let mut chords = vec![
        (VK_R, [Some(Run), None, None, None]),
        (VK_S, [Some(Search), None, None, None]),
        (VK_Q, [Some(Search), None, None, None]),
        (VK_V, [Some(Clipboard), None, None, None]),
        (VK_I, [Some(Settings), None, None, None]),
    ];
    for (slot, key) in [VK_1, VK_2, VK_3, VK_4, VK_5, VK_6, VK_7, VK_8, VK_9, VK_0]
        .into_iter()
        .enumerate()
    {
        let desktop = (slot < 9).then_some(Desktop(slot as u8 + 1));
        chords.push((
            key,
            [
                Some(Program(slot)),
                Some(NewWindow(slot)),
                Some(Menu(slot)),
                desktop,
            ],
        ));
    }
    for key in [
        VK_D, VK_L, VK_P, VK_X, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_TAB, VK_NUMPAD1,
    ] {
        chords.push((key, [None; 4]));
    }
    for (key, [plain, shift, alt, control]) in chords {
        for win in [VK_LWIN, VK_RWIN] {
            for flags in 0..8 {
                let chosen = match flags {
                    0 => plain,
                    1 => shift,
                    2 => alt,
                    4 => control,
                    _ => None,
                };
                for take in [ON, OFF] {
                    let expected = chosen
                        .filter(|_| take.panels)
                        .map_or(Act::Pass, Act::Shortcut);
                    for win_first in [true, false] {
                        let mut modifiers = vec![];
                        for (i, vk) in [VK_SHIFT, VK_MENU, VK_CONTROL].into_iter().enumerate() {
                            if flags & (1 << i) != 0 {
                                modifiers.push(vk);
                            }
                        }
                        modifiers.insert(if win_first { 0 } else { modifiers.len() }, win);
                        let mut held = vec![];
                        let mut press = Press::default();
                        for vk in modifiers {
                            let effect = if vk == win && held.is_empty() {
                                Act::Mask
                            } else {
                                Act::Pass
                            };
                            assert_eq!(press.key(take, vk, true, 0, |k| held.contains(&k)), effect);
                            held.push(vk);
                        }
                        assert_eq!(
                            press.key(take, key, true, 1, |k| held.contains(&k)),
                            expected
                        );
                        let took = expected != Act::Pass;
                        if let Act::Shortcut(action) = expected {
                            let chord = Shortcut {
                                action,
                                key,
                                time: 1,
                            };
                            assert_eq!(Shortcut::from_code(chord.code(), 1), Some(chord));
                        }
                        if took {
                            assert!(press.still_held(key, 1, |k| held.contains(&k)));
                            assert!(!press.still_held(key, 0, |k| held.contains(&k)));
                            assert_eq!(press.key(OFF, key, true, 2, |_| false), Act::Eat);
                            let mut failed_post = press;
                            failed_post.pass(key);
                            assert_eq!(
                                failed_post.key(take, key, false, 3, |k| held.contains(&k)),
                                Act::Pass
                            );
                        }
                        held.push(key);
                        releases(press, &mut held, key, took);
                    }
                }
            }
        }
    }
}

#[test]
fn interleaved_repeats_stale_presses_and_keys_already_down() {
    for key in &LETTERS[3..] {
        let mut press = Press::default();
        let win = |k| k == VK_RWIN;
        assert_eq!(press.key(ON, VK_RWIN, true, 0, |k| k == *key), Act::Pass);
        assert_eq!(
            press.key(ON, *key, true, 1, |k| win(k) || k == *key),
            Act::Pass
        );
        assert_eq!(
            press.key(ON, *key, true, 2, |k| win(k) || k == VK_LWIN),
            Act::Pass
        );
        assert!(matches!(
            press.key(ON, *key, true, 3, win),
            Act::Shortcut(_)
        ));
        assert_eq!(press.key(OFF, VK_RWIN, false, 4, win), Act::Pass);
        assert!(!press.still_held(*key, 3, win));
        assert_eq!(press.key(ON, *key, true, 1600, |_| false), Act::Pass);
    }

    let mut press = Press::default();
    press.key(ON, VK_LWIN, true, 0, |_| false);
    for &key in &LETTERS[3..] {
        assert!(matches!(
            press.key(ON, key, true, 1, |k| k == VK_LWIN),
            Act::Shortcut(_)
        ));
    }
    for &key in LETTERS[3..].iter().rev() {
        assert_eq!(press.key(OFF, key, true, 2, |_| false), Act::Eat);
        assert_eq!(press.key(OFF, key, false, 3, |_| false), Act::Eat);
    }
}
