//! Chosen folders as a source.

use crate::{
    disk::{Rules, path_buf},
    follow::Follower,
    index::{Wide, same_path, starts_with_path},
    source::{Delivery, Desk, Root, Source},
    watch::Port,
};
use std::{os::windows::ffi::OsStrExt, path::PathBuf};
use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
            FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_Videos, KF_FLAG_DONT_VERIFY,
            SHGetKnownFolderPath,
        },
    },
    core::GUID,
};

pub struct Folders {
    roots: Option<Vec<Root>>,
    rules: Rules,
    tables: bool,
    profiles: Option<crate::profiles::Profiles>,
}

pub(crate) fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let folder = path_buf(path.as_wide());
        CoTaskMemFree(Some(path.as_ptr().cast()));
        Some(folder)
    }
}

impl Folders {
    pub fn new(roots: Vec<Root>, rules: Rules) -> Folders {
        Folders {
            roots: Some(roots),
            rules,
            tables: false,
            profiles: None,
        }
    }

    /// Desktop, Documents, Downloads, Pictures, Videos, Music and the rest of the user folder.
    pub fn of_user() -> Folders {
        Folders {
            roots: None,
            rules: Rules::default(),
            tables: false,
            profiles: None,
        }
    }

    /// Include every local drive while the owner's reader is available.
    pub fn with_tables() -> Folders {
        Folders {
            tables: true,
            ..Self::of_user()
        }
    }

    fn prepare(&mut self) {
        if self.roots.is_some() {
            return;
        }
        let mut places = Self::user_roots();
        if self.tables {
            let start = std::time::Instant::now();
            loop {
                self.profiles = crate::tables::drives(&mut places).ok();
                if self.profiles.is_some() || start.elapsed() > std::time::Duration::from_secs(5) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(125));
            }
            if self.profiles.is_some() {
                self.rules = Rules {
                    skip: Vec::new(),
                    skip_dots: false,
                };
            }
        }
        self.roots = Some(places);
    }

    fn plan(&mut self) -> Plan {
        self.prepare();
        let roots = self
            .roots
            .iter()
            .flatten()
            .map(|root| root.path.as_os_str().encode_wide().collect())
            .collect();
        Plan {
            roots,
            rules: self.rules.clone(),
            profiles: self.profiles.take(),
        }
    }

    pub fn user_roots() -> Vec<Root> {
        let places: [(&GUID, &[&str], u8); 7] = [
            (&FOLDERID_Desktop, &["바탕 화면", "Desktop"], 0),
            (&FOLDERID_Documents, &["문서", "Documents"], 0),
            (&FOLDERID_Downloads, &["다운로드", "Downloads"], 0),
            (&FOLDERID_Pictures, &["사진", "Pictures"], 0),
            (&FOLDERID_Videos, &["동영상", "Videos"], 0),
            (&FOLDERID_Music, &["음악", "Music"], 0),
            (&FOLDERID_Profile, &[], 3),
        ];
        let mut roots: Vec<Root> = Vec::new();
        for (id, names, distance) in places {
            let Some(path) = known_folder(id) else {
                continue;
            };
            // Two of these can be set to the same folder.
            if roots.iter().all(|root| root.path != path) {
                roots.push(Root::new(path, names, distance));
            }
        }
        roots
    }
}

impl Root {
    /// A folder under its own name and any others.
    pub fn new(path: impl Into<PathBuf>, others: &[&str], distance: u8) -> Root {
        let path = path.into();
        let own = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        let mut names = vec![own];
        for other in others {
            if !names.iter().any(|name| name.eq_ignore_ascii_case(other)) {
                names.push((*other).to_owned());
            }
        }
        Root {
            path,
            names,
            distance,
        }
    }
}

impl Source for Folders {
    fn serves_folders(&self) -> bool {
        self.tables
    }

    fn accepts_drives(&mut self, bookmark: Option<&[u8]>) -> bool {
        if !self.tables {
            return false;
        }
        let plan = self.plan();
        let accepted = plan.profiles.is_some()
            && bookmark
                .and_then(|bytes| {
                    crate::owed::Owed::read(
                        &plan,
                        bytes.strip_prefix(crate::journal::PARTIAL).unwrap_or(bytes),
                    )
                })
                .is_some();
        self.profiles = plan.profiles;
        accepted
    }

    fn run(mut self: Box<Self>, desk: Desk) {
        let Ok(port) = Port::new() else { return };
        let bell = port.clone();
        desk.on_ring(move || bell.ring());
        let plan = self.plan();
        if plan.profiles.is_some() {
            desk.signals
                .tables
                .store(true, std::sync::atomic::Ordering::Release);
        }
        if desk.deliver(Delivery::Roots(self.roots.take().unwrap_or_default())) {
            Follower::new(plan, desk, port).follow();
        }
    }
}

/// Which folders belong to the source.
#[derive(Clone)]
pub(crate) struct Plan {
    pub roots: Vec<Wide>,
    pub rules: Rules,
    pub profiles: Option<crate::profiles::Profiles>,
}

impl Plan {
    pub fn is_root(&self, path: &[u16]) -> bool {
        self.roots.iter().any(|root| same_path(root, path))
    }

    /// Number of the innermost root around a path.
    pub fn root_of(&self, path: &[u16]) -> Option<usize> {
        (0..self.roots.len())
            .filter(|&number| starts_with_path(path, &self.roots[number]))
            .max_by_key(|&number| self.roots[number].len())
    }

    /// Whether a folder is kept, as far as names tell.
    pub fn holds(&self, folder: &[u16]) -> bool {
        if self
            .profiles
            .as_ref()
            .is_some_and(|profiles| !profiles.allows(folder))
        {
            return false;
        }
        self.root_of(folder).is_some_and(|root| {
            let below = &folder[self.roots[root].len()..];
            !below
                .split(|&unit| unit == 92)
                .any(|name| !name.is_empty() && self.rules.skips(name))
        })
    }

    /// Whether a change below a watched folder is none of our business there.
    pub fn leaves_out(&self, watched: &[u16], path: &[u16]) -> bool {
        // The last name may be that of a file, for which the rules do not hold.
        let end = path
            .iter()
            .rposition(|&unit| unit == 92)
            .unwrap_or(0)
            .max(watched.len());
        // What lies in another root is seen by the watch of that root.
        let parent = if end == 2 && path.get(2) == Some(&92) {
            &path[..3]
        } else {
            &path[..end]
        };
        !self.holds(parent)
            || self.root_of(parent) != self.root_of(watched)
            || self
                .profiles
                .as_ref()
                .is_some_and(|profiles| !profiles.allows(path))
    }

    /// Stands for the roots and rules in a bookmark.
    pub fn number(&self) -> u64 {
        let mut number = 0xcbf2_9ce4_8422_2325u64;
        let mut add = |byte: u64| number = (number ^ byte).wrapping_mul(0x100_0000_01b3);
        for root in &self.roots {
            root.iter().for_each(|&unit| add(unit.into()));
            add(0);
        }
        for skip in &self.rules.skip {
            skip.bytes().for_each(|byte| add(byte.into()));
            add(0);
        }
        if let Some(profiles) = &self.profiles {
            add(0xff);
            for unit in profiles.scope() {
                add(unit.into());
            }
        }
        add(self.rules.skip_dots.into());
        number
    }
}
