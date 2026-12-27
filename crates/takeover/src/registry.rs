//! Raw values keep the type, expansion rules and even the original terminating bytes.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Registry::*;
use windows::core::HSTRING;

const RECORD: &str = r"Software\Tsuta Win\Components";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Value(u32, Vec<u8>);

impl Value {
    pub(crate) fn text(s: &str) -> Self {
        Self(REG_SZ.0, s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect())
    }

    pub(crate) fn as_text(&self) -> Option<String> {
        let (pairs, tail) = self.1.as_chunks::<2>();
        if self.0 != REG_SZ.0 || !tail.is_empty() {
            return None;
        }
        let words: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
        String::from_utf16(words.strip_suffix(&[0])?).ok().filter(|s| !s.contains('\0'))
    }

    pub(crate) fn dword(value: u32) -> Self {
        Self(REG_DWORD.0, value.to_le_bytes().to_vec())
    }

    pub(crate) fn empty() -> Self {
        Self(REG_NONE.0, vec![])
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn open(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> io::Result<Option<Self>> {
        let mut key = HKEY::default();
        match unsafe { RegOpenKeyExW(root, &HSTRING::from(path), None, access | KEY_WOW64_64KEY, &mut key) } {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
            other => {
                other.ok()?;
                Ok(Some(Self(key)))
            }
        }
    }

    fn write(root: HKEY, path: &str, name: &str, value: Option<&Value>) -> io::Result<Option<Self>> {
        let name = HSTRING::from(name);
        let rights = KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY;
        if let Some(Value(kind, data)) = value {
            let mut key = HKEY::default();
            unsafe {
                RegCreateKeyExW(root, &HSTRING::from(path), None, None, REG_OPTION_NON_VOLATILE, rights, None, &mut key, None)
                    .ok()?;
                let key = Self(key);
                RegSetValueExW(key.0, &name, None, REG_VALUE_TYPE(*kind), Some(data)).ok()?;
                Ok(Some(key))
            }
        } else if let Some(key) = Self::open(root, path, rights)? {
            let result = unsafe { RegDeleteValueW(key.0, &name) };
            if result != ERROR_FILE_NOT_FOUND {
                result.ok()?;
            }
            Ok(Some(key))
        } else {
            Ok(None)
        }
    }
}

pub(crate) fn read(root: HKEY, path: &str, name: &str) -> io::Result<Option<Value>> {
    let Some(key) = Key::open(root, path, KEY_QUERY_VALUE)? else { return Ok(None) };
    let (mut kind, mut size) = (REG_VALUE_TYPE::default(), 0);
    let name = HSTRING::from(name);
    unsafe {
        match RegQueryValueExW(key.0, &name, None, Some(&mut kind), None, Some(&mut size)) {
            ERROR_FILE_NOT_FOUND => return Ok(None),
            other => other.ok()?,
        }
        let mut data = vec![0; size as usize];
        RegQueryValueExW(key.0, &name, None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut size)).ok()?;
        data.truncate(size as usize);
        Ok(Some(Value(kind.0, data)))
    }
}

pub(crate) fn load<T: DeserializeOwned + Default>(root: HKEY) -> io::Result<T> {
    match read(root, RECORD, "State")? {
        None => Ok(T::default()),
        Some(Value(kind, data)) if kind == REG_BINARY.0 => Ok(serde_json::from_slice(&data)?),
        Some(_) => Err(io::ErrorKind::InvalidData.into()),
    }
}

pub(crate) fn save<T: Serialize>(root: HKEY, record: Option<&T>) -> io::Result<()> {
    let data = record.map(serde_json::to_vec).transpose()?.map(|v| Value(REG_BINARY.0, v));
    if let Some(key) = Key::write(root, RECORD, "State", data.as_ref())? {
        unsafe { RegFlushKey(key.0) }.ok()?;
    }
    if data.is_none() {
        remove_if_empty(root, RECORD);
    }
    Ok(())
}

fn remove_if_empty(root: HKEY, path: &str) {
    let Ok(Some(key)) = Key::open(root, path, KEY_READ) else { return };
    let (mut keys, mut values) = (0, 0);
    let result = unsafe {
        RegQueryInfoKeyW(key.0, None, None, None, Some(&mut keys), None, None, Some(&mut values), None, None, None, None)
    };
    if result.is_ok() && keys == 0 && values == 0 {
        let _ = unsafe { RegDeleteKeyExW(root, &HSTRING::from(path), KEY_WOW64_64KEY.0, None) };
    }
}

/// One write-ahead entry. Repeating either half, including after interruption, is safe.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Edit {
    pub(crate) path: String,
    pub(crate) name: String,
    before: Option<Value>,
    absent: Vec<String>,
    pub(crate) after: Value,
}

impl Edit {
    pub(crate) fn prepare(root: HKEY, path: &str, name: &str, after: Value) -> io::Result<Self> {
        let mut absent = Vec::new();
        let mut at = path;
        while Key::open(root, at, KEY_QUERY_VALUE)?.is_none() {
            absent.push(at.to_owned());
            let Some((parent, _)) = at.rsplit_once('\\') else { break };
            at = parent;
        }
        Ok(Self { path: path.into(), name: name.into(), before: read(root, path, name)?, absent, after })
    }

    pub(crate) fn applied(&self, root: HKEY) -> io::Result<bool> {
        Ok(read(root, &self.path, &self.name)?.as_ref() == Some(&self.after))
    }

    pub(crate) fn apply(&self, root: HKEY) -> io::Result<()> {
        let current = read(root, &self.path, &self.name)?;
        if current.as_ref() == Some(&self.after) {
            return Ok(());
        }
        if current != self.before {
            return Err(io::Error::other("Another program changed this setting"));
        }
        Key::write(root, &self.path, &self.name, Some(&self.after))?;
        Ok(())
    }

    pub(crate) fn restore(&self, root: HKEY) -> io::Result<()> {
        if self.applied(root)? {
            Key::write(root, &self.path, &self.name, self.before.as_ref())?;
        }
        for path in &self.absent {
            remove_if_empty(root, path);
        }
        Ok(())
    }
}

#[test]
fn install_location_reads_only_a_single_terminated_string() {
    let path = r"C:\앱\Tsuta Win\";
    assert_eq!(Value::text(path).as_text().as_deref(), Some(path));
    assert_eq!(Value::text("one\0two").as_text(), None);
    assert_eq!(Value::empty().as_text(), None);
    assert_eq!(Value(REG_SZ.0, vec![0]).as_text(), None);
    assert_eq!(Value(REG_SZ.0, vec![1, 0]).as_text(), None);
}

#[test]
fn removes_file_associations_with_unnamed_and_empty_values() {
    let root = HKEY_CURRENT_USER;
    let path = format!(r"Software\Tsuta Test\Handlers {}", std::process::id());
    let mut edits = [
        Edit::prepare(root, &path, "", Value::text("Notepad")).unwrap(),
        Edit::prepare(root, &format!(r"{path}\OpenWithProgids"), "Tsuta.Win.notepad", Value::empty()).unwrap(),
    ];
    for edit in &mut edits {
        edit.absent.retain(|key| key.starts_with(&path));
        edit.apply(root).unwrap();
    }
    for edit in edits.iter().rev() {
        assert!(edit.applied(root).unwrap());
        edit.restore(root).unwrap();
    }
    assert!(Key::open(root, &path, KEY_READ).unwrap().is_none());
}

#[test]
fn restores_only_our_value_and_keeps_the_previous_type() {
    let path = format!(r"Software\Tsuta Test\Takeover {}", std::process::id());
    let root = HKEY_CURRENT_USER;
    let original = Value(REG_EXPAND_SZ.0, vec![1, 0, 2, 0, 0, 0]);
    let mut made = Edit::prepare(root, &path, "Shell", original.clone()).unwrap();
    made.absent.retain(|key| key == &path);
    made.apply(root).unwrap();
    let edit = Edit::prepare(root, &path, "Shell", Value::text("test")).unwrap();
    let saved = serde_json::to_vec(&edit).unwrap();
    edit.apply(root).unwrap();
    let recovered: Edit = serde_json::from_slice(&saved).unwrap();
    recovered.apply(root).unwrap();
    recovered.restore(root).unwrap();
    assert_eq!(read(root, &path, "Shell").unwrap(), Some(original));
    edit.apply(root).unwrap();
    let external = Edit::prepare(root, &path, "Shell", Value::text("other")).unwrap();
    external.apply(root).unwrap();
    edit.restore(root).unwrap();
    assert!(external.applied(root).unwrap());
    external.restore(root).unwrap();
    edit.restore(root).unwrap();
    made.restore(root).unwrap();
    assert!(Key::open(root, &path, KEY_READ).unwrap().is_none());
}
