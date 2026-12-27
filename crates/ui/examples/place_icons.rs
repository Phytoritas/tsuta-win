//! Write the exact icon files used by the shell to a preview folder, without applying anything.
use std::{fs, path::PathBuf};
use tsuta_ui::emblems::{Badge, Emblem, KNOWN, Location, Tone};
use tsuta_ui::ico;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::args_os().nth(1).ok_or("give an output folder")?);
    let folders = out.join("Folders");
    fs::create_dir_all(&folders)?;
    for (name, _, tone, sign) in KNOWN {
        fs::write(folders.join(format!("{name}.ico")), ico::folder(Emblem::Folder(tone), Some(sign))?)?;
    }
    for (section, badges) in
        [("Tools", Badge::TOOLS.as_slice()), ("Devices", Badge::DEVICES.as_slice()), ("Files", Badge::FILES.as_slice())]
    {
        let dir = out.join(section);
        fs::create_dir_all(&dir)?;
        for &badge in badges {
            let file = dir.join(format!("{badge:?}.ico").to_lowercase());
            fs::write(file, ico::folder(Emblem::Badge(badge, badge.tone()), None)?)?;
        }
    }
    if std::env::args_os().nth(2).is_some_and(|arg| arg == "badges") {
        return Ok(());
    }
    for tone in Tone::ALL {
        let dir = out.join(format!("{tone:?}"));
        fs::create_dir_all(&dir)?;
        for place in Location::ALL {
            let file = dir.join(format!("{}.ico", place.name()));
            fs::write(file, ico::folder(Emblem::Location(place, tone), None)?)?;
        }
    }
    Ok(())
}
