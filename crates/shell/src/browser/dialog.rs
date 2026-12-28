//! Recognize visible, native common item dialogs by their actual controls.
//! An unknown layout, including an arbitrary Edit in an app, is a no-op.
use super::Decision;
use crate::WindowId;
use crate::text::wide;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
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
    pub file_type: Option<String>,
    thread: u32,
    pub process: u32,
    edit: WindowId,
    view: WindowId,
    ok: WindowId,
    cancel: WindowId,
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
    unsafe { class(w, "#32770") && GetAncestor(w, GA_ROOT) == w }
}

/// Creation can be announced before the owner is attached. Start the
/// observer then, but require the actual foreground owner before covering.
pub(super) fn starting_in_front(id: WindowId) -> bool {
    let front = unsafe { GetForegroundWindow() };
    !front.is_invalid()
        && (crate::windows::process_of(front) == crate::windows::process_of(id.handle())
            || unsafe { GetWindow(id.handle(), GW_OWNER) }.ok() == Some(front))
}

/// Only the direct owner of a still-hidden dialog may stand in for it.
/// Reading a selection and showing Trellis still require the dialog itself.
pub(super) fn front_owner(id: WindowId) -> Option<HWND> {
    let w = id.handle();
    unsafe {
        let front = GetForegroundWindow();
        (!front.is_invalid()
            && !IsWindowVisible(w).as_bool()
            && GetWindow(w, GW_OWNER).ok() == Some(front))
        .then_some(front)
    }
}

pub(super) fn candidate(id: WindowId) -> bool {
    let w = id.handle();
    unsafe {
        announced(id)
            && GetForegroundWindow() == w
            && IsWindowVisible(w).as_bool()
            && !IsIconic(w).as_bool()
            && IsWindowEnabled(w).as_bool()
    }
}

#[derive(Default)]
struct Parts {
    preparing: bool,
    edit: Option<(HWND, Kind)>,
    view: Option<HWND>,
    address: Option<HWND>,
    ambiguous: bool,
    filter: Option<HWND>,
    old_files: Option<HWND>,
    old_directories: bool,
    old_drive: bool,
}

fn parent(w: HWND) -> HWND {
    unsafe { GetAncestor(w, GA_PARENT) }
}

fn field(w: HWND, id: i32) -> Option<Kind> {
    let outer = parent(w);
    match id {
        1148 | 1001
            if class(outer, "ComboBox")
                && class(parent(outer), "ComboBoxEx32")
                && (id == 1148 || unsafe { GetDlgCtrlID(parent(outer)) } == 1148) =>
        {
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
    // IsWindowVisible includes the top-level window. The controls of a
    // common dialog may already be in place well before its first Show.
    let visible = if parts.preparing {
        unsafe { GetWindowLongW(window, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 }
    } else {
        unsafe { IsWindowVisible(window) }.as_bool()
    };
    // Edge may construct its view or breadcrumb before setting WS_VISIBLE.
    // Only the structural hint can use these. The edit must already be
    // visible by style, and final inspection still requires a visible view.
    if visible || parts.preparing {
        let id = unsafe { GetDlgCtrlID(window) };
        if id == 1121 && class(window, "SHELLDLL_DefView") {
            parts.ambiguous |= parts.view.replace(window).is_some();
        } else if visible && id == 1136 && class(window, "ComboBox") {
            // cmb1 is the file type. A custom options combo is not the filter.
            parts.ambiguous |= parts.filter.replace(window).is_some();
        } else if visible && id == 1120 && class(window, "ListBox") {
            parts.old_files = Some(window);
        } else if visible && id == 1121 && class(window, "ListBox") {
            parts.old_directories = true;
        } else if visible && id == 1137 && class(window, "ComboBox") {
            parts.old_drive = true;
        } else if id == 1001
            && class(window, "ToolbarWindow32")
            && class(parent(window), "Breadcrumb Parent")
        {
            parts.address = Some(window);
        } else if visible
            && matches!(id, 1148 | 1001 | 1152)
            && class(window, "Edit")
            && let Some(kind) = field(window, id)
        {
            parts.ambiguous |= parts.edit.replace((window, kind)).is_some();
        }
    }
    BOOL(1)
}

/// Only system messages for verified controls. Bound the wait even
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
    read_text(|letters| {
        send(
            window,
            WM_GETTEXT,
            letters.len(),
            LPARAM(letters.as_mut_ptr() as isize),
        )
    })
}

// WM_GETTEXT is marshalled across processes. Don't ask Windows for 64 KiB
// per control on every check. A full buffer may be truncated; retry once
// with the original limit rather than ever acting on a prefix.
fn read_text(mut get: impl FnMut(&mut [u16]) -> Option<usize>) -> Option<String> {
    let mut short = [0u16; 256];
    let n = get(&mut short)?;
    if n < short.len() - 1 {
        return String::from_utf16(&short[..n]).ok();
    }
    let mut full = vec![0u16; 32_768];
    let n = get(&mut full)?;
    (n < full.len() - 1).then(|| String::from_utf16(&full[..n]).ok())?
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
    if kind == Kind::Folder && same_folder(current, Path::new(value)) {
        ""
    } else {
        value
    }
}

fn same_folder(current: Option<&Path>, target: &Path) -> bool {
    let Some(current) = current else { return false };
    if current == target {
        return true;
    }
    // Drive-letter and shell capitalization can differ. Never equate
    // different directories on a case-sensitive volume on spelling alone.
    current.as_os_str().eq_ignore_ascii_case(target.as_os_str())
        && current
            .canonicalize()
            .is_ok_and(|actual| target.canonicalize().is_ok_and(|p| actual == p))
}

struct Controls {
    thread: u32,
    process: u32,
    edit: HWND,
    kind: Kind,
    view: Option<HWND>,
    address: Option<HWND>,
    filter: Option<HWND>,
    ok: WindowId,
    cancel: WindowId,
}

impl Controls {
    fn inspect(window: WindowId, preparing: bool) -> Option<Self> {
        let w = window.handle();
        let mut parts = Parts {
            preparing,
            ..Default::default()
        };
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(w, Some(&mut process)) };
        if thread == 0 || !announced(window) {
            return None;
        }
        let button = |id| unsafe {
            let button = GetDlgItem(Some(w), id).ok()?;
            (class(button, "Button")
                && (preparing || IsWindowVisible(button).as_bool())
                && GetWindowThreadProcessId(button, None) == thread
                && parent(button) == w)
                .then_some(WindowId::from(button))
        };
        let ok = button(IDOK.0)?;
        let cancel = button(IDCANCEL.0)?;
        unsafe {
            let _ = EnumChildWindows(Some(w), Some(inspect), LPARAM((&raw mut parts) as isize));
        }
        let (edit, kind) = parts.edit?;
        let same = |child| unsafe {
            GetAncestor(child, GA_ROOT) == w && GetWindowThreadProcessId(child, None) == thread
        };
        let filter = parts.filter.filter(|v| same(*v));
        // A classic non-Explorer OPENFILENAME template has no shell view.
        // Require the complete list, directory, drive, file type and edt1
        // signature. A lone edit or a message box is never a file picker.
        let legacy = kind == Kind::Folder
            && parts.old_directories
            && parts.old_drive
            && filter.is_some()
            && parts.old_files.is_some_and(|v| parent(v) == w);
        let view = parts
            .view
            .or(if legacy { parts.old_files } else { None })
            .filter(|v| same(*v));
        let address = parts.address.filter(|a| same(*a));
        if parts.ambiguous
            || !same(edit)
            || (view.is_none() && (!preparing || address.is_none()))
            || !unsafe { IsWindowEnabled(edit) }.as_bool()
        {
            return None;
        }
        let style = unsafe { GetWindowLongW(edit, GWL_STYLE) };
        if style & (ES_READONLY | ES_PASSWORD) != 0 {
            return None;
        }
        Some(Self {
            thread,
            process,
            edit,
            kind,
            view,
            address,
            filter,
            ok,
            cancel,
        })
    }
}

// Open and Save can share a file-name edit in legacy Win32 and Office
// templates. Only use an exact localised action after validating the entire
// file dialog. Never infer Save from a suggested name or a window title.
fn purpose(layout: Kind, has_filter: bool, action: &str) -> Kind {
    if layout == Kind::Folder && !has_filter {
        return Kind::Folder;
    }
    let plain = action.trim().replace('&', "");
    let verb = plain
        .split_once('(')
        .map_or(plain.as_str(), |(v, _)| v)
        .trim();
    match verb.to_ascii_lowercase().as_str() {
        "save"
        | "save as"
        | "저장"
        | "다른 이름으로 저장"
        | "保存"
        | "另存为"
        | "名前を付けて保存"
        | "speichern"
        | "enregistrer"
        | "guardar"
        | "salva"
        | "salvar" => Kind::Save,
        "open" | "열기" | "불러오기" | "開く" | "打开" | "öffnen" | "ouvrir" | "abrir" | "apri" => {
            Kind::Files
        }
        _ if layout == Kind::Folder => Kind::Files,
        _ => layout,
    }
}

fn useful_type(text: &str) -> bool {
    !text.trim().is_empty()
        && text.encode_utf16().count() <= 256
        && !text.chars().any(char::is_control)
}

#[test]
fn file_kind_needs_structure_and_does_not_confuse_a_folder_with_open() {
    assert_eq!(purpose(Kind::Folder, false, "열기(&O)"), Kind::Folder);
    assert_eq!(purpose(Kind::Folder, true, "저장(&S)"), Kind::Save);
    assert_eq!(purpose(Kind::Files, true, "&Save"), Kind::Save);
    assert_eq!(purpose(Kind::Save, true, "불러오기(&O)"), Kind::Files);
    assert_eq!(purpose(Kind::Save, true, "Save a copy"), Kind::Save);
    assert_eq!(purpose(Kind::Files, true, "Download and save"), Kind::Files);
    assert!(useful_type("한글 문서 (*.hwpx)"));
    assert!(!useful_type("Fake\nlabel"));
    assert!(!useful_type(&"a".repeat(257)));
}

impl Dialog {
    /// Only the verified application's file controls qualify for an early
    /// cover. Never read text, choose a mode or submit from this hint.
    pub fn preparing(window: WindowId, pid: u32, broker: Option<&super::DialogOwner>) -> bool {
        let w = window.handle();
        if unsafe { IsIconic(w).as_bool() || !IsWindowEnabled(w).as_bool() } {
            return false;
        }
        if unsafe { GetForegroundWindow() } != w
            && !front_owner(window).is_some_and(|owner| {
                crate::windows::process_of(owner) == pid || broker.is_some_and(|b| b.matches(owner))
            })
        {
            return false;
        }
        // A hidden sibling can make the early layout ambiguous. Once visible,
        // try the normal controls too, still before reading either text field.
        let matches =
            |preparing| Controls::inspect(window, preparing).is_some_and(|c| c.process == pid);
        matches(true) || (candidate(window) && matches(false))
    }

    pub fn read(window: WindowId) -> Option<Self> {
        if !candidate(window) {
            return None;
        }
        let w = window.handle();
        let Controls {
            thread,
            process,
            edit,
            kind,
            view,
            address,
            filter,
            ok,
            cancel,
        } = Controls::inspect(window, false)?;
        let view = view?;
        let original = read(edit)?;
        let kind = purpose(
            kind,
            filter.is_some(),
            read(ok.handle()).as_deref().unwrap_or_default(),
        );
        let file_type = filter.and_then(read).filter(|value| useful_type(value));
        let address = address.and_then(read);
        let directory = address.as_deref().and_then(directory);
        let owner = unsafe { GetWindow(w, GW_OWNER) }.unwrap_or_default().into();
        Some(Self {
            window,
            kind,
            original,
            directory,
            file_type,
            thread,
            process,
            edit: edit.into(),
            view: view.into(),
            ok,
            cancel,
            owner,
            address,
        })
    }

    pub fn current(&self) -> bool {
        Self::read(self.window).as_ref() == Some(self)
    }

    // For launch only. Re-enumerate the full set of controls at the
    // decision boundary, not between consecutive steps of the same launch.
    pub fn present(&self) -> bool {
        let w = self.window.handle();
        let mut pid = 0;
        candidate(self.window)
            && unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) } == self.thread
            && pid == self.process
            && unsafe { GetAncestor(self.edit.handle(), GA_ROOT) } == w
            && unsafe { GetAncestor(self.view.handle(), GA_ROOT) } == w
    }

    fn fill(&mut self, value: &str) -> Option<()> {
        let value = native_text(self.kind, self.directory.as_deref(), value);
        let letters = wide(value);
        if !self.current() || !candidate(self.window) {
            return None;
        }
        let edit = self.edit.handle();
        if send(edit, WM_SETTEXT, 0, LPARAM(letters.as_ptr() as isize))? == 0 {
            return None;
        }
        if read(edit)? != value {
            return None;
        }
        self.original = value.into();
        Some(())
    }

    /// Re-read the entire dialog after WM_SETTEXT. A rejected edit, changed
    /// folder, lost foreground or new modal must never receive confirmation.
    fn press(&self, cancel: bool, valid: &impl Fn() -> bool) -> Option<()> {
        let (id, button) = if cancel {
            (IDCANCEL, self.cancel)
        } else {
            (IDOK, self.ok)
        };
        if !self.current()
            || !valid()
            || !candidate(self.window)
            || unsafe { GetLastActivePopup(self.window.handle()) } != self.window.handle()
            || !unsafe { IsWindowEnabled(button.handle()) }.as_bool()
        {
            return None;
        }
        // Address only the original common dialog, never synthesize input.
        // A timeout or the dialog closing during the call is not a reason
        // to send another command (in particular to an overwrite prompt).
        let _ = send(
            self.window.handle(),
            WM_COMMAND,
            id.0 as usize,
            LPARAM(button.0),
        );
        Some(())
    }

    pub fn finish(mut self, decision: Decision, valid: impl Fn() -> bool) -> Option<()> {
        if !valid() {
            return None;
        }
        let mut target = None;
        if let Decision::Confirm(value) = &decision {
            self.fill(value)?;
            if self.kind == Kind::Folder && !self.original.is_empty() {
                target = Some(Path::new(value));
            }
        }
        self.press(decision == Decision::Cancel, &valid)?;
        let mut end = Instant::now() + Duration::from_millis(900);
        let w = self.window.handle();
        while Instant::now() < end && unsafe { IsWindowVisible(w) }.as_bool() {
            let popup = unsafe { GetLastActivePopup(w) };
            if popup != w && unsafe { IsWindowVisible(popup) }.as_bool() {
                // A modal belongs to Windows. Never touch it or take focus.
                break;
            }
            // DIALOGEND, loss of focus and disabling the dialog all may
            // precede its last frame. Retain the cover, not permission to
            // perform a second action, until Windows actually hides it.
            if target.is_some() && (!valid() || !candidate(self.window)) {
                target = None;
            }
            // FOS_PICKFOLDERS treats a different typed path as navigation.
            // Confirm current-folder only after the breadcrumb has actually
            // become that exact destination, in the same folder picker.
            if let Some(path) = target
                && let Some(mut next) = Self::read(self.window)
                && same_folder(next.directory.as_deref(), path)
                && next.kind == Kind::Folder
                && next.thread == self.thread
                && next.process == self.process
                && next.owner == self.owner
                && next.edit == self.edit
                && next.ok == self.ok
                && next.cancel == self.cancel
            {
                next.fill(path.to_str()?)?;
                next.press(false, &valid)?;
                target = None;
                end = Instant::now() + Duration::from_millis(900);
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        Some(())
    }
}

#[test]
fn short_dialog_text_stays_small_and_a_full_buffer_never_becomes_a_path() {
    for n in [0, 1, 254, 255, 256, 32766, 32767, 32768] {
        let mut calls = Vec::new();
        let result = read_text(|buffer| {
            calls.push(buffer.len());
            let copied = n.min(buffer.len() - 1);
            buffer[..copied].fill(b'x' as u16);
            Some(copied)
        });
        assert_eq!(result, (n < 32767).then(|| "x".repeat(n)));
        assert_eq!(calls, if n < 255 { vec![256] } else { vec![256, 32768] });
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
