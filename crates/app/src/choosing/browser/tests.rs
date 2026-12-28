use super::*;
use crate::app::{Button, Command, Mods, Target};
use crate::canvas::Canvas;
use crate::geometry::Rect;
use crate::graphics::Device;
use crate::settings::Favorite;
use std::sync::Arc;
use trellis_files::api::{Entry, FileTime, Listing};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

const ROOT: &str = r"C:\Trellis browser picker fixture";
const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false };
const SHIFT: Mods = Mods { ctrl: false, shift: true, alt: false };

fn parse(args: &[&str]) -> Option<BrowserRequest> {
    BrowserRequest::parse(args.iter().map(OsString::from))
}

#[test]
fn app_context_is_explicit_and_file_type_is_only_a_label() {
    let kind = "한글 문서 (*.hwpx;*.hwp)";
    for mode in ["open-confirm", "save-confirm", "folder-confirm"] {
        assert!(parse(&[mode, "--owner", "1"]).unwrap().app.is_none());
        let request = parse(&[mode, "--file-type", kind, "--owner", "1", "--context", "app"]).unwrap();
        let app = request.app.unwrap();
        assert_eq!(app.file_type.as_deref(), Some(kind));
        assert_eq!(app.suffix, None);
        assert!(parse(&[mode, "--context", "app", "--owner", "1"]).is_some());
    }
    for tail in [
        &["--file-type", kind][..],
        &["--context", "site"],
        &["--context", "app", "--context", "app"],
        &["--context", "app", "--file-type", kind, "--file-type", kind],
        &["--context", "app", "--file-type", "name\nanother line"],
        &["--context", "app", "--file-type"],
    ] {
        let mut args = vec!["save-confirm", "--owner", "1"];
        args.extend_from_slice(tail);
        assert!(parse(&args).is_none());
    }
}

#[test]
fn browser_cli_needs_an_owner_and_an_unambiguous_location() {
    let request = parse(&["save-confirm", "--start", ROOT, "--owner", "42", "--name", "한글 이름 🌱.txt"]).unwrap();
    assert_eq!(request.owner, 42);
    assert_eq!(request.mode, Mode::Save);
    assert_eq!(request.start.as_deref(), Some(Path::new(ROOT)));
    assert_eq!(request.name, "한글 이름 🌱.txt");
    assert_eq!(parse(&["open-confirm", "--owner", "1"]).unwrap().mode, Mode::Files);
    assert_eq!(parse(&["folder-confirm", "--owner", "-42"]).unwrap().mode, Mode::Folder);
    for args in [
        &["open-confirm"][..],
        &["files", "--owner", "1"],
        &["save", "--owner", "1"],
        &["folder", "--owner", "1"],
        &["save-confirm", "--owner", "0"],
        &["folder-confirm", "--owner", "0x123"],
        &["launch", "--owner", "1"],
        &["open-confirm", "--owner", "1", "--owner", "1"],
        &["save-confirm", "--owner", "1", "--start", "relative"],
        &["open-confirm", "--owner", "1", "--new-tab"],
        &["save-confirm", "--owner", "1", "--name"],
    ] {
        assert!(parse(args).is_none(), "{args:?}");
    }
    for bad in [".", "..", r"..\dir", "a/b.txt", "NUL.log", "aux .txt", "COM¹", "lpt8", "a:b", "a<", "a.", "a ", "a\n"] {
        let request = parse(&["save-confirm", "--owner", "1", "--name", bad]).unwrap();
        assert!(request.name.is_empty(), "{bad:?}");
    }
    assert!(valid_name(" 100% 잎 (1).csv"));
}

#[test]
fn browser_reply_is_utf8_json_or_silent() {
    let paths = vec![PathBuf::from(r"C:\작업\첫 파일.txt"), PathBuf::from(r"C:\작업\🍃.png")];
    let mut out = Vec::new();
    assert_eq!(reply(Ok(None), &mut out), 1);
    assert_eq!(reply(Ok(Some(BrowserReply::Open(vec![]))), &mut out), 2);
    assert_eq!(reply(Ok(Some(BrowserReply::Save("relative".into()))), &mut out), 2);
    assert_eq!(reply(Err(windows::Win32::Foundation::E_FAIL.into()), &mut out), 2);
    assert!(out.is_empty());
    for (answer, expected) in [
        (BrowserReply::Open(paths.clone()), serde_json::json!({"action":"open","paths":paths})),
        (BrowserReply::Save(paths[0].clone()), serde_json::json!({"action":"save","paths":[paths[0]]})),
        (BrowserReply::Folder(ROOT.into()), serde_json::json!({"action":"folder","paths":[ROOT]})),
        (BrowserReply::Cancel, serde_json::json!({"action":"cancel","paths":[]})),
    ] {
        out.clear();
        assert_eq!(reply(Ok(Some(answer)), &mut out), 0);
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&out).unwrap(), expected);
    }
}

#[test]
fn browser_files_must_be_siblings_and_fit_the_native_field() {
    let item = |path: &str, folder: bool| Chosen { path: path.into(), folder, created: None };
    let first = item(r"C:\A\one.txt", false);
    assert!(siblings(vec![]).is_none());
    assert!(siblings(vec![first.clone(), item(r"C:\B\two.txt", false)]).is_none());
    assert!(siblings(vec![first, item(r"C:\A\folder", true)]).is_none());
    assert!(fits(&[PathBuf::from("가".repeat(32766))]));
    assert!(!fits(&vec![PathBuf::from("x".repeat(16381)); 2]));
}

/// Only the synthetic listing below reaches the view. No files, history or settings are loaded.
fn picker(mode: Mode, name: &str) -> App {
    picker_for(mode, name, false)
}

fn picker_for(mode: Mode, name: &str, native: bool) -> App {
    let favorite = Favorite { path: ROOT.into(), name: "Test".into() };
    let settings = Settings { favorites: vec![favorite], ..Default::default() };
    let action = match mode {
        Mode::Files => "open-confirm",
        Mode::Save => "save-confirm",
        Mode::Folder => "folder-confirm",
    };
    let mut args = vec![action, "--owner", "1", "--start", ROOT, "--name", name];
    if native {
        args.extend(["--context", "app", "--file-type", "문서 (*.docx;*.hwpx;*.txt)"]);
    }
    let request = parse(&args).unwrap();
    let mut app = App::for_browser(Engine::for_a_question(), settings, request, Instant::now());
    let entries = ["folder", "first.txt", "둘째 문서.txt", "last.exe"]
        .into_iter()
        .map(|name| Entry {
            name: name.into(),
            folder: name == "folder",
            size: 0,
            modified: FileTime(1),
            created: FileTime(1),
            attributes: 0,
            hidden: false,
            link: false,
            online_only: false,
        })
        .collect();
    let listing =
        Listing { path: ROOT.into(), sections: Vec::new(), entries, folders: 1, files: 3, bytes: 0, complete: true, revision: 1 };
    app.pane_mut().columns.last_mut().unwrap().receive(Arc::new(listing));
    app
}

fn take(app: &mut App) -> Option<BrowserReply> {
    app.choosing.take().unwrap().browser_reply()
}

#[test]
fn app_save_keeps_the_suggested_extension_after_a_full_replacement_but_never_guesses_from_a_filter() {
    for (name, typed, expected) in [
        ("문서.hwpx", "수정본", "수정본.hwpx"),
        ("Draft.DOCX", "Final", "Final.DOCX"),
        ("Draft.docx", "Final.docx", "Final.docx"),
        ("", "새 문서", "새 문서"),
    ] {
        let mut app = picker_for(Mode::Save, name, true);
        assert!(matches!(app.choosing.as_ref().unwrap().title.as_str(), "다른 이름으로 저장" | "Save as"));
        app.key(VK_A, CTRL, false);
        for letter in typed.chars() {
            app.character(letter);
        }
        app.key(VK_TAB, Mods::default(), false);
        assert_eq!(app.save_name(), expected);
        app.key(VK_RETURN, Mods::default(), false);
        assert_eq!(take(&mut app), Some(BrowserReply::Save(Path::new(ROOT).join(expected))));
    }
    let mut app = picker_for(Mode::Save, "문서.hwpx", true);
    app.key(VK_BACK, Mods::default(), false);
    assert!(!app.valid_save_name());
    app.key(VK_RETURN, Mods::default(), false);
    assert!(!app.requests.contains(&Request::Close));
    app.key(VK_W, Mods { alt: true, ..Mods::default() }, false);
    assert_eq!(take(&mut app), None);
}

#[test]
fn browser_save_edits_only_the_stem_and_never_renames_a_file() {
    let mut app = picker(Mode::Save, "suggestion.csv");
    assert_eq!(app.editing.as_ref().unwrap().field.selected(), "suggestion");
    for letter in "측정 자료".chars() {
        app.character(letter);
    }
    app.key(VK_TAB, Mods::default(), false);
    assert_eq!(app.save_name(), "측정 자료.csv");
    assert!(!app.requests.contains(&Request::Close));
    app.key(VK_F2, Mods::default(), false);
    app.key(VK_RETURN, Mods::default(), false);
    assert!(app.requests.contains(&Request::Close));
    assert_eq!(take(&mut app), Some(BrowserReply::Save(Path::new(ROOT).join("측정 자료.csv"))));
}

#[test]
fn browser_empty_name_and_escape_never_return_a_directory_as_a_save_path() {
    let mut app = picker(Mode::Save, "");
    app.key(VK_RETURN, Mods::default(), false);
    assert!(!app.requests.contains(&Request::Close));
    app.key(VK_ESCAPE, Mods::default(), false);
    assert!(app.requests.contains(&Request::Close));
    assert_eq!(take(&mut app), Some(BrowserReply::Cancel));
}

#[test]
fn browser_held_enter_and_ime_confirmation_do_not_submit() {
    let mut app = picker(Mode::Save, "suggestion.csv");
    app.compose("잎");
    app.key(VK_RETURN, Mods::default(), false);
    assert!(!app.requests.contains(&Request::Close));
    app.commit("잎");
    for (mods, repeat) in [(Mods::default(), true), (CTRL, false), (SHIFT, false)] {
        app.key(VK_RETURN, mods, repeat);
        assert!(!app.requests.contains(&Request::Close));
    }
    app.key(VK_RETURN, Mods::default(), false);
    assert_eq!(take(&mut app), Some(BrowserReply::Save(Path::new(ROOT).join("잎.csv"))));
}

#[test]
fn browser_folder_navigation_and_single_click_are_not_final_choices() {
    for mode in [Mode::Files, Mode::Folder, Mode::Save] {
        let mut app = picker(mode, "name.csv");
        let column = app.pane().focus;
        let area = Rect::new(12.0, 50.0, 150.0, 30.0);
        app.areas.push((area, Target::Row { pane: 0, column, row: 0 }));
        for count in 1..=2 {
            app.mouse_down(area.center(), Button::Left, Mods::default(), count);
            app.mouse_up(area.center(), Button::Left);
            assert!(!app.requests.contains(&Request::Close));
        }
        assert_eq!(app.chosen_folder(), Some(Path::new(ROOT).join("folder")));
        assert_eq!(take(&mut app), None);
    }
}

#[test]
fn browser_search_double_click_cannot_confirm_a_replaced_result() {
    for changed in [false, true] {
        let mut app = picker(Mode::Files, "");
        let mut find = crate::app::Find::below(0, ROOT.into(), app.now);
        let entry = app.pane().column().unwrap().entry(1).unwrap().clone();
        find.found.push(trellis_files::api::Found { folder: ROOT.into(), entry, place: None });
        app.find = Some(find);
        let area = Rect::new(12.0, 50.0, 150.0, 30.0);
        app.areas.push((area, Target::Found(0)));
        app.mouse_down(area.center(), Button::Left, Mods::default(), 1);
        app.mouse_up(area.center(), Button::Left);
        assert!(!app.requests.contains(&Request::Close));
        if changed {
            app.find.as_mut().unwrap().found[0].entry.name = "other.txt".into();
        }
        app.mouse_down(area.center(), Button::Left, Mods::default(), 2);
        app.mouse_up(area.center(), Button::Left);
        assert_eq!(app.requests.contains(&Request::Close), !changed);
        assert_eq!(take(&mut app), (!changed).then(|| BrowserReply::Open(vec![Path::new(ROOT).join("first.txt")])));
    }
}

#[test]
fn browser_files_accept_ctrl_and_shift_without_drop_or_file_operations() {
    let mut app = picker(Mode::Files, "");
    for cmd in [
        Command::NewFolder,
        Command::Rename,
        Command::DeleteForever,
        Command::Paste,
        Command::NewTab,
        Command::OpenTerminal,
        Command::Copy,
        Command::WindowsMenu,
        Command::PreviewPanel,
    ] {
        assert!(!app.allows(cmd), "{cmd:?}");
    }
    app.keep();
    assert!(app.settings.tabs.is_empty());
    assert!(!app.pane().only_folders);
    let column = app.pane().focus;
    for (row, mods) in [(1, Mods::default()), (3, SHIFT), (2, CTRL)] {
        let rect = Rect::new(2.0, row as f32 * 30.0, 120.0, 28.0);
        app.areas.push((rect, Target::Row { pane: 0, column, row }));
        app.mouse_down(rect.center(), Button::Left, mods, 1);
        app.mouse_up(rect.center(), Button::Left);
    }
    assert_eq!(app.context().unwrap().items.len(), 2);
    let selected = Target::Row { pane: 0, column, row: 1 };
    let from = app.areas.iter().find(|(_, target)| *target == selected).unwrap().0.center();
    app.mouse_down(from, Button::Left, Mods::default(), 1);
    let outside = crate::geometry::Point { x: from.x + 400.0, y: from.y };
    app.mouse_move(outside, Mods::default());
    app.mouse_up(outside, Button::Left);
    assert!(!app.requests.iter().any(|request| matches!(request, Request::Drag(_))));
    app.key(VK_RETURN, Mods::default(), false);
    let root = Path::new(ROOT);
    assert_eq!(take(&mut app), Some(BrowserReply::Open(vec![root.join("first.txt"), root.join("last.exe")])));
}

#[test]
fn browser_double_click_selects_a_path_and_late_cancellation_clears_the_reply() {
    let mut app = picker(Mode::Files, "");
    let column = app.pane().focus;
    let rect = Rect::new(30.0, 120.0, 130.0, 28.0);
    app.areas.push((rect, Target::Row { pane: 0, column, row: 3 }));
    for count in 1..=2 {
        app.mouse_down(rect.center(), Button::Left, Mods::default(), count);
        app.mouse_up(rect.center(), Button::Left);
        assert_eq!(app.requests.contains(&Request::Close), count == 2);
    }
    assert!(app.requests.contains(&Request::Close));
    let choice = app.choosing.as_mut().unwrap();
    assert_eq!(choice.browser.as_ref().unwrap().decision, Some(BrowserReply::Open(vec![Path::new(ROOT).join("last.exe")])));
    choice.cancel();
    assert_eq!(take(&mut app), None);
}

#[test]
fn browser_rejects_mixed_selections_and_virtual_destinations() {
    let mut app = picker(Mode::Files, "");
    app.pane_mut().columns.last_mut().unwrap().selection.only(0);
    app.key(VK_DOWN, SHIFT, false);
    app.run(Command::GiveFolder);
    assert!(app.notice.as_ref().is_some_and(|notice| notice.bad));
    assert!(!app.requests.contains(&Request::Close));
    let mut app = picker(Mode::Save, "safe.txt");
    app.run(Command::Computer);
    app.run(Command::GiveFolder);
    assert!(!app.requests.contains(&Request::Close));
    assert!(take(&mut app).is_none());
}

#[test]
fn browser_folder_returns_only_an_open_directory() {
    let mut app = picker(Mode::Folder, "");
    assert!(app.pane().only_folders);
    assert_eq!(app.pane().column().unwrap().lines.rows(), 1);
    app.run(Command::GiveFolder);
    assert_eq!(take(&mut app), Some(BrowserReply::Folder(ROOT.into())));
}

#[test]
fn browser_only_explicit_cancellation_closes_the_original_dialog() {
    let alt = Mods { alt: true, ..Default::default() };
    for (key, mods, explicit) in [(VK_ESCAPE, Mods::default(), true), (VK_F4, alt, true), (VK_W, alt, false)] {
        let mut app = picker(Mode::Folder, "");
        app.choosing.as_mut().unwrap().wanted = Some(ROOT.into());
        app.key(key, mods, false);
        app.answer_when_ready();
        assert!(app.requests.contains(&Request::Close));
        assert_eq!(take(&mut app), explicit.then_some(BrowserReply::Cancel));
    }
    let mut app = picker(Mode::Folder, "");
    app.key(VK_ESCAPE, Mods::default(), false);
    app.choosing.as_mut().unwrap().cancel();
    assert_eq!(take(&mut app), None);
}

#[test]
fn browser_picker_draws_at_minimum_width_and_native_return_is_silent() {
    let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
    let about = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
        ..Default::default()
    };
    let context = canvas.device.context.clone();
    let size = D2D_SIZE_U { width: 640, height: 420 };
    let target = unsafe { context.CreateBitmap(size, None, 0, &about) }.unwrap();
    for mode in [Mode::Files, Mode::Save, Mode::Folder] {
        for native in [false, true] {
            let mut app = picker_for(mode, "새 문서.txt", native);
            app.spoken = Some(Vec::new());
            (app.width, app.height, app.scale) = (640.0, 420.0, 1.0);
            if mode == Mode::Files {
                app.key(VK_A, CTRL, false);
                assert_eq!(app.context().unwrap().items.len(), 3);
            }
            unsafe {
                context.SetTarget(&target);
                context.BeginDraw();
            }
            canvas.begin(1.0);
            app.paint(&mut canvas);
            unsafe {
                context.EndDraw(None, None).unwrap();
                context.SetTarget(None);
            }
            let area = |key| app.areas.iter().find(|(_, target)| *target == key).map(|(area, _)| *area).unwrap();
            let spoken = app.spoken.as_ref().unwrap();
            let upload = spoken.iter().any(|part| part.name.contains("업로드") || part.name.contains("upload"));
            assert_eq!(upload, !native && mode == Mode::Files);
            assert_eq!(
                spoken.iter().any(|part| part.name.contains("문서 (*.docx;*.hwpx;*.txt)") && part.name.contains("Alt+W")),
                native && mode != Mode::Folder
            );
            let back = area(Target::UseWindows);
            let cancel = area(Target::Command(Command::Quit));
            let next = area(Target::Command(Command::GiveFolder));
            assert!(back.right() < cancel.x && cancel.right() < next.x && next.right() <= app.width);
            assert!(area(Target::Parent(0)).w > 0.0);
            if mode == Mode::Save {
                let field = area(Target::Field);
                assert!(field.w > 100.0 && field.right() < back.x);
            }
            let primary = match mode {
                Mode::Files => {
                    BrowserReply::Open(["first.txt", "둘째 문서.txt", "last.exe"].map(|name| Path::new(ROOT).join(name)).into())
                }
                Mode::Save => BrowserReply::Save(Path::new(ROOT).join("새 문서.txt")),
                Mode::Folder => BrowserReply::Folder(ROOT.into()),
            };
            for (button, expected) in [
                (back, None),
                (cancel, Some(BrowserReply::Cancel)),
                (area(Target::Close), Some(BrowserReply::Cancel)),
                (next, Some(primary)),
            ] {
                let mut click = picker_for(mode, "새 문서.txt", native);
                click.areas.clone_from(&app.areas);
                if mode == Mode::Files {
                    click.key(VK_A, CTRL, false);
                }
                click.mouse_down(button.center(), Button::Left, Mods::default(), 1);
                click.mouse_up(button.center(), Button::Left);
                assert!(click.requests.contains(&Request::Close));
                assert_eq!(take(&mut click), expected);
            }
        }
    }
}
