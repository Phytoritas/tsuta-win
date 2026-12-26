//! Clipboard, drag and drop and the Windows context menu.
//! Except for clipboard reads, call on the window thread after OleInitialize.
use crate::{api::*, clipboard, data, drop_target, menu, selection};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
};
use trellis_words::words;
use windows::Win32::{Foundation::HWND, System::Ole::*};

pub type Result<T> = std::result::Result<T, Failure>;

fn failure(path: Option<&Path>, err: windows::core::Error) -> Failure {
    Failure {
        path: path.unwrap_or_else(|| Path::new("")).to_owned(),
        code: err.code().0 as u32,
        reason: Reason::Other,
        message: (words().shell_failed)(&err.message()),
    }
}

pub fn copy_to_clipboard(items: &[Item], cut: bool) -> Result<()> {
    data::clipboard_object(items, cut)
        .and_then(clipboard::set)
        .map_err(|e| failure(items.first().map(|i| i.path.as_path()), e))
}

/// Leaves the copied files on the clipboard after exit without reading the disk.
/// Call on the copying thread before OleUninitialize.
pub fn keep_clipboard() {
    clipboard::keep();
}

fn read_failure(err: windows::core::Error) -> Failure {
    Failure {
        path: PathBuf::new(),
        code: err.code().0 as u32,
        reason: Reason::Other,
        message: if err.code() == windows::Win32::Foundation::CLIPBRD_E_CANT_OPEN {
            words().clipboard_busy
        } else {
            words().clipboard_read
        }
        .into(),
    }
}

/// Call on a worker thread while the owner can process window messages.
pub fn clipboard_files() -> Result<Option<ClipboardFiles>> {
    clipboard::files().map_err(read_failure)
}

/// Call on a worker thread while the owner can process window messages.
pub fn clipboard_text() -> Result<Option<String>> {
    clipboard::text().map_err(read_failure)
}

pub fn drag(window: isize, items: &[Item]) -> Result<DropEffect> {
    selection::object(items)
        .and_then(|obj| drop_target::start(HWND(window as _), &obj))
        .map_err(|e| failure(items.first().map(|i| i.path.as_path()), e))
}

/// Keep alive until immediately before destroying the window.
pub struct DropRegistration {
    id: u64,
    hwnd: HWND,
    _target: IDropTarget,
}
impl Drop for DropRegistration {
    fn drop(&mut self) {
        let _ = unsafe { RevokeDragDrop(self.hwnd) };
        drop_target::release(self.id);
    }
}

pub fn accept_drops(window: isize, handler: Rc<dyn DropHandler>) -> Result<DropRegistration> {
    let hwnd = HWND(window as _);
    let (id, target) = drop_target::register(hwnd, handler).map_err(|e| failure(None, e))?;
    Ok(DropRegistration {
        id,
        hwnd,
        _target: target,
    })
}

/// Shows the background menu for an empty list, or the selected items' menu.
pub fn show_windows_menu(
    window: isize,
    folder: &Path,
    paths: &[PathBuf],
    x: i32,
    y: i32,
) -> Result<MenuOutcome> {
    menu::show(HWND(window as _), folder, paths, x, y).map_err(|e| failure(Some(folder), e))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuOutcome {
    Closed,
    Invoked,
    Rename,
    Properties,
}
