//! Recognize visible, native common item dialogs by their actual controls.
//! An unknown layout, including an arbitrary Edit in a browser, is a no-op.
use crate::WindowId;
use crate::text::wide;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Files,
    Save,
    Folder,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Dialog {
    pub window: WindowId,
    pub kind: Kind,
    pub original: String,
    pub directory: Option<PathBuf>,
    thread: u32,
    pub process: u32,
    edit: WindowId,
    view: WindowId,
    owner: WindowId,
    address: Option<String>,
}

fn class(window: HWND, expected: &str) -> bool {
    let mut letters = [0u16; 48];
    let length = unsafe { GetClassNameW(window, &mut letters) };
    length > 0
        && letters[..length as usize]
            .iter()
            .copied()
            .eq(expected.encode_utf16())
}

/// A foreground event may precede visibility or enabling the dialog. Keep
/// the cheap identity check on the pump and wait for its controls off-thread.
pub(super) fn announced(id: WindowId) -> bool {
    let w = id.handle();
    unsafe { GetForegroundWindow() == w && class(w, "#32770") && GetAncestor(w, GA_ROOT) == w }
}

pub(super) fn candidate(id: WindowId) -> bool {
    let w = id.handle();
    unsafe {
        announced(id)
            && IsWindowVisible(w).as_bool()
            && !IsIconic(w).as_bool()
            && IsWindowEnabled(w).as_bool()
    }
}

#[derive(Default)]
struct Parts {
    edit: Option<(HWND, Kind)>,
    view: Option<HWND>,
    address: Option<HWND>,
    ambiguous: bool,
}

fn parent(w: HWND) -> HWND {
    unsafe { GetAncestor(w, GA_PARENT) }
}

fn field(w: HWND, id: i32) -> Option<Kind> {
    let outer = parent(w);
    match id {
        1148 if class(outer, "ComboBox") && class(parent(outer), "ComboBoxEx32") => {
            Some(Kind::Files)
        }
        1001 if class(outer, "ComboBox") && class(parent(outer), "FloatNotifySink") => {
            Some(Kind::Save)
        }
        1152 if class(outer, "#32770") => Some(Kind::Folder),
        _ => None,
    }
}

unsafe extern "system" fn inspect(window: HWND, param: LPARAM) -> BOOL {
    // EnumChildWindows calls synchronously. Never send messages from the callback.
    let parts = unsafe { &mut *(param.0 as *mut Parts) };
    if unsafe { IsWindowVisible(window) }.as_bool() {
        let id = unsafe { GetDlgCtrlID(window) };
        if id == 1121 && class(window, "SHELLDLL_DefView") {
            parts.ambiguous |= parts.view.replace(window).is_some();
        } else if id == 1001
            && class(window, "ToolbarWindow32")
            && class(parent(window), "Breadcrumb Parent")
        {
            parts.address = Some(window);
        } else if matches!(id, 1148 | 1001 | 1152)
            && class(window, "Edit")
            && let Some(kind) = field(window, id)
        {
            parts.ambiguous |= parts.edit.replace((window, kind)).is_some();
        }
    }
    BOOL(1)
}

/// Only system messages for ordinary edit controls. Bound the wait even
/// when a browser stops responding in the middle of a file choice.
fn send(window: HWND, message: u32, count: usize, letters: LPARAM) -> Option<usize> {
    let mut result = 0;
    let ok = unsafe {
        SendMessageTimeoutW(
            window,
            message,
            WPARAM(count),
            letters,
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT | SMTO_BLOCK,
            200,
            Some(&mut result),
        )
    };
    (ok.0 != 0).then_some(result)
}

fn read(window: HWND) -> Option<String> {
    let mut letters = vec![0u16; 32768];
    let n = send(
        window,
        WM_GETTEXT,
        letters.len(),
        LPARAM(letters.as_mut_ptr() as isize),
    )?;
    if n >= letters.len() - 1 {
        return None;
    }
    String::from_utf16(&letters[..n]).ok()
}

/// A breadcrumb may be localized, a virtual location, a URL or a share.
/// Only the explicit local drive form is a safe initial folder.
fn directory(address: &str) -> Option<PathBuf> {
    let text = address
        .split_once(": ")
        .map_or(address, |(_, path)| path)
        .trim();
    let [drive, b':', b'\\', ..] = text.as_bytes() else {
        return None;
    };
    (drive.is_ascii_alphabetic() && !text[2..].contains(':')).then(|| PathBuf::from(text))
}

/// The native folder picker treats a typed path as navigation, even when
/// already there. An empty edit confirms the folder currently in the view.
fn native_text<'a>(kind: Kind, current: Option<&Path>, value: &'a str) -> &'a str {
    if kind == Kind::Folder && current == Some(Path::new(value)) {
        ""
    } else {
        value
    }
}

impl Dialog {
    pub fn read(window: WindowId) -> Option<Self> {
        let w = window.handle();
        let mut parts = Parts::default();
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(w, Some(&mut process)) };
        if thread == 0 || !candidate(window) {
            return None;
        }
        unsafe {
            for id in [IDOK, IDCANCEL] {
                let button = GetDlgItem(Some(w), id.0).ok()?;
                if !class(button, "Button") || !IsWindowVisible(button).as_bool() {
                    return None;
                }
            }
            let _ = EnumChildWindows(Some(w), Some(inspect), LPARAM((&raw mut parts) as isize));
        }
        let (edit, kind) = parts.edit?;
        let view = parts.view?;
        let same = |child| unsafe {
            GetAncestor(child, GA_ROOT) == w && GetWindowThreadProcessId(child, None) == thread
        };
        if parts.ambiguous
            || !same(edit)
            || !same(view)
            || !unsafe { IsWindowEnabled(edit) }.as_bool()
        {
            return None;
        }
        let style = unsafe { GetWindowLongW(edit, GWL_STYLE) };
        if style & (ES_READONLY | ES_PASSWORD) != 0 {
            return None;
        }
        let original = read(edit)?;
        let address = parts.address.filter(|a| same(*a)).and_then(read);
        let directory = address.as_deref().and_then(directory);
        let owner = unsafe { GetWindow(w, GW_OWNER) }.unwrap_or_default().into();
        Some(Self {
            window,
            kind,
            original,
            directory,
            thread,
            process,
            edit: edit.into(),
            view: view.into(),
            owner,
            address,
        })
    }

    pub fn current(&self) -> bool {
        Self::read(self.window).as_ref() == Some(self)
    }

    pub fn fill(&self, value: &str) -> Option<()> {
        let value = native_text(self.kind, self.directory.as_deref(), value);
        let letters = wide(value);
        if !self.current() || !candidate(self.window) {
            return None;
        }
        let edit = self.edit.handle();
        if send(edit, WM_SETTEXT, 0, LPARAM(letters.as_ptr() as isize))? == 0 {
            return None;
        }
        (read(edit)?.as_str() == value).then_some(())
    }
}

#[test]
fn only_an_already_open_folder_uses_native_current_folder_confirmation() {
    let here = r"C:\선택한 폴더";
    let current = Some(Path::new(here));
    assert_eq!(native_text(Kind::Folder, current, here), "");
    assert_eq!(native_text(Kind::Folder, None, here), here);
    assert_eq!(
        native_text(Kind::Folder, Some(Path::new(r"C:\")), here),
        here
    );
    for kind in [Kind::Files, Kind::Save] {
        assert_eq!(native_text(kind, current, here), here);
    }
}

#[test]
fn only_local_breadcrumb_paths_are_suggested() {
    for address in [r"주소: C:\가 나", r"Address: C:\가 나", r"C:\가 나"] {
        assert_eq!(directory(address), Some(r"C:\가 나".into()));
    }
    for address in [
        "Downloads",
        "내 PC",
        "https://example.org/",
        r"\\server\folder",
        r"\\?\C:\abc",
        r"C:relative",
    ] {
        assert_eq!(directory(address), None);
    }
}
