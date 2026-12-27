//! Paths not to cross, on both sides of the reader pipe.
//! Use Windows' profile list rather than guessing an account name from its SID.

mod paths;

use crate::{
    index::{Wide, same_path, starts_with_path},
    pipe::{at, invalid},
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
        return Err(invalid());
    }
    decoded(text.get(..bytes as usize / 2).ok_or_else(invalid)?)
}

fn decoded(buffer: &[u16]) -> io::Result<Wide> {
    // RegGetValueW can return the size before expansion even when the
    // expanded string is shorter. Only its first terminator counts.
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .ok_or_else(invalid)?;
    let mut path = &buffer[..end];
    while path.len() > 3 && path.last() == Some(&92) {
        path = &path[..path.len() - 1];
    }
    if !matches!(path, [65..=90 | 97..=122, 58, 92, ..]) {
        return Err(invalid());
    }
    Ok(path.to_vec())
}

#[derive(Clone)]
pub(crate) struct Profiles {
    users: Vec<Wide>,
    own: Vec<Wide>,
    public: Vec<Wide>,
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
        let users = value(list.0, "", "ProfilesDirectory")
            .and_then(paths::names)
            .map_err(at("read ProfilesDirectory"))?;
        let own = value(list.0, owner, "ProfileImagePath")
            .and_then(paths::names)
            .map_err(at("read owner ProfileImagePath"))?;
        let public = value(list.0, "", "Public")
            .and_then(paths::names)
            .unwrap_or_default();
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
                if same_path(&path, &own[0]) {
                    continue;
                }
                match paths::names(path.clone()) {
                    Ok(names) => others.extend(names),
                    // Only SYSTEM can list the parent of systemprofile on
                    // a normal installation. The reader still resolves it.
                    Err(error)
                        if sid == crate::pipe::SYSTEM
                            && error.kind() == io::ErrorKind::PermissionDenied
                            && crate::pipe::owner()? != crate::pipe::SYSTEM =>
                    {
                        others.push(path)
                    }
                    Err(error) => return Err(at("resolve other ProfileImagePath")(error)),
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
        for users in &self.users {
            if path.len() > users.len() && starts_with_path(path, users) {
                // An alias at or above the profiles root cannot open the whole tree.
                let inside = |profile: &[u16]| {
                    profile.len() > users.len() && starts_with_path(profile, users)
                };
                if !self.own.iter().any(|own| {
                    inside(own) && (starts_with_path(path, own) || starts_with_path(own, path))
                }) && !self
                    .public
                    .iter()
                    .any(|public| inside(public) && starts_with_path(path, public))
                {
                    return false;
                }
            }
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
        // Do not reopen an index built before expansion and link checks.
        [2].into_iter()
            .chain(
                [&self.own, &self.users, &self.public, &self.others]
                    .into_iter()
                    .flat_map(|group| {
                        group
                            .iter()
                            .flat_map(|path| path.iter().copied().chain([0]))
                            .chain([0])
                    }),
            )
            .chain(self.sid.iter().copied())
    }

    #[cfg(test)]
    pub(crate) fn show_hosted(&self) {
        let paths = |items: &[Wide]| {
            items
                .iter()
                .map(|path| String::from_utf16_lossy(path))
                .collect::<Vec<_>>()
        };
        println!(
            "own={:?} users={:?} public={:?} others={:?}",
            paths(&self.own),
            paths(&self.users),
            paths(&self.public),
            paths(&self.others)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folder;
    use std::{
        fs,
        os::windows::{ffi::OsStrExt, process::CommandExt},
        path::Path,
        process::Command,
    };

    #[test]
    fn a_profiles_junction_protects_the_target_and_the_original_path() {
        let folder = Folder::new("aliases");
        let link = folder.path().join("Profile Directory");
        let target = folder.path().join("Physical Directory");
        let private = folder.path().join("Outside");
        let own = target.join("Owner Name");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir(&private).unwrap();
        let junction = |from: &Path, to: &Path| {
            let created = Command::new("powershell.exe")
                .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
                .args(["-NoProfile", "-NonInteractive", "-Command",
                    "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:LINK_PATH -Target $env:LINK_TARGET | Out-Null"])
                .env("LINK_PATH", from)
                .env("LINK_TARGET", to)
                .output().unwrap();
            assert!(created.status.success());
        };
        junction(&link, &target);
        junction(&target.join("Other"), &private);
        let wide = |path: &Path| path.as_os_str().encode_wide().collect::<Wide>();
        let owner = paths::names(wide(&link.join("Owner Name"))).unwrap();
        let profiles = Profiles {
            users: paths::names(wide(&link)).unwrap(),
            own: owner,
            public: vec![],
            others: paths::names(wide(&link.join("Other"))).unwrap(),
            sid: vec![],
        };
        for root in [&link, &target] {
            assert!(profiles.allows(&wide(&root.join(r"Owner Name\Desktop"))));
            assert!(!profiles.allows(&wide(&root.join("Default"))));
            assert!(!profiles.allows(&wide(&root.join("Other"))));
        }
        assert!(!profiles.allows(&wide(&private.join("Desktop"))));
        // Some NTFS volumes have 8.3 generation disabled.
        for spelling in &profiles.own {
            assert!(profiles.allows(spelling));
            let from_registry = paths::names(spelling.clone()).unwrap();
            assert!(
                from_registry
                    .iter()
                    .any(|root| same_path(root, &wide(&own)))
            );
        }
    }

    #[test]
    fn expansion_can_leave_bytes_after_the_first_terminator() {
        let mut value: Wide = "C:\\Users\\\0".encode_utf16().collect();
        value.resize(20, 0);
        assert_eq!(
            decoded(&value).unwrap(),
            r"C:\Users".encode_utf16().collect::<Wide>()
        );
        value[10] = 33;
        assert_eq!(decoded(&value).unwrap().len(), 8);
        assert!(decoded(&value[..8]).is_err());
    }

    #[test]
    fn profile_boundaries_are_not_string_prefixes() {
        let wide = |path: &str| path.encode_utf16().collect::<Vec<_>>();
        let profiles = Profiles {
            users: vec![wide(r"C:\Users")],
            own: vec![wide(r"C:\Users\One")],
            public: vec![wide(r"C:\Users\Public")],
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
