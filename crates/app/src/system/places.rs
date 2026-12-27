//! Registrations only. Listing a distribution here must never start it.
use crate::model::{is_within, same_path};
use std::path::{Component, Path, PathBuf, Prefix};
use tsuta_ui::emblems::{Emblem, KNOWN, Location};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING, PWSTR};

const WINDOWS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion";
const WSL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Lxss";
const SYNC: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager";
const ONEDRIVE: &str = r"Software\Microsoft\OneDrive\Accounts";

#[derive(Default, Debug)]
pub struct Places {
    pub pictures: Vec<(PathBuf, Location)>,
    pub bin_full: bool,
    pub distributions: Vec<String>,
    pub clouds: Vec<PathBuf>,
    pub code: Option<PathBuf>,
    pub protected: Protected,
}

#[derive(Debug, Default)]
pub struct Protected {
    known: Vec<(PathBuf, Emblem)>,
    trees: Vec<PathBuf>,
}

pub fn disk(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && !path.components().any(|p| p == Component::ParentDir)
}

impl Protected {
    pub fn emblem(&self, path: &Path) -> Option<Emblem> {
        self.known.iter().find(|(p, _)| p.as_os_str().eq_ignore_ascii_case(path.as_os_str())).map(|(_, emblem)| *emblem)
    }

    pub fn allows(&self, path: &Path, clouds: &[PathBuf]) -> bool {
        disk(path)
            && path.parent().is_some()
            && !self.known.iter().any(|(p, _)| same_path(p, path))
            && !self.trees.iter().chain(clouds).any(|p| is_within(path, p))
    }
}

pub fn read() -> Places {
    super::apartment(|| Ok(registrations())).unwrap_or_default()
}

fn registrations() -> Places {
    let mut distributions: Vec<_> = children(HKEY_CURRENT_USER, WSL)
        .into_iter()
        .filter_map(|key| {
            let name = text(HKEY_CURRENT_USER, &key, "DistributionName")?;
            installed(&name, number(HKEY_CURRENT_USER, &key, "State")?).then_some(name)
        })
        .collect();
    distributions.sort_by_key(|name| name.to_lowercase());
    distributions.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let (protected, mut clouds) = protected();
    // A provider can leave an old registration after signing out.
    clouds.retain(|folder| folder.parent().is_some() && trellis_files::named(folder).is_some_and(|e| e.folder));
    let pictures = [(FOLDERID_Profile, Location::Profile), (FOLDERID_Libraries, Location::Libraries)]
        .into_iter()
        .filter_map(|(id, place)| Some((known(id)?, place)))
        .collect();
    let bin_full = tsuta_shell::session::Bin::read().is_ok_and(|bin| bin.items > 0);
    Places { distributions, clouds, code: editor(), protected, pictures, bin_full }
}

fn installed(name: &str, state: u32) -> bool {
    // LxssDistributionStateInstalled and LxssDistributionStateRunning.
    matches!(state, 1 | 2)
        && !name.trim().is_empty()
        && !matches!(name, "." | "..")
        && !name.contains(['\\', '/', ':', '\0'])
        && !matches!(name.to_ascii_lowercase().as_str(), "docker-desktop" | "docker-desktop-data")
}

pub fn distribution(name: &str) -> PathBuf {
    PathBuf::from(format!(r"\\wsl.localhost\{name}\"))
}

fn known(id: GUID) -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(&id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let value = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0.cast()));
        value
    }
}

/// Keep all the registered paths for the exclusion check, even paths already shown as favourites.
pub fn protected() -> (Protected, Vec<PathBuf>) {
    let trees = [FOLDERID_Windows, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_ProgramFilesX64];
    let protected = Protected {
        known: KNOWN.into_iter().filter_map(|(_, id, tone, sign)| Some((known(id)?, Emblem::SignedFolder(tone, sign)))).collect(),
        trees: trees.into_iter().filter_map(known).collect(),
    };
    let mut paths = Vec::new();
    if let Ok(sid) = tsuta_shell::workspace::link::user_sid() {
        for provider in children(HKEY_LOCAL_MACHINE, SYNC) {
            if let Some(value) = text(HKEY_LOCAL_MACHINE, &format!(r"{provider}\UserSyncRoots"), &sid) {
                add_cloud(&mut paths, value.into());
            }
        }
    }
    for account in children(HKEY_CURRENT_USER, ONEDRIVE) {
        if let Some(root) = text(HKEY_CURRENT_USER, &account, "UserFolder") {
            add_cloud(&mut paths, root.into());
        }
    }
    for path in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].into_iter().filter_map(std::env::var_os) {
        add_cloud(&mut paths, path.into());
    }
    (protected, paths)
}

fn add_cloud(paths: &mut Vec<PathBuf>, path: PathBuf) {
    // FindFirstFile does not accept a trailing separator.
    let path: PathBuf = path.components().collect();
    if disk(&path) && !paths.iter().any(|p| same_path(p, &path)) {
        paths.push(path);
    }
}

fn editor() -> Option<PathBuf> {
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let app = format!(r"{WINDOWS}\App Paths\Code.exe");
        if let Some(path) = text(hive, &app, "").and_then(|s| code(&s)).filter(|path| path.is_file()) {
            return Some(path);
        }
    }
    for (root, relative) in [
        ("LOCALAPPDATA", r"Programs\Microsoft VS Code\Code.exe"),
        ("ProgramFiles", r"Microsoft VS Code\Code.exe"),
        ("ProgramFiles(x86)", r"Microsoft VS Code\Code.exe"),
    ] {
        if let Some(path) = std::env::var_os(root).map(|p| PathBuf::from(p).join(relative)).filter(|p| disk(p) && p.is_file()) {
            return Some(path);
        }
    }
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for base in [WINDOWS, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion"] {
            for key in children(hive, &format!(r"{base}\Uninstall")) {
                let get = |name| text(hive, &key, name);
                if !get("DisplayName").is_some_and(|s| {
                    matches!(
                        s.as_str(),
                        "Microsoft Visual Studio Code" | "Microsoft Visual Studio Code (User)" | "Visual Studio Code"
                    )
                }) {
                    continue;
                }
                let location = get("InstallLocation").map(|v| Path::new(v.trim_matches('"')).join("Code.exe"));
                let icon = get("DisplayIcon").and_then(|v| code(&v));
                if let Some(path) = [location, icon].into_iter().flatten().find(|p| disk(p) && p.is_file()) {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn code(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    let path = PathBuf::from(value.strip_suffix(",0").unwrap_or(value).trim().trim_matches('"'));
    (disk(&path) && path.file_name()?.eq_ignore_ascii_case("Code.exe")).then_some(path)
}

fn children(root: HKEY, parent: &str) -> Vec<String> {
    let mut key = HKEY::default();
    let mut paths = Vec::new();
    unsafe {
        if RegOpenKeyExW(root, &HSTRING::from(parent), None, KEY_ENUMERATE_SUB_KEYS, &mut key).is_err() {
            return paths;
        }
        let mut buffer = [0; 256];
        for index in 0.. {
            let mut size = buffer.len() as u32;
            if RegEnumKeyExW(key, index, Some(PWSTR(buffer.as_mut_ptr())), &mut size, None, None, None, None).is_err() {
                break;
            }
            if let Ok(name) = String::from_utf16(&buffer[..size as usize]) {
                paths.push(format!(r"{parent}\{name}"));
            }
        }
        let _ = RegCloseKey(key);
    }
    paths
}

fn text(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut size = 0;
    unsafe {
        RegGetValueW(root, &key, &name, flags, None, None, Some(&mut size)).ok().ok()?;
        if size > 65536 || !size.is_multiple_of(2) {
            return None;
        }
        let mut buffer = vec![0u16; size as usize / 2];
        RegGetValueW(root, &key, &name, flags, None, Some(buffer.as_mut_ptr().cast()), Some(&mut size)).ok().ok()?;
        let units = &buffer[..size as usize / 2];
        let text = String::from_utf16(units.strip_suffix(&[0])?).ok()?;
        (!text.contains('\0')).then_some(text)
    }
}

fn number(root: HKEY, key: &str, name: &str) -> Option<u32> {
    let mut n = 0u32;
    let mut size = 4;
    unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut n).cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    (size == 4).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ready_user_distributions() {
        for name in ["", "Docker-Desktop", "docker-desktop-data", "..", r"Distro\More"] {
            assert!(!installed(name, 1));
        }
        for state in [0, 3, 4, 5, 100] {
            assert!(!installed("Test", state));
        }
        assert!(installed("Test", 1) && installed("Test", 2));
        assert!(trellis_files::is_wsl(&distribution("Work")));
    }

    #[test]
    fn registered_programs_and_roots() {
        let path = Path::new(r"C:\작업, Files\Code.exe");
        assert_eq!(code(r#""C:\작업, Files\Code.exe",0"#).as_deref(), Some(path));
        for name in ["Code.exe", r"\\share\Code.exe", r"C:\code.cmd", r"C:\Code.exe /arg"] {
            assert!(code(name).is_none());
        }
        let mut clouds = Vec::new();
        for path in [r"C:\Cloud", r"c:\cloud\", r"C:/CLOUD", r"relative", r"\\wsl$\test"] {
            add_cloud(&mut clouds, path.into());
        }
        assert_eq!(clouds, vec![PathBuf::from(r"C:\Cloud")]);
        add_cloud(&mut clouds, r"C:\다른 폴더\".into());
        assert_eq!(clouds[1].as_os_str(), r"C:\다른 폴더");
        let picture = Emblem::SignedFolder(KNOWN[2].2, KNOWN[2].3);
        let protected = Protected { known: vec![(r"D:\Notes".into(), picture)], trees: vec![r"C:\Windows".into()] };
        assert_eq!(protected.emblem(Path::new(r"d:\notes")), Some(picture));
        assert_eq!(protected.emblem(Path::new(r"e:\notes")), None);
        for path in [r"D:\", r"D:\NOTES", r"C:\Cloud\synced", r"C:\Windows\System32", r"C:\Work\..\Windows", r"\\PC\Here\Work"] {
            assert!(!protected.allows(Path::new(path), &clouds));
        }
        for path in [r"D:\Notes\mine", r"C:\Windows2", r"C:\Clouded"] {
            assert!(protected.allows(Path::new(path), &clouds));
        }
    }
}
