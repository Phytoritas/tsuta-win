use super::text;
use std::io;
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HLOCAL, LocalFree};
use windows::Win32::System::Power::*;
use windows::core::GUID;

#[derive(Clone, Debug)]
pub struct Plan {
    pub name: String,
    pub active: bool,
    // An entry is valid for the active scheme we saw alongside it, not for any later snapshot.
    keys: Option<(GUID, GUID)>,
}

impl Plan {
    pub(super) fn sample(name: &str, active: bool) -> Self {
        Self { name: name.into(), active, keys: None }
    }

    pub fn activate(&self) -> io::Result<()> {
        let (chosen, expected) = self.keys.ok_or(io::ErrorKind::InvalidInput)?;
        let current = active()?;
        if current == chosen {
            return Ok(());
        }
        if current != expected || name(&chosen).as_ref() != Some(&self.name) || active()? != expected {
            return Err(io::ErrorKind::NotFound.into());
        }
        let result = unsafe { PowerSetActiveScheme(None, Some(&chosen)) };
        if result != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(result.0 as i32));
        }
        if active()? != chosen {
            return Err(io::Error::other("Windows did not activate the selected power plan"));
        }
        Ok(())
    }
}

fn active() -> io::Result<GUID> {
    let mut scheme = std::ptr::null_mut();
    let result = unsafe { PowerGetActiveScheme(None, &mut scheme) };
    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result.0 as i32));
    }
    let id = unsafe { scheme.as_ref().copied() }.ok_or(io::ErrorKind::InvalidData)?;
    unsafe { LocalFree(Some(HLOCAL(scheme.cast()))) };
    Ok(id)
}

fn name(id: &GUID) -> Option<String> {
    let mut bytes = 0;
    let size = unsafe { PowerReadFriendlyName(None, Some(id), None, None, None, &mut bytes) };
    if !matches!(size, ERROR_SUCCESS | ERROR_MORE_DATA) || !(2..=65536).contains(&bytes) || !bytes.is_multiple_of(2) {
        return None;
    }
    let mut wide = vec![0u16; bytes as usize / 2];
    let read = unsafe { PowerReadFriendlyName(None, Some(id), None, None, Some(wide.as_mut_ptr().cast()), &mut bytes) };
    if read != ERROR_SUCCESS {
        return None;
    }
    let name = text(&wide);
    (!name.is_empty()).then_some(name)
}

pub(super) fn plans() -> Vec<Plan> {
    let Ok(current) = active() else { return vec![] };
    let mut plans = Vec::new();
    for index in 0.. {
        let mut id = GUID::zeroed();
        let mut bytes = size_of::<GUID>() as u32;
        let read = unsafe { PowerEnumerate(None, None, None, ACCESS_SCHEME, index, Some((&raw mut id).cast()), &mut bytes) };
        if read == ERROR_NO_MORE_ITEMS {
            break;
        }
        if read != ERROR_SUCCESS || bytes != size_of::<GUID>() as u32 {
            return vec![];
        }
        if let Some(name) = name(&id) {
            plans.push(Plan { name, active: id == current, keys: Some((id, current)) });
        }
    }
    plans
}
