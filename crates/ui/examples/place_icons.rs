//! Write the exact icon files used by the shell to a preview folder, without applying anything.
use std::{fs, path::PathBuf};
use tsuta_ui::emblems::{Emblem, Location, Tone};
use tsuta_ui::ico;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = PathBuf::from(std::env::args_os().nth(1).ok_or("give an output folder")?);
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
