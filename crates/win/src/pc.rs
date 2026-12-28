//! Device snapshots and installed desktop apps are read separately on workers.

mod about;
mod display;
mod power;
mod preview;
mod software;

pub use display::{Display, Mode};
pub use power::Plan;
pub use preview::{Preview, serve_preview};
pub use software::{Software, manage_software, repair_software, software};
use windows::Win32::System::Registry::{HKEY, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::PCWSTR;

#[derive(Clone, Default)]
pub struct Snapshot {
    pub displays: Vec<Display>,
    pub plans: Vec<Plan>,
    pub drives: Vec<Drive>,
    pub about: Vec<(String, String)>,
    pub account: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Drive {
    pub name: String,
    pub free: u64,
    pub total: u64,
}

pub fn read(korean: bool) -> Snapshot {
    Snapshot {
        displays: display::displays(korean),
        plans: power::plans(),
        drives: about::drives(),
        about: about::about(korean),
        account: about::account(),
    }
}

impl Snapshot {
    /// The offscreen gallery has no device identifiers or authority to change the system.
    pub fn sample(korean: bool) -> Self {
        let word = |ko, en| if korean { ko } else { en };
        Self {
            displays: vec![Display::sample(word("디스플레이 1", "Display 1"))],
            plans: vec![Plan::sample(word("균형 조정", "Balanced"), true), Plan::sample(word("절전", "Power saver"), false)],
            drives: vec![Drive { name: "C:".into(), free: 186 << 30, total: 512 << 30 }],
            account: Some("Studio".into()),
            about: vec![
                (word("장치 이름", "Device name").into(), "Studio".into()),
                (word("논리 프로세서", "Logical processors").into(), "12".into()),
                (word("설치된 RAM", "Installed RAM").into(), "32.0 GB".into()),
                (word("시스템 종류", "System type").into(), "x64".into()),
            ],
        }
    }
}

fn text(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end]).trim().to_owned()
}

fn registry_text(root: HKEY, path: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut bytes = size_of_val(&buffer) as u32;
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
    unsafe { RegGetValueW(root, path, name, flags, None, Some(buffer.as_mut_ptr().cast()), Some(&mut bytes)) }.ok().ok()?;
    let value = text(&buffer);
    (!value.is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_snapshot_is_read_only_and_internally_consistent() {
        let snapshot = read(false);
        assert!(snapshot.displays.iter().all(|d| d.modes.contains(&d.current)));
        assert!(snapshot.drives.iter().all(|d| d.total > 0 && d.free <= d.total));
        assert!(snapshot.plans.iter().filter(|p| p.active).count() <= 1);
        assert!(snapshot.about.iter().any(|(key, _)| key == "Logical processors"));
        assert!(snapshot.account.as_deref().is_none_or(|name| !name.trim().is_empty()));
    }

    #[test]
    fn samples_are_localized_and_cannot_change_the_machine() {
        let ko = Snapshot::sample(true);
        let en = Snapshot::sample(false);
        assert_eq!(ko.about[0].0, "장치 이름");
        assert_eq!(en.about[0].0, "Device name");
        assert_eq!(ko.account.as_deref(), Some("Studio"));
        assert!(ko.plans[1].activate().is_err());
        assert!(en.displays[0].try_mode(en.displays[0].modes[1]).is_err());
        assert_eq!(en.displays[0].current.label(), "2560 × 1440 · 120 Hz");
    }
}
