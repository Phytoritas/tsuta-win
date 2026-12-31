//! Helpers of the tests.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

/// Numbers that are the same in every run.
pub(crate) struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Random {
        Random(seed)
    }

    pub fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ value >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ value >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((value ^ value >> 31) % end.max(1) as u64) as usize
    }
}

/// A folder of its own for one test, removed with it.
pub(crate) struct Folder(PathBuf);

/// The temporary folder by its real name. Windows may give it in the short form, as in C:\Users\RUNNER~1, under which
/// the journal of the drive does not know it.
pub(crate) fn ground() -> PathBuf {
    let real = std::env::temp_dir()
        .canonicalize()
        .expect("the temporary folder");
    let real = real.to_str().expect("a readable name");
    PathBuf::from(real.strip_prefix(r"\\?\").unwrap_or(real))
}

impl Folder {
    pub fn new(name: &str) -> Folder {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = ground().join(format!(
            "tsuta-index-{}-{number}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&folder).expect("a temporary folder");
        Folder(folder)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn junction(link: &Path, target: &Path) {
    use std::os::windows::process::CommandExt;
    let made = std::process::Command::new("powershell.exe")
        .creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0)
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:LINK_PATH -Target $env:LINK_TARGET | Out-Null"])
        .env("LINK_PATH", link)
        .env("LINK_TARGET", target)
        .output()
        .expect("PowerShell");
    assert!(made.status.success());
}

/// A failure scoped to one test's private tree and one kind of open.
pub(crate) struct Denied(std::sync::Arc<Rule>);

struct Rule {
    prefix: Vec<u16>,
    watch: bool,
    count: AtomicU32,
}

static DENIED: std::sync::Mutex<Vec<std::sync::Arc<Rule>>> = std::sync::Mutex::new(Vec::new());

impl Denied {
    pub fn new(prefix: &Path, watch: bool) -> Self {
        use std::os::windows::ffi::OsStrExt;
        assert!(prefix.starts_with(ground()));
        let rule = std::sync::Arc::new(Rule {
            prefix: prefix.as_os_str().encode_wide().collect(),
            watch,
            count: AtomicU32::new(0),
        });
        DENIED.lock().unwrap().push(rule.clone());
        Self(rule)
    }

    pub fn calls(&self) -> u32 {
        self.0.count.load(Ordering::Relaxed)
    }
}

impl Drop for Denied {
    fn drop(&mut self) {
        DENIED
            .lock()
            .unwrap()
            .retain(|rule| !std::sync::Arc::ptr_eq(rule, &self.0));
    }
}

pub(crate) fn denied(path: &[u16], watch: bool) -> bool {
    DENIED.lock().unwrap().iter().any(|rule| {
        let hit = watch == rule.watch && path.starts_with(&rule.prefix);
        if hit {
            rule.count.fetch_add(1, Ordering::Relaxed);
        }
        hit
    })
}
