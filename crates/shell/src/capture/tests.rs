use super::*;

#[test]
fn a_session_accepts_only_one_request_until_the_worker_leaves() {
    let name = windows::core::HSTRING::from(format!(
        r"Local\Tsuta.Win.Capture.Test.{}",
        std::process::id()
    ));
    let name = PCWSTR(name.as_ptr());
    let first = claim(name).unwrap().unwrap();
    assert!(claim(name).unwrap().is_none());
    drop(first);
    assert!(claim(name).unwrap().is_some());
}

#[test]
fn a_reverse_drag_crosses_three_4k_monitors_without_scaling() {
    let bounds = Rect::new(-3840, -1200, 11520, 3360);
    let a = POINT { x: -1250, y: -988 };
    let b = POINT { x: 3921, y: 1034 };
    let expected = Rect::new(2590, 212, 5171, 2022);
    assert_eq!(selection(bounds, a, b), Some(expected));
    assert_eq!(selection(bounds, b, a), Some(expected));
}

#[test]
fn only_a_nonempty_drag_inside_the_virtual_desktop_selects_pixels() {
    let bounds = Rect::new(-100, -50, 400, 200);
    let a = POINT { x: -20, y: 50 };
    assert_eq!(selection(bounds, a, a), None);
    assert_eq!(selection(bounds, a, POINT { x: 45, y: 50 }), None);
    assert_eq!(selection(bounds, a, POINT { x: -20, y: 55 }), None);
    assert_eq!(
        selection(bounds, POINT { x: -120, y: 0 }, POINT { x: -101, y: 1 }),
        None
    );
    assert_eq!(
        selection(bounds, POINT { x: -500, y: -51 }, POINT { x: 500, y: 151 }),
        Some(Rect::new(0, 0, 400, 200)),
    );
}

#[test]
fn escapes_focus_loss_and_configuration_changes_dismiss_selection() {
    for message in [
        WM_ACTIVATE,
        WM_ACTIVATEAPP,
        WM_KILLFOCUS,
        WM_CANCELMODE,
        WM_CAPTURECHANGED,
        WM_RBUTTONDOWN,
        WM_DISPLAYCHANGE,
        WM_DPICHANGED,
        WM_ENDSESSION,
        WM_CLOSE,
    ] {
        assert!(dismisses(message, WPARAM(0)));
    }
    assert!(dismisses(WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize)));
    assert!(dismisses(WM_SYSKEYDOWN, WPARAM(VK_ESCAPE.0 as usize)));
    assert!(!dismisses(WM_ACTIVATE, WPARAM(WA_CLICKACTIVE as usize)));
    assert!(!dismisses(WM_ACTIVATEAPP, WPARAM(1)));
    assert!(!dismisses(WM_KEYDOWN, WPARAM(VK_SHIFT.0 as usize)));
    assert!(!dismisses(WM_LBUTTONUP, WPARAM(0)));
}
