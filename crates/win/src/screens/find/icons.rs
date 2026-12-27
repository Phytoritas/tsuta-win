//! Icons of programs and kinds of files, asked from Windows on another thread.

use crate::state::State;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use trellis_files::api::Picture;
use tsuta_index::{Hit, Kind};
use tsuta_ui::emblems::{Badge, Emblem, KNOWN, Location, Tone};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

/// So many icons are kept while the screen is there.
const MOST: usize = 400;

/// Icons by what they belong to. Files share one for each ending.
#[derive(Default)]
pub struct Icons(HashMap<String, Option<Arc<Picture>>>, Vec<(PathBuf, Emblem)>);

/// Icons that were read, with None where Windows has none.
pub struct Read(Vec<(String, Option<Picture>)>, Vec<(PathBuf, Emblem)>);

const FOLDERS: &str = ":folders:";

impl Icons {
    pub fn emblem(&self, hit: &Hit, state: &State) -> Option<Emblem> {
        if hit.kind == Kind::Folder {
            let Some(tone) = state.settings.folder_icons else { return Some(super::FOLDER) };
            let picture = self.1.iter().find(|(folder, _)| hit.path.as_os_str().eq_ignore_ascii_case(folder.as_os_str()));
            return Some(match picture {
                Some((_, Emblem::Location(place, _))) => Emblem::Location(*place, tone),
                Some((_, picture)) => *picture,
                _ => Emblem::Folder(tone),
            });
        }
        if matches!(hit.kind, Kind::Text | Kind::Archive | Kind::Other) {
            let badge = Badge::document(&extension(hit));
            return Some(Emblem::Badge(badge, badge.tone()));
        }
        None
    }

    /// Office shows the icon of its program for a document, and the bar may know that one already.
    pub fn of(&self, hit: &Hit, state: &State) -> Option<Arc<Picture>> {
        if let Some(Some(icon)) = self.0.get(&key(hit)) {
            return Some(icon.clone());
        }
        let programs: &[&str] = match hit.kind {
            Kind::Word => &["winword", "word"],
            Kind::Excel => &["excel"],
            Kind::Slides => &["powerpnt", "ppt"],
            Kind::Code => &["code"],
            _ => return None,
        };
        let is_it = |key: &str| Path::new(key).file_stem().is_some_and(|name| programs.iter().any(|known| name == *known));
        state.icons.iter().find(|(key, _)| is_it(key)).map(|(_, icon)| icon.clone())
    }

    /// Those that nobody asked for yet. They count as asked from now on.
    pub fn missing<'a>(&mut self, hits: impl Iterator<Item = &'a Hit>) -> Vec<(String, OsString)> {
        if self.0.len() > MOST {
            self.0.clear();
        }
        let mut missing = Vec::new();
        for hit in hits {
            let key = key(hit);
            if !self.0.contains_key(&key) {
                // Indexed apps already include shell:AppsFolder\ in their parsing name.
                let menu = Path::new("shell:AppsFolder");
                let place =
                    if hit.path.is_absolute() || hit.path.starts_with(menu) { hit.path.clone() } else { menu.join(&hit.path) };
                self.0.insert(key.clone(), None);
                missing.push((key, place.into_os_string()));
            }
        }
        missing
    }

    pub fn take(&mut self, read: Read) {
        if !read.1.is_empty() {
            self.1 = read.1;
        }
        self.0.extend(read.0.into_iter().map(|(key, icon)| (key, icon.map(Arc::new))));
    }
}

fn extension(hit: &Hit) -> String {
    hit.path.extension().map(|ending| ending.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn key(hit: &Hit) -> String {
    match hit.kind {
        // These have an icon of their own.
        Kind::App | Kind::Program | Kind::Shortcut => hit.path.to_string_lossy().into_owned(),
        Kind::Folder => FOLDERS.to_owned(),
        Kind::Text | Kind::Archive | Kind::Other => format!(":file:{}", extension(hit)),
        _ => extension(hit),
    }
}

/// Asks the Explorer library, which can take its time.
pub fn read(wanted: Vec<(String, OsString)>, side: u32) -> Read {
    let entered = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let mut folders = Vec::new();
    let pictures = wanted
        .into_iter()
        .map(|(key, place)| {
            let image = if key == FOLDERS {
                use windows::Win32::UI::Shell::*;
                let signed = KNOWN.into_iter().map(|(_, id, tone, icon)| (id, Emblem::SignedFolder(tone, icon)));
                let places = [(FOLDERID_Profile, Location::Profile), (FOLDERID_Libraries, Location::Libraries)]
                    .map(|(id, place)| (id, Emblem::Location(place, Tone::Jade)));
                for (id, picture) in signed.chain(places) {
                    if let Ok(path) = unsafe { SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY, None) } {
                        if let Ok(name) = unsafe { path.to_string() } {
                            folders.push((PathBuf::from(name), picture));
                        }
                        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(path.0.cast())) };
                    }
                }
                None
            } else if let Some(ext) = key.strip_prefix(":file:") {
                tsuta_shell::windows::file_icon(ext).map(to_picture)
            } else {
                icon(&place, side)
            };
            (key, image)
        })
        .collect();
    let read = Read(pictures, folders);
    if entered {
        unsafe { CoUninitialize() };
    }
    read
}

fn icon(place: &OsStr, side: u32) -> Option<Picture> {
    tsuta_shell::windows::icon_of(place, side).ok().map(to_picture)
}

fn to_picture(icon: tsuta_shell::Picture) -> Picture {
    Picture { width: icon.width, height: icon.height, pixels: icon.pixels.to_vec() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_menu_icons_use_the_parsing_name_exactly_once() {
        let mut icons = Icons::default();
        let hit =
            |path: &str| Hit { name: "Notepad".into(), path: path.into(), kind: Kind::App, size: 0, modified: 0, points: 1 };
        let items = [
            hit(r"shell:AppsFolder\Microsoft.Windows.Notepad"),
            hit(r"shell:AppsFolder\Maker.App_1!App"),
            hit(r"C:\Menu\Notepad.lnk"),
            hit("Maker.App_2!App"),
        ];
        let wanted = icons.missing(items.iter());
        assert_eq!(wanted.len(), 4);
        for ((_, place), hit) in wanted.iter().zip(&items[..3]) {
            assert_eq!(place, hit.path.as_os_str());
        }
        assert_eq!(wanted[3].1, r"shell:AppsFolder\Maker.App_2!App");
    }

    #[test]
    fn a_program_shows_its_own_icon_with_free_corners() {
        let place = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("explorer.exe");
        let read = read(vec![("explorer".to_owned(), place.into()), ("nothing".to_owned(), "C:/nothing/there.exe".into())], 64);
        let icon = read.0[0].1.as_ref().unwrap();
        assert_eq!((icon.width, icon.height, icon.pixels.len()), (64, 64, 64 * 64 * 4));
        assert_eq!(icon.pixels[3], 0);
        assert!(icon.pixels.iter().skip(3).step_by(4).any(|alpha| *alpha == 255));
        assert!(read.0[1].1.is_none());
    }
}
