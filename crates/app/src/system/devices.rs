//! Portable devices have shell items but no paths. Keep COM on the worker
//! and pass only display names, parsing names and pixels to the window.
use std::sync::Arc;
use trellis_files::api::Picture;
use windows::Win32::Storage::EnhancedStorage::{PKEY_Devices_InterfaceClassGuid, PKEY_Devices_WiaDeviceType};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemServices::{SFGAO_FILESYSTEM, SFGAO_FOLDER};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, Interface, w};

const WPD: GUID = GUID::from_u128(0x6ac27878_a6fa_4155_ba85_f98f491d4f33);

#[derive(Clone, Debug)]
pub struct Device {
    pub name: String,
    pub camera: bool,
    pub parsing: String,
    pub icon: Option<Arc<Picture>>,
}

pub fn read() -> Vec<Device> {
    super::apartment(|| unsafe {
        let computer: IShellItem = SHGetKnownFolderItem(&FOLDERID_ComputerFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = computer.BindToHandler(None, &BHID_EnumItems)?;
        let mut devices = Vec::new();
        loop {
            let mut row = [None];
            items.Next(&mut row, None)?;
            let Some(item) = row[0].take() else {
                break;
            };
            if let Some(device) = portable(item) {
                devices.push(device);
            }
        }
        Ok(devices)
    })
    .unwrap_or_default()
}

fn name(item: &IShellItem, format: SIGDN) -> Option<String> {
    unsafe {
        let text = item.GetDisplayName(format).ok()?;
        let name = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        name.filter(|name| !name.trim().is_empty())
    }
}

fn portable(item: IShellItem) -> Option<Device> {
    let attributes = unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_FILESYSTEM) }.ok()?;
    if attributes != SFGAO_FOLDER {
        return None;
    }
    let parsing = name(&item, SIGDN_DESKTOPABSOLUTEPARSING)?;
    let properties = item.cast::<IShellItem2>().ok()?;
    // Some drivers put the WPD interface ID only in the parsing name.
    let camera = matches!(unsafe { properties.GetUInt32(&PKEY_Devices_WiaDeviceType) }, Ok(2 | 3));
    if !device_name(&parsing) && unsafe { properties.GetCLSID(&PKEY_Devices_InterfaceClassGuid) }.ok() != Some(WPD) && !camera {
        return None;
    }
    let name = name(&item, SIGDN_NORMALDISPLAY)?;
    let icon = tsuta_shell::windows::icon_of(&parsing, 48)
        .ok()
        .map(|picture| Arc::new(Picture { width: picture.width, height: picture.height, pixels: picture.pixels.to_vec() }));
    Some(Device { name, parsing, camera, icon })
}

fn device_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("{6ac27878-a6fa-4155-ba85-f98f491d4f33}") || lower.contains("{35786d3c-b075-49b9-88dd-029876e11c01}")
}

pub fn open(parsing: &str) -> bool {
    if super::trial() {
        return false;
    }
    super::apartment(|| unsafe {
        let mut id = std::ptr::null_mut();
        SHParseDisplayName(&HSTRING::from(parsing), None, &mut id, 0, None)?;
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("open"),
            lpIDList: id.cast(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let opened = ShellExecuteExW(&mut info);
        CoTaskMemFree(Some(id.cast()));
        opened
    })
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_namespace_or_wpd_interface() {
        assert!(device_name(r"::{This PC}\USB#TEST#{6AC27878-A6FA-4155-BA85-F98F491D4F33}"));
        assert!(device_name(r"::{35786D3C-B075-49b9-88DD-029876E11C01}\Camera"));
        assert!(!device_name(r"::{This PC}\::{Other extension}"));
    }
}
