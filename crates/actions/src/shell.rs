//! Small RAII wrappers for the Windows shell.
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::*,
        System::{Com::*, Ole::*},
        UI::{
            Shell::{Common::ITEMIDLIST, *},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::*,
};

pub(crate) fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub(crate) struct Apartment;
impl Apartment {
    pub fn enter() -> Result<Self> {
        unsafe { OleInitialize(None)? };
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { OleUninitialize() }
    }
}

pub(crate) struct Pidl(pub *mut ITEMIDLIST);
impl Pidl {
    pub fn parse(path: &Path) -> Result<Self> {
        let text = wide(path);
        if text[..text.len() - 1].contains(&0) {
            return Err(E_INVALIDARG.into());
        }
        let mut id = Self(std::ptr::null_mut());
        unsafe { SHParseDisplayName(PCWSTR(text.as_ptr()), None, &mut id.0, 0, None)? };
        Ok(id)
    }
}
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}

pub(crate) fn data_object(paths: &[PathBuf]) -> Result<IDataObject> {
    unsafe { item_array(paths)?.BindToHandler(None, &BHID_DataObject) }
}

pub(crate) fn item_array(paths: &[PathBuf]) -> Result<IShellItemArray> {
    if paths.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    let ids = paths
        .iter()
        .map(|p| Pidl::parse(p))
        .collect::<Result<Vec<_>>>()?;
    let raw = ids.iter().map(|i| i.0.cast_const()).collect::<Vec<_>>();
    unsafe { SHCreateShellItemArrayFromIDLists(&raw) }
}

pub(crate) fn open(paths: &[PathBuf], properties: bool) -> Result<()> {
    let _apt = Apartment::enter()?;
    if properties {
        let data = data_object(paths)?;
        return unsafe { SHMultiFileProperties(&data, 0) };
    }
    let path = paths.first().ok_or(E_INVALIDARG)?;
    let text = wide(path);
    if text[..text.len() - 1].contains(&0) {
        return Err(E_INVALIDARG.into());
    }
    if tsuta_takeover::redirect(path.as_os_str(), &[])? {
        return Ok(());
    }
    // Scripts look for their files beside themselves, as when Windows opens them.
    let folder = path.parent().filter(|_| path.is_absolute()).map(wide);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(text.as_ptr()),
        lpDirectory: PCWSTR(
            folder
                .as_ref()
                .map_or(std::ptr::null(), |folder| folder.as_ptr()),
        ),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }
}
