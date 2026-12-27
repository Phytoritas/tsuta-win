//! Per-user pictures for the shell namespace. Only a key we made, empty again, may go.
use super::super::personal::{Result, save};
use super::common::{Key, text};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use tsuta_ui::emblems::{Emblem, Location, Tone};
use tsuta_ui::ico;
use windows::Win32::System::Registry::*;
use windows::core::HSTRING;

const RECORD: &str = "place-icons.json";
const ROOTS: [&str; 3] = [
    r"Software\Classes\CLSID",
    r"Software\Classes\Wow6432Node\CLSID",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\CLSID",
];

type Value = (u32, Vec<u8>);

#[derive(Default, Serialize, Deserialize)]
struct Record {
    colour: Option<Tone>,
    ready: bool,
    before: BTreeMap<String, Before>,
}

#[derive(Serialize, Deserialize)]
struct Before {
    class: bool,
    icon: bool,
    values: BTreeMap<String, Option<Value>>,
}

fn picture(home: &Path, place: Location) -> PathBuf {
    home.join("icons").join(format!("{}.ico", place.name()))
}

fn resource(home: &Path, place: Location) -> Value {
    (REG_SZ.0, text(&format!("{},0", picture(home, place).display())))
}

fn locations(roots: &[&str; 3]) -> impl Iterator<Item = (String, Location)> {
    use Location::*;
    Location::ALL.into_iter().flat_map(move |place| {
        let count = if matches!(place, Computer | Network | Profile | Bin | Controls) { 3 } else { 2 };
        place.classes().iter().flat_map(move |class| roots[..count].iter().map(move |root| (format!(r"{root}\{class}"), place)))
    })
}

fn entries(place: Location) -> impl Iterator<Item = (&'static str, Location)> {
    std::iter::once(("", place))
        .chain([("empty", Location::Bin), ("full", Location::FullBin)].into_iter().filter(move |_| place == Location::Bin))
}

fn stock((kind, value): &Value, place: Location) -> bool {
    if ![REG_SZ.0, REG_EXPAND_SZ.0].contains(kind) || !value.len().is_multiple_of(2) {
        return false;
    }
    let words = value.as_chunks::<2>().0.iter().map(|bytes| u16::from_le_bytes(*bytes)).collect::<Vec<_>>();
    let value = String::from_utf16_lossy(&words).trim_end_matches('\0').to_ascii_lowercase();
    if value.is_empty() {
        return true;
    }
    let system = std::env::var("SystemRoot").unwrap_or_default().to_ascii_lowercase();
    let Some(file) =
        ["%systemroot%", "%windir%", &system].iter().find_map(|root| value.strip_prefix(root)?.strip_prefix(r"\system32\"))
    else {
        return false;
    };
    use Location::*;
    match place {
        Home => file == "shell32.dll,-51380",
        Gallery => file == "shell32.dll,-51586",
        Computer => file == "imageres.dll,-109",
        Network => file == "imageres.dll,-25",
        Libraries => file == "imageres.dll,-1023",
        Profile => file == "imageres.dll,-123",
        Bin => file == "imageres.dll,-55",
        FullBin => file == "imageres.dll,-54",
        Controls => file == "imageres.dll,-27",
        Linux => file == "wsl.exe,-1",
    }
}

fn snapshot(roots: &[&str; 3]) -> Result<Record> {
    let mut record = Record::default();
    let mut custom = Vec::new();
    for (path, place) in locations(roots) {
        let class = Key::open(HKEY_CURRENT_USER, &path, KEY_READ)?.is_some();
        let key = Key::open(HKEY_CURRENT_USER, &format!(r"{path}\DefaultIcon"), KEY_READ)?;
        let mut values = BTreeMap::new();
        for (name, item) in entries(place) {
            let old = key.as_ref().map(|key| key.read(name)).transpose()?.flatten();
            if old.as_ref().is_some_and(|value| {
                !stock(value, item) && !(place == Location::Bin && name.is_empty() && stock(value, Location::FullBin))
            }) {
                custom.push(place);
            }
            values.insert(name.to_owned(), old);
        }
        record.before.insert(path, Before { class, icon: key.is_some(), values });
    }
    // Don't shadow an explicit desktop choice with a new class (or the other way round).
    for (path, place) in locations(roots) {
        if custom.contains(&place) {
            record.before.remove(&path);
        }
    }
    Ok(record)
}

fn remove_empty(path: &str) -> Result<()> {
    if Key::open(HKEY_CURRENT_USER, path, KEY_READ)?.is_some_and(|key| key.is_empty()) {
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(path)) }.ok()?;
    }
    Ok(())
}

fn update(home: &Path, roots: &[&str; 3], record: &Record, apply: bool) -> Result<bool> {
    let mut changed = false;
    for (path, place) in locations(roots) {
        let Some(before) = record.before.get(&path) else { continue };
        let icon = format!(r"{path}\DefaultIcon");
        let rights = KEY_READ | KEY_SET_VALUE;
        let key = if apply {
            Some(Key::create(HKEY_CURRENT_USER, &icon, rights)?.0)
        } else {
            Key::open(HKEY_CURRENT_USER, &icon, rights)?
        };
        if let Some(key) = key {
            for (name, item) in entries(place) {
                let Some(old) = before.values.get(name) else { continue };
                let now = key.read(name)?;
                if apply {
                    if now == *old {
                        key.write(name, &resource(home, item))?;
                        changed = true;
                    }
                } else if now == Some(resource(home, item))
                    || (name.is_empty() && place == Location::Bin && now == Some(resource(home, Location::FullBin)))
                {
                    match old {
                        Some(value) => key.write(name, value)?,
                        None => key.remove(name)?,
                    }
                    changed = true;
                }
            }
        }
        if !apply {
            if !before.icon {
                remove_empty(&icon)?;
            }
            if !before.class {
                remove_empty(&path)?;
            }
        }
    }
    Ok(changed)
}

pub(super) fn pending(home: &Path) -> bool {
    home.join(RECORD).is_file()
}

pub(super) fn sync(home: &Path, tone: Option<Tone>) -> Result<bool> {
    sync_at(home, tone, &ROOTS)
}

fn sync_at(home: &Path, tone: Option<Tone>, roots: &[&str; 3]) -> Result<bool> {
    let file = home.join(RECORD);
    let mut record = if file.try_exists()? {
        serde_json::from_slice::<Record>(&fs::read(&file)?)?
    } else if tone.is_some() {
        fs::create_dir_all(home.join("icons"))?;
        let record = snapshot(roots)?;
        save(&file, &record)?;
        record
    } else {
        return Ok(false);
    };
    let Some(tone) = tone else {
        let changed = update(home, roots, &record, false)?;
        for place in Location::ALL {
            let icon = picture(home, place);
            for path in [icon.with_extension("new"), icon] {
                if path.try_exists()? {
                    fs::remove_file(path)?;
                }
            }
        }
        let _ = fs::remove_dir(home.join("icons"));
        fs::remove_file(file)?;
        return Ok(changed);
    };
    let repaint = record.colour != Some(tone);
    let mut changed = false;
    if repaint && record.colour.take().is_some() {
        save(&file, &record)?;
    }
    for place in Location::ALL {
        let icon = picture(home, place);
        if repaint || !icon.try_exists()? {
            fs::create_dir_all(home.join("icons"))?;
            let fresh = icon.with_extension("new");
            fs::write(&fresh, ico::folder(Emblem::Location(place, tone), None)?)?;
            fs::rename(fresh, icon)?;
            changed = true;
        }
    }
    if !record.ready {
        update(home, roots, &record, true)?;
        record.ready = true;
        changed = true;
    }
    if changed {
        record.colour = Some(tone);
        save(&file, &record)?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Location::*;

    struct Trial(PathBuf, String);

    impl Drop for Trial {
        fn drop(&mut self) {
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.1)) };
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn upgrade_retry_recolour_and_forget_preserve_other_choices() {
        let id = std::process::id();
        let trial = Trial(std::env::temp_dir().join(format!("tsuta-places-{id}")), format!(r"Software\Tsuta Test\Places {id}"));
        let home = &trial.0;
        let names = ["Classes", "Wow6432Node", "Explorer"].map(|name| format!(r"{}\{name}", trial.1));
        let roots = names.each_ref().map(String::as_str);
        let icon = |root, place: Location| format!(r"{}\{}\DefaultIcon", roots[root], place.classes()[0]);
        let set = |root, place, name: &str, value: &Value| {
            Key::create(HKEY_CURRENT_USER, &icon(root, place), KEY_WRITE).unwrap().0.write(name, value).unwrap();
        };
        let read = |root, place, name: &str| {
            Key::open(HKEY_CURRENT_USER, &icon(root, place), KEY_READ).unwrap().and_then(|key| key.read(name).unwrap())
        };
        let old = (REG_EXPAND_SZ.0, text(r"%SystemRoot%\system32\imageres.dll,-109"));
        let mine = (REG_SZ.0, text(r"D:\나의 그림.ico,0"));
        let extra = (REG_BINARY.0, vec![7, 0, 17, 0]);
        set(2, Computer, "", &old);
        set(2, Network, "", &mine);
        set(2, Bin, "Extra", &extra);
        set(0, Home, "", &(REG_SZ.0, text("")));
        fs::create_dir_all(home.join("icons")).unwrap();
        fs::write(home.join("icons/desktop.ico"), b"0.3.0").unwrap();
        // A stopped installation: some values have changed, but the commit did not reach disk.
        let mut before = snapshot(&roots).unwrap();
        before.colour = Some(Tone::Jade);
        save(&home.join(RECORD), &before).unwrap();
        for item in Location::ALL {
            fs::write(picture(home, item), b"first colour").unwrap();
        }
        set(0, Profile, "", &resource(home, Profile));
        let change = |tone| sync_at(home, tone, &roots).unwrap();
        assert!(change(Some(Tone::Jade)));
        assert!(!change(Some(Tone::Jade)));
        for root in 0..3 {
            assert_eq!(read(root, Computer, ""), Some(resource(home, Computer)));
            assert_eq!(read(root, Bin, "empty"), Some(resource(home, Bin)));
            assert_eq!(read(root, Bin, "full"), Some(resource(home, FullBin)));
        }
        assert_eq!(read(0, Network, ""), None);
        assert_eq!(read(2, Network, ""), Some(mine.clone()));
        set(1, Gallery, "", &mine);
        set(2, Bin, "", &resource(home, FullBin));
        set(0, Linux, "extra", &extra);
        assert!(change(Some(Tone::Plum)));
        assert_eq!(&fs::read(picture(home, Home)).unwrap()[..6], &[0, 0, 1, 0, 10, 0]);
        assert!(change(None));
        assert!(!change(None));
        assert_eq!(read(2, Computer, ""), Some(old));
        assert_eq!(read(2, Bin, ""), None);
        assert_eq!(read(2, Bin, "Extra"), Some(extra.clone()));
        assert_eq!(read(0, Linux, "extra"), Some(extra));
        assert_eq!(read(1, Gallery, ""), Some(mine));
        assert_eq!(read(0, Home, ""), Some((REG_SZ.0, text(""))));
        assert!(Key::open(HKEY_CURRENT_USER, &icon(0, Profile), KEY_READ).unwrap().is_none());
        assert!(home.join("icons/desktop.ico").exists() && !pending(home));
    }
}
