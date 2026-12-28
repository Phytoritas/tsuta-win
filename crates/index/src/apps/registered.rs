//! App Paths is a map from a file name to a file. Neither the private Path
//! value nor a shell command or an uninstall string describes a launch target.

use super::{Port, discovery::executable};
use crate::disk::Owned;
use std::{ffi::c_void, path::PathBuf};
use windows::{
    Win32::System::{Registry::*, Threading::*},
    core::{PCWSTR, PWSTR, w},
};

const APP_PATHS: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\App Paths");

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn views(access: REG_SAM_FLAGS) -> impl Iterator<Item = Key> {
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .flat_map(move |root| {
            [KEY_WOW64_64KEY, KEY_WOW64_32KEY]
                .into_iter()
                .filter_map(move |view| {
                    let mut key = HKEY::default();
                    unsafe { RegOpenKeyExW(root, APP_PATHS, None, access | view, &mut key) }
                        .ok()
                        .ok()?;
                    Some(Key(key))
                })
        })
}

pub(super) fn each(mut add: impl FnMut(PathBuf, String)) {
    let mut buffer = vec![0u16; 32768];
    for key in views(KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE) {
        for index in 0.. {
            let mut name = [0; 256];
            let mut length = name.len() as u32;
            let result = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if result.is_err() {
                break;
            }
            let Ok(alias) = String::from_utf16(&name[..length as usize]) else {
                continue;
            };
            if !executable(alias.as_ref()) || alias.contains(['/', '\\', ':', '"']) {
                continue;
            }
            let mut bytes = (buffer.len() * 2) as u32;
            let mut kind = REG_VALUE_TYPE::default();
            // RegGetValue expands REG_EXPAND_SZ, including a per-user installation.
            let result = unsafe {
                RegGetValueW(
                    key.0,
                    PCWSTR(name.as_ptr()),
                    PCWSTR::null(),
                    RRF_RT_ANY,
                    Some(&mut kind),
                    Some(buffer.as_mut_ptr().cast()),
                    Some(&mut bytes),
                )
            };
            if result.is_err()
                || !matches!(kind, REG_SZ | REG_EXPAND_SZ)
                || !bytes.is_multiple_of(2)
            {
                continue;
            }
            let Some(data) = buffer.get(..bytes as usize / 2) else {
                continue;
            };
            if let Some(end) = data.iter().position(|&c| c == 0)
                && let Ok(text) = String::from_utf16(&data[..end])
                && let Some(path) = application(&text)
            {
                add(path, alias);
            }
        }
    }
}

fn application(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    let text = if let Some(start) = text.strip_prefix('"') {
        start.strip_suffix('"')?
    } else {
        text
    };
    if text.contains(['"', '*', '?', '|', '<', '>', '%'])
        || text.chars().any(char::is_control)
        || !matches!(
            text.as_bytes(),
            [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]
        )
        || text[2..].contains(':')
        || text
            .split(['\\', '/'])
            .any(|part| part == ".." || part.ends_with(' '))
    {
        return None;
    }
    let path = PathBuf::from(text);
    executable(&path).then_some(path)
}

/// A registry notification wakes the same completion port as a new shortcut.
/// One event covers all views. Rearm them together before taking a new snapshot.
pub(super) struct Changes {
    wait: PTP_WAIT,
    _port: Box<Port>,
    _keys: Vec<Key>,
    _event: Owned,
}

impl Changes {
    pub(super) fn listen(port: &Port) -> Option<Self> {
        let event = Owned(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?);
        let filter = REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET;
        let keys: Vec<Key> = views(KEY_NOTIFY)
            .filter(|key| {
                unsafe { RegNotifyChangeKeyValue(key.0, true, filter, Some(event.0), true) }.is_ok()
            })
            .collect();
        if keys.is_empty() {
            return None;
        }
        let port = Box::new(port.clone());
        unsafe extern "system" fn changed(
            _: PTP_CALLBACK_INSTANCE,
            context: *mut c_void,
            _: PTP_WAIT,
            _: u32,
        ) {
            // The box outlives all callbacks, including one racing with Drop.
            unsafe { &*context.cast::<Port>() }.done();
        }
        unsafe {
            let wait = CreateThreadpoolWait(
                Some(changed),
                Some((&raw const *port).cast_mut().cast()),
                None,
            )
            .ok()?;
            SetThreadpoolWait(wait, Some(event.0), None);
            Some(Self {
                wait,
                _port: port,
                _keys: keys,
                _event: event,
            })
        }
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        unsafe {
            SetThreadpoolWait(self.wait, None, None);
            WaitForThreadpoolWaitCallbacks(self.wait, true);
            CloseThreadpoolWait(self.wait);
        }
    }
}

#[test]
fn only_fully_qualified_executables_not_command_lines() {
    let path = PathBuf::from(r"C:\Apps\My Editor.exe");
    assert_eq!(
        application(r#"  "C:\Apps\My Editor.exe"  "#),
        Some(path.clone())
    );
    assert_eq!(application(r"C:\Apps\My Editor.exe"), Some(path));
    for entry in [
        "editor.exe",
        r"C:app.exe",
        r"\\server\share\a.exe",
        r"\\?\C:\app.exe",
        r"C:\Tools\readme.dll",
        r"C:\app.exe -x",
        r#""C:\app.exe" "second.exe""#,
        r"C:\app.exe:stream.exe",
        r"C:\..\app.exe",
        r"shell:AppsFolder\app.exe",
    ] {
        assert_eq!(application(entry), None);
    }
}
