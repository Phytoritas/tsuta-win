//! Read-only fallback and exact KiB/date metadata. The registry cannot authorize a verb.
use super::{Software, date};
use crate::pc::registry_text;
use std::collections::BTreeMap;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Registry::*;
use windows::core::{Owned, PCWSTR, PWSTR, w};

const PROGRAMS: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall");
pub(super) type Inventory = BTreeMap<(String, String), (Software, Option<Registration>)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Registration {
    machine: bool,
    view32: bool,
    key: String,
    written: u64,
}

pub(super) fn read() -> Inventory {
    let mut rows = Inventory::new();
    for machine in [false, true] {
        for view32 in [false, true] {
            collect(&mut rows, machine, view32);
        }
    }
    rows
}

fn collect(rows: &mut Inventory, machine: bool, view32: bool) {
    let hive = if machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
    let view = if view32 { KEY_WOW64_32KEY } else { KEY_WOW64_64KEY };
    let Some(root) = open(hive, PROGRAMS, KEY_ENUMERATE_SUB_KEYS | view) else { return };
    for index in 0.. {
        let mut name = [0; 256];
        let mut length = name.len() as u32;
        let next = unsafe { RegEnumKeyExW(*root, index, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None) };
        if next.is_err() {
            break;
        }
        let Some(app) = open(*root, PCWSTR(name.as_ptr()), KEY_QUERY_VALUE | view) else { continue };
        let field = |name| registry_text(*app, PCWSTR::null(), name);
        let Some(title) = field(w!("DisplayName")) else { continue };
        if number(*app, w!("SystemComponent")).is_some_and(|n| n != 0) || field(w!("ParentKeyName")).is_some() {
            continue;
        }
        let publisher = field(w!("Publisher")).unwrap_or_default();
        let version = field(w!("DisplayVersion")).unwrap_or_default();
        let mut row = Software::sample(&title, &publisher, &version);
        row.size_kib = number(*app, w!("EstimatedSize")).filter(|&n| n > 0).map(u64::from);
        row.installed = field(w!("InstallDate")).and_then(|s| date(&s)).unwrap_or_default();
        let registration = stamp(*app).map(|written| Registration {
            machine,
            view32,
            key: String::from_utf16_lossy(&name[..length as usize]),
            written,
        });
        // The current user's display metadata wins over a machine duplicate.
        rows.entry(row.key()).or_insert((row, registration));
    }
}

fn open(root: HKEY, path: PCWSTR, access: REG_SAM_FLAGS) -> Option<Owned<HKEY>> {
    let mut key = HKEY::default();
    unsafe { RegOpenKeyExW(root, path, None, access, &mut key) }.ok().ok()?;
    Some(unsafe { Owned::new(key) })
}

fn stamp(key: HKEY) -> Option<u64> {
    let mut time = FILETIME::default();
    unsafe { RegQueryInfoKeyW(key, None, None, None, None, None, None, None, None, None, None, Some(&mut time)) }.ok().ok()?;
    Some((u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime))
}

fn number(key: HKEY, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut bytes = size_of_val(&value) as u32;
    let status = unsafe {
        RegGetValueW(key, PCWSTR::null(), name, RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()), Some(&mut bytes))
    };
    (status.is_ok() && bytes == 4).then_some(value)
}
