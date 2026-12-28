//! Per-user Windows integration. A transaction covers the changed values and the record of what
//! they replaced. The paths below are fixed. No key to write or delete comes from the record.
use super::registry::{Place, Transaction, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use windows::Win32::Foundation::{E_ACCESSDENIED, E_INVALIDARG};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, REG_BINARY};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::core::Result;

const RECORD: Place = (r"Software\Tsuta Trellis", "Windows integration");
const PATHS: Place = (r"Software\Microsoft\Windows\CurrentVersion\App Paths\tsuta-trellis.exe", "");
const RUN: Place = (r"Software\Microsoft\Windows\CurrentVersion\Run", "Tsuta Trellis");
const APPROVED: Place = (r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run", "Tsuta Trellis");
const SHORTCUT: &str = r"Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command";
const VERB: &str = "Tsuta.Trellis";
const FOLDERS: &[Place] = &[
    (r"Software\Classes\Directory\shell", ""),
    (r"Software\Classes\Directory\shell\Tsuta.Trellis", ""),
    (r"Software\Classes\Directory\shell\Tsuta.Trellis", "MultiSelectModel"),
    (r"Software\Classes\Directory\shell\Tsuta.Trellis\command", ""),
    (r"Software\Classes\Drive\shell", ""),
    (r"Software\Classes\Drive\shell\Tsuta.Trellis", ""),
    (r"Software\Classes\Drive\shell\Tsuta.Trellis", "MultiSelectModel"),
    (r"Software\Classes\Drive\shell\Tsuta.Trellis\command", ""),
];

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum Setting {
    Folders,
    WinE,
    Login,
    Paths,
}

use Setting::*;

const ALL: [Setting; 4] = [Folders, WinE, Login, Paths];

impl Setting {
    fn places(self) -> &'static [Place] {
        match self {
            Folders => FOLDERS,
            WinE => &[(SHORTCUT, ""), (SHORTCUT, "DelegateExecute")],
            Login => &[RUN, APPROVED],
            Paths => &[PATHS],
        }
    }

    fn values(self, program: &str) -> Vec<Option<Value>> {
        let text = |value: &str| Some(Value::text(value));
        match self {
            Folders => {
                // A single-selection verb avoids a process per folder for a large selection.
                let command = format!("\"{program}\" \"%1\"");
                [VERB, "Tsuta Trellis", "Single", &command].into_iter().cycle().take(8).map(text).collect()
            }
            WinE => vec![text(&format!("\"{program}\" --new-window")), text("")],
            Login => vec![text(&format!("\"{program}\" --tray")), None],
            Paths => vec![text(program)],
        }
    }
}

/// Upgrade only the exact command installed by earlier versions, keeping the original backup.
fn previous_shortcut(place: Place, program: &str, value: Option<&Value>) -> bool {
    place == (SHORTCUT, "") && value == Some(&Value::text(&format!("\"{program}\" --new-tab")))
}

#[derive(Default, Deserialize, Serialize)]
struct Record {
    saved: BTreeMap<Setting, Saved>,
    made: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct Saved {
    program: String,
    before: Vec<Option<Value>>,
}

impl Record {
    fn read(tx: &Transaction) -> Result<Self> {
        let Some(value) = tx.read(RECORD)? else { return Ok(Self::default()) };
        let record: Self = serde_json::from_slice(&value.1).map_err(|_| E_INVALIDARG)?;
        if value.0 != REG_BINARY.0 || record.saved.iter().any(|(setting, saved)| saved.before.len() != setting.places().len()) {
            return Err(E_INVALIDARG.into());
        }
        Ok(record)
    }

    fn write(&mut self, tx: &Transaction) -> Result<()> {
        let previous = tx.read(RECORD)?;
        if self.saved.is_empty() && previous.is_some() {
            tx.write(RECORD, None, &mut self.made)?;
        }
        // Only prune empty keys that Trellis made. Leave every foreign value and subkey alone.
        for index in (0..self.made.len()).rev() {
            let path = &self.made[index];
            let known = std::iter::once(&RECORD)
                .chain(ALL.iter().flat_map(|s| s.places()))
                .any(|(key, _)| *key == path || key.strip_prefix(path).is_some_and(|rest| rest.starts_with('\\')));
            if !known || tx.remove_if_empty(path)? {
                self.made.remove(index);
            }
        }
        if !self.saved.is_empty() {
            tx.create(RECORD.0, &mut self.made)?;
            let value = Value(REG_BINARY.0, serde_json::to_vec(self).map_err(|_| E_INVALIDARG)?);
            if previous.as_ref() != Some(&value) {
                tx.write(RECORD, Some(&value), &mut self.made)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Change {
    Set(Setting, bool),
    Renew,
    Forget,
}

struct Windows {
    root: HKEY,
    program: String,
}

impl Windows {
    fn here() -> Result<Self> {
        // Neither a trial nor a capture may touch the Windows settings of the person running it.
        if super::trial() {
            return Err(E_ACCESSDENIED.into());
        }
        let program = std::env::current_exe().ok().and_then(|p| p.into_os_string().into_string().ok()).ok_or(E_INVALIDARG)?;
        Ok(Self { root: HKEY_CURRENT_USER, program })
    }

    fn active(&self, setting: Setting) -> Result<bool> {
        let tx = Transaction::begin(self.root)?;
        for (&place, expected) in setting.places().iter().zip(setting.values(&self.program)) {
            let current = tx.read(place)?;
            if place == APPROVED {
                let disabled = current.is_some_and(|v| v.0 == REG_BINARY.0 && v.1.first().is_some_and(|byte| byte & 1 != 0));
                return Ok(!disabled);
            }
            if current != expected && !previous_shortcut(place, &self.program, current.as_ref()) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn change(&self, change: Change) -> Result<()> {
        let tx = Transaction::begin(self.root)?;
        let mut record = Record::read(&tx)?;
        let mut notify = false;
        for setting in ALL {
            if matches!(change, Change::Set(asked, _) if setting != asked) {
                continue;
            }
            let changed = self.apply(&tx, &mut record, setting, change)?;
            notify |= changed && matches!(setting, Folders | WinE);
        }
        record.write(&tx)?;
        tx.commit()?;
        if notify && self.root == HKEY_CURRENT_USER {
            unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
        }
        Ok(())
    }

    fn apply(&self, tx: &Transaction, record: &mut Record, setting: Setting, change: Change) -> Result<bool> {
        let places = setting.places();
        let mut saved = record.saved.remove(&setting);
        let recorded = saved.is_some();
        if !recorded && matches!(setting, Folders | WinE) && !matches!(change, Change::Set(_, true)) {
            return Ok(false);
        }
        let current = places.iter().map(|&p| tx.read(p)).collect::<Result<Vec<_>>>()?;
        // Earlier Trellis versions left only their exact App Paths and Run strings.
        if saved.is_none()
            && matches!(setting, Paths | Login)
            && let Some(program) = legacy(setting, current[0].as_ref())
        {
            saved = Some(Saved { program, before: vec![None; places.len()] });
        }
        let take = matches!(change, Change::Set(_, true));
        let remove = matches!(change, Change::Forget | Change::Set(_, false));
        if let Some(old) = &saved {
            if old.program != self.program && (remove || !matches!(Path::new(&old.program).try_exists(), Ok(false))) {
                if take {
                    return Err(E_ACCESSDENIED.into());
                }
                if recorded {
                    record.saved.insert(setting, saved.unwrap());
                }
                return Ok(false);
            }
        } else if !take && (remove || setting != Paths || current[0].is_some()) {
            return Ok(false);
        }

        let installing = saved.is_none();
        let mut saved = saved.unwrap_or_else(|| Saved { program: self.program.clone(), before: current.clone() });
        let was = setting.values(&saved.program);
        let new = setting.values(&self.program);
        let mut changed = false;
        for (index, &place) in places.iter().enumerate() {
            // The Task Manager flag follows its Run entry. Never clear a different program's flag.
            let ours = if place == APPROVED {
                current[0] == was[0]
            } else {
                current[index] == was[index] || previous_shortcut(place, &saved.program, current[index].as_ref())
            };
            if !ours && !installing {
                if !take {
                    continue;
                }
                // Explicitly taking it back after a change must restore the newer choice next time.
                saved.before[index].clone_from(&current[index]);
            }
            let next = if remove { &saved.before[index] } else { &new[index] };
            if place == APPROVED && matches!(change, Change::Renew) {
                continue;
            }
            if current[index] != *next {
                tx.write(place, next.as_ref(), &mut record.made)?;
                changed = true;
            }
        }
        if !remove {
            saved.program.clone_from(&self.program);
            record.saved.insert(setting, saved);
        }
        Ok(changed)
    }
}

fn legacy(setting: Setting, value: Option<&Value>) -> Option<String> {
    let value = value?.string()?;
    let program = match setting {
        Login => value.strip_prefix('"')?.strip_suffix("\" --tray")?,
        Paths => &value,
        _ => return None,
    };
    let path = Path::new(program);
    (path.is_absolute() && path.file_name()?.eq_ignore_ascii_case("tsuta-trellis.exe")).then(|| program.to_owned())
}

pub fn make_known() {
    if let Ok(windows) = Windows::here() {
        let _ = windows.change(Change::Renew);
    }
}

pub fn active(setting: Setting) -> bool {
    Windows::here().and_then(|windows| windows.active(setting)).unwrap_or(false)
}

pub fn set(setting: Setting, on: bool) -> Result<()> {
    let windows = Windows::here()?;
    windows.change(Change::Set(setting, on))?;
    if windows.active(setting)? != on {
        return Err(E_ACCESSDENIED.into());
    }
    Ok(())
}

pub fn forget() -> Result<()> {
    let settings = Windows::here()?.change(Change::Forget);
    let colours = super::colours::forget();
    settings.and(colours)
}

pub fn starts_with_windows() -> bool {
    active(Login)
}

pub fn start_with_windows(on: bool) -> Result<()> {
    set(Login, on)
}

#[cfg(test)]
mod tests;
