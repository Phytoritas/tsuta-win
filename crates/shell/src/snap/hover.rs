//! One answer of the window per rest. No hook or window queries while the pointer moves.

use super::{Engine, SnapChange, cursor, hit_test, inside, under};
use crate::monitors::monitor_of;
use crate::{Monitor, Rect, WindowId, monitors, pixels, tidy};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// The first observation follows the last movement by up to one 180 ms tick.
const DWELL: Duration = Duration::from_millis(350);
const GRACE: Duration = Duration::from_millis(175);
/// A window that has just opened is too busy to answer or has no buttons yet. It is asked again for a few seconds.
const TRIES: u8 = 20;

#[derive(Default)]
pub(super) struct Hover {
    at: Option<(i32, i32)>,
    due: Option<Instant>,
    tries: u8,
    button: Option<Rect>,
    left: Option<Instant>,
}

impl Hover {
    pub fn dismiss(&mut self) -> bool {
        self.due = None;
        self.left = None;
        self.button.take().is_some()
    }

    fn sample(&mut self, at: (i32, i32), now: Instant) -> bool {
        if self.at != Some(at) {
            self.at = Some(at);
            self.due = Some(now + DWELL);
            self.tries = TRIES;
        } else if self.due.is_some_and(|due| now >= due) {
            self.due = None;
            return true;
        }
        false
    }

    fn ask_again(&mut self, now: Instant) {
        self.tries = self.tries.saturating_sub(1);
        self.due = (self.tries > 0).then_some(now);
    }
}

impl Engine {
    pub(super) fn close_hover(&mut self) {
        if self.hover.dismiss() {
            self.pane = None;
            self.hits.clear();
            self.tell(SnapChange::HoverEnded);
        }
    }

    pub(super) fn rest(&mut self) {
        let Some(at) = cursor() else {
            self.close_hover();
            return;
        };
        self.pull(at);
        if self.drag.is_some() {
            return;
        }
        let now = Instant::now();
        if let Some(button) = self.hover.button {
            if inside(button, at) || self.pane.is_some_and(|pane| inside(pane, at)) {
                self.hover.left = None;
            } else if now.duration_since(*self.hover.left.get_or_insert(now)) >= GRACE {
                // On the way back the button is a new place for the pointer, even within one tick.
                self.hover.at = Some(at);
                self.close_hover();
            }
            return;
        }
        if self.hover.sample(at, now)
            && self.pane.is_none()
            && unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) } >= 0
            && let Some(found) = maximize_button(at)
        {
            let Ok((window, button, monitor)) = found else {
                self.hover.ask_again(now);
                return;
            };
            self.hover.button = Some(button);
            self.tell(SnapChange::HoverMaximize {
                window,
                button,
                monitor,
            });
        }
    }
}

struct NotYet;

fn maximize_button((x, y): (i32, i32)) -> Option<Result<(WindowId, Rect, Monitor), NotYet>> {
    let at = (x, y);
    let (part, window) = under(at);
    let whole = tidy::whole_window(window)?;
    if y > whole.top + pixels(76, unsafe { GetDpiForWindow(window) }.max(96))
        || !super::place::resizable(window.into())
    {
        return None;
    }
    let current = monitor_of(window);
    let monitor = monitors().into_iter().find(|m| m.handle == current)?;
    if y > whole.top + pixels(76, monitor.dpi) || !super::place::movable(window.into()) {
        return None;
    }
    let (w, h) = (pixels(46, monitor.dpi), pixels(32, monitor.dpi));
    let mut corner = POINT::default();
    let _ = unsafe { ClientToScreen(window, &mut corner) };
    let button = if corner.y >= whole.top + pixels(20, monitor.dpi) {
        // The usual title bar. Windows answers with the narrower buttons of older versions, so only the
        // bounds of those on the screen tell which one lies under the pointer.
        let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32;
        if style & WS_MAXIMIZEBOX.0 == 0 {
            return None;
        }
        let buttons = [HTMINBUTTON, HTMAXBUTTON, HTCLOSE];
        if !hit_test(window, at).is_some_and(|hit| buttons.contains(&hit)) {
            return Some(Err(NotYet));
        }
        middle_button(caption_buttons(window)?.moved(whole.left, whole.top), w)
    } else {
        // A title bar of its own, sometimes with the buttons in a child window. It need not tell their bounds.
        let maximize = |w| hit_test(w, at) == Some(HTMAXBUTTON);
        if !maximize(part) && (part == window || !maximize(window)) {
            return Some(Err(NotYet));
        }
        Rect::new(x - w / 2, y - h / 2, w, h).kept_in(&whole)
    };
    inside(button, (x, y)).then(|| Ok((window.into(), button, monitor)))
}

/// All three together, from the corner of the window.
fn caption_buttons(window: HWND) -> Option<Rect> {
    let mut area = RECT::default();
    let (place, size) = ((&raw mut area).cast(), size_of::<RECT>() as u32);
    unsafe { DwmGetWindowAttribute(window, DWMWA_CAPTION_BUTTON_BOUNDS, place, size) }.ok()?;
    Some(Rect::from(area)).filter(|area| !area.is_empty())
}

/// The bounds can have a little room to the left of the buttons.
fn middle_button(all: Rect, width: i32) -> Rect {
    let width = width.min(all.width() / 3);
    Rect::new(all.right - 2 * width, all.top, width, all.height())
}

#[test]
fn the_maximize_button_lies_where_windows_paints_it() {
    // Notepad on Windows 11 at 100 %. Its right edge on the screen is 953.
    let button = middle_button(Rect::new(807, 210, 146, 30), 46);
    assert_eq!((button.left, button.right), (861, 907));
    assert_eq!(middle_button(Rect::new(0, 0, 90, 30), 46).width(), 30);
}

#[test]
fn the_pointer_must_rest_and_is_only_tested_once() {
    let mut hover = Hover::default();
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    assert!(!hover.sample((10, 20), start));
    assert!(!hover.sample((11, 20), at(180)));
    assert!(!hover.sample((11, 20), at(360)));
    assert!(hover.sample((11, 20), at(540)));
    assert!(!hover.sample((11, 20), at(720)));
    assert!(!hover.sample((11, 20), at(10_000)));
}

#[test]
fn a_window_that_still_opens_is_asked_again_for_a_while() {
    let mut hover = Hover::default();
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    assert!(!hover.sample((10, 20), start));
    let mut asked = 0;
    for tick in 1..100 {
        if hover.sample((10, 20), at(tick * 180)) {
            asked += 1;
            hover.ask_again(at(tick * 180));
        }
    }
    assert_eq!(asked, TRIES as usize);
    assert!(!hover.sample((12, 20), at(20_000)));
    assert!(hover.sample((12, 20), at(20_360)));
}
