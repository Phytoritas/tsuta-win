//! The shell owns all commands, bitmaps and submenu handles until a choice
//! comes back. No such handle crosses the pipe.
use super::{Entry, Icon, Request, find, wire};
#[cfg(test)]
mod tests;
use crate::{
    menu::{Host, Popup},
    shell::{Apartment, Pidl, wide},
};
use std::{collections::HashMap, ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::*,
};

const FIRST: u32 = 1;
const LAST: u32 = 0x7fff;

fn context(request: &Request) -> Result<IContextMenu> {
    if request.paths.is_empty() {
        return unsafe { SHGetDesktopFolder()?.CreateViewObject(HWND(request.window as _)) };
    }
    let first = &request.paths[0];
    if request.paths.len() > 1
        && request
            .paths
            .iter()
            .any(|p| !p.is_absolute() || p.parent() != first.parent())
    {
        return mixed(request);
    }
    let ids = request
        .paths
        .iter()
        .map(|path| Pidl::parse(path))
        .collect::<Result<Vec<_>>>()?;
    let raw = ids
        .iter()
        .map(|pidl| pidl.0.cast_const())
        .collect::<Vec<_>>();
    unsafe { SHCreateShellItemArrayFromIDLists(&raw)?.BindToHandler(None, &BHID_SFUIObject) }
}

// BHID_SFUIObject needs a common parent. For a mixture of personal, public and
// virtual icons use their IDs as children of the desktop, in the order chosen.
fn mixed(request: &Request) -> Result<IContextMenu> {
    let desktop = unsafe { SHGetDesktopFolder()? };
    let flags = SHCONTF_FOLDERS.0
        | SHCONTF_NONFOLDERS.0
        | SHCONTF_INCLUDEHIDDEN.0
        | SHCONTF_INCLUDESUPERHIDDEN.0;
    let mut items = None;
    unsafe {
        desktop
            .EnumObjects(HWND::default(), flags as u32, &mut items)
            .ok()?
    };
    let items = items.ok_or(E_FAIL)?;
    let mut wanted: HashMap<_, _> = request
        .paths
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    let mut ids: Vec<_> = request
        .paths
        .iter()
        .map(|_| Pidl(std::ptr::null_mut()))
        .collect();
    while !wanted.is_empty() {
        let mut id = Pidl(std::ptr::null_mut());
        unsafe { items.Next(std::slice::from_mut(&mut id.0), None).ok()? };
        if id.0.is_null() {
            return Err(E_FAIL.into());
        }
        let Ok(name) = (unsafe {
            SHGetNameFromIDList(id.0, SIGDN_FILESYSPATH)
                .or_else(|_| SHGetNameFromIDList(id.0, SIGDN_DESKTOPABSOLUTEPARSING))
        }) else {
            continue;
        };
        let path = PathBuf::from(OsString::from_wide(unsafe { name.as_wide() }));
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(name.0.cast())) };
        if let Some(i) = wanted.remove(path.as_path()) {
            ids[i] = id;
        }
    }
    if ids.iter().any(|id| id.0.is_null()) {
        return Err(E_INVALIDARG.into());
    }
    let children = ids.iter().map(|id| id.0.cast_const()).collect::<Vec<_>>();
    unsafe { desktop.GetUIObjectOf(HWND(request.window as _), &children, None) }
}

pub(super) fn run(
    request: &Request,
    verb: Option<&str>,
    choose: impl FnOnce(&[Entry]) -> Option<u32>,
) -> Result<()> {
    let _apartment = Apartment::enter()?;
    let result = command(request, verb, choose);
    crate::wait_for_shell();
    result
}

fn command(
    request: &Request,
    verb: Option<&str>,
    choose: impl FnOnce(&[Entry]) -> Option<u32>,
) -> Result<()> {
    if let Some(verb) = verb.filter(|v| {
        matches!(*v, "openas" | "properties") || *v == "paste" && super::can_paste_files()
    }) {
        let direct = Entry {
            id: FIRST,
            text: String::new(),
            verb: verb.to_owned(),
            enabled: true,
            ..Entry::default()
        };
        if choose(&[direct]) != Some(FIRST) {
            return Ok(());
        }
        let _host = Host::install();
        return match (verb, request.paths.as_slice()) {
            ("openas", [path]) if path.is_absolute() => {
                let name = wide(path);
                let open = OPENASINFO {
                    pcszFile: PCWSTR(name.as_ptr()),
                    oaifInFlags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC,
                    ..Default::default()
                };
                unsafe { SHOpenWithDialog(Some(HWND(request.window as _)), &open) }
            }
            ("properties", [_, ..]) => super::windows_properties(&request.paths),
            ("paste", _) => {
                let (files, sequence) =
                    crate::clipboard::files_with_sequence()?.ok_or(E_INVALIDARG)?;
                if paste(request, files, FOFX_ADDUNDORECORD)? {
                    crate::clipboard::finish_cut(sequence);
                }
                Ok(())
            }
            _ => Err(E_INVALIDARG.into()),
        };
    }
    present(&context(request)?, request, verb, choose)
}

// Returns true only after a completed move. The caller can then release the cut files.
fn paste(
    request: &Request,
    mut files: crate::api::ClipboardFiles,
    mut flags: FILEOPERATION_FLAGS,
) -> Result<bool> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    let destination = match request.paths.as_slice() {
        [] => &request.folder,
        [folder] => folder,
        _ => return Err(E_INVALIDARG.into()),
    };
    if !destination.is_absolute()
        || files
            .paths
            .iter()
            .any(|path| !path.is_absolute() || path == destination)
    {
        return Err(E_INVALIDARG.into());
    }
    let here = |path: &PathBuf| path.parent() == Some(destination);
    if files.cut {
        files.paths.retain(|p| !here(p));
        if files.paths.is_empty() {
            return Ok(false);
        }
    } else if files.paths.iter().any(here) {
        flags |= FOF_RENAMEONCOLLISION;
    }
    let items = crate::shell::item_array(&files.paths)?;
    unsafe {
        let folder: IShellItem =
            SHCreateItemFromParsingName(PCWSTR(wide(destination).as_ptr()), None)?;
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        op.SetOperationFlags(flags | FOF_NO_CONNECTED_ELEMENTS | FOF_NORECURSEREPARSE)?;
        if request.window != 0 {
            op.SetOwnerWindow(HWND(request.window as _))?;
        }
        if files.cut {
            op.MoveItems(&items, &folder)?;
        } else {
            op.CopyItems(&items, &folder)?;
        }
        op.PerformOperations()?;
        Ok(files.cut && !op.GetAnyOperationsAborted()?.as_bool())
    }
}

fn present(
    menu: &IContextMenu,
    request: &Request,
    wanted: Option<&str>,
    choose: impl FnOnce(&[Entry]) -> Option<u32>,
) -> Result<()> {
    let popup = Popup(unsafe { CreatePopupMenu()? });
    let mut flags = CMF_DISABLEDVERBS;
    if wanted.is_none() || wanted == Some("newlink") {
        flags |= CMF_SYNCCASCADEMENU;
    }
    if !request.paths.is_empty() {
        flags |= CMF_CANRENAME | CMF_ITEMMENU;
    }
    unsafe { menu.QueryContextMenu(popup.0, 0, FIRST, LAST, flags).ok()? };
    let mut left = wire::ITEMS;
    let items = list(menu, popup.0, wire::LEVELS, &mut left, wanted);
    let Some(id) = choose(&items) else {
        return Ok(());
    };
    let entry = find(&items, |item| item.id == id).ok_or(E_INVALIDARG)?;
    let offset = (entry.id - FIRST) as usize;
    let folder = wide(&request.folder);
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        hwnd: HWND(request.window as _),
        lpVerb: PCSTR(offset as *const u8),
        lpVerbW: PCWSTR(offset as *const u16),
        lpDirectoryW: PCWSTR(folder.as_ptr()),
        fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: POINT {
            x: request.x,
            y: request.y,
        },
        ..Default::default()
    };
    let _host = Host::install();
    unsafe { menu.InvokeCommand(std::ptr::from_ref(&info).cast())? }
    // The OLE clipboard can still be asking this apartment for the file list.
    if matches!(entry.standard(), Some("cut" | "copy")) && owns_clipboard() {
        let _ = unsafe { windows::Win32::System::Ole::OleFlushClipboard() };
    }
    Ok(())
}

fn owns_clipboard() -> bool {
    let Ok(owner) = (unsafe { windows::Win32::System::DataExchange::GetClipboardOwner() }) else {
        return false;
    };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(owner, Some(&mut pid)) };
    pid == std::process::id()
}

fn list(
    menu: &IContextMenu,
    popup: HMENU,
    levels: usize,
    left: &mut usize,
    wanted: Option<&str>,
) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut separator = false;
    let count = unsafe { GetMenuItemCount(Some(popup)) }.max(0) as u32;
    for pos in 0..count {
        if *left == 0 {
            break;
        }
        *left -= 1;
        let mut text = [0u16; 1024];
        let mut row = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_ID | MIIM_FTYPE | MIIM_STATE | MIIM_STRING | MIIM_BITMAP | MIIM_SUBMENU,
            dwTypeData: PWSTR(text.as_mut_ptr()),
            cch: text.len() as u32,
            ..Default::default()
        };
        if unsafe { GetMenuItemInfoW(popup, pos, true, &mut row) }.is_err() {
            continue;
        }
        if row.fType.contains(MFT_SEPARATOR) {
            separator = !entries.is_empty();
            continue;
        }
        let text = caption(&string(&text));
        if text.is_empty() {
            continue;
        }
        let mut id = row.wID;
        let verb = if (FIRST..=LAST).contains(&id) {
            verb(menu, (id - FIRST) as usize)
        } else {
            id = 0;
            String::new()
        };
        let icon = if wanted.is_none() {
            bitmap(row.hbmpItem)
        } else {
            None
        };
        let mut children = Vec::new();
        if !row.hSubMenu.is_invalid() {
            id = 0;
            if levels > 1 && (wanted.is_none() || wanted == Some("newlink") && verb == "new") {
                populate(menu, row.hSubMenu, pos);
                children = list(menu, row.hSubMenu, levels - 1, left, wanted);
            }
        }
        let entry = Entry {
            id,
            text,
            verb,
            icon,
            enabled: (id != 0 || !children.is_empty()) && (row.fState & MFS_DISABLED).0 == 0,
            checked: row.fState.contains(MFS_CHECKED),
            line_before: std::mem::take(&mut separator),
            children,
        };
        if wanted.is_some() && entry.standard() == wanted {
            entries.push(entry);
            break;
        }
        if wanted.is_none() || !entry.children.is_empty() {
            entries.push(entry);
        }
    }
    entries
}

fn populate(menu: &IContextMenu, sub: HMENU, pos: u32) {
    let handle = WPARAM(sub.0 as usize);
    let index = LPARAM(pos as isize);
    unsafe {
        let mut result = LRESULT(0);
        if let Ok(menu) = menu.cast::<IContextMenu3>()
            && menu
                .HandleMenuMsg2(WM_INITMENUPOPUP, handle, index, Some(&mut result))
                .is_ok()
        {
            return;
        }
        if let Ok(menu) = menu.cast::<IContextMenu2>() {
            let _ = menu.HandleMenuMsg(WM_INITMENUPOPUP, handle, index);
        }
    }
}

fn verb(menu: &IContextMenu, offset: usize) -> String {
    let mut verb = [0u16; 256];
    if unsafe {
        menu.GetCommandString(
            offset,
            GCS_VERBW,
            None,
            PSTR(verb.as_mut_ptr().cast()),
            verb.len() as u32,
        )
    }
    .is_ok()
    {
        let value = string(&verb);
        if !value.is_empty() {
            return value.to_ascii_lowercase();
        }
    }
    let mut ansi = [0u8; 256];
    if unsafe {
        menu.GetCommandString(
            offset,
            GCS_VERBA,
            None,
            PSTR(ansi.as_mut_ptr()),
            ansi.len() as u32,
        )
    }
    .is_ok()
    {
        let end = ansi.iter().position(|b| *b == 0).unwrap_or(ansi.len());
        if ansi[..end].is_ascii() {
            return String::from_utf8_lossy(&ansi[..end]).to_ascii_lowercase();
        }
    }
    String::new()
}

fn string(value: &[u16]) -> String {
    let end = value.iter().position(|&c| c == 0).unwrap_or(value.len());
    String::from_utf16_lossy(&value[..end])
}

fn caption(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text
        .split('\t')
        .next()
        .unwrap_or_default()
        .chars()
        .peekable();
    while let Some(c) = chars.next() {
        if c == '(' {
            let mut rest = chars.clone();
            if rest.next() == Some('&')
                && rest.next().is_some_and(|c| c.is_ascii_alphanumeric())
                && rest.next() == Some(')')
            {
                chars = rest;
                continue;
            }
        }
        if c != '&' || chars.next_if_eq(&'&').is_some() {
            out.push(c);
        }
    }
    out.trim().to_owned()
}

fn bitmap(handle: HBITMAP) -> Option<Icon> {
    // The menu also stores pseudo-handles such as HBMMENU_CALLBACK.
    if handle == HBMMENU_CALLBACK || handle.0.addr() <= 11 {
        return None;
    }
    let mut bitmap = BITMAP::default();
    let size = size_of::<BITMAP>() as i32;
    if unsafe { GetObjectW(handle.into(), size, Some((&raw mut bitmap).cast())) } != size {
        return None;
    }
    let width = bitmap.bmWidth as u32;
    let height = bitmap.bmHeight as u32;
    if !(1..=wire::EDGE).contains(&width) || !(1..=wire::EDGE).contains(&height) {
        return None;
    }
    let mut pixels = vec![0u8; 4 * (width * height) as usize];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biPlanes: 1,
            biBitCount: 32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return None;
    }
    let lines = unsafe {
        GetDIBits(
            dc,
            handle,
            0,
            height,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    let _ = unsafe { DeleteDC(dc) };
    if lines != height as i32 {
        return None;
    }
    let (colours, _) = pixels.as_chunks_mut::<4>();
    if colours.iter().all(|px| px[3] == 0) {
        for px in colours {
            px[3] = 255;
        }
    } else if colours.iter().any(|px| px[..3].iter().any(|&v| v > px[3])) {
        for px in colours {
            let alpha = px[3] as u16;
            for v in &mut px[..3] {
                *v = ((*v as u16 * alpha + 127) / 255) as u8;
            }
        }
    }
    Some(Icon {
        width,
        height,
        pixels,
    })
}
