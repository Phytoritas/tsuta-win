//! Names and icons of programs, asked from the Explorer library. This can touch the disk, so it runs on a worker.

use super::Program;
use crate::Picture;
use crate::text::{taken, wide};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Storage::EnhancedStorage::PKEY_FileDescription;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub name: String,
    pub icon: Option<Picture>,
}

pub(super) fn look(program: &Program, window: Option<HWND>, side: u32) -> Look {
    let app = program
        .app_id
        .as_ref()
        .and_then(|id| item(format!("shell:AppsFolder\\{id}")).ok());
    let file = program.path.as_ref().and_then(|path| item(path).ok());
    let shown = |item: &IShellItem2| {
        unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }
            .ok()
            .and_then(taken)
    };
    let name = app
        .as_ref()
        .and_then(shown)
        .or_else(|| file.as_ref().and_then(description));
    let name = name
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());
    let icon = program
        .tool()
        .and_then(|tool| tool_icon(program.path.as_deref()?, tool, side))
        .or_else(|| {
            [&app, &file]
                .into_iter()
                .flatten()
                // Now and then the library refuses while the PC is very busy, and answers right afterwards.
                .find_map(|item| icon(item, side).or_else(|_| icon(item, side)).ok())
        });
    Look {
        name: name.unwrap_or_else(|| program.short_name()),
        icon: icon.or_else(|| window.and_then(window_icon)),
    }
}

fn tool_icon(path: &std::path::Path, tool: tsuta_takeover::Tool, side: u32) -> Option<Picture> {
    let mut image = HICON::default();
    let path = wide(path);
    unsafe {
        SHDefExtractIconW(
            PCWSTR(path.as_ptr()),
            -i32::from(tool.icon_id()),
            0,
            Some(&mut image),
            None,
            side,
        )
        .ok()
        .ok()?;
        if image.is_invalid() {
            return None;
        }
        let picture = Picture::from_icon(image).ok();
        let _ = DestroyIcon(image);
        picture
    }
}

/// Query an extension on a worker. Keep icons supplied by another program, never opening a real file.
pub fn file_icon(extension: &str) -> Option<Picture> {
    if extension.is_empty() || extension.contains(['\\', '/', ':', '\0']) {
        return None;
    }
    let name = HSTRING::from(format!(".{extension}"));
    let query = |which| {
        let mut letters = [0u16; 2048];
        let mut count = letters.len() as u32;
        unsafe {
            AssocQueryStringW(
                ASSOCF_NOTRUNCATE,
                which,
                &name,
                PCWSTR::null(),
                Some(PWSTR(letters.as_mut_ptr())),
                &mut count,
            )
        }
        .ok()
        .ok()?;
        Some(crate::text::until_end(&letters).to_ascii_lowercase())
    };
    let id = query(ASSOCSTR_PROGID).unwrap_or_default();
    let icon = query(ASSOCSTR_DEFAULTICON).unwrap_or_default();
    if our_page(&id, &icon) {
        return None;
    }
    let mut details = SHFILEINFOW::default();
    let name = HSTRING::from(format!("file.{extension}"));
    unsafe {
        let flags = SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | SHGFI_LARGEICON;
        let present = SHGetFileInfoW(
            &name,
            windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
            Some(&mut details),
            size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if present == 0 || details.hIcon.is_invalid() {
            return None;
        }
        let picture = Picture::from_icon(details.hIcon).ok();
        let _ = DestroyIcon(details.hIcon);
        picture
    }
}

fn our_page(id: &str, icon: &str) -> bool {
    if id == "tsuta.win.notepad" || icon.starts_with("@{microsoft.windowsnotepad_") {
        return true;
    }
    if !matches!(
        id,
        "" | "unknown"
            | "compressedfolder"
            | "txtfile"
            | "txtfilelegacy"
            | "applications\\notepad.exe"
    ) && !id.starts_with("windows.compressedfolder.")
    {
        return false;
    }
    if icon.is_empty() {
        return true;
    }
    let path = icon
        .rsplit_once(',')
        .map_or(icon, |(file, _)| file)
        .trim_matches('"');
    let system = std::env::var("SystemRoot")
        .unwrap_or_default()
        .to_ascii_lowercase();
    ["%systemroot%", "%windir%", &system].iter().any(|root| {
        matches!(
            path.strip_prefix(root)
                .and_then(|file| file.strip_prefix(r"\system32\")),
            Some("shell32.dll" | "imageres.dll" | "zipfldr.dll" | "notepad.exe")
        )
    })
}

#[test]
fn other_editors_keep_their_own_pictures() {
    assert!(our_page("tsuta.win.notepad", ""));
    assert!(our_page("appx1", "@{microsoft.windowsnotepad_11.0}"));
    assert!(our_page("compressedfolder", ""));
    assert!(our_page(
        "txtfile",
        r"%systemroot%\system32\imageres.dll,-102"
    ));
    assert!(!our_page("txtfile", r"c:\apps\mine.ico,0"));
    assert!(!our_page("compressedfolder", r"c:\apps\archive.exe,-1"));
    assert!(!our_page("antigravityide.md", "editor.ico"));
    assert!(!our_page("thirdparty.zip", "archive.ico"));
}

fn item(name: impl AsRef<std::ffi::OsStr>) -> Result<IShellItem2> {
    unsafe { SHCreateItemFromParsingName(PCWSTR(wide(name).as_ptr()), None) }
}

fn description(item: &IShellItem2) -> Option<String> {
    unsafe { item.GetString(&PKEY_FileDescription) }
        .ok()
        .and_then(taken)
}

/// What a program calls itself. Call it on a worker with COM.
pub(crate) fn described(path: &std::path::Path) -> Option<String> {
    let name = description(&item(path).ok()?)?.trim().to_owned();
    (!name.is_empty()).then_some(name)
}

fn icon(item: &IShellItem2, side: u32) -> Result<Picture> {
    Picture::icon_of(&item.cast()?, side)
}

/// The icon of a file, a program or anything else Explorer has a name for. Call it on a worker with COM.
pub fn icon_of(name: impl AsRef<std::ffi::OsStr>, side: u32) -> Result<Picture> {
    use tsuta_takeover::Tool;
    let name = name.as_ref();
    let own = name
        .to_str()
        .and_then(|name| name.strip_prefix(r"shell:AppsFolder\"))
        .and_then(Tool::from_app_id);
    let replaced = || Tool::for_program(name).filter(|tool| tsuta_takeover::tool_enabled(*tool));
    if let Some(tool) = own.or_else(replaced)
        && let Ok(exe) = std::env::current_exe()
        && let Some(picture) = tool_icon(&exe.with_file_name("tsuta-tools.exe"), tool, side)
    {
        return Ok(picture);
    }
    icon(&item(name)?, side)
}

/// The program gets a tenth of a second to answer. The icon stays its own, so it is not destroyed here.
fn window_icon(window: HWND) -> Option<Picture> {
    let mut answer = 0usize;
    let how = SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT;
    let icon = unsafe {
        let which = WPARAM(ICON_BIG as usize);
        SendMessageTimeoutW(
            window,
            WM_GETICON,
            which,
            LPARAM(0),
            how,
            100,
            Some(&mut answer),
        );
        if answer == 0 {
            GetClassLongPtrW(window, GCLP_HICON)
        } else {
            answer
        }
    };
    (icon != 0)
        .then(|| Picture::from_icon(HICON(icon as *mut _)).ok())
        .flatten()
}
