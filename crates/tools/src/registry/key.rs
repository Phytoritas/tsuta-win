use super::value::Value;
use crate::admin::{Result, msg};
use crate::frame::tr;
use windows::Win32::{Foundation::*, System::Registry::*};
use windows::core::{HSTRING, Owned, PCWSTR, PWSTR};

pub const ROOTS: &[(&str, &str, HKEY)] = &[
    ("HKEY_CLASSES_ROOT", "HKCR", HKEY_CLASSES_ROOT),
    ("HKEY_CURRENT_USER", "HKCU", HKEY_CURRENT_USER),
    ("HKEY_LOCAL_MACHINE", "HKLM", HKEY_LOCAL_MACHINE),
    ("HKEY_USERS", "HKU", HKEY_USERS),
    ("HKEY_CURRENT_CONFIG", "HKCC", HKEY_CURRENT_CONFIG),
];

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Path {
    pub root: usize,
    pub sub: String,
}

pub fn bad_name() -> String {
    tr("레지스트리 이름이나 경로를 확인해 주세요", "Check the registry name or path").to_owned()
}

impl Path {
    pub fn roots() -> impl Iterator<Item = Self> {
        (0..ROOTS.len()).map(|root| Self { root, sub: String::new() })
    }

    pub fn parse(path: &str) -> Result<Self> {
        let path = path.trim_matches('\\');
        let (root, rest) = path.split_once('\\').unwrap_or((path, ""));
        if root.eq_ignore_ascii_case("Computer") || root == "컴퓨터" {
            let (computer_root, rest) = rest.split_once('\\').unwrap_or((rest, ""));
            return Self::from_parts(computer_root, rest);
        }
        Self::from_parts(root, rest)
    }

    fn from_parts(root: &str, rest: &str) -> Result<Self> {
        if root.is_empty() {
            return Err(bad_name());
        }
        let root = ROOTS
            .iter()
            .position(|(name, short, _)| name.eq_ignore_ascii_case(root) || short.eq_ignore_ascii_case(root))
            .ok_or_else(bad_name)?;
        if rest.contains('\0') || rest.contains("\\\\") || rest.starts_with('\\') {
            return Err(bad_name());
        }
        Ok(Self { root, sub: rest.into() })
    }

    pub fn name(&self) -> &str {
        if self.sub.is_empty() { ROOTS[self.root].0 } else { self.sub.rsplit('\\').next().unwrap() }
    }

    pub fn full(&self) -> String {
        let name = ROOTS[self.root].0;
        if self.sub.is_empty() { name.to_owned() } else { format!(r"{name}\{}", self.sub) }
    }

    pub fn parent(&self) -> Option<Self> {
        (!self.sub.is_empty()).then(|| Self { root: self.root, sub: self.sub.rsplit_once('\\').map_or("", |p| p.0).to_owned() })
    }

    pub fn child(&self, name: &str) -> Result<Self> {
        if name.is_empty() || name.contains(['\\', '\0']) {
            return Err(bad_name());
        }
        let mut path = self.clone();
        if !path.sub.is_empty() {
            path.sub.push('\\');
        }
        path.sub.push_str(name);
        Ok(path)
    }

    pub fn try_open(&self, access: REG_SAM_FLAGS) -> Result<Option<Key>> {
        let mut key = Owned::default();
        // Enumerating a link itself, not its target, also keeps searches acyclic.
        let status = unsafe {
            RegOpenKeyExW(ROOTS[self.root].2, &HSTRING::from(&self.sub), Some(REG_OPTION_OPEN_LINK.0), access, &mut *key)
        };
        if matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(None);
        }
        status.ok().map_err(msg)?;
        Ok(Some(Key(key)))
    }

    pub fn open(&self, access: REG_SAM_FLAGS) -> Result<Key> {
        self.try_open(access)?.ok_or_else(|| msg(ERROR_FILE_NOT_FOUND.to_hresult().message()))
    }

    pub fn create(&self) -> Result<bool> {
        let parent = self.parent().ok_or_else(bad_name)?.open(KEY_CREATE_SUB_KEY)?;
        let mut key = Owned::default();
        let mut what = REG_CREATE_KEY_DISPOSITION::default();
        unsafe {
            RegCreateKeyExW(
                *parent.0,
                &HSTRING::from(self.name()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_QUERY_VALUE,
                None,
                &mut *key,
                Some(&mut what),
            )
        }
        .ok()
        .map_err(msg)?;
        Ok(what == REG_CREATED_NEW_KEY)
    }

    pub fn delete_empty(&self) -> Result<()> {
        self.parent().ok_or_else(bad_name)?;
        let key = self.open(KEY_READ)?;
        let contents = key.list()?;
        if !contents.children.is_empty() || !contents.values.is_empty() {
            return Err(changed());
        }
        unsafe { RegDeleteKeyExW(ROOTS[self.root].2, &HSTRING::from(&self.sub), 0, None) }.ok().map_err(msg)
    }

    pub fn rename(&self, new_name: &str) -> Result<Self> {
        let parent = self.parent().ok_or_else(bad_name)?;
        let next = parent.child(new_name)?;
        let key = parent.open(KEY_WRITE)?;
        unsafe { RegRenameKey(*key.0, &HSTRING::from(self.name()), &HSTRING::from(new_name)) }.ok().map_err(msg)?;
        Ok(next)
    }

    pub fn list(&self) -> Result<Contents> {
        self.open(KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS)?.list()
    }
}

pub fn changed() -> String {
    tr("다른 변경이 있어 중단했어요. 새로 고침 후 확인해 주세요", "The key has changed. Refresh before continuing.").to_owned()
}

#[derive(Default)]
pub struct Contents {
    pub children: Vec<String>,
    pub values: Vec<(String, Value)>,
}

pub struct Key(pub Owned<HKEY>);

impl Key {
    pub fn get(&self, name: &str) -> Result<Option<Value>> {
        if name.contains('\0') {
            return Err(bad_name());
        }
        let mut kind = REG_VALUE_TYPE::default();
        let name = HSTRING::from(name);
        let mut data = Vec::new();
        loop {
            let mut length = data.len() as u32;
            let ptr = (!data.is_empty()).then_some(data.as_mut_ptr());
            let result = unsafe { RegQueryValueExW(*self.0, &name, None, Some(&mut kind), ptr, Some(&mut length)) };
            match result {
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_MORE_DATA | ERROR_SUCCESS if length as usize > data.len() => data.resize(length as usize, 0),
                _ => {
                    result.ok().map_err(msg)?;
                    data.truncate(length as usize);
                    return Ok(Some(Value { kind: kind.0, bytes: data }));
                }
            }
        }
    }

    pub fn set(&self, name: &str, value: Option<&Value>) -> Result<()> {
        if name.contains('\0') {
            return Err(bad_name());
        }
        let name = HSTRING::from(name);
        unsafe {
            match value {
                Some(v) => RegSetValueExW(*self.0, &name, None, REG_VALUE_TYPE(v.kind), Some(&v.bytes)),
                None => RegDeleteValueW(*self.0, &name),
            }
        }
        .ok()
        .map_err(msg)
    }

    fn list(&self) -> Result<Contents> {
        let mut result = Contents::default();
        let mut names = vec![0u16; 256];
        loop {
            let mut size = names.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    *self.0,
                    result.children.len() as u32,
                    Some(PWSTR(names.as_mut_ptr())),
                    &mut size,
                    None,
                    None,
                    None,
                    None,
                )
            };
            match status {
                ERROR_MORE_DATA => {
                    names.resize(names.len() * 2, 0);
                    continue;
                }
                ERROR_NO_MORE_ITEMS => break,
                _ => status.ok().map_err(msg)?,
            }
            result.children.push(String::from_utf16(&names[..size as usize]).map_err(msg)?);
        }
        let mut data = vec![0; 256];
        loop {
            let (mut length, mut size, mut kind) = (names.len() as u32, data.len() as u32, 0);
            let status = unsafe {
                RegEnumValueW(
                    *self.0,
                    result.values.len() as u32,
                    Some(PWSTR(names.as_mut_ptr())),
                    &mut length,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr()),
                    Some(&mut size),
                )
            };
            match status {
                ERROR_NO_MORE_ITEMS => break,
                ERROR_MORE_DATA => {
                    if size as usize > data.len() {
                        data.resize(size as usize, 0);
                    } else {
                        names.resize(names.len() * 2, 0);
                    }
                    continue;
                }
                _ => status.ok().map_err(msg)?,
            }
            let name = String::from_utf16(&names[..length as usize]).map_err(msg)?;
            let value = Value { kind, bytes: data[..size as usize].to_vec() };
            result.values.push((name, value));
        }
        Ok(result)
    }
}
