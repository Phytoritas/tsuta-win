use super::*;
use crate::demo;
use crate::shown::Shown;
use tsuta_shell::WindowId;
use tsuta_ui::graphics::Device;
use tsuta_ui::layers::Stage;

fn group(count: isize) -> App {
    App {
        key: "test".into(),
        name: "Editor".into(),
        windows: (1..=count)
            .map(|i| Open { id: WindowId(i), here: true, title: format!("Window {i}"), ..Open::default() })
            .collect(),
        ..App::default()
    }
}

struct Strip {
    state: State,
    shown: Shown,
    canvas: Canvas,
}

impl Strip {
    fn new(count: isize) -> Self {
        let mut state = demo::state(false);
        state.apps = vec![group(count)];
        state.hint = Some(Hint::App("test".into()));
        state.hint_held = true;
        let screen = Rect::new(0., 0., 730., 600.);
        let room = Room { screen, work: screen, bar: Rect::new(0., 0., 730., 38.), ..Room::default() };
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let screen = Screen::Preview;
        let stage = Stage::without_window(&canvas.device, 1.0);
        let mut shown = Shown::new(Some(screen), screen.panel(), stage, room, 1.0, Part::Usual);
        shown.place(&state, &mut canvas);
        shown.layers(&state, &mut canvas);
        shown.ask(&state, &mut canvas, |panel, cx| panel.opened(cx));
        Self { state, shown, canvas }
    }

    fn items(&self) -> Vec<Named> {
        self.shown.panel.names(&self.shown.view(&self.state))
    }

    fn send(&mut self, pointer: Pointer) {
        self.shown.pointer(&self.state, &mut self.canvas, pointer, Mods::default());
    }

    fn click(&mut self, point: Point, button: Button) {
        self.send(Pointer::Down(point, button, 1));
        self.send(Pointer::Up(point, button));
    }
}

#[test]
fn missing_window_titles_use_the_same_app_name_on_the_bar_and_in_the_preview() {
    let mut strip = Strip::new(3);
    for (open, title) in strip.state.apps[0].windows.iter_mut().zip(["  ", "아이콘 1", "Report.md"]) {
        open.title = title.into();
    }
    strip.shown.ask(&strip.state, &mut strip.canvas, |panel, cx| panel.changed(What::Windows, cx));
    let labels = strip.items();
    for (index, name) in ["Editor", "Editor", "Report.md"].iter().enumerate() {
        assert_eq!(labels[index].name, *name);
        assert_eq!(strip.state.title(WindowId(index as isize + 1)), *name);
    }
}

#[test]
fn slack_previews_keep_the_app_name_and_distinguish_windows() {
    let mut strip = Strip::new(3);
    strip.state.apps[0].name = "Slack".into();
    for (open, title) in strip.state.apps[0].windows.iter_mut().zip(["Workspace - Slack", "Slack", "Notes"]) {
        open.title = title.into();
    }
    strip.shown.ask(&strip.state, &mut strip.canvas, |panel, cx| panel.changed(What::Windows, cx));
    let labels = strip.items();
    for (i, name) in ["Slack · Workspace", "Slack", "Slack · Notes"].iter().enumerate() {
        assert_eq!(labels[i].name, *name);
    }
    assert_eq!(strip.state.apps[0].windows[0].title, "Workspace - Slack");
}

#[test]
fn the_wheel_and_arrows_reach_every_window_without_moving_the_strip() {
    let mut strip = Strip::new(8);
    let items = strip.items();
    assert_eq!(items.len(), 5);
    let first = items[0].area.center();
    let next = items[4].area.center();
    assert!(strip.shown.holds(next));
    strip.send(Pointer::Wheel(first, -0.5));
    assert_eq!(strip.items()[0].name, "Window 1");
    strip.send(Pointer::Wheel(first, -0.5));
    assert_eq!(strip.items()[0].name, "Window 2");
    strip.click(next, Button::Left);
    assert_eq!(strip.items()[0].name, "Window 5");
    strip.click(next, Button::Left);
    assert_eq!(strip.items()[2].name, "Window 8");
    assert_eq!(strip.items()[0].area.center(), first);
    strip.click(strip.items()[2].area.center(), Button::Left);
    assert!(matches!(strip.shown.orders.commands.as_slice(), [Command::Hint(None), Command::Bring(WindowId(8))]));
}

#[test]
fn a_press_never_follows_a_neighbor_or_turns_into_a_close() {
    let mut strip = Strip::new(3);
    let first = strip.items()[0].area;
    let second = strip.items()[1].area;
    let close = Preview::close_area(first).center();
    for at in [second.center(), close] {
        strip.send(Pointer::Down(first.center(), Button::Left, 1));
        strip.send(Pointer::Move(at));
        strip.send(Pointer::Up(at, Button::Left));
        assert!(strip.shown.orders.commands.is_empty());
    }
    strip.send(Pointer::Down(close, Button::Left, 1));
    strip.state.apps[0].windows.remove(0);
    strip.shown.ask(&strip.state, &mut strip.canvas, |panel, cx| panel.changed(What::Windows, cx));
    strip.send(Pointer::Up(close, Button::Left));
    assert!(strip.shown.orders.commands.is_empty());
    strip.click(close, Button::Left);
    strip.click(second.center(), Button::Middle);
    assert!(matches!(
        strip.shown.orders.commands.as_slice(),
        [Command::CloseWindow(WindowId(2)), Command::CloseWindow(WindowId(3))]
    ));
}

#[test]
fn a_departure_cancels_the_timer_and_sharing_suppresses_the_preview() {
    let mut strip = Strip::new(2);
    let point = strip.items()[0].area.center();
    strip.send(Pointer::Move(point));
    assert!(strip.shown.orders.wake.is_some());
    strip.send(Pointer::Leave);
    strip.shown.ask(&strip.state, &mut strip.canvas, |panel, cx| {
        cx.view.now += DWELL;
        panel.woke(cx);
    });
    assert!(matches!(strip.shown.orders.commands.as_slice(), [Command::Hint(None)]));
    strip.state.tidying.sharing = true;
    strip.shown.orders = Orders::default();
    strip.send(Pointer::Move(point));
    assert!(strip.shown.orders.wake.is_none());
    let peek = Screen::Peek.panel();
    assert!(peek.manners().through && !peek.manners().focus && !peek.holds(point));
}

/// Use a disposable interactive Windows desktop. The two opaque test windows overlap exactly.
#[test]
#[ignore = "shows a real taskbar and two test windows on an isolated desktop"]
fn covered_window_is_visible_only_while_hovering() -> windows::core::Result<()> {
    use crate::glass::{self, Glass};
    use crate::program::Program;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::Graphics::Dwm::DwmFlush;
    use windows::Win32::Graphics::Gdi::{BLACK_BRUSH, GetDC, GetPixel, GetStockObject, HBRUSH, ReleaseDC, WHITE_BRUSH};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    fn settle(ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until {
            unsafe {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        unsafe { DwmFlush().unwrap() };
    }

    let _ole = tsuta_shell::system::clipboard::drag::Apartment::enter()?;
    let monitor = tsuta_shell::monitors().into_iter().find(|m| m.primary).unwrap();
    let area = monitor.work;
    let x = area.left + area.width() / 2;
    let y = area.top + area.height() * 3 / 4;
    let sample = || unsafe {
        let dc = GetDC(None);
        let rgb = GetPixel(dc, x, y).0;
        ReleaseDC(None, dc);
        assert_ne!(rgb, u32::MAX);
        rgb & 255
    };
    extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }
    let instance = unsafe { GetModuleHandleW(None)? }.into();
    let make = |class, brush| unsafe {
        let spec = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hbrBackground: HBRUSH(GetStockObject(brush).0),
            lpszClassName: class,
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&spec), 0);
        CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_TOPMOST,
            class,
            w!("Test"),
            WS_POPUP | WS_VISIBLE,
            x - 140,
            y - 90,
            280,
            180,
            None,
            None,
            Some(instance),
            None,
        )
    };
    let back = make(w!("PreviewWhite"), WHITE_BRUSH)?;
    let front = make(w!("PreviewBlack"), BLACK_BRUSH)?;
    let mut state = demo::state(false);
    let mut editor = group(2);
    for (open, hwnd) in editor.windows.iter_mut().zip([back, front]) {
        open.id = hwnd.into();
        open.monitor = monitor.handle;
        open.process = std::process::id();
    }
    state.apps = vec![editor];
    state.tidying.monitors = vec![monitor.clone()];
    let bar = Pixels::new(area.left, area.top, area.width(), 38);
    let listener = glass::listener()?;
    let mut program = Program::new(state, Box::new(demo::Demo::new(None)), Device::quick()?, Glass::new(listener, false))?;
    program.set_sites(vec![crate::host::site(&monitor, bar, false, false)]);
    let names = |shown: &Shown, state: &State| shown.panel.names(&shown.view(state));
    let bar = program.panes.iter().find(|p| p.is_bar()).unwrap();
    let icon = names(&bar.shown, &program.state).into_iter().find(|item| item.name == "Editor").unwrap();
    let bar_id = bar.number;
    let hovered = || unsafe { WindowFromPoint(POINT { x, y }) };
    settle(250);
    println!("Test setup: front {front:?}, back {back:?}, hit {:?}, pixel {}", hovered(), sample());
    assert_eq!(hovered(), front);
    assert!(sample() < 40);
    let focus = unsafe { GetForegroundWindow() };
    program.pointer(bar_id, Pointer::Move(icon.area.center()), Mods::default());
    settle(400);
    program.wake();
    let strip = program.screen(Screen::Preview).filter(|p| p.is_open()).unwrap();
    let id = strip.number;
    let tile = names(&strip.shown, &program.state)[0].area.center();
    program.pointer(bar_id, Pointer::Leave, Mods::default());
    program.pointer(id, Pointer::Move(tile), Mods::default());
    assert!(!program.state.is_open(Screen::Peek));
    settle(300);
    program.wake();
    settle(400);
    let peek = program.screen(Screen::Peek).filter(|p| p.is_open()).unwrap();
    assert!(matches!(peek.shown.part, Part::Peek { window, minimized: false, .. } if window == back.into()));
    assert_eq!(unsafe { GetForegroundWindow() }, focus);
    assert_eq!(hovered(), front);
    let light = sample();
    println!("Channel of the covered white window while hovering: {light}");
    assert!(light > 215);
    program.pointer(id, Pointer::Leave, Mods::default());
    settle(200);
    assert!(!program.state.is_open(Screen::Peek));
    assert_eq!(hovered(), front);
    assert!(sample() < 40);
    assert_eq!(unsafe { GetForegroundWindow() }, focus);
    unsafe {
        let _ = ShowWindow(back, SW_SHOWMINNOACTIVE);
        settle(300);
        let (display, restored, minimized) =
            Thumbnail::location(back.into(), std::process::id(), std::slice::from_ref(&monitor)).unwrap();
        assert!(minimized && IsIconic(back).as_bool());
        assert!(display == monitor.handle && restored.contains(&Pixels::new(x, y, 1, 1)));
        DestroyWindow(back)?;
        DestroyWindow(front)?;
        DestroyWindow(listener)?;
    }
    Ok(())
}
