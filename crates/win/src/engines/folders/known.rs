//! The folders of the user, like Downloads and Pictures. Each has its own colour and sign, without an administrator.
//! Windows takes the icon from the class of the folder, which every user can have of their own, and older versions from
//! its desktop.ini. An icon the user chose stays.

use super::super::personal::{Result, save};
use super::common::{Key, text};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tsuta_ui::emblems::{Emblem, Tone};
use tsuta_ui::ico;
use tsuta_ui::icons::Icon;
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::*;
use windows::Win32::System::WindowsProgramming::*;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING, PCWSTR, w};

const RECORD: &str = "folder-icons.json";
const PICTURES: &str = "icons";
const KNOWN: [(&str, GUID, Tone, Icon); 6] = [
    ("desktop", FOLDERID_Desktop, Tone::Moss, Icon::Desktop),
    ("downloads", FOLDERID_Downloads, Tone::Jade, Icon::Download),
    ("documents", FOLDERID_Documents, Tone::Mist, Icon::TextLines),
    ("pictures", FOLDERID_Pictures, Tone::Rain, Icon::Photo),
    ("music", FOLDERID_Music, Tone::Sunset, Icon::Note),
    ("videos", FOLDERID_Videos, Tone::Plum, Icon::PlayFull),
];
/// Their classes, for the folder itself and for the entries below This PC and in libraries.
const CLASSES: [(&str, &str); 11] = [
    ("desktop", "{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}"),
    ("downloads", "{374DE290-123F-4565-9164-39C4925E467B}"),
    ("downloads", "{088E3905-0323-4B02-9826-5D99428E115F}"),
    ("documents", "{D3162B92-9365-467A-956B-92703ACA08AF}"),
    ("documents", "{A8CDFF1C-4878-43BE-B5FD-F8091C1C60D0}"),
    ("pictures", "{24AD3AD4-A569-4530-98E1-AB02F9417AA8}"),
    ("pictures", "{3ADD1653-EB32-4CB0-BBD7-DFA0ABB5ACCA}"),
    ("music", "{3DFDF296-DBEC-4FB4-81D1-6A3438BCF4DE}"),
    ("music", "{1CF1260C-4DD0-4EBB-811F-33C572699FDE}"),
    ("videos", "{F86FA3AB-70D2-4FC7-9C99-FCBF05467F3A}"),
    ("videos", "{A0953C92-50DC-43BF-BE83-3742FED03C9C}"),
];
/// 32-bit programs have classes of their own.
const OWN_CLASSES: [&str; 2] = [r"Software\Classes\CLSID", r"Software\Classes\Wow6432Node\CLSID"];

/// The folder and the icon it had, by the name of our picture.
type Record = BTreeMap<String, Before>;

#[derive(Serialize, Deserialize)]
struct Before {
    folder: PathBuf,
    icon: String,
}

struct Place {
    name: &'static str,
    folder: PathBuf,
}

pub(super) fn place(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        text.ok().map(PathBuf::from)
    }
}

/// Another computer would look for the picture in vain.
pub(super) fn stays_here(folder: &Path) -> bool {
    let clouds = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].into_iter().filter_map(std::env::var_os);
    let mut clouds = clouds.filter(|cloud| !cloud.is_empty());
    let Some(drive) = folder.ancestors().last() else { return false };
    !clouds.any(|cloud| folder.starts_with(cloud)) && unsafe { GetDriveTypeW(&HSTRING::from(drive)) } == DRIVE_FIXED
}

const PART: PCWSTR = w!(".ShellClassInfo");

fn ini(folder: &Path) -> HSTRING {
    HSTRING::from(folder.join("desktop.ini").as_path())
}

pub(super) fn read(folder: &Path, key: &str) -> Option<String> {
    let mut letters = [0; 1024];
    let length = unsafe { GetPrivateProfileStringW(PART, &HSTRING::from(key), None, Some(&mut letters), &ini(folder)) };
    Some(String::from_utf16_lossy(&letters[..length as usize])).filter(|icon| !icon.is_empty())
}

/// Without a value the line goes.
pub(super) fn write(folder: &Path, key: &str, value: Option<&str>) -> Result<()> {
    let value = value.map(HSTRING::from);
    let value = value.as_ref().map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr()));
    let key = HSTRING::from(key);
    change(folder, PCWSTR(key.as_ptr()), value)
}

/// Whether there is anything about the look of the folder.
pub(super) fn has_part(folder: &Path) -> bool {
    unsafe { GetPrivateProfileSectionW(PART, Some(&mut [0; 64]), &ini(folder)) > 0 }
}

pub(super) fn remove_part(folder: &Path) -> Result<()> {
    change(folder, PCWSTR::null(), PCWSTR::null())
}

fn change(folder: &Path, key: PCWSTR, value: PCWSTR) -> Result<()> {
    let file = ini(folder);
    unsafe {
        WritePrivateProfileStringW(PART, key, value, &file)?;
        // Windows keeps the file in memory otherwise. This call never tells of a success.
        let _ = WritePrivateProfileStringW(PCWSTR::null(), PCWSTR::null(), PCWSTR::null(), &file);
    }
    Ok(())
}

fn is_usual(icon: &str) -> bool {
    let icon = icon.to_lowercase();
    ["\\imageres.dll,", "\\shell32.dll,"].iter().any(|library| icon.contains(library))
}

fn recorded(home: &Path) -> Result<Record> {
    let file = home.join(RECORD);
    Ok(if file.try_exists()? { serde_json::from_slice(&fs::read(file)?)? } else { Record::default() })
}

fn picture(home: &Path, name: &str) -> PathBuf {
    home.join(PICTURES).join(format!("{name}.ico"))
}

/// Dresses the folders and returns those that look different now.
pub(super) fn apply(home: &Path) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(home.join(PICTURES))?;
    for (name, _, tone, sign) in KNOWN {
        let file = picture(home, name);
        if !file.try_exists()? {
            fs::write(file, ico::folder(Emblem::Folder(tone), Some(sign))?)?;
        }
    }
    let named = dress_classes(home, &OWN_CLASSES)?;
    let places = KNOWN.into_iter().filter_map(|(name, id, ..)| Some(Place { name, folder: place(&id)? }));
    let (here, elsewhere): (Vec<_>, Vec<_>) = places.partition(|place| stays_here(&place.folder));
    let again = here.iter().chain(&elsewhere).filter(|place| named.contains(&place.name)).map(|place| place.folder.clone());
    let mut changed: Vec<_> = again.collect();
    changed.extend(apply_to(home, here)?);
    Ok(changed)
}

/// Returns the names of the folders whose classes have our picture only now.
fn dress_classes(home: &Path, classes: &[&str]) -> Result<Vec<&'static str>> {
    let mut changed = Vec::new();
    for (name, class) in CLASSES {
        let ours = (REG_SZ.0, text(&format!("{},0", picture(home, name).display())));
        for path in classes {
            let path = format!(r"{path}\{class}\DefaultIcon");
            let theirs = Key::open(HKEY_CURRENT_USER, &path, KEY_READ)?;
            if theirs.map(|key| key.read("")).transpose()?.flatten().is_none() {
                Key::create(HKEY_CURRENT_USER, &path, KEY_READ | KEY_WRITE)?.0.write("", &ours)?;
                changed.push(name);
            }
        }
    }
    Ok(changed)
}

fn undress_classes(home: &Path, classes: &[&str]) -> Result<Vec<&'static str>> {
    let mut changed = Vec::new();
    for (name, class) in CLASSES {
        let ours = (REG_SZ.0, text(&format!("{},0", picture(home, name).display())));
        for path in classes {
            let path = format!(r"{path}\{class}");
            let icon = format!(r"{path}\DefaultIcon");
            if Key::open(HKEY_CURRENT_USER, &icon, KEY_READ)?.map(|key| key.read("")).transpose()?.flatten() != Some(ours.clone())
            {
                continue;
            }
            let Some(key) = Key::open(HKEY_CURRENT_USER, &icon, KEY_READ | KEY_SET_VALUE)? else { continue };
            if key.read("")? != Some(ours.clone()) {
                continue;
            }
            key.remove("")?;
            if key.is_empty() {
                drop(key);
                unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(icon)) }.ok()?;
            }
            if Key::open(HKEY_CURRENT_USER, &path, KEY_READ)?.is_some_and(|key| key.is_empty()) {
                unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(path)) }.ok()?;
            }
            changed.push(name);
        }
    }
    Ok(changed)
}

fn apply_to(home: &Path, places: Vec<Place>) -> Result<Vec<PathBuf>> {
    let mut record = recorded(home)?;
    let mut wanted = Vec::new();
    for Place { name, folder } in places {
        let file = picture(home, name);
        let (Some(now), ours) = (read(&folder, "IconResource"), format!("{},0", file.display())) else { continue };
        if now == ours || !is_usual(&now) {
            continue;
        }
        record.insert(name.to_owned(), Before { folder: folder.clone(), icon: now });
        wanted.push((folder, ours));
    }
    if !wanted.is_empty() {
        save(&home.join(RECORD), &record)?;
    }
    for (folder, icon) in &wanted {
        write(folder, "IconResource", Some(icon))?;
    }
    Ok(wanted.into_iter().map(|(folder, _)| folder).collect())
}

/// Gives each folder its icon back, unless the user has chosen another one since then.
pub(super) fn restore(home: &Path) -> Result<Vec<PathBuf>> {
    let named = undress_classes(home, &OWN_CLASSES)?;
    let again = KNOWN.into_iter().filter(|(name, ..)| named.contains(name)).filter_map(|(_, id, ..)| place(&id));
    let mut changed: Vec<_> = again.collect();
    changed.extend(restore_to(home)?);
    for (name, ..) in KNOWN {
        let file = picture(home, name);
        if file.try_exists()? {
            fs::remove_file(file)?;
        }
    }
    let _ = fs::remove_dir(home.join(PICTURES));
    Ok(changed)
}

fn restore_to(home: &Path) -> Result<Vec<PathBuf>> {
    let mut changed = Vec::new();
    for (name, Before { folder, icon }) in recorded(home)? {
        let file = picture(home, &name);
        if read(&folder, "IconResource").is_some_and(|now| now == format!("{},0", file.display())) {
            write(&folder, "IconResource", Some(&icon))?;
            changed.push(folder);
        }
    }
    if home.join(RECORD).try_exists()? {
        fs::remove_file(home.join(RECORD))?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_icons_of_windows_are_replaced_and_they_come_back() {
        let home = std::env::temp_dir().join(format!("tsuta-known-folders-{}", std::process::id()));
        let usual = r"%SystemRoot%\system32\imageres.dll,-184";
        let folder = |name: &str, icon: &str| {
            let folder = home.join(name);
            fs::create_dir_all(&folder).unwrap();
            let text = format!("\u{feff}\r\n[.ShellClassInfo]\r\nLocalizedResourceName=잎,-1\r\nIconResource={icon}\r\n");
            let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            fs::write(folder.join("desktop.ini"), &bytes).unwrap();
            (folder, bytes)
        };
        let (downloads, before) = folder("받은 파일", usual);
        let (documents, own) = folder("Documents", r"D:\mine.ico,0");
        let places = || {
            [("downloads", &downloads), ("documents", &documents)].map(|(name, folder)| Place { name, folder: folder.clone() })
        };
        let bytes = |folder: &Path| fs::read(folder.join("desktop.ini")).unwrap();
        let only = std::slice::from_ref(&downloads);
        assert_eq!(apply_to(&home, places().into()).unwrap(), only);
        assert_eq!(read(&downloads, "IconResource").unwrap(), format!("{},0", picture(&home, "downloads").display()));
        assert_eq!(bytes(&documents), own);
        assert!(apply_to(&home, places().into()).unwrap().is_empty());
        assert_eq!(restore_to(&home).unwrap(), only);
        assert_eq!(bytes(&downloads), before);
        assert!(!home.join(RECORD).exists());
        // What the user chooses in between stays.
        apply_to(&home, places().into()).unwrap();
        write(&downloads, "IconResource", Some(r"D:\other.ico,0")).unwrap();
        assert!(restore_to(&home).unwrap().is_empty());
        assert_eq!(read(&downloads, "IconResource").unwrap(), r"D:\other.ico,0");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_class_gets_our_picture_and_what_others_wrote_stays() {
        let top = format!(r"Software\Tsuta Test\Win classes {}", std::process::id());
        let classes = [format!(r"{top}\CLSID"), format!(r"{top}\Wow6432Node\CLSID")];
        let classes = [classes[0].as_str(), classes[1].as_str()];
        let home = Path::new(r"C:\잎");
        let theirs = (REG_SZ.0, text(r"D:\mine.ico,0"));
        let icon = |class: usize| format!(r"{}\{}\DefaultIcon", classes[0], CLASSES[class].1);
        let read = |class| Key::open(HKEY_CURRENT_USER, &icon(class), KEY_READ).unwrap().and_then(|key| key.read("").unwrap());
        Key::create(HKEY_CURRENT_USER, &icon(3), KEY_WRITE).unwrap().0.write("", &theirs).unwrap();
        assert_eq!(dress_classes(home, &classes).unwrap().len(), 21);
        assert_eq!(read(1), Some((REG_SZ.0, text(r"C:\잎\icons\downloads.ico,0"))));
        assert!(dress_classes(home, &classes).unwrap().is_empty());
        assert_eq!(undress_classes(home, &classes).unwrap().len(), 21);
        assert_eq!((read(1), read(3)), (None, Some(theirs)));
        assert!(Key::open(HKEY_CURRENT_USER, classes[1], KEY_READ).unwrap().unwrap().is_empty());
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(top)) }.ok().unwrap();
    }
}
