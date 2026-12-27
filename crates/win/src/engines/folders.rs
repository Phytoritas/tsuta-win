//! The icons of folders everywhere in Windows. Plain folders have one colour, chosen beside the wallpapers, and the
//! folders of the user each their own. They stay while this program is closed.

mod common;
mod desktop;
mod known;
mod places;

use super::personal::{self, Result};
use super::{Engines, News};
use common::Common;
pub use common::{REMOVE as REMOVE_FOLDER_ICONS, SET_UP as SET_UP_FOLDER_ICONS};
pub(super) use desktop::Watch;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tsuta_ui::emblems::Tone;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNE_UPDATEITEM, SHCNF_IDLIST, SHCNF_PATHW, SHChangeNotify};
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, EnumWindows, GetClassNameW, PostMessageW, WM_COMMAND};
use windows::core::{BOOL, HSTRING};

/// Runs as administrator, for this user.
pub fn set_up_folder_icons(user: &str) -> bool {
    Common::here().and_then(|common| common.set_up(user)).is_ok()
}

/// Runs as administrator.
pub fn remove_folder_icons() -> bool {
    Common::here().and_then(|common| common.remove()).is_ok()
}

/// None gives the pictures of Windows back. The answer is false when Windows was not allowed to change them.
fn sync(home: &Path, wanted: Option<Tone>) -> Result<bool> {
    // Removal must still restore the user's icons if the shared installation is damaged.
    let restored = if wanted.is_none() { places::sync(home, None) } else { Ok(false) };
    let common = sync_folders(home, wanted);
    let places = if wanted.is_some() && matches!(common, Ok(Some(_))) { places::sync(home, wanted) } else { restored };
    if let Ok(Some((painted, folders))) = &common {
        if *painted || !folders.is_empty() || !matches!(places, Ok(false)) {
            renew(folders);
        }
    } else if !matches!(places, Ok(false)) {
        renew(&[]);
    }
    places?;
    Ok(common?.is_some())
}

fn sync_folders(home: &Path, wanted: Option<Tone>) -> Result<Option<(bool, Vec<PathBuf>)>> {
    let common = Common::here()?;
    if wanted.is_some() && !common.ready() {
        if !common::ask(common::SET_UP)? {
            return Ok(None);
        }
        if !common.ready() {
            return Err("the folder icons are not ready".into());
        }
    }
    let painted = if common.installed() { common.paint(wanted)? } else { false };
    let icon = common.icon();
    let folders = if wanted.is_some() {
        let mut folders = known::apply(home)?;
        if let Some(desktop) = desktop::place() {
            folders.extend(desktop::apply(home, &desktop, &icon)?);
        }
        folders
    } else {
        [known::restore(home)?, desktop::restore(home, &icon)?].concat()
    };
    Ok(Some((painted, folders)))
}

fn tell(folders: &[PathBuf]) {
    for folder in folders {
        let path = HSTRING::from(folder.as_path());
        unsafe { SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(path.as_ptr().cast()), None) };
    }
}

/// The previews of folders need COM on their own thread. Borrowed from another thread, it ends with that one.
struct Com(bool);

impl Com {
    fn enter() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

/// Only one thread at a time changes the icons.
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Windows forgets the pictures it kept, and every open folder and the desktop ask for them again.
fn renew(folders: &[PathBuf]) {
    tell(folders);
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    let _ = std::process::Command::new("ie4uinit.exe").arg("-show").status();
    refresh_views();
}

/// As with F5. Without it the desktop shows blank papers for its links once Windows has forgotten the pictures.
fn refresh_views() {
    const REFRESH: usize = 0x7103;
    fn class(window: HWND) -> String {
        let mut letters = [0; 64];
        let length = unsafe { GetClassNameW(window, &mut letters) };
        String::from_utf16_lossy(&letters[..length as usize])
    }
    unsafe extern "system" fn inside(window: HWND, _: LPARAM) -> BOOL {
        if class(window) == "SHELLDLL_DefView" {
            let _ = unsafe { PostMessageW(Some(window), WM_COMMAND, WPARAM(REFRESH), LPARAM(0)) };
        }
        true.into()
    }
    unsafe extern "system" fn top(window: HWND, _: LPARAM) -> BOOL {
        if matches!(&*class(window), "Progman" | "WorkerW" | "CabinetWClass") {
            let _ = unsafe { EnumChildWindows(Some(window), Some(inside), LPARAM(0)) };
        }
        true.into()
    }
    let _ = unsafe { EnumWindows(Some(top), LPARAM(0)) };
}

/// Before the program is removed. Without the consent the files stay, with the pictures of Windows in them.
pub fn forget_folder_icons(home: &Path, trial: bool) -> bool {
    if !personal::allowed(!trial) {
        return true;
    }
    let off = personal::write_setting(home, "folder_icons", serde_json::Value::Null).is_ok();
    let back = sync(home, None).is_ok();
    if Common::here().is_ok_and(|common| common.installed()) {
        let _ = common::ask(common::REMOVE);
    }
    back && off
}

impl Engines {
    /// Existing colour choices predate the shell pictures. Catch up without asking for elevation at sign-in.
    pub(super) fn resume_places(&self, tone: Option<Tone>) {
        if tone.is_none() && !places::pending(&self.home) {
            return;
        }
        let (home, latest) = (self.home.clone(), self.folder_icons.clone());
        let number = latest.load(Ordering::Relaxed);
        let work = move || {
            let _turn = turn();
            if latest.load(Ordering::Relaxed) != number {
                return;
            }
            let _com = Com::enter();
            if !matches!(places::sync(&home, tone), Ok(false)) {
                renew(&[]);
            }
        };
        let _ = std::thread::Builder::new().name("shell icons".to_owned()).spawn(work);
    }

    /// Windows may ask the user in between, so this has a thread of its own.
    pub(super) fn dress_folders(&mut self, wanted: Option<Tone>) {
        self.desktop_folders = None;
        let (post, home, latest) = (self.post.clone(), self.home.clone(), self.folder_icons.clone());
        let number = latest.fetch_add(1, Ordering::Relaxed) + 1;
        let work = move || {
            let _turn = turn();
            if latest.load(Ordering::Relaxed) != number {
                return;
            }
            let _com = Com::enter();
            post.put(News::FolderIcons(number, sync(&home, wanted).map_err(|_| ())));
        };
        if std::thread::Builder::new().name("folder icons".to_owned()).spawn(work).is_err() {
            self.post.put(News::FolderIcons(number, Err(())));
        }
    }

    pub(super) fn follow_desktop(&mut self) {
        self.desktop_folders = Watch::start(self.home.clone());
    }
}
