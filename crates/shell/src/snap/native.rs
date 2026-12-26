//! Borrow the session switch. Record its original value before the first change.

use crate::bars::taskbar;
use crate::{store, windows::Process};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{E_FAIL, ERROR_ALREADY_EXISTS};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Result};

pub(crate) fn allowed() -> bool {
    !cfg!(test)
        && std::env::var_os("TSUTA_HOME").is_none()
        && !std::env::args_os().any(|arg| arg == "--trial")
}

/// WINARRANGING controls both docking and snap sizing. No profile write.
fn read() -> Result<bool> {
    let mut on = BOOL::default();
    unsafe {
        SystemParametersInfoW(
            SPI_GETWINARRANGING,
            0,
            Some((&raw mut on).cast()),
            Default::default(),
        )?;
    }
    Ok(on.as_bool())
}

fn set(on: bool) -> Result<()> {
    if read()? != on {
        // Build 26100 also reads uiParam. A successful call alone does not prove the change.
        let value = on.then_some(std::ptr::without_provenance_mut(1));
        unsafe {
            SystemParametersInfoW(
                SPI_SETWINARRANGING,
                u32::from(on),
                value,
                Default::default(),
            )?;
        }
        if read()? != on {
            return Err(E_FAIL.into());
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Note {
    owner: (u32, u64),
    original: bool,
}

impl Note {
    fn wanted(self, active: bool) -> bool {
        self.original && !active
    }
}

/// The lock also guards the short handover between the watcher and a new bar.
pub(super) struct Native {
    home: PathBuf,
    note: Note,
    active: bool,
}

impl Native {
    pub fn begin(home: PathBuf, standalone: bool) -> Result<Self> {
        std::fs::create_dir_all(&home)?;
        let process = std::process::id();
        let started = Process::open(process)
            .and_then(|p| p.started())
            .ok_or(E_FAIL)?;
        // On a live change the bar thread may still be starting the watcher.
        let _lock = (0..60)
            .find_map(|attempt| {
                if attempt != 0 {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                // The desktop's own watcher is already armed. No Explorer
                // taskbar was borrowed, so there is no taskbar.json.
                if !standalone
                    && !crate::desktop::active()
                    && !taskbar::watching(&home, process, started)
                {
                    return None;
                }
                taskbar::handover(&home).ok()
            })
            .ok_or(E_FAIL)?;
        let file = home.join("snap.json");
        if file.try_exists()? {
            let old = store::load::<Note>(&file).ok_or(E_FAIL)?;
            if Process::open(old.owner.0).and_then(|p| p.started()) == Some(old.owner.1) {
                return Err(ERROR_ALREADY_EXISTS.to_hresult().into());
            }
            set(old.original)?;
        }
        let note = Note {
            owner: (process, started),
            original: read()?,
        };
        if standalone && !crate::desktop::active() {
            // The shell example runs without a replacement bar.
            taskbar::watch(&home, process, started)?;
        }
        store::save(&file, &note)?;
        Ok(Self {
            home,
            note,
            active: false,
        })
    }

    pub fn switch(&mut self, active: bool) -> Result<()> {
        if active != self.active {
            set(self.note.wanted(active))?;
            self.active = active;
        }
        Ok(())
    }

    pub fn active(&self) -> bool {
        self.active
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // A watcher will retry after a failed read-back or failed removal.
        let file = self.home.join("snap.json");
        if store::load::<Note>(&file) == Some(self.note) && set(self.note.original).is_ok() {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Only the dead process's watcher, the next start and uninstall may take over its note.
pub(crate) fn recover(home: &Path, owner: Option<(u32, u64)>) -> bool {
    !allowed() || finish(home, owner, |original| set(original).is_ok())
}

fn finish(home: &Path, owner: Option<(u32, u64)>, apply: impl FnOnce(bool) -> bool) -> bool {
    let file = home.join("snap.json");
    if !file.exists() {
        return true;
    }
    let Ok(_lock) = taskbar::handover(home) else {
        return false;
    };
    let Some(note) = store::load::<Note>(&file) else {
        return !file.exists();
    };
    if owner.is_some_and(|owner| note.owner != owner) {
        return true;
    }
    if Process::open(note.owner.0).and_then(|p| p.started()) == Some(note.owner.1) {
        return false;
    }
    apply(note.original) && std::fs::remove_file(file).is_ok()
}

#[test]
fn pausing_and_leaving_keep_a_users_disabled_setting() {
    for original in [true, false] {
        let note = Note {
            owner: (1, 2),
            original,
        };
        assert!(!note.wanted(true));
        assert_eq!(note.wanted(false), original);
    }
}

#[test]
fn only_a_dead_owners_watcher_restores_and_a_failed_readback_keeps_the_note() {
    let folder = crate::store::TestFolder::new("snap-owner");
    let file = folder.0.join("snap.json");
    let process = std::process::id();
    let started = Process::open(process).unwrap().started().unwrap();
    let live = Note {
        owner: (process, started),
        original: false,
    };
    store::save(&file, &live).unwrap();
    assert!(!finish(&folder.0, None, |_| panic!("still running")));
    let old = Note {
        owner: (process, started - 1),
        original: true,
    };
    store::save(&file, &old).unwrap();
    assert!(finish(&folder.0, Some(live.owner), |_| panic!(
        "wrong watcher"
    )));
    assert!(!finish(&folder.0, Some(old.owner), |_| false));
    assert_eq!(store::load::<Note>(&file), Some(old));
    assert!(finish(&folder.0, None, |on| on));
    assert!(!file.exists());
}
