//! Read display metadata only. Never query command lines, installers, icons or install paths.

use super::registry_text;
use std::collections::BTreeMap;
use windows::Win32::System::Registry::*;
use windows::core::{Owned, PCWSTR, PWSTR, w};

const PROGRAMS: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall");

/// Called only when opening the installed desktop apps page, on a worker.
pub fn software() -> Vec<(String, String)> {
    let mut list = Applications::default();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            list.collect(hive, view);
        }
    }
    list.0.into_values().collect()
}

// User registration wins on duplicate entries. Keep distinct publishers and side-by-side versions.
#[derive(Default)]
struct Applications(BTreeMap<(String, String), (String, String)>);

impl Applications {
    fn add(&mut self, name: String, publisher: Option<String>, version: Option<String>) {
        let detail = [publisher, version].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        self.0.entry((name.to_lowercase(), detail.to_lowercase())).or_insert((name, detail));
    }

    fn collect(&mut self, hive: HKEY, view: REG_SAM_FLAGS) {
        let Some(root) = open(hive, PROGRAMS, KEY_ENUMERATE_SUB_KEYS | view) else { return };
        for index in 0.. {
            let mut name = [0; 256];
            let mut length = name.len() as u32;
            let next =
                unsafe { RegEnumKeyExW(*root, index, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None) };
            if next.is_err() {
                break;
            }
            let Some(app) = open(*root, PCWSTR(name.as_ptr()), KEY_QUERY_VALUE | view) else { continue };
            let field = |key| registry_text(*app, PCWSTR::null(), key);
            let Some(title) = field(w!("DisplayName")) else { continue };
            if component(*app) || field(w!("ParentKeyName")).is_some() {
                continue;
            }
            self.add(title, field(w!("Publisher")), field(w!("DisplayVersion")));
        }
    }
}

fn open(root: HKEY, path: PCWSTR, access: REG_SAM_FLAGS) -> Option<Owned<HKEY>> {
    let mut key = HKEY::default();
    unsafe { RegOpenKeyExW(root, path, None, access, &mut key) }.ok().ok()?;
    Some(unsafe { Owned::new(key) })
}

fn component(key: HKEY) -> bool {
    let mut hidden = 0u32;
    let mut bytes = size_of_val(&hidden) as u32;
    let status = unsafe {
        RegGetValueW(
            key,
            PCWSTR::null(),
            w!("SystemComponent"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut hidden).cast()),
            Some(&mut bytes),
        )
    };
    status.is_ok() && hidden != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_registrations_without_dropping_distinct_versions() {
        let mut list = Applications::default();
        list.add("Tsuta Win".into(), Some("Phytoritas".into()), Some("0.3.2".into()));
        list.add("tsuta win".into(), Some("PHYTORITAS".into()), Some("0.3.2".into()));
        list.add("Tsuta Win".into(), Some("Phytoritas".into()), Some("0.3.1".into()));
        list.add("Atlas".into(), None, None);
        list.add("Beta".into(), Some("Studio".into()), None);
        list.add("Gamma".into(), None, Some("2".into()));
        let rows: Vec<_> = list.0.into_values().collect();
        assert_eq!(
            rows,
            [
                ("Atlas".into(), "".into()),
                ("Beta".into(), "Studio".into()),
                ("Gamma".into(), "2".into()),
                ("Tsuta Win".into(), "Phytoritas · 0.3.1".into()),
                ("Tsuta Win".into(), "Phytoritas · 0.3.2".into()),
            ]
        );
    }

    #[test]
    fn native_rows_are_named_sorted_and_unique_without_logging_private_data() {
        let rows = software();
        assert!(rows.iter().all(|(name, _)| !name.trim().is_empty()));
        let key = |(name, detail): &(String, String)| (name.to_lowercase(), detail.to_lowercase());
        assert!(rows.windows(2).all(|pair| key(&pair[0]) < key(&pair[1])));
    }
}
