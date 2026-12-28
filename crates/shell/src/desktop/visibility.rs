//! The desktop shares a namespace with folder windows, not their visibility rules.
use crate::text::{taken, wide};
use std::mem::size_of;
use std::path::Path;
use windows::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemServices::SFGAO_NONENUMERATED;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING, Owned, PCWSTR, w};

const PANEL: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\NewStartPanel");
const POLICIES: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\Explorer");
const NON_ENUM: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\NonEnum");
const ADVANCED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced");
pub(super) const BIN: &str = "{645FF040-5081-101B-9F08-00AA002F954E}";
const CONTROL: &str = "{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}";
const CATEGORY: &str = "{26EE0668-A00A-44D7-9371-BEB064C98683}";
const CLASSIC: &str = "{21EC2020-3AEA-1069-A2DD-08002B30309D}";
const NETWORK: &str = "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";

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

fn registered(id: &str) -> bool {
    let path = HSTRING::from(format!(
        r"Software\Microsoft\Windows\CurrentVersion\Explorer\Desktop\NameSpace\{id}"
    ));
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .any(|root| {
            let mut key = Owned::default();
            unsafe { RegOpenKeyExW(root, &path, None, KEY_QUERY_VALUE, &mut *key) }.is_ok()
        })
}

fn default_visible(id: &str, hidden: bool, junction: impl FnOnce() -> bool) -> bool {
    if hidden {
        return false;
    }
    match id {
        BIN => true,
        CONTROL | CATEGORY | CLASSIC | NETWORK
        | "{20D04FE0-3AEA-1069-A2D8-08002B30309D}" // This PC
        | "{59031A47-3F72-44A7-89C5-5595FE6B30EE}" // User files
        | "{031E4825-7B94-4DC3-B131-E946B44C8DD5}" // Libraries
        | "{F874310E-B6B7-47DC-BC84-B9E6B38F5903}" // Home
        | "{679F85CB-0220-4080-B29B-5540CC05AAB6}" // Quick access
        | "{E88865EA-0E1C-4E20-9AA6-EDCD0212C87C}" // Gallery
        | "{B2B4A4D1-2754-4140-A2EB-9A76D9D7CDC6}" => false, // Linux
        // Extensions can register a desktop junction without an entry in
        // HideDesktopIcons. Devices enumerated under it are not junctions.
        _ => junction(),
    }
}

fn selected(user: Option<u32>, machine: Option<u32>, default: impl FnOnce() -> bool) -> bool {
    user.or(machine).map_or_else(default, |v| v == 0)
}

fn visible(id: &str) -> bool {
    let name = HSTRING::from(id);
    let name = PCWSTR(name.as_ptr());
    if policy(NON_ENUM, name)
        || match id {
            NETWORK => policy(POLICIES, w!("NoNetHood")),
            CONTROL | CATEGORY | CLASSIC => policy(POLICIES, w!("NoControlPanel")),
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
    selected(
        value(HKEY_CURRENT_USER, PANEL, name),
        value(HKEY_LOCAL_MACHINE, PANEL, name),
        || {
            default_visible(id, flag(folder, w!("HideOnDesktopPerUser")), || {
                registered(id)
            })
        },
    )
}

fn belongs_to(path: &Path, desktop: &Path) -> bool {
    path.parent().is_some_and(|parent| {
        parent == desktop
            || unsafe { CompareStringOrdinal(&wide(parent), &wide(desktop), true) == CSTR_EQUAL }
    })
}

// The common-dialog view can also enumerate aliases for Documents, Music
// and other personal folders. A filesystem path alone is not sufficient.
fn desktop_child(path: String) -> bool {
    [FOLDERID_Desktop, FOLDERID_PublicDesktop]
        .iter()
        .any(|folder| {
            unsafe { SHGetKnownFolderPath(folder, KF_FLAG_DONT_VERIFY, None) }
                .ok()
                .and_then(taken)
                .is_some_and(|desktop| belongs_to(Path::new(&path), Path::new(&desktop)))
        })
}

pub(super) fn include(folder: Option<&IShellFolder>, id: *const Common::ITEMIDLIST) -> bool {
    if id.is_null() || hidden() {
        return false;
    }
    // Users Files can have a filesystem parsing name. Ask for its registration
    // before trying the canonical name, never compare localized labels.
    unsafe {
        let mut item = SHDESCRIPTIONID::default();
        if let Some(folder) = folder
            && SHGetDataFromIDListW(
                folder,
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
            if item.dwDescriptionId == SHDID_FS_FILE.0 as u32 {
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
            .is_some_and(desktop_child)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_children_of_the_redirected_desktop_are_on_it() {
        let desktop = Path::new(r"D:\Data\바탕 화면");
        assert!(belongs_to(Path::new(r"d:\DATA\바탕 화면\Music"), desktop));
        assert!(!belongs_to(Path::new(r"D:\Data\Music"), desktop));
        assert!(!belongs_to(desktop, desktop));
        assert!(!belongs_to(
            Path::new(r"D:\Data\바탕 화면\Music\A"),
            desktop
        ));
    }

    #[test]
    fn default_desktop_includes_registered_extensions_but_not_transient_devices() {
        assert!(default_visible(BIN, false, || false));
        assert!(!default_visible(BIN, true, || true));
        assert!(!default_visible(CATEGORY, false, || true));
        assert!(default_visible("extension", false, || true));
        assert!(!default_visible("extension", true, || true));
        assert!(!default_visible("device", false, || false));
    }

    #[test]
    fn user_choices_precede_machine_choices_and_defaults() {
        assert!(!selected(Some(1), Some(0), || true));
        assert!(selected(Some(0), Some(1), || false));
        assert!(selected(None, Some(0), || false));
        assert!(!selected(None, None, || false));
    }
}
