use crate::{
    api::{ClipboardFiles, Item},
    selection,
};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, HANDLE, HGLOBAL},
        System::{
            Com::*,
            DataExchange::{RegisterClipboardFormatW, SetClipboardData},
            Memory::*,
            Ole::*,
        },
        UI::Shell::*,
    },
    core::*,
};

struct Medium(STGMEDIUM);
impl Drop for Medium {
    fn drop(&mut self) {
        unsafe { ReleaseStgMedium(&mut self.0) }
    }
}

fn format(cf: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

pub(crate) fn preferred() -> Result<FORMATETC> {
    let id = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    if id == 0 {
        return Err(Error::from_thread());
    }
    Ok(format(id as u16))
}

pub(crate) fn clipboard_object(items: &[Item], cut: bool) -> Result<IDataObject> {
    let object = selection::object(items)?;
    set_block(&object, preferred()?.cfFormat, &effect(cut))?;
    Ok(object)
}

fn effect(cut: bool) -> [u8; 4] {
    let effect = if cut {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    };
    effect.0.to_ne_bytes()
}

pub(crate) fn file_bytes(paths: &[PathBuf], cut: bool) -> (Vec<u8>, [u8; 4]) {
    (
        selection::drop_files(paths.iter().map(|p| p.as_path())),
        effect(cut),
    )
}

fn block(bytes: &[u8]) -> Result<Medium> {
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let medium = Medium(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: mem },
            ..Default::default()
        });
        let ptr = GlobalLock(mem).cast::<u8>();
        if ptr.is_null() {
            return Err(Error::from_thread());
        }
        ptr.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
        let _ = GlobalUnlock(mem);
        Ok(medium)
    }
}

pub(crate) fn set_block(object: &IDataObject, id: u16, bytes: &[u8]) -> Result<()> {
    let medium = block(bytes)?;
    unsafe {
        object.SetData(&format(id), &medium.0, true)?;
    }
    std::mem::forget(medium); // SetData took ownership.
    Ok(())
}

/// The label beside the mouse that carries this object. Without words it says what the source of the files wants.
pub(crate) fn set_label(
    object: &IDataObject,
    image: DROPIMAGETYPE,
    words: &str,
    name: &str,
) -> Result<()> {
    let id = unsafe { RegisterClipboardFormatW(CFSTR_DROPDESCRIPTION) };
    let units = |text: &str| {
        // The last unit ends the text.
        let mut units = [0; 260];
        for (unit, letter) in units[..259].iter_mut().zip(text.encode_utf16()) {
            *unit = letter;
        }
        units
    };
    let label = DROPDESCRIPTION {
        r#type: image,
        szMessage: units(words),
        szInsert: units(name),
    };
    let bytes =
        unsafe { std::slice::from_raw_parts((&raw const label).cast(), size_of_val(&label)) };
    set_block(object, id as u16, bytes)
}

/// A number that Windows or a target of the files noted on this object.
pub(crate) fn number(object: &IDataObject, name: PCWSTR) -> Option<u32> {
    let id = unsafe { RegisterClipboardFormatW(name) };
    let medium = get(object, format(id as u16))?;
    read_memory(unsafe { medium.0.u.hGlobal }, |bytes| {
        Ok(u32::from_ne_bytes(
            *bytes.first_chunk().ok_or(E_INVALIDARG)?,
        ))
    })
    .ok()
}

pub(crate) struct ClipboardBlock(u16, Medium);
impl ClipboardBlock {
    pub fn new(id: u16, bytes: &[u8]) -> Result<Self> {
        Ok(Self(id, block(bytes)?))
    }

    pub fn copy(data: &IDataObject, id: u16) -> Option<Self> {
        let medium = get(data, format(id))?;
        // A custom release owner may keep using the same memory.
        let mem = if medium.0.pUnkForRelease.is_some() {
            read_memory(unsafe { medium.0.u.hGlobal }, block).ok()?
        } else {
            medium
        };
        Some(Self(id, mem))
    }
    pub fn publish(self) -> Result<()> {
        let Self(id, medium) = self;
        unsafe {
            SetClipboardData(id.into(), Some(HANDLE(medium.0.u.hGlobal.0)))?;
        }
        std::mem::forget(medium);
        Ok(())
    }
}

fn get(data: &IDataObject, fmt: FORMATETC) -> Option<Medium> {
    let medium = Medium(unsafe { data.GetData(&fmt).ok()? });
    (medium.0.tymed == fmt.tymed).then_some(medium)
}

struct Locked(HGLOBAL);
impl Drop for Locked {
    fn drop(&mut self) {
        let _ = unsafe { GlobalUnlock(self.0) };
    }
}

pub(crate) fn read_memory<T>(mem: HGLOBAL, read: impl FnOnce(&[u8]) -> Result<T>) -> Result<T> {
    let size = unsafe { GlobalSize(mem) };
    if size == 0 || size > isize::MAX as usize {
        return Err(E_INVALIDARG.into());
    }
    let ptr = unsafe { GlobalLock(mem) }.cast::<u8>();
    if ptr.is_null() {
        return Err(Error::from_thread());
    }
    let _lock = Locked(mem);
    read(unsafe { std::slice::from_raw_parts(ptr, size) })
}

pub(crate) fn cut(mem: HGLOBAL) -> Result<bool> {
    read_memory(mem, |bytes| {
        let effect = bytes.first_chunk::<4>().ok_or(E_INVALIDARG)?;
        Ok(u32::from_ne_bytes(*effect) & DROPEFFECT_MOVE.0 != 0)
    })
}

pub(crate) fn paths(mem: HGLOBAL) -> Result<Vec<PathBuf>> {
    read_memory(mem, |bytes| {
        if bytes.len() < size_of::<DROPFILES>() {
            return Err(E_INVALIDARG.into());
        }
        let header = unsafe { bytes.as_ptr().cast::<DROPFILES>().read_unaligned() };
        let offset = header.pFiles as usize;
        if offset < size_of::<DROPFILES>() || offset >= bytes.len() {
            return Err(E_INVALIDARG.into());
        }
        let names = &bytes[offset..];
        if !header.fWide.as_bool() {
            if !names.windows(2).any(|s| s == [0, 0]) {
                return Err(E_INVALIDARG.into());
            }
            return ansi_paths(HDROP(mem.0));
        }
        // DragQueryFileW scans the entire prefix for each index.
        let (prefix, units, _) = unsafe { names.align_to::<u16>() };
        if !prefix.is_empty() {
            return Err(E_INVALIDARG.into());
        }
        let mut paths = Vec::new();
        for name in units.split(|&u| u == 0) {
            if name.is_empty() {
                break;
            }
            if name.len() > 32767 {
                return Err(E_INVALIDARG.into());
            }
            paths.push(PathBuf::from(OsString::from_wide(name)));
        }
        if paths.is_empty() || !units.windows(2).any(|s| s == [0, 0]) {
            return Err(E_INVALIDARG.into());
        }
        Ok(paths)
    })
}

fn ansi_paths(list: HDROP) -> Result<Vec<PathBuf>> {
    let count = unsafe { DragQueryFileW(list, u32::MAX, None) };
    if count == 0 {
        return Err(E_INVALIDARG.into());
    }
    let mut paths = Vec::new();
    for i in 0..count {
        let len = unsafe { DragQueryFileW(list, i, None) };
        if len == 0 || len > 32767 {
            return Err(E_INVALIDARG.into());
        }
        let mut text = vec![0; len as usize + 1];
        if unsafe { DragQueryFileW(list, i, Some(&mut text)) } != len {
            return Err(E_INVALIDARG.into());
        }
        paths.push(PathBuf::from(OsString::from_wide(&text[..len as usize])));
    }
    Ok(paths)
}

pub(crate) fn files(data: &IDataObject) -> Option<ClipboardFiles> {
    let medium = get(data, format(CF_HDROP.0))?;
    let paths = paths(unsafe { medium.0.u.hGlobal }).ok()?;
    let cut = preferred()
        .ok()
        .and_then(|fmt| get(data, fmt))
        .and_then(|m| cut(unsafe { m.0.u.hGlobal }).ok())
        .unwrap_or(false);
    Some(ClipboardFiles { paths, cut })
}

#[cfg(test)]
pub(crate) fn check_hdrop(data: &IDataObject, paths: &[PathBuf]) {
    let medium = get(data, format(CF_HDROP.0)).unwrap();
    let list = HDROP(unsafe { medium.0.u.hGlobal.0 });
    assert_eq!(ansi_paths(list).unwrap(), paths);
}

/// The image, the words and the name of the label.
#[cfg(test)]
pub(crate) fn label(data: &IDataObject) -> (DROPIMAGETYPE, String, String) {
    let id = unsafe { RegisterClipboardFormatW(CFSTR_DROPDESCRIPTION) };
    let medium = get(data, format(id as u16)).unwrap();
    let label = read_memory(unsafe { medium.0.u.hGlobal }, |bytes| {
        assert!(bytes.len() >= size_of::<DROPDESCRIPTION>());
        Ok(unsafe { bytes.as_ptr().cast::<DROPDESCRIPTION>().read_unaligned() })
    })
    .unwrap();
    let text = |units: [u16; 260]| {
        String::from_utf16_lossy(units.split(|unit| *unit == 0).next().unwrap())
    };
    (label.r#type, text(label.szMessage), text(label.szInsert))
}
