//! One immutable set of words per language. A frame only reads the current choice.
use std::sync::{
    LazyLock,
    atomic::{AtomicUsize, Ordering},
};
use windows::Win32::Globalization::GetUserDefaultUILanguage;

macro_rules! languages {
    ($($variant:ident => $code:ident),+ $(,)?) => {
        $(mod $code;)+

        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Language { $($variant),+ }

        impl Language {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn code(self) -> &'static str {
                match self { $(Self::$variant => stringify!($code)),+ }
            }
            pub fn from_code(code: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|lang| lang.code() == code)
            }
            pub fn words(self) -> &'static Words {
                match self { $(Self::$variant => &$code::WORDS),+ }
            }
        }
    }
}

languages! {
    English => en,
    Korean => ko,
}

static CURRENT: LazyLock<AtomicUsize> =
    LazyLock::new(|| AtomicUsize::new(Language::windows() as usize));

impl Language {
    pub fn windows() -> Self {
        // The low ten bits identify the primary language.
        if unsafe { GetUserDefaultUILanguage() } & 0x3ff == 0x12 {
            Self::Korean
        } else {
            Self::English
        }
    }
    pub fn current() -> Self {
        Self::ALL[CURRENT.load(Ordering::Relaxed)]
    }
    pub fn select(self) {
        CURRENT.store(self as usize, Ordering::Relaxed);
    }
    pub fn display_name(self) -> &'static str {
        self.words().language_name
    }
}

pub fn words() -> &'static Words {
    Language::current().words()
}

pub fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

pub struct Words {
    pub new_name: &'static str,
    pub replace_part: &'static str,
    pub keep_extension: &'static str,
    pub number_example: &'static str,
    pub number_hint: &'static str,
    pub replace_hint: &'static str,
    pub find_part: &'static str,
    pub put_part: &'static str,
    pub check_failed: &'static str,
    pub close_recycle: &'static str,
    pub close_delete: &'static str,
    pub close_move: &'static str,
    pub close_rename: &'static str,
    pub waiting_close: &'static str,
    pub manual_close: &'static str,
    pub save_first: &'static str,
    pub not_closed: &'static str,
    pub no_window: &'static str,
    pub next_program: &'static str,
    pub win_absent: &'static str,
    pub to_drawer: &'static str,
    pub change_many: fn(u64) -> String,
    pub renamed_many: fn(u64) -> String,
    pub held_by: fn(&str) -> String,
    pub go_program: fn(&str) -> String,
    pub language_name: &'static str,
    pub language: &'static str,
    pub items: fn(u64) -> String,
    pub folder_group: &'static str,
    pub date_time: fn(u16, u8, u8, u8, u8, Option<&str>, bool) -> String,
    pub copy_unverified: fn(&str) -> String,
    pub properties_failed: &'static str,
    pub open_failed: &'static str,
    pub missing: &'static str,
    pub changed: &'static str,
    pub denied: &'static str,
    pub in_use: &'static str,
    pub disk_full: &'static str,
    pub invalid_name: &'static str,
    pub name_taken: &'static str,
    pub into_itself: &'static str,
    pub no_recycle: &'static str,
    pub failed: &'static str,
    pub recycle_unknown: &'static str,
    pub copy_possible: fn(&str, &str) -> String,
    pub restore_failed: fn(&str, &str) -> String,
    pub copy_left: fn(&str, &str) -> String,
    pub shell_failed: fn(&str) -> String,
    pub clipboard_busy: &'static str,
    pub clipboard_read: &'static str,
    pub save_tags: &'static str,
    pub save_settings: &'static str,
    pub save_failed: fn(&str) -> String,
    pub parent_opened: fn(&str) -> String,
    pub rename_missing: &'static str,
    pub stopped: &'static str,
    pub failed_count: fn(u64) -> String,
    pub details: &'static str,
    pub undo: &'static str,
    pub copied: fn(u64) -> String,
    pub moved: fn(u64) -> String,
    pub recycled: fn(u64) -> String,
    pub deleted: fn(u64) -> String,
    pub undo_copy: &'static str,
    pub undo_move: &'static str,
    pub undo_recycle: &'static str,
    pub undo_rename: &'static str,
    pub undo_folder: &'static str,
    pub undone: &'static str,
    pub new_folder: &'static str,
    pub copy_path: &'static str,
    pub new_inside: &'static str,
    pub rename: &'static str,
    pub show_hidden: &'static str,
    pub refresh: &'static str,
    pub invalid_chars: &'static str,
    pub tag_exists: &'static str,
    pub enter_path: &'static str,
    pub paths_busy: &'static str,
    pub path_missing: fn(&str) -> String,
    pub in_progress: &'static str,
    pub stop_undo: &'static str,
    pub open_limit: fn(usize) -> String,
    pub path_copied: &'static str,
    pub startup_failed: &'static str,
    pub new_start: fn(&str) -> String,
    pub clipboard_changed: &'static str,
    pub no_files: &'static str,
    pub paste: &'static str,
    pub view_menu: &'static str,
    pub space_map: &'static str,
    pub terminal: &'static str,
    pub terminal_admin: &'static str,
    pub open_code: &'static str,
    pub launch_failed: &'static str,
    pub device_failed: &'static str,
    pub wsl_failed: &'static str,
    pub folder_colour: &'static str,
    pub folder_tones: [&'static str; 8],
    pub original: &'static str,
    pub colour_failed: fn(usize) -> String,
    pub add_favorite: &'static str,
    pub open: &'static str,
    pub show_in_folder: &'static str,
    pub open_tab: &'static str,
    pub open_below: &'static str,
    pub cut: &'static str,
    pub copy: &'static str,
    pub recycle: &'static str,
    /// Beside the mouse while it carries files. The name of the folder takes the place of %1.
    pub move_to: &'static str,
    pub copy_to: &'static str,
    pub tags: &'static str,
    pub properties: &'static str,
    pub windows_properties: &'static str,
    pub property_changed: &'static str,
    pub attributes_changed: &'static str,
    pub changing_attributes: &'static str,
    pub property_type: &'static str,
    pub property_location: &'static str,
    pub property_read_only: &'static str,
    pub property_hidden: &'static str,
    pub files_read_only: &'static str,
    pub property_apply: &'static str,
    pub on_disk: &'static str,
    pub opened_date: &'static str,
    pub opens_with: &'static str,
    pub default_apps: &'static str,
    pub shortcut_target: &'static str,
    pub internet_source: &'static str,
    pub unblock: &'static str,
    pub unblock_confirm: &'static str,
    pub unblock_failed: &'static str,
    pub unblocked: &'static str,
    pub partial_count: &'static str,
    pub file_system: &'static str,
    pub space_used: &'static str,
    pub space_free: &'static str,
    pub capacity: &'static str,
    pub file_various: &'static str,
    pub various_locations: &'static str,
    pub mark_security: &'static str,
    pub windows_menu: &'static str,
    pub no_group: &'static str,
    pub group_extension: &'static str,
    pub group_date: &'static str,
    pub sort_name: &'static str,
    pub sort_modified: &'static str,
    pub sort_size: &'static str,
    pub sort_kind: &'static str,
    pub descending: &'static str,
    pub show_details: &'static str,
    pub select_group: &'static str,
    pub only_group: &'static str,
    pub fold_groups: &'static str,
    pub unfold_groups: &'static str,
    pub make_first: &'static str,
    pub move_top: &'static str,
    pub move_up: &'static str,
    pub move_down: &'static str,
    pub remove_favorite: &'static str,
    pub seconds_left: fn(u64) -> String,
    pub minutes_left: fn(u64, u64) -> String,
    pub hours_left: fn(u64, u64) -> String,
    pub folder: &'static str,
    pub no_extension: &'static str,
    pub today: &'static str,
    pub yesterday: &'static str,
    pub week: &'static str,
    pub month: fn(u16) -> String,
    pub month_year: fn(u16, u16) -> String,
    pub year: fn(u16) -> String,
    pub unknown_date: &'static str,
    pub row: fn(&str) -> String,
    pub sheet_row: fn(&str, &str) -> String,
    pub slide: fn(&str) -> String,
    pub page: fn(&str) -> String,
    pub line: fn(&str) -> String,
    pub drop_changed: &'static str,
    pub read_only: &'static str,
    pub damaged: fn(&str) -> String,
    pub unreadable: fn(&str) -> String,
    pub new_tag: &'static str,
    pub tagged: &'static str,
    pub edit_tag: &'static str,
    pub delete_tag: &'static str,
    pub tag_deleted: fn(&str) -> String,
    pub choose_folder: &'static str,
    pub cancel: &'static str,
    pub create_here: &'static str,
    pub empty_folder: &'static str,
    pub select_all: &'static str,
    pub retry: &'static str,
    pub find_folders: fn(&str) -> String,
    pub find_content: &'static str,
    pub find_names: &'static str,
    pub no_folders: &'static str,
    pub no_content: &'static str,
    pub no_names: &'static str,
    pub no_tags: &'static str,
    pub name: &'static str,
    pub content: &'static str,
    pub names_hint: &'static str,
    pub content_hint: &'static str,
    pub scope: fn(&str) -> String,
    pub choose_title: &'static str,
    pub one_view: &'static str,
    pub tiles: &'static str,
    pub columns: &'static str,
    pub parent_folder: &'static str,
    pub computer: &'static str,
    pub no_drives: &'static str,
    pub split_view: &'static str,
    pub group_hint: &'static str,
    pub extension_hint: &'static str,
    pub date_hint: &'static str,
    pub folder_hint: &'static str,
    pub search_hint: &'static str,
    pub search_folders: &'static str,
    pub search: &'static str,
    pub search_content: &'static str,
    pub close_search: &'static str,
    pub back: &'static str,
    pub forward: &'static str,
    pub close_tab: &'static str,
    pub new_tab: &'static str,
    pub counting: &'static str,
    pub map_total: fn(&str, u64, &str) -> String,
    pub map_files: fn(u64) -> String,
    pub map_rest: fn(&str) -> String,
    pub map_empty: &'static str,
    pub map_count: fn(u64) -> String,
    pub tag_name: &'static str,
    pub create: &'static str,
    pub replace: &'static str,
    pub appearance: &'static str,
    pub system: &'static str,
    pub light: &'static str,
    pub dark: &'static str,
    pub theme: &'static str,
    pub normal: &'static str,
    pub compact: &'static str,
    pub spacing: &'static str,
    pub none: &'static str,
    pub extension: &'static str,
    pub date: &'static str,
    pub group_by: &'static str,
    pub preview: &'static str,
    pub date_size: &'static str,
    pub hidden: &'static str,
    pub startup: &'static str,
    pub first_favorite: &'static str,
    pub last_tabs: &'static str,
    pub start_at: &'static str,
    pub hide_tray: &'static str,
    pub hotkey: &'static str,
    pub start_windows: &'static str,
    pub open_folders: &'static str,
    pub win_e: &'static str,
    pub external_tabs: &'static str,
    pub window_failed: &'static str,
    pub in_explorer: [&'static str; 2],
    pub association_failed: &'static str,
    pub quit: &'static str,
    pub quit_hint: &'static str,
    pub glass: &'static str,
    pub clear: &'static str,
    pub opaque: &'static str,
    pub permanent_only: &'static str,
    pub bypass_bin: &'static str,
    pub delete_one: fn(&str) -> String,
    pub delete_many: fn(u64) -> String,
    pub and_more: fn(&str) -> String,
    pub in_folder: fn(&str) -> String,
    pub mixed_folders: &'static str,
    pub delete_forever: &'static str,
    pub more_failures: fn(usize) -> String,
    pub failures: &'static str,
    pub close: &'static str,
    pub wait_note: &'static str,
    pub close_when_done: &'static str,
    pub stop_work: &'static str,
    pub unfinished: &'static str,
    pub conflict: &'static str,
    pub incoming: &'static str,
    pub existing: &'static str,
    pub newer: fn(&str) -> String,
    pub merge_note: &'static str,
    pub replace_note: &'static str,
    pub no_bin_note: &'static str,
    pub same_time: fn(&str) -> String,
    pub apply_all: &'static str,
    pub merge: &'static str,
    pub keep_both: &'static str,
    pub skip: &'static str,
    pub cancel_all: &'static str,
    pub file: &'static str,
    pub file_type: fn(&str) -> String,
    pub contents: &'static str,
    pub folder_files: fn(u64, u64) -> String,
    pub pixels: &'static str,
    pub length: &'static str,
    pub sheets: &'static str,
    pub sheet_count: fn(usize) -> String,
    pub slides: &'static str,
    pub slide_suffix: &'static str,
    pub pages: &'static str,
    pub page_suffix: &'static str,
    pub taken: &'static str,
    pub camera: &'static str,
    pub modified: &'static str,
    pub created: &'static str,
    pub storage: &'static str,
    pub online_only: &'static str,
    pub add_tags: &'static str,
    pub size: &'static str,
    pub calculate: &'static str,
    pub selected: fn(&str) -> String,
    pub folders: fn(u64) -> String,
    pub files_size: fn(u64, &str) -> String,
    pub map_hint: &'static str,
    pub preview_hint: &'static str,
    pub page_failed: &'static str,
    pub truncated: &'static str,
    pub empty_table: &'static str,
    pub recent: &'static str,
    pub favorites: &'static str,
    pub locations: &'static str,
    pub settings: &'static str,
    pub first_hint: &'static str,
    pub drive_free: fn(&str, &str) -> String,
    pub waiting: &'static str,
    pub free: fn(&str) -> String,
    pub opening: fn(&str) -> String,
    pub enter_content: fn(&str) -> String,
    pub enter_name: fn(&str) -> String,
    pub searching: &'static str,
    pub found: fn(&str, &str) -> String,
    pub found_selected: fn(&str, &str, &str) -> String,
    pub loading: &'static str,
    pub items_status: fn(u64, &str, &str) -> String,
    pub items_selected: fn(u64, &str, &str, &str) -> String,
    pub copying: &'static str,
    pub moving: &'static str,
    pub recycling: &'static str,
    pub deleting: &'static str,
    pub undoing: &'static str,
    pub renaming: &'static str,
    pub creating: &'static str,
    pub progress: fn(&str, &str, &str) -> String,
    pub preparing: &'static str,
    pub paused: &'static str,
    pub asking: &'static str,
    pub resume: &'static str,
    pub pause: &'static str,
    pub stop: &'static str,
    pub unresponsive: &'static str,
    pub clipboard_write: &'static str,
    pub closing_unsaved: &'static str,
    pub hotkey_taken: &'static str,
    pub open_app: &'static str,
    pub exit: &'static str,
    pub clipboard_timeout: &'static str,
    pub crash: &'static str,
    pub log_path: fn(&str) -> String,
    pub archive: &'static str,
    pub local_disk: &'static str,
    pub removable: &'static str,
    pub network: &'static str,
    pub optical: &'static str,
    pub cloud: &'static str,
    pub linked: &'static str,
    pub file_read: &'static str,
    pub too_large: &'static str,
    pub layout_failed: &'static str,
    pub no_pages: &'static str,
    pub protected: &'static str,
    pub unsupported_document: &'static str,
    pub unsupported_preview: &'static str,
    pub preview_stopped: &'static str,
    pub folder_missing: &'static str,
    pub folder_denied: &'static str,
    pub not_ready: &'static str,
    pub offline: &'static str,
    pub folder_read: &'static str,
    pub save: &'static str,
    pub recycle_bin: &'static str,
    pub system_drive: &'static str,
    pub data_drive: &'static str,
    pub backup_drive: &'static str,
    pub shared_drive: &'static str,
    pub font_letters: &'static str,
    pub font_sentence: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_text_and_counts() {
        assert!(
            !include_str!("en.rs")
                .chars()
                .any(|c| matches!(c, '가'..='힣' | 'ㄱ'..='ㅎ' | 'ㅏ'..='ㅣ' | 'ᄀ'..='ᇿ'))
        );
        let en = Language::English.words();
        assert_eq!(
            (en.date_time)(2026, 3, 12, 14, 3, None, false),
            "Mar 12, 2026"
        );
        assert_eq!(
            (en.date_time)(2026, 3, 12, 14, 3, Some(en.today), false),
            "Today 14:03"
        );
        assert_eq!(
            (en.date_time)(2026, 3, 11, 9, 12, Some(en.yesterday), false),
            "Yesterday 09:12"
        );
        assert_eq!((en.items)(1), "1 item");
        assert_eq!((en.items)(2), "2 items");
        assert_eq!((en.folder_files)(1, 0), "1 folder, 0 files");
        assert_eq!((en.folder_files)(2, 1), "2 folders, 1 file");
    }
}
