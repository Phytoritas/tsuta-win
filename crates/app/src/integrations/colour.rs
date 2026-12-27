//! The icon cache is populated for visible rows in batches. Most folders
//! don't even have the attribute that would make Explorer read desktop.ini.
use super::Reply;
use crate::app::App;
use crate::engine::Event;
use crate::system::{self, colours};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;
use trellis_files::api::{DriveKind, Entry, Picture};
use trellis_words::words;
use tsuta_ui::emblems::{Badge, Emblem, Location, Tone};

#[derive(Default)]
pub(super) struct Colours {
    files: HashMap<String, Option<Arc<Picture>>>,
    extensions: HashSet<String>,
    requesting: bool,
    associations: u64,
    icons: HashMap<PathBuf, (Option<Tone>, u64)>,
    wanted: HashSet<PathBuf>,
    reading: bool,
    generation: u64,
    /// The colour chosen in Tsuta Win for all folders, and when that was read.
    usual: Option<Tone>,
    settled: Option<SystemTime>,
}

impl Colours {
    pub(super) fn documents(&mut self, generation: u64, entries: Vec<(String, Option<Arc<Picture>>)>) {
        self.requesting = false;
        if self.associations == generation {
            self.files.extend(entries);
        }
    }

    pub(super) fn received(&mut self, generation: u64, items: Vec<(PathBuf, Option<Tone>)>) {
        self.reading = false;
        if generation == self.generation {
            self.icons.extend(items.into_iter().map(|(path, tone)| (path, (tone, 0))));
        }
    }
}

fn tone_in(settings: &[u8]) -> Option<Tone> {
    #[derive(serde::Deserialize)]
    struct Settings {
        folder_icons: Option<Tone>,
    }
    serde_json::from_slice::<Settings>(settings).ok()?.folder_icons
}

fn shell_place(path: &str) -> Option<Location> {
    let path = path.trim_end_matches(['\\', '/']);
    let name = path.get(..6).filter(|s| s.eq_ignore_ascii_case("shell:")).map_or(path, |_| &path[6..]);
    if let Some(class) = name.strip_prefix("::") {
        return Location::ALL.into_iter().find(|item| item.classes().iter().any(|id| class.eq_ignore_ascii_case(id)));
    }
    if name.len() == path.len() {
        return None;
    }
    use Location::*;
    match name.to_ascii_lowercase().as_str() {
        "home" | "quick access" => Some(Home),
        "gallery" => Some(Gallery),
        "mycomputerfolder" => Some(Computer),
        "networkplacesfolder" => Some(Network),
        "libraries" | "userslibrariesfolder" => Some(Libraries),
        "profile" | "usersfilesfolder" => Some(Profile),
        "recyclebinfolder" => Some(Bin),
        "controlpanelfolder" => Some(Controls),
        "linux" => Some(Linux),
        _ => None,
    }
}

impl App {
    pub(crate) fn foreign_icon(&mut self, extension: &str) -> Option<Arc<Picture>> {
        if extension.is_empty() || system::trial() {
            return None;
        }
        let colours = &mut self.integrations.colours;
        if let Some(file) = colours.files.get(extension) {
            return file.clone();
        }
        colours.extensions.insert(extension.to_owned());
        None
    }

    fn ask_documents(&mut self) {
        let colours = &mut self.integrations.colours;
        if colours.requesting || colours.extensions.is_empty() {
            return;
        }
        if colours.files.len() > 512 {
            colours.files.clear();
        }
        let generation = colours.associations;
        let extensions = std::mem::take(&mut colours.extensions);
        colours.requesting = self.engine.ask(move |results| {
            let entries = system::apartment(|| {
                Ok(extensions
                    .into_iter()
                    .map(|ext| {
                        let file = tsuta_shell::windows::file_icon(&ext).map(|image| {
                            Arc::new(Picture { width: image.width, height: image.height, pixels: image.pixels.to_vec() })
                        });
                        (ext, file)
                    })
                    .collect())
            })
            .unwrap_or_default();
            results.push(Event::Windows(Reply::Documents(generation, entries)));
        });
    }

    pub(crate) fn badge(&self, badge: Badge) -> Option<Emblem> {
        Some(Emblem::Badge(badge, self.integrations.colours.usual?))
    }

    pub(crate) fn location_icon(&self, location: Location) -> Option<Emblem> {
        let tone = self.integrations.colours.usual?;
        let full = self.integrations.places.as_ref().is_some_and(|places| places.bin_full);
        let location = if location == Location::Bin && full { Location::FullBin } else { location };
        Some(Emblem::Location(location, tone))
    }

    pub(crate) fn place_icon(&self, path: &Path) -> Option<Emblem> {
        self.integrations.colours.usual?;
        let place = if !path.is_absolute() {
            shell_place(path.to_str()?)?
        } else if path.parent().is_none() {
            if trellis_files::is_wsl(path) {
                Location::Linux
            } else {
                match self.drive_of(path).map(|drive| drive.kind) {
                    Some(DriveKind::System) => return self.badge(Badge::System),
                    Some(DriveKind::Fixed) => return self.badge(Badge::Fixed),
                    Some(DriveKind::Removable) => return self.badge(Badge::Usb),
                    Some(DriveKind::Network) => return self.badge(Badge::Remote),
                    Some(DriveKind::Optical) => return self.badge(Badge::Optical),
                    _ if path.to_str()?.starts_with(r"\\") => return self.badge(Badge::Shared),
                    _ => return None,
                }
            }
        } else {
            let places = self.integrations.places.as_ref()?;
            if let Some(picture) = places.protected.emblem(path) {
                return Some(picture);
            }
            let known = &places.pictures;
            known.iter().find(|(folder, _)| path.as_os_str().eq_ignore_ascii_case(folder.as_os_str()))?.1
        };
        self.location_icon(place)
    }

    pub(crate) fn folder_tone(&mut self, folder: &Path, entry: Option<&Entry>) -> Option<Tone> {
        if entry.is_some_and(|entry| !colours::marked(entry.attributes) || entry.online_only || entry.link) {
            return None;
        }
        if let Some((tone, used)) = self.integrations.colours.icons.get_mut(folder) {
            *used = self.frame;
            return *tone;
        }
        if self.drive_of(folder).is_some_and(|d| matches!(d.kind, DriveKind::System | DriveKind::Fixed)) {
            self.integrations.colours.wanted.insert(folder.to_owned());
        }
        None
    }

    /// Of a folder without a colour of its own.
    pub(crate) fn usual_tone(&self) -> Tone {
        self.integrations.colours.usual.unwrap_or(Tone::Jade)
    }

    /// Folders look here as they do in Windows. The choice may have changed while another window was in front.
    pub(crate) fn see_usual_tone(&mut self) {
        let colours = &mut self.integrations.colours;
        self.dirty |= !colours.files.is_empty();
        colours.files.clear();
        colours.associations += 1;
        let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|_| !system::trial()) else { return };
        let file = Path::new(&local).join(r"Tsuta Win\settings.json");
        let settled = std::fs::metadata(&file).and_then(|about| about.modified()).ok();
        let colours = &mut self.integrations.colours;
        if settled == colours.settled {
            return;
        }
        colours.settled = settled;
        let chosen = std::fs::read(file).ok().and_then(|bytes| tone_in(&bytes));
        self.dirty |= chosen != colours.usual;
        colours.usual = chosen;
    }

    pub(crate) fn ask_colours(&mut self) {
        self.ask_documents();
        let colours = &mut self.integrations.colours;
        let wanted = std::mem::take(&mut colours.wanted);
        if colours.reading || wanted.is_empty() {
            return;
        }
        if colours.icons.len() > 2048 {
            colours.icons.retain(|_, (_, used)| *used >= self.frame.saturating_sub(180));
        }
        let generation = colours.generation;
        colours.reading = self.engine.ask(move |results| {
            let found: Vec<_> = wanted
                .into_iter()
                .map(|path| {
                    let tone = colours::read(&path);
                    (path, tone)
                })
                .collect();
            let _ = colours::remember(&found);
            results.push(Event::Windows(Reply::Colours(generation, found)));
        });
    }

    pub(crate) fn reset_colours(&mut self) {
        self.integrations.colours.icons.clear();
        self.integrations.colours.generation += 1;
    }

    pub(crate) fn refresh_colours(&mut self, folder: &Path) {
        let colours = &mut self.integrations.colours;
        colours.icons.retain(|path, _| path != folder && path.parent() != Some(folder));
        if colours.reading {
            colours.generation += 1;
        }
    }

    pub(crate) fn change_colours(&mut self, paths: Vec<PathBuf>, tone: Option<Tone>) {
        let count = paths.len();
        if !system::trial()
            && !self.engine.ask(move |results| {
                results.push(Event::Windows(Reply::Changed(colours::change(paths, tone))));
            })
        {
            self.say((words().colour_failed)(count), None, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_names_are_not_ordinary_folders() {
        for place in Location::ALL {
            for id in place.classes() {
                assert_eq!(shell_place(&format!("shell:::{id}")), Some(place));
                assert_eq!(shell_place(&format!("::{id}").to_lowercase()), Some(place));
            }
        }
        assert_eq!(shell_place(crate::settings::RECYCLE_BIN), Some(Location::Bin));
        assert_eq!(shell_place(r"C:\Photos\Gallery"), None);
        assert_eq!(shell_place("Home"), None);
    }

    #[test]
    fn the_choice_is_read_among_other_settings() {
        assert_eq!(tone_in(br#"{"theme":"dark","folder_icons":"plum"}"#), Some(Tone::Plum));
        for other in [&br#"{"folder_icons":null}"#[..], br#"{"theme":"dark"}"#, br#"{"folder_icons":"mauve"}"#, b""] {
            assert_eq!(tone_in(other), None);
        }
    }
}
