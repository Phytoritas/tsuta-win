//! Paths not to cross, on both sides of the reader pipe.
//! Use Windows' profile list rather than guessing an account name from its SID.

use crate::{
    index::{Wide, same_path, starts_with_path},
    pipe::at,
};
use std::io;
use windows::{
    Win32::{Foundation::ERROR_NO_MORE_ITEMS, System::Registry::*},
    core::{HSTRING, PWSTR, w},
};

struct List(HKEY);

impl Drop for List {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn value(key: HKEY, subkey: &str, name: &str) -> io::Result<Wide> {
    let mut text = vec![0u16; 32768];
    let mut bytes = (text.len() * 2) as u32;
    let mut kind = REG_VALUE_TYPE::default();
    unsafe {
        RegGetValueW(
            key,
            &HSTRING::from(subkey),
            &HSTRING::from(name),
            RRF_RT_ANY,
            Some(&mut kind),
            Some(text.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .ok()?;
    }
    if !matches!(kind, REG_SZ | REG_EXPAND_SZ) || !bytes.is_multiple_of(2) {
        return Err(crate::pipe::invalid());
    }
    text.truncate((bytes as usize / 2).saturating_sub(1));
    while text.last() == Some(&92) {
        text.pop();
    }
    if !matches!(text.as_slice(), [_, 58, 92, ..]) {
        return Err(crate::pipe::invalid());
    }
    Ok(text)
}

#[derive(Clone)]
pub(crate) struct Profiles {
    users: Wide,
    own: Wide,
    public: Option<Wide>,
    others: Vec<Wide>,
    sid: Wide,
}

impl Profiles {
    pub fn open(owner: &str) -> io::Result<Self> {
        let mut key = HKEY::default();
        unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList"),
                None,
                KEY_READ | KEY_WOW64_64KEY,
                &mut key,
            )
            .ok()
            .map_err(at("open ProfileList"))?;
        }
        let list = List(key);
        let users = value(list.0, "", "ProfilesDirectory").map_err(at("read ProfilesDirectory"))?;
        let own =
            value(list.0, owner, "ProfileImagePath").map_err(at("read owner ProfileImagePath"))?;
        let public = value(list.0, "", "Public").ok();
        let mut others = Vec::new();
        for index in 0.. {
            let mut name = [0; 256];
            let mut len = name.len() as u32;
            let result = unsafe {
                RegEnumKeyExW(
                    list.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if result == ERROR_NO_MORE_ITEMS {
                break;
            }
            result.ok().map_err(at("enumerate ProfileList"))?;
            let sid = String::from_utf16_lossy(&name[..len as usize]);
            if sid.starts_with("S-1-") && sid != owner {
                // Fail closed if a relocated profile cannot be accounted for.
                let path = value(list.0, &sid, "ProfileImagePath")
                    .map_err(at("read other ProfileImagePath"))?;
                if !same_path(&path, &own) {
                    others.push(path);
                }
            }
        }
        Ok(Self {
            users,
            own,
            public,
            others,
            sid: owner.encode_utf16().collect(),
        })
    }

    /// Newly created profiles below the profiles directory are private too.
    pub fn allows(&self, path: &[u16]) -> bool {
        if self
            .others
            .iter()
            .any(|folder| starts_with_path(path, folder))
        {
            return false;
        }
        if starts_with_path(path, &self.users) && path.len() > self.users.len() {
            return starts_with_path(path, &self.own)
                || starts_with_path(&self.own, path)
                || self
                    .public
                    .as_ref()
                    .is_some_and(|public| starts_with_path(path, public));
        }
        // Recycle bins are per-volume and contain one folder per SID.
        if let [_, 58, 92, rest @ ..] = path {
            let mut names = rest.split(|&unit| unit == 92);
            if let (Some(first), Some(second)) = (names.next(), names.next())
                && first.len() == 12
                && first.iter().all(|unit| *unit < 128)
                && first
                    .iter()
                    .zip(b"$recycle.bin")
                    .all(|(&a, b)| (a as u8).eq_ignore_ascii_case(b))
                && !same_path(second, &self.sid)
            {
                return false;
            }
        }
        true
    }

    pub fn scope(&self) -> impl Iterator<Item = u16> + '_ {
        self.own
            .iter()
            .chain(&self.users)
            .chain(&self.sid)
            .chain(self.public.iter().flatten())
            .chain(self.others.iter().flatten())
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_boundaries_are_not_string_prefixes() {
        let wide = |path: &str| path.encode_utf16().collect::<Vec<_>>();
        let profiles = Profiles {
            users: wide(r"C:\Users"),
            own: wide(r"C:\Users\One"),
            public: Some(wide(r"C:\Users\Public")),
            others: vec![wide(r"D:\Relocated")],
            sid: wide("S-1-5-21-1"),
        };
        for path in [
            r"C:\Users",
            r"c:\USERS\One\Desktop",
            r"C:\Users\Public\files",
            r"D:\Relocated2",
            r"D:\$RECYCLE.BIN\S-1-5-21-1",
        ] {
            assert!(profiles.allows(&wide(path)));
        }
        for path in [
            r"C:\Users\OneMore",
            r"C:\Users\Other\Desktop",
            r"D:\Relocated\file",
            r"D:\$Recycle.Bin\S-1-5-21-11",
        ] {
            assert!(!profiles.allows(&wide(path)));
        }
    }
}
