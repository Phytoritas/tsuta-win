//! What Windows knows about Trellis, and what programs that are opened from here inherit.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{PCSTR, w};

pub mod colours;
pub mod devices;
mod folders;
pub mod launch;
pub mod places;
mod registry;
pub use folders::*;

pub fn trial() -> bool {
    cfg!(test) || ["TSUTA_HOME", "TRELLIS_HOME", "TRELLIS_TEST_PIPE"].iter().any(|name| std::env::var_os(name).is_some())
}

/// Each worker that talks to the shell has its own apartment.
pub(crate) fn apartment<T>(work: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let result = work();
    unsafe {
        CoUninitialize();
    }
    result
}

/// Whoever started Trellis may have handed over an environment of its own, and a window that lives for days
/// misses what was installed meanwhile. Programs opened from here get what Windows itself would give them.
pub fn renew_environment() {
    let Some(fresh) = environment() else { return };
    let is_known = |name: &OsString| fresh.iter().any(|(known, _)| known.eq_ignore_ascii_case(name));
    let own = |name: &OsString| name.to_string_lossy().starts_with("TRELLIS_") || name.eq_ignore_ascii_case("TSUTA_HOME");
    let stale = std::env::vars_os().map(|(name, _)| name);
    let stale: Vec<_> = stale.filter(|name| !name.to_string_lossy().contains('=') && !is_known(name) && !own(name)).collect();
    // Windows guards the environment itself, so other threads may read it meanwhile.
    unsafe {
        stale.iter().for_each(|name| std::env::remove_var(name));
        fresh.iter().for_each(|(name, value)| std::env::set_var(name, value));
    }
}

/// The variables of the system and of the user, as they are now.
fn environment() -> Option<Vec<(OsString, OsString)>> {
    let mut found = Vec::new();
    unsafe {
        let (mut token, mut block) = (HANDLE::default(), std::ptr::null_mut());
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token).ok()?;
        let made = CreateEnvironmentBlock(&mut block, Some(token), false);
        let _ = CloseHandle(token);
        made.ok()?;
        let mut line = block.cast::<u16>().cast_const();
        while *line != 0 {
            let length = (0..).take_while(|index| *line.add(*index) != 0).count();
            let letters = std::slice::from_raw_parts(line, length);
            // A name may begin with the sign that ends it.
            if let Some(end) = letters.iter().skip(1).position(|letter| *letter == u16::from(b'=')).filter(|_| letters[0] != 61) {
                found.push((OsString::from_wide(&letters[..=end]), OsString::from_wide(&letters[end + 2..])));
            }
            line = line.add(length + 1);
        }
        let _ = DestroyEnvironmentBlock(block);
    }
    (!found.is_empty()).then_some(found)
}

/// Menus that Windows draws follow the look of the window. Windows has no public name for this, so nothing
/// happens when it is missing.
pub fn darken_menus(dark: bool) {
    const SET_MODE: usize = 135;
    const FLUSH: usize = 136;
    let mode = if dark { 2 } else { 3 };
    unsafe {
        let Ok(library) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else {
            return;
        };
        let find = |number: usize| GetProcAddress(library, PCSTR(std::ptr::without_provenance(number)));
        if let (Some(set_mode), Some(flush)) = (find(SET_MODE), find(FLUSH)) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            set_mode(mode);
            flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_tells_the_usual_variables() {
        let fresh = environment().unwrap();
        let value = |name: &str| fresh.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value);
        assert_eq!(value("SystemRoot"), std::env::var_os("SystemRoot").as_ref());
        assert!(value("Path").is_some_and(|path| path.to_string_lossy().contains(';')));
        assert!(value("USERPROFILE").is_some());
    }
}
