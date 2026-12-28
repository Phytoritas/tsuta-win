//! Generated virtual keys only. No hook installation, input injection or live key polling.
use super::*;

fn state() -> State {
    State {
        window: HWND::default(),
        keeper: WindowId::default(),
        take: Take {
            start: true,
            panels: true,
            ..Take::default()
        },
        press: Press::default(),
    }
}

fn event(key: VIRTUAL_KEY, down: bool) -> KBDLLHOOKSTRUCT {
    KBDLLHOOKSTRUCT {
        vkCode: key.0.into(),
        flags: if down { Default::default() } else { LLKHF_UP },
        ..Default::default()
    }
}

fn plain(key: VIRTUAL_KEY, down: bool) -> Route {
    route(&event(key, down), || panic!("unexpected modifier poll"))
}

const FULL: Route = Route::Shortcut { alt_down: false };

#[test]
fn typing_skips_only_idle_keys_and_resumes_after_the_last_release() {
    let mut state = state();
    remember(Some(state));
    for key in [VK_A, VK_S, VK_1, VK_BACK, VK_RETURN, VK_OEM_PERIOD] {
        assert_eq!(plain(key, true), Route::Pass);
        assert_eq!(plain(key, false), Route::Pass);
    }
    for key in [
        VK_LWIN,
        VK_RWIN,
        VK_SNAPSHOT,
        VK_ESCAPE,
        VK_APPS,
        VK_F10,
        VK_MENU,
        VK_LMENU,
        VK_RMENU,
    ] {
        assert_eq!(plain(key, true), FULL);
        assert_eq!(plain(key, false), FULL);
    }
    state.press.key(state.take, VK_LWIN, true, 0, |_| false);
    remember(Some(state));
    assert_eq!(plain(VK_SHIFT, true), FULL);
    assert_eq!(plain(VK_TAB, true), FULL);
    let chord = |k| k == VK_LWIN || k == VK_SHIFT;
    assert_eq!(
        state.press.key(state.take, VK_S, true, 1, chord),
        Act::Capture
    );
    state.press.key(state.take, VK_LWIN, false, 2, chord);
    remember(Some(state));
    assert_eq!(plain(VK_S, true), FULL);
    assert_eq!(plain(VK_S, false), FULL);
    state.press.key(state.take, VK_S, false, 3, |_| false);
    remember(Some(state));
    assert_eq!(plain(VK_S, true), Route::Pass);
    remember(None);
    assert_eq!(plain(VK_S, true), FULL);
}

#[test]
fn both_edges_of_language_keys_and_external_injections_reach_their_handlers() {
    remember(Some(state()));
    for down in [false, true] {
        for key in [
            VK_SHIFT,
            VK_LSHIFT,
            VK_RSHIFT,
            VK_CONTROL,
            VK_LCONTROL,
            VK_RCONTROL,
            VK_HANGUL,
            VK_SPACE,
            VK_LWIN,
            VK_RWIN,
            VK_MENU,
            VK_LMENU,
            VK_RMENU,
        ] {
            let expected = match key {
                VK_LWIN | VK_RWIN | VK_MENU | VK_LMENU | VK_RMENU => FULL,
                _ => Route::Input,
            };
            assert_eq!(plain(key, down), expected);
            let mut input = event(key, down);
            input.flags |= LLKHF_INJECTED | LLKHF_EXTENDED | LLKHF_LOWER_IL_INJECTED;
            assert_eq!(route(&input, || false), expected);
            input.dwExtraInfo = OWN;
            assert_eq!(route(&input, || false), Route::Pass);
        }
        assert_eq!(plain(UNUSED, down), Route::Pass);
    }
    remember(None);
}

#[test]
fn plain_tab_and_grave_need_at_most_one_poll_and_never_poll_on_release() {
    remember(Some(state()));
    let alt = Route::Shortcut { alt_down: true };
    for key in [VK_TAB, VK_OEM_3] {
        assert_eq!(plain(key, false), Route::Pass);
        let mut input = event(key, true);
        let mut polls = 0;
        assert_eq!(
            route(&input, || {
                polls += 1;
                false
            }),
            Route::Pass
        );
        assert_eq!(polls, 1);
        input.flags |= LLKHF_INJECTED;
        assert_eq!(route(&input, || true), alt);
        input.flags |= LLKHF_ALTDOWN;
        assert_eq!(route(&input, || panic!("Alt already known")), alt);
    }
    remember(None);
}

#[test]
fn a_lost_win_release_does_not_force_every_future_letter_through_shortcuts() {
    let mut state = state();
    let win = |k| k == VK_LWIN;
    state
        .press
        .key(state.take, VK_LWIN, true, u32::MAX - 10, |_| false);
    let press = &mut state.press;
    assert_eq!(
        press.key(state.take, VK_A, true, u32::MAX - 9, |_| false),
        Act::Pass
    );
    assert!(!press.idle());
    // One missed observation followed by a genuine chord must still work.
    assert_eq!(
        press.key(state.take, VK_S, true, u32::MAX - 8, win),
        Act::Shortcut(super::super::WinKey::Search)
    );
    assert_eq!(
        press.key(state.take, VK_S, false, u32::MAX - 7, win),
        Act::Eat
    );
    assert_eq!(
        press.key(state.take, VK_A, true, u32::MAX - 5, |_| false),
        Act::Pass
    );
    assert!(!press.idle());
    let polls = Cell::new(0);
    assert_eq!(
        press.key(state.take, VK_S, true, 1600, |key| {
            assert_eq!(key, VK_LWIN);
            polls.set(polls.get() + 1);
            false
        }),
        Act::Pass
    );
    assert_eq!(polls.get(), 1);
    remember(Some(state));
    assert_eq!(plain(VK_S, true), Route::Pass);
    assert_eq!(plain(VK_LWIN, false), FULL);
    remember(None);
}

/// The idle routing decision in 0.3.11 (601ced8), including the fixed Alt keys
/// formerly tested in alt::watches. Keep it out of the installed hook.
fn previous(input: &KBDLLHOOKSTRUCT) -> Route {
    let key = VIRTUAL_KEY(input.vkCode as u16);
    if input.dwExtraInfo == OWN || key == UNUSED {
        Route::Pass
    } else if IDLE.get()
        && !matches!(
            key,
            VK_LWIN | VK_RWIN | VK_SNAPSHOT | VK_ESCAPE | VK_APPS | VK_F10
        )
        && !matches!(key, VK_MENU | VK_LMENU | VK_RMENU | VK_TAB | VK_OEM_3)
        && !alt::watches(key)
    {
        Route::Input
    } else {
        Route::Shortcut {
            alt_down: input.flags.contains(LLKHF_ALTDOWN),
        }
    }
}

fn current(input: &KBDLLHOOKSTRUCT) -> Route {
    route(input, || panic!("typing must not poll Alt"))
}

fn sequence() -> Vec<KBDLLHOOKSTRUCT> {
    let mut sample = Vec::new();
    for i in 0u16..26 {
        let letter = VIRTUAL_KEY(VK_A.0 + (i * 11) % 26);
        if i.is_multiple_of(9) {
            sample.push(event(VK_LSHIFT, true));
        }
        sample.push(event(letter, true));
        if i.is_multiple_of(7) {
            sample.push(event(letter, true));
        }
        sample.push(event(letter, false));
        if i.is_multiple_of(9) {
            sample.push(event(VK_LSHIFT, false));
        }
        if i.is_multiple_of(6) {
            sample.extend([event(VK_SPACE, true), event(VK_SPACE, false)]);
        }
    }
    for key in [
        VK_1,
        VK_0,
        VK_BACK,
        VK_RETURN,
        VK_OEM_PERIOD,
        VK_LEFT,
        VK_DELETE,
        VK_RIGHT,
    ] {
        sample.extend([event(key, true), event(key, false)]);
    }
    sample
}

fn tracker_calls(
    sample: &[KBDLLHOOKSTRUCT],
    classify: impl Fn(&KBDLLHOOKSTRUCT) -> Route,
) -> usize {
    sample
        .iter()
        .filter(|e| classify(e) == Route::Input)
        .count()
}

#[test]
fn only_shift_and_space_in_the_typing_sample_need_input_tracking() {
    remember(Some(state()));
    let sample = sequence();
    assert_eq!(tracker_calls(&sample, previous), sample.len());
    assert_eq!(tracker_calls(&sample, current), 16);
    for input in sample {
        let expected = match VIRTUAL_KEY(input.vkCode as u16) {
            VK_LSHIFT | VK_SPACE => Route::Input,
            _ => Route::Pass,
        };
        assert_eq!(current(&input), expected);
    }
    remember(None);
}

/// Same-process comparison of idle key dispatch plus the real input tracker.
/// No OS callback, scheduling, rendering, or timing of single keystrokes.
#[test]
#[ignore = "opt-in release timing of synthetic events"]
fn compare_typing() {
    use std::hint::black_box;
    const REPEATS: usize = 8192;
    const PAIRS: usize = 24;

    fn measure(sample: &[KBDLLHOOKSTRUCT], classify: impl Fn(&KBDLLHOOKSTRUCT) -> Route) -> f64 {
        let start = Instant::now();
        for _ in 0..REPEATS {
            for input in sample {
                match black_box(classify(black_box(input))) {
                    Route::Pass => {}
                    Route::Input => hear(input),
                    Route::Shortcut { .. } => panic!("unexpected shortcut in typing sample"),
                }
            }
        }
        start.elapsed().as_secs_f64() * 1e9 / (REPEATS * sample.len()) as f64
    }

    remember(Some(state()));
    let sample = sequence();
    let before = || measure(&sample, previous);
    let after = || measure(&sample, current);
    black_box((before(), after()));
    println!(
        "typing events_per_sequence={} sequences_per_batch={REPEATS} tracker_before={} tracker_after={}",
        sample.len(),
        tracker_calls(&sample, previous),
        tracker_calls(&sample, current)
    );
    let mut old = Vec::with_capacity(PAIRS);
    let mut new = Vec::with_capacity(PAIRS);
    for pair in 0..PAIRS {
        let first = pair.is_multiple_of(2);
        let (a, b) = if first {
            (before(), after())
        } else {
            let b = after();
            (before(), b)
        };
        println!(
            "typing pair={pair} old_first={first} before_ns_per_event={a:.4} after_ns_per_event={b:.4}"
        );
        old.push(a);
        new.push(b);
    }
    for (label, mut times) in [("before", old), ("after", new)] {
        times.sort_by(f64::total_cmp);
        let mean = times.iter().sum::<f64>() / PAIRS as f64;
        let median = (times[PAIRS / 2 - 1] + times[PAIRS / 2]) / 2.0;
        let p95 = times[(PAIRS * 95).div_ceil(100) - 1];
        println!(
            "typing {label} pairs={PAIRS} batch_ns_per_event mean={mean:.4} median={median:.4} p95={p95:.4}"
        );
    }
    remember(None);
}
