//! The choices belonging to one button of the bar.

mod drops;
mod example;
mod jumps;

pub use drops::Buttons;
pub(crate) use drops::{Hover, Over, dropped, front};
pub(crate) use example::sample;
pub(crate) use jumps::Rows;

use crate::menu::{Item, Menu};
use crate::state::{App, Command};
use crate::words::{self, either};
use std::path::PathBuf;
use std::sync::Arc;
use tsuta_shell::WindowId;
use tsuta_shell::windows::{Start, Target};
use tsuta_ui::icons::Icon;
use windows::core::{PCWSTR, w};

#[derive(Debug, Clone)]
pub enum Wish {
    Administrator(String),
    End { key: String, owners: Vec<(WindowId, u32)> },
    Open { key: String, paths: Arc<[PathBuf]>, dropped: bool },
    Task(Start),
    Capture(Capture),
}

#[derive(Debug, Clone, Copy)]
pub enum Capture {
    Area,
    Window,
    Screen,
    Video,
}

impl Capture {
    pub(crate) fn address(self) -> PCWSTR {
        // The documented image modes are rectangle, freeform and window.
        // FullscreenSnip can only be enabled in the overlay, never preselected.
        match self {
            Self::Area => w!("ms-screenclip://capture/image?rectangle&auto-save&user-agent=TsutaWin"),
            Self::Window => w!("ms-screenclip://capture/image?window&auto-save&user-agent=TsutaWin"),
            Self::Screen => {
                w!("ms-screenclip://capture/image?rectangle&enabledModes=FullscreenSnip&auto-save&user-agent=TsutaWin")
            }
            Self::Video => w!("ms-screenclip://capture/video?enabledModes=RectangleRecord&auto-save&user-agent=TsutaWin"),
        }
    }
}

pub(crate) fn capture_menu() -> Menu {
    let entry = |name, icon, way| Item::new(name, Some(icon), Command::App(Wish::Capture(way)));
    Menu {
        items: vec![
            entry(either("영역 캡처", "Capture an area"), Icon::Capture, Capture::Area),
            entry(either("창 캡처", "Capture a window"), Icon::App, Capture::Window),
            entry(either("캡처 도구에서 전체 화면 선택", "Choose full screen in Snipping Tool"), Icon::Monitor, Capture::Screen),
            entry(either("화면 녹화", "Record the screen"), Icon::Movie, Capture::Video),
            Item::new(words::read_screen(), Some(Icon::ReadText), Command::ReadScreen).apart(),
        ],
    }
}

pub(crate) fn menu(app: &App) -> Menu {
    let mut items = Vec::new();
    if app.windows.len() > 1 {
        for open in &app.windows {
            let name = open.caption(Some(&app.name));
            let mut item = Item::new(name, Some(Icon::App), Command::Bring(open.id)).ticked(open.active);
            item.picture = app.icon.clone();
            items.push(item);
        }
    }
    let new = Item::new(words::new_window(), Some(Icon::Plus), Command::NewWindow(app.key.clone()));
    items.push(if items.is_empty() { new } else { new.apart() });
    let program = app.program.as_deref();
    if let Some(Target::File(path)) = program.and_then(Target::of)
        && path.is_absolute()
        && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        items.push(Item::new(
            either("관리자 권한으로 실행", "Run as administrator"),
            Some(Icon::Terminal),
            Command::App(Wish::Administrator(app.key.clone())),
        ));
    }
    if let Some(path) = program.and_then(|program| program.path.clone()) {
        items.push(Item::new(either("파일 위치 열기", "Open file location"), Some(Icon::Folder), Command::OpenFolderOf(path)));
    }
    items.push(match app.pin {
        Some(_) => Item::new(words::unpin(), Some(Icon::Pin), Command::Unpin(app.key.clone())),
        None => Item::new(words::pin(), Some(Icon::Pin), Command::Pin(app.key.clone())),
    });
    match &app.windows[..] {
        [] => return Menu { items },
        [window] => items.push(Item::new(words::close(), Some(Icon::Close), Command::CloseWindow(window.id)).apart()),
        _ => items.push(Item::new(words::close_all(), Some(Icon::Close), Command::CloseApp(app.key.clone())).apart()),
    }
    if let Some(exe) = program.and_then(|program| program.path.as_ref()).and_then(|path| path.file_name())
        && !["explorer.exe", "ApplicationFrameHost.exe"].iter().any(|host| exe.eq_ignore_ascii_case(host))
    {
        let end = Wish::End { key: app.key.clone(), owners: app.windows.iter().map(|open| (open.id, open.process)).collect() };
        let heading = either("저장하지 않은 내용은 사라져요", "Unsaved changes will be lost");
        let label = either("강제 종료", "End task");
        let confirm = Menu {
            items: vec![
                Item::note(heading),
                Item::new(format!("{} · {label}", app.name), Some(Icon::Warning), Command::App(end)),
            ],
        };
        items.push(Item::new(label, Some(Icon::Warning), Command::Menu(confirm)));
    }
    Menu { items }
}

pub(crate) enum Failure {
    Open,
    End,
}

impl Failure {
    pub(crate) fn words(&self) -> &'static str {
        match self {
            Failure::Open => either("이 앱에서 열 수 없어요", "This app can’t open that"),
            Failure::End => either("앱을 종료하지 못했어요", "Couldn’t end the task"),
        }
    }
}

#[cfg(test)]
mod tests;
