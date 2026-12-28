//! What Trellis remembers between starts.

use crate::store::Store;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use trellis_files::api::{FolderView, GroupBy, SortBy};
use trellis_words::Language;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Pictures, FOLDERID_RoamingAppData, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath,
};
use windows::core::{GUID, HSTRING};

pub const RECYCLE_BIN: &str = "shell:RecycleBinFolder";
pub const FILE: &str = "settings.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    System,
    #[default]
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Name,
    Modified,
    Size,
    Kind,
}

/// What the files of a folder are put together by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    #[default]
    None,
    Extension,
    Modified,
}

/// What a start opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Beginning {
    /// The folder on top of the favourites.
    #[default]
    First,
    /// The tabs that were open last.
    Last,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Favorite {
    pub name: String,
    pub path: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub maximized: bool,
}

impl Placement {
    /// Whether a window of this size can be used.
    fn makes_sense(&self) -> bool {
        let long = |from: i32, to: i32| (200..=100_000).contains(&(i64::from(to) - i64::from(from)));
        long(self.left, self.right) && long(self.top, self.bottom)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenPane {
    pub computer: bool,
    pub root: String,
    pub folder: String,
    pub from_drive: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenTab {
    pub upper: OpenPane,
    pub lower: Option<OpenPane>,
    pub split: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(with = "language")]
    pub language: Option<Language>,
    pub look: Look,
    /// How milky the glass is, from 0 for nearly clear to 1 for nearly solid.
    pub glass: f32,
    pub show_hidden: bool,
    pub compact: bool,
    /// Show the current folder as tiles instead of the chain of columns.
    pub tiles: bool,
    /// Date and size beside the names of the last column.
    pub details: bool,
    pub preview: bool,
    pub preview_width: f32,
    pub sidebar_width: f32,
    pub order: Order,
    pub descending: bool,
    pub group: Group,
    pub beginning: Beginning,
    /// Open requests from other programs in tabs of the active window.
    pub external_tabs: bool,
    /// Closing the window only hides it. The icon beside the clock brings it back.
    pub tray: bool,
    /// Win+Alt+E shows and hides the window.
    pub hotkey: bool,
    pub favorites: Vec<Favorite>,
    pub window: Option<Placement>,
    pub tabs: Vec<OpenTab>,
    pub tab: usize,
    /// A tray session was still running when Windows stopped. An explicit Quit clears this.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub resume_tabs: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            language: None,
            look: Look::Light,
            glass: 0.5,
            show_hidden: false,
            compact: false,
            tiles: false,
            details: false,
            preview: true,
            preview_width: 300.0,
            sidebar_width: 188.0,
            order: Order::Name,
            descending: false,
            group: Group::None,
            beginning: Beginning::First,
            external_tabs: false,
            tray: true,
            hotkey: true,
            favorites: Vec::new(),
            window: None,
            tabs: Vec::new(),
            tab: 0,
            resume_tabs: false,
        }
    }
}

mod language {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Option<Language>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(value.map_or("windows", Language::code))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Language>, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(value.as_str().and_then(Language::from_code))
    }
}

impl Settings {
    /// Reads the settings. On the first start, takes over the favourites of OneCommander,
    /// or the usual Windows folders where it is not installed.
    pub fn load(store: &mut Store) -> Settings {
        let first = || Settings { favorites: first_favorites(), ..Settings::default() };
        store.read(FILE).unwrap_or_else(first).checked()
    }

    fn checked(mut self) -> Settings {
        let within = |value: f32, low: f32, high: f32, usual: f32| {
            if value.is_finite() { value.clamp(low, high) } else { usual }
        };
        self.glass = within(self.glass, 0.0, 1.0, 0.5);
        self.preview_width = within(self.preview_width, 220.0, 720.0, 300.0);
        self.sidebar_width = within(self.sidebar_width, 140.0, 420.0, 188.0);
        self.window = self.window.filter(Placement::makes_sense);
        self.favorites.retain(|favorite| !favorite.path.is_empty());
        self
    }

    pub fn view(&self) -> FolderView {
        FolderView {
            group: match self.group {
                Group::None => GroupBy::None,
                Group::Extension => GroupBy::Extension,
                Group::Modified => GroupBy::Modified,
            },
            sort: match self.order {
                Order::Name => SortBy::Name,
                Order::Modified => SortBy::Modified,
                Order::Size => SortBy::Size,
                Order::Kind => SortBy::Kind,
            },
            descending: self.descending,
            show_hidden: self.show_hidden,
        }
    }
}

fn named_folder(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable).map(PathBuf::from).filter(|path| path.is_absolute())
}

/// Another place for the files, for tests. A Trellis with a place of its own runs beside the usual one.
pub fn own_home() -> Option<PathBuf> {
    named_folder("TRELLIS_HOME")
}

/// Where Trellis keeps its own files. The place stays the same until the end. Without one, nothing is
/// kept.
pub fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    let find = || {
        let roaming = known_folder(&FOLDERID_RoamingAppData).or_else(|| named_folder("APPDATA"));
        let roaming = roaming.or_else(|| Some(named_folder("USERPROFILE")?.join("AppData\\Roaming")));
        own_home().or_else(|| Some(roaming?.join("Tsuta Trellis")))
    };
    FOLDER.get_or_init(find).as_deref()
}

pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        windows::Win32::System::Com::CoTaskMemFree(Some(text.0.cast()));
        path
    }
}

fn first_favorites() -> Vec<Favorite> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA")
        && let Ok(bytes) = std::fs::read(Path::new(&local).join("OneCommander/Settings/Favorites.json"))
    {
        let taken_over = from_one_commander(&bytes);
        if !taken_over.is_empty() {
            return taken_over;
        }
    }
    let usual = [&FOLDERID_Desktop, &FOLDERID_Downloads, &FOLDERID_Documents, &FOLDERID_Pictures];
    usual
        .into_iter()
        .filter_map(|id| {
            use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_DISPLAYNAME, SHGetFileInfoW};
            let path = known_folder(id)?;
            let mut info = SHFILEINFOW::default();
            let full = path.to_str()?.to_owned();
            let result = unsafe {
                SHGetFileInfoW(
                    &HSTRING::from(&full),
                    Default::default(),
                    Some(&mut info),
                    size_of::<SHFILEINFOW>() as u32,
                    SHGFI_DISPLAYNAME,
                )
            };
            let name = if result != 0 && info.szDisplayName[0] != 0 {
                let end = info.szDisplayName.iter().position(|c| *c == 0).unwrap_or(info.szDisplayName.len());
                String::from_utf16_lossy(&info.szDisplayName[..end])
            } else {
                path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
            };
            Some(Favorite { name, path: full })
        })
        .collect()
}

#[derive(Deserialize)]
struct OneCommanderFavorite {
    #[serde(rename = "FullPath", default)]
    path: String,
    #[serde(rename = "Alias", default)]
    alias: String,
}

/// Keeps the order and the names. A folder listed twice is taken once, "This PC" is already in the sidebar.
fn from_one_commander(bytes: &[u8]) -> Vec<Favorite> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let Ok(entries) = serde_json::from_slice::<Vec<OneCommanderFavorite>>(bytes) else {
        return Vec::new();
    };
    let mut favorites: Vec<Favorite> = Vec::new();
    for entry in entries {
        let path = match entry.path.trim() {
            "" | "\\" => continue,
            "%RecycleBin%" => RECYCLE_BIN.to_owned(),
            path => path.to_owned(),
        };
        let known = |favorite: &Favorite| {
            favorite.path.trim_end_matches('\\').to_lowercase() == path.trim_end_matches('\\').to_lowercase()
        };
        if favorites.iter().any(known) {
            continue;
        }
        let name = match entry.alias.trim() {
            "" => Path::new(&path).file_name().map_or(path.clone(), |name| name.to_string_lossy().into_owned()),
            alias => alias.to_owned(),
        };
        favorites.push(Favorite { name, path });
    }
    favorites
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_preserves_settings() {
        for (json, language) in [
            (r#"{"details":true}"#, None),
            (r#"{"details":true,"language":"unknown"}"#, None),
            (r#"{"details":true,"language":42}"#, None),
            (r#"{"details":true,"language":"ko"}"#, Some(Language::Korean)),
            (r#"{"details":true,"language":"en"}"#, Some(Language::English)),
        ] {
            let settings: Settings = serde_json::from_str(json).unwrap();
            assert!(settings.details);
            assert_eq!(settings.language, language);
            let saved = serde_json::to_string(&settings).unwrap();
            assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), settings);
        }
    }

    #[test]
    fn favourites_of_one_commander_are_taken_over_once_each() {
        let list = r#"[
            {"FullPath":"\\","Alias":"이 PC"},
            {"FullPath":"C:\\Users\\me","Alias":"me"},
            {"FullPath":"%RecycleBin%","Alias":"휴지통"},
            {"FullPath":"c:\\users\\ME\\","Alias":"Home"},
            {"FullPath":"Z:\\자료\\토마토","Alias":""}
        ]"#;
        let favorites = from_one_commander(list.as_bytes());
        let names: Vec<_> = favorites.iter().map(|favorite| favorite.name.as_str()).collect();
        assert_eq!(names, ["me", "휴지통", "토마토"]);
        assert_eq!(favorites[1].path, RECYCLE_BIN);
    }

    #[test]
    fn older_settings_files_still_load() {
        let text = r#"{"look":"dark","sidebar_width":9999,"tabs":[{"upper":{"root":"C:\\","folder":"C:\\work"}}],
            "favorites":[{"path":"C:\\work"},{"name":"nowhere"}],"window":{"left":10,"top":10,"bottom":900}}"#;
        let settings: Settings = serde_json::from_str(text).unwrap();
        let settings = settings.checked();
        assert_eq!(settings.look, Look::Dark);
        assert_eq!(settings.sidebar_width, 420.0);
        assert!(settings.preview);
        assert!(settings.tray);
        assert!(!settings.external_tabs);
        assert!(!settings.resume_tabs);
        assert_eq!((settings.beginning, settings.group), (Beginning::First, Group::None));
        assert_eq!((settings.tabs[0].upper.folder.as_str(), settings.tabs[0].split), ("C:\\work", false));
        assert_eq!(settings.window, None);
        assert_eq!(settings.favorites.len(), 1);
    }
}
