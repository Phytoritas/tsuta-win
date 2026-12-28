use super::*;
use std::sync::{Mutex, MutexGuard};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR};

struct Trial {
    root: HKEY,
    path: HSTRING,
    _turn: MutexGuard<'static, ()>,
}

impl Trial {
    fn new() -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|error| error.into_inner());
        let path = HSTRING::from(format!(r"Software\Tsuta Test\Trellis {}", std::process::id()));
        let mut root = HKEY::default();
        let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &path,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_ALL_ACCESS,
                None,
                &mut root,
                Some(&mut disposition),
            )
            .ok()
            .unwrap();
        }
        assert_eq!(disposition, REG_CREATED_NEW_KEY);
        Self { root, path, _turn: turn }
    }

    fn here(&self) -> Windows {
        Windows { root: self.root, program: std::env::current_exe().unwrap().to_str().unwrap().to_owned() }
    }

    fn read(&self, place: Place) -> Option<Value> {
        Transaction::begin(self.root).unwrap().read(place).unwrap()
    }

    fn put(&self, place: Place, value: &Value) {
        let tx = Transaction::begin(self.root).unwrap();
        tx.write(place, Some(value), &mut Vec::new()).unwrap();
        tx.commit().unwrap();
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.root).ok().unwrap();
            RegDeleteTreeW(HKEY_CURRENT_USER, &self.path).ok().unwrap();
        }
    }
}

#[test]
fn an_interrupted_change_or_unreadable_record_cannot_leave_part_of_a_switch() -> Result<()> {
    let trial = Trial::new();
    let here = trial.here();
    let old = Value::text("previous");
    trial.put(FOLDERS[0], &old);
    {
        let tx = Transaction::begin(trial.root)?;
        let mut record = Record::default();
        here.apply(&tx, &mut record, Folders, Change::Set(Folders, true))?;
        assert_eq!(tx.read(FOLDERS[0])?, Some(Value::text(VERB)));
        // Leave without committing, as when writing the record failed.
    }
    assert_eq!(trial.read(FOLDERS[0]), Some(old.clone()));
    assert!(trial.read(FOLDERS[3]).is_none());
    trial.put(RECORD, &Value(REG_BINARY.0, vec![0xFF]));
    assert!(here.change(Change::Set(Folders, true)).is_err());
    assert_eq!(trial.read(FOLDERS[0]), Some(old));
    Ok(())
}

#[test]
fn both_choices_are_opt_in_independent_and_reversible() -> Result<()> {
    let trial = Trial::new();
    let here = trial.here();
    here.change(Change::Renew)?;
    assert!(here.active(Paths)?);
    for setting in [Folders, WinE, Login] {
        assert!(!here.active(setting)?);
        here.change(Change::Set(setting, true))?;
        assert!(here.active(setting)?);
        here.change(Change::Set(setting, false))?;
        assert!(!here.active(setting)?);
        for &place in setting.places() {
            assert!(trial.read(place).is_none());
        }
    }
    here.change(Change::Forget)?;
    here.change(Change::Forget)?;
    assert!(trial.read(RECORD).is_none());
    assert!(trial.read(PATHS).is_none());
    let mut keys = 0;
    unsafe { RegQueryInfoKeyW(trial.root, None, None, None, Some(&mut keys), None, None, None, None, None, None, None).ok()? };
    assert_eq!(keys, 0);
    Ok(())
}

#[test]
fn preserves_the_old_choice_and_any_newer_one_byte_for_byte() -> Result<()> {
    let trial = Trial::new();
    let here = trial.here();
    let former = Value::text("other");
    let later = Value::text("newer");
    let mut expanded = Value::text(r#""%LocalAppData%\elsewhere.exe" "%1""#);
    expanded.0 = REG_EXPAND_SZ.0;
    let empty = Value(REG_BINARY.0, vec![]);
    trial.put(FOLDERS[0], &former);
    trial.put(FOLDERS[4], &former);
    trial.put((SHORTCUT, ""), &expanded);
    trial.put((SHORTCUT, "DelegateExecute"), &empty);
    for setting in [Folders, WinE] {
        here.change(Change::Set(setting, true))?;
        here.change(Change::Set(setting, true))?;
    }
    trial.put(FOLDERS[0], &later);
    trial.put((FOLDERS[3].0, "Another value"), &later);
    assert!(!here.active(Folders)?);
    here.change(Change::Renew)?;
    assert_eq!(trial.read(FOLDERS[0]), Some(later.clone()));
    here.change(Change::Set(Folders, true))?;
    here.change(Change::Set(Folders, false))?;
    assert_eq!(trial.read(FOLDERS[0]), Some(later.clone()));
    assert_eq!(trial.read(FOLDERS[4]), Some(former));
    assert_eq!(trial.read((FOLDERS[3].0, "Another value")), Some(later.clone()));
    here.change(Change::Set(WinE, false))?;
    assert_eq!(trial.read((SHORTCUT, "")), Some(expanded));
    assert_eq!(trial.read((SHORTCUT, "DelegateExecute")), Some(empty));
    here.change(Change::Set(WinE, true))?;
    trial.put((SHORTCUT, ""), &later);
    assert!(!here.active(WinE)?);
    here.change(Change::Forget)?;
    here.change(Change::Forget)?;
    assert_eq!(trial.read((SHORTCUT, "")), Some(later));
    Ok(())
}

#[test]
fn win_e_only_upgrades_the_exact_legacy_command_and_keeps_its_backup() -> Result<()> {
    let trial = Trial::new();
    let here = trial.here();
    let previous = Value::text("another program");
    trial.put((SHORTCUT, ""), &previous);
    here.change(Change::Set(WinE, true))?;
    trial.put((SHORTCUT, ""), &Value::text(&format!("\"{}\" --new-tab", here.program)));
    assert!(here.active(WinE)?);
    here.change(Change::Renew)?;
    assert_eq!(trial.read((SHORTCUT, "")), Some(Value::text(&format!("\"{}\" --new-window", here.program))));
    here.change(Change::Forget)?;
    assert_eq!(trial.read((SHORTCUT, "")), Some(previous));
    Ok(())
}

#[test]
fn only_a_move_renews_owned_commands() -> Result<()> {
    let trial = Trial::new();
    let here = trial.here();
    let old = Windows { root: trial.root, program: format!(r"{}\gone\tsuta-trellis.exe", here.program) };
    let second = Windows { root: trial.root, program: format!(r"{}\other\tsuta-trellis.exe", here.program) };
    old.change(Change::Renew)?;
    for setting in [Folders, WinE, Login] {
        old.change(Change::Set(setting, true))?;
    }
    let foreign = Value::text("other");
    trial.put(FOLDERS[0], &foreign);
    here.change(Change::Renew)?;
    assert_eq!(trial.read(FOLDERS[0]), Some(foreign));
    assert_eq!(trial.read(FOLDERS[3]), Folders.values(&here.program)[3]);
    second.change(Change::Renew)?;
    assert!(second.change(Change::Set(WinE, true)).is_err());
    second.change(Change::Forget)?;
    for setting in [WinE, Paths, Login] {
        assert!(here.active(setting)?);
    }
    let disabled = Value(REG_BINARY.0, vec![3; 12]);
    trial.put(APPROVED, &disabled);
    here.change(Change::Renew)?;
    assert!(!here.active(Login)?);
    here.change(Change::Forget)?;
    for place in [PATHS, RUN, APPROVED, RECORD, FOLDERS[3]] {
        assert!(trial.read(place).is_none());
    }
    Ok(())
}

#[test]
fn forgetting_an_unrelated_copy_never_adopts_it() -> Result<()> {
    let trial = Trial::new();
    let here = trial.here();
    let owner = r"C:\Other\tsuta-trellis.exe";
    let other = Value::text(owner);
    trial.put(PATHS, &other);
    trial.put(RUN, Login.values(owner)[0].as_ref().unwrap());
    here.change(Change::Forget)?;
    here.change(Change::Forget)?;
    assert!(trial.read(RECORD).is_none());
    assert_eq!(trial.read(PATHS), Some(other));
    assert_eq!(trial.read(RUN), Login.values(owner)[0]);
    Ok(())
}

#[test]
fn unrelated_startup_and_program_paths_survive() -> Result<()> {
    let trial = Trial::new();
    let here = trial.here();
    let other = Value::text(r"C:\elsewhere.exe");
    let flag = Value(REG_BINARY.0, vec![3; 12]);
    trial.put(PATHS, &other);
    trial.put(RUN, &other);
    trial.put(APPROVED, &flag);
    here.change(Change::Renew)?;
    assert!(!here.active(Paths)?);
    assert!(!here.active(Login)?);
    here.change(Change::Set(Login, true))?;
    here.change(Change::Forget)?;
    assert_eq!(trial.read(PATHS), Some(other.clone()));
    assert_eq!(trial.read(RUN), Some(other));
    assert_eq!(trial.read(APPROVED), Some(flag));
    Ok(())
}
