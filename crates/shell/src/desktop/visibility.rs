//! The desktop shares a namespace with folder windows, not their visibility rules.
use crate::text::taken;
use std::mem::size_of;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemServices::SFGAO_NONENUMERATED;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING, PCWSTR, w};

const PANEL: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\NewStartPanel");
const POLICIES: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\Explorer");
const NON_ENUM: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\NonEnum");
const ADVANCED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
pub(super) const BIN: &str = "{645FF040-5081-101B-9F08-00AA002F954E}";

fn value(root: HKEY, key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut len = size_of::<u32>() as u32;
    unsafe {
        RegGetValueW(
            root,
            key,
            name,
            RRF_RT_DWORD,
            None,
            Some((&raw mut data).cast()),
            Some(&mut len),
        )
    }
    .ok()
    .ok()?;
    Some(data)
}

fn policy(key: PCWSTR, name: PCWSTR) -> bool {
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .any(|root| value(root, key, name).is_some_and(|v| v != 0))
}

pub(super) fn hidden() -> bool {
    policy(POLICIES, w!("NoDesktop"))
        || value(HKEY_CURRENT_USER, ADVANCED, w!("HideIcons")).is_some_and(|v| v != 0)
}

fn flag(key: PCWSTR, name: PCWSTR) -> bool {
    unsafe { RegGetValueW(HKEY_CLASSES_ROOT, key, name, RRF_RT_ANY, None, None, None) }.is_ok()
}

fn default_visible(id: &str, user: Option<u32>, machine: Option<u32>, hidden: bool) -> bool {
    user.or(machine).map_or_else(
        || id.eq_ignore_ascii_case(BIN) && !hidden,
        |value| value == 0,
    )
}

fn visible(id: &str) -> bool {
    let name = HSTRING::from(id);
    let name = PCWSTR(name.as_ptr());
    if policy(NON_ENUM, name)
        || match id {
            "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}" => policy(POLICIES, w!("NoNetHood")),
            "{21EC2020-3AEA-1069-A2DD-08002B30309D}" | "{26EE0668-A00A-44D7-9371-BEB064C98683}" => {
                policy(POLICIES, w!("NoControlPanel"))
            }
            _ => false,
        }
    {
        return false;
    }
    let folder = HSTRING::from(format!(r"CLSID\{id}\ShellFolder"));
    let folder = PCWSTR(folder.as_ptr());
    let attributes = value(HKEY_CLASSES_ROOT, folder, w!("Attributes")).unwrap_or_default();
    if attributes & SFGAO_NONENUMERATED.0 != 0 || flag(folder, w!("HideOnDesktop")) {
        return false;
    }
    default_visible(
        id,
        value(HKEY_CURRENT_USER, PANEL, name),
        value(HKEY_LOCAL_MACHINE, PANEL, name),
        flag(folder, w!("HideOnDesktopPerUser")),
    )
}

pub(super) fn include(id: *const Common::ITEMIDLIST) -> bool {
    if id.is_null() || hidden() {
        return false;
    }
    // Users Files can have a filesystem parsing name. Ask for its registration
    // before trying the canonical name, never compare localized labels.
    unsafe {
        let mut item = SHDESCRIPTIONID::default();
        if let Ok(folder) = SHGetDesktopFolder()
            && SHGetDataFromIDListW(
                &folder,
                id,
                SHGDFIL_DESCRIPTIONID,
                (&raw mut item).cast(),
                size_of::<SHDESCRIPTIONID>() as i32,
            )
            .is_ok()
        {
            if item.dwDescriptionId == SHDID_ROOT_REGITEM.0 as u32 && item.clsid != GUID::zeroed() {
                return visible(&format!("{{{:?}}}", item.clsid));
            }
            if [SHDID_FS_FILE, SHDID_FS_DIRECTORY, SHDID_FS_OTHER]
                .iter()
                .any(|kind| item.dwDescriptionId == kind.0 as u32)
            {
                return true;
            }
        }
        if let Some(path) = SHGetNameFromIDList(id, SIGDN_DESKTOPABSOLUTEPARSING)
            .ok()
            .and_then(taken)
            && let Some(class) = path.strip_prefix("::").and_then(|name| name.get(..38))
            && class.starts_with('{')
            && class.ends_with('}')
        {
            return visible(&class.to_ascii_uppercase());
        }
        SHGetNameFromIDList(id, SIGDN_FILESYSPATH)
            .ok()
            .and_then(taken)
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bin_is_the_only_default_and_the_user_choice_wins() {
        assert!(default_visible(BIN, None, None, false));
        assert!(!default_visible(BIN, None, None, true));
        assert!(!default_visible("other", None, None, false));
        assert!(!default_visible(BIN, Some(1), Some(0), false));
        assert!(default_visible("other", Some(0), Some(1), true));
        assert!(default_visible("other", None, Some(0), false));
    }
}
