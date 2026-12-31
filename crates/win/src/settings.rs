//! What the user chose, and the folder everything is kept in.

use crate::notes::Notes;
use crate::scenery::Scenery;
use crate::updates::Updates;
use crate::weather::City;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use trellis_words::Language;
use tsuta_ui::emblems::Tone;
use tsuta_ui::store::Store;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    /// As Windows is.
    #[default]
    Follow,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub windows_colours: bool,
    /// None for the language of Windows.
    pub language: Option<String>,
    /// The weather is asked for only after a city was chosen.
    pub city: Option<City>,
    pub calendar: Option<crate::calendars::Destination>,
    pub gauges: bool,
    /// Explicit choices only. Other tray icons follow Windows.
    pub tray_pins: Vec<String>,
    pub tray_hidden: Vec<String>,
    /// Bars with windows, clock and bell on the other monitors.
    pub slim_bars: bool,
    pub record_day: bool,
    /// The taskbar of Windows is hidden as long as this program runs.
    pub instead: bool,
    /// Win+N and Win+A follow the bar when it replaces the taskbar.
    pub notification_shortcuts: bool,
    pub group_alt_tab: bool,
    pub snap: bool,
    pub desktop_menu: bool,
    pub switch_this_monitor: bool,
    /// GitHub is asked once a day for a newer version.
    pub update_news: bool,
    /// The card of the first start was answered.
    pub welcomed: bool,
    /// None until something was changed.
    pub scenery: Option<Scenery>,
    pub wallpaper: bool,
    /// The colour of plain folders in Windows. None for the icons of Windows.
    pub folder_icons: Option<Tone>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            theme: ThemeChoice::Follow,
            windows_colours: false,
            language: None,
            city: None,
            calendar: None,
            gauges: true,
            tray_pins: Vec::new(),
            tray_hidden: Vec::new(),
            slim_bars: true,
            record_day: false,
            instead: false,
            notification_shortcuts: true,
            group_alt_tab: true,
            snap: true,
            desktop_menu: true,
            switch_this_monitor: false,
            update_news: true,
            welcomed: false,
            scenery: None,
            wallpaper: false,
            folder_icons: None,
        }
    }
}

pub(crate) const SETTINGS: &str = "settings.json";
const NOTES: &str = "notes.json";
const UPDATES: &str = "updates.json";

/// The settings and notes on the disk. They are written by a thread of their own.
pub struct Files {
    store: Store,
    beside: Option<bool>,
}

impl Files {
    pub fn open(home: &Path, failed: impl Fn() + Send + 'static) -> (Files, Settings, Notes) {
        let mut store = Store::open(Some(home.to_owned()), move |_| failed());
        let settings: Settings = store.read(SETTINGS).unwrap_or_default();
        let notes = store.read(NOTES).unwrap_or_default();
        if let Some(language) = settings.language.as_deref().and_then(Language::from_code) {
            language.select();
        }
        let beside = tsuta_shell::desktop::active().then_some(settings.instead);
        (Files { store, beside }, settings, notes)
    }

    /// Sentences about files that could not be read.
    pub fn troubles(&mut self) -> Vec<String> {
        std::mem::take(&mut self.store.troubles)
    }

    pub fn download_folders(&mut self) -> std::collections::HashMap<String, PathBuf> {
        self.store.read("download-folders.json").unwrap_or_default()
    }
    pub fn keep_folders(&self, folders: &std::collections::HashMap<String, PathBuf>) {
        self.store.write("download-folders.json", folders.clone());
    }

    pub fn updates(&mut self) -> Updates {
        self.store.read(UPDATES).unwrap_or_default()
    }

    pub fn keep_updates(&self, updates: &Updates) {
        self.store.write(UPDATES, updates.clone());
    }

    pub fn keep_settings(&self, settings: &Settings) {
        let mut saved = settings.clone();
        if let Some(instead) = self.beside {
            saved.instead = instead;
        }
        self.store.write(SETTINGS, saved);
    }

    pub fn keep_notes(&self, notes: &Notes) {
        self.store.write(NOTES, notes.clone());
    }

    /// Waits until everything is on the disk.
    pub fn finish(&self) -> bool {
        self.store.flush(Duration::from_secs(3))
    }
}

/// TSUTA_HOME, or the folder of the program below the local data of the user.
pub fn home() -> PathBuf {
    let own = |name| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    own("TSUTA_HOME").unwrap_or_else(|| own("LOCALAPPDATA").unwrap_or_else(std::env::temp_dir).join("Tsuta Win"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_notes_come_back() {
        let home = std::env::temp_dir().join(format!("tsuta-win-settings-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let (files, mut settings, mut notes) = Files::open(&home, || {});
        assert_eq!((settings.clone(), notes.todos.len()), (Settings::default(), 0));
        settings.gauges = false;
        settings.wallpaper = true;
        settings.folder_icons = Some(Tone::Plum);
        settings.windows_colours = true;
        settings.notification_shortcuts = false;
        settings.group_alt_tab = false;
        settings.snap = false;
        settings.desktop_menu = false;
        settings.switch_this_monitor = true;
        settings.update_news = false;
        settings.city = Some(crate::weather::CITIES[0].city());
        notes.add_todo("종이 두께 묻기", 42);
        files.keep_settings(&settings);
        files.keep_notes(&notes);
        assert!(files.finish());
        drop(files);
        // A file of an older version lacks some lines.
        let (files, read, kept) = Files::open(&home, || {});
        assert_eq!((read, kept), (settings, notes));
        drop(files);
        // One of a newer version has some more.
        let short: Settings = serde_json::from_str(r#"{"theme":"dark","of_tomorrow":[1]}"#).unwrap();
        assert!(short.update_news);
        assert!(!short.wallpaper);
        assert!(short.folder_icons.is_none());
        assert!(!short.windows_colours);
        assert!(short.notification_shortcuts);
        assert!(short.group_alt_tab && !short.switch_this_monitor);
        assert!(short.snap);
        assert!(short.desktop_menu);
        assert_eq!((short.theme, short.gauges), (ThemeChoice::Dark, true));
        std::fs::remove_dir_all(&home).unwrap();
    }
}
