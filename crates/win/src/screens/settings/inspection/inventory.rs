//! Only local, read-only WMI queries. Never enumerate MSI products to infer
//! Windows features; querying Win32_Product can trigger installer repairs.
use super::Page;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows::{
    Win32::System::{
        Com::*,
        Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
        Variant::{VARIANT, VT_EMPTY, VT_NULL},
        Wmi::*,
    },
    core::{BSTR, HSTRING},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Inventory {
    Features,
    Hotfixes,
    Printers,
    Graphics,
    Adapters,
    Disks,
    Pools,
    Encryption,
    Protection,
    Firewall,
    Restore,
    Services(&'static str),
}

type Rows = Vec<(String, String)>;

// A stalled provider can outlive a visit. Repeated refreshes must not
// queue an unbounded number of COM connections while it is unavailable.
static READERS: AtomicUsize = AtomicUsize::new(0);

struct Visit;
impl Visit {
    fn acquire() -> Option<Self> {
        READERS.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < 4).then_some(n + 1)).ok()?;
        Some(Self)
    }
}

impl Drop for Visit {
    fn drop(&mut self) {
        READERS.fetch_sub(1, Ordering::Relaxed);
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Object(IWbemClassObject);
impl Object {
    fn property(&self, key: &str) -> Option<VARIANT> {
        let mut value = VARIANT::default();
        unsafe { self.0.Get(&HSTRING::from(key), 0, &mut value, None, None) }.ok()?;
        (!matches!(value.vt(), VT_EMPTY | VT_NULL)).then_some(value)
    }

    fn name(&self, key: &str) -> Option<String> {
        let text = BSTR::try_from(&self.property(key)?).ok()?;
        let text = String::from_utf16(&text).ok()?;
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    fn number(&self, key: &str) -> Option<u32> {
        u32::try_from(&self.property(key)?).ok()
    }

    fn flag(&self, key: &str) -> Option<bool> {
        bool::try_from(&self.property(key)?).ok()
    }
}

fn feature_status(code: Option<u32>, ko: bool) -> &'static str {
    match (code, ko) {
        (Some(1), true) => "사용",
        (Some(1), false) => "Enabled",
        (Some(2), true) => "사용 안 함",
        (Some(2), false) => "Disabled",
        (Some(3), true) => "설치되지 않음",
        (Some(3), false) => "Absent",
        (_, true) => "알 수 없음",
        (_, false) => "Unknown",
    }
}

impl Inventory {
    pub(super) fn for_page(page: Page) -> Option<Self> {
        use Page::*;
        Some(match page {
            Detail("optionalfeatures") => Self::Features,
            Detail("windowsupdate-history") => Self::Hotfixes,
            Detail("display-advancedgraphics" | "display-advancedgraphics-default" | "videoplayback") => Self::Graphics,
            Detail("network-advancedsettings" | "network-ethernet") | Panel("ncpa.cpl") => Self::Adapters,
            Detail("disksandvolumes") => Self::Disks,
            Panel("Microsoft.StorageSpaces") => Self::Pools,
            Detail("deviceencryption") | Panel("Microsoft.BitLockerDriveEncryption") => Self::Encryption,
            Detail("windowsdefender") => Self::Protection,
            Panel("Microsoft.WindowsFirewall") => Self::Firewall,
            Detail("recovery") | Panel("Microsoft.Recovery") => Self::Restore,
            Detail("search") | Panel("Microsoft.IndexingOptions") => Self::Services("WSearch"),
            Detail("remotedesktop") | Panel("Microsoft.RemoteAppAndDesktopConnections") => Self::Services("TermService"),
            Detail("delivery-optimization" | "delivery-optimization-advanced" | "delivery-optimization-activity") => {
                Self::Services("DoSvc")
            }
            Detail("windowsupdate-options" | "windowsupdate-optionalupdates") => Self::Services("wuauserv"),
            Detail("backup") | Panel("Microsoft.FileHistory") => Self::Services("fhsvc"),
            Detail("workplace") | Panel("Microsoft.WorkFolders") => Self::Services("workfolderssvc"),
            Panel("Microsoft.CredentialManager") => Self::Services("VaultSvc"),
            Panel("Microsoft.SyncCenter") => Self::Services("CscService"),
            Detail("network-dialup") | Panel("Microsoft.PhoneAndModem") => Self::Services("TapiSrv"),
            Detail("network-cellular") => Self::Services("WwanSvc"),
            _ => return None,
        })
    }

    fn namespace(self) -> &'static str {
        match self {
            Self::Pools => r"ROOT\Microsoft\Windows\Storage",
            Self::Encryption => r"ROOT\CIMV2\Security\MicrosoftVolumeEncryption",
            Self::Protection => r"ROOT\Microsoft\Windows\Defender",
            Self::Firewall => r"ROOT\StandardCimv2",
            Self::Restore => r"ROOT\DEFAULT",
            _ => r"ROOT\CIMV2",
        }
    }

    fn query(self) -> String {
        match self {
            Self::Features => "SELECT Caption,Name,InstallState FROM Win32_OptionalFeature",
            Self::Hotfixes => "SELECT HotFixID,InstalledOn,Description FROM Win32_QuickFixEngineering",
            Self::Printers => "SELECT Name,Default,DriverName FROM Win32_Printer",
            Self::Graphics => "SELECT Name,DriverVersion FROM Win32_VideoController",
            Self::Adapters => {
                "SELECT Name,NetConnectionID,NetEnabled FROM Win32_NetworkAdapter WHERE NetConnectionID IS NOT NULL"
            }
            Self::Disks => "SELECT Model,Size,InterfaceType FROM Win32_DiskDrive",
            Self::Pools => "SELECT FriendlyName,Size FROM MSFT_StoragePool WHERE IsPrimordial=FALSE",
            Self::Encryption => "SELECT DriveLetter,ProtectionStatus FROM Win32_EncryptableVolume WHERE DriveLetter IS NOT NULL",
            Self::Protection => "SELECT AntivirusEnabled,RealTimeProtectionEnabled FROM MSFT_MpComputerStatus",
            Self::Firewall => "SELECT Name,Enabled FROM MSFT_NetFirewallProfile",
            Self::Restore => "SELECT Description,SequenceNumber FROM SystemRestore",
            // Constants in for_page, never a user-supplied identifier.
            Self::Services(name) => return format!("SELECT DisplayName,State FROM Win32_Service WHERE Name='{name}'"),
        }
        .to_owned()
    }

    pub(super) fn title(self, ko: bool) -> &'static str {
        let pair = match self {
            Self::Features => ("Windows 기능", "Windows features"),
            Self::Hotfixes => ("설치된 핫픽스", "Installed hotfixes"),
            Self::Printers => ("설치된 프린터", "Installed printers"),
            Self::Graphics => ("그래픽 어댑터", "Graphics adapters"),
            Self::Adapters => ("네트워크 어댑터", "Network adapters"),
            Self::Disks => ("물리 디스크", "Physical disks"),
            Self::Pools => ("저장소 풀", "Storage pools"),
            Self::Encryption => ("BitLocker 보호", "BitLocker protection"),
            Self::Protection => ("Microsoft Defender 상태", "Microsoft Defender status"),
            Self::Firewall => ("Windows 방화벽 프로필", "Windows Firewall profiles"),
            Self::Restore => ("시스템 복원 지점", "System restore points"),
            Self::Services(_) => ("관련 서비스 상태", "Related service status"),
        };
        if ko { pair.0 } else { pair.1 }
    }

    fn describe(self, obj: &Object, ko: bool, rows: &mut Rows) -> Option<()> {
        let word = |a, b| if ko { a } else { b };
        let switch = |value| match value {
            Some(true) => word("켜짐", "On"),
            Some(false) => word("꺼짐", "Off"),
            None => word("알 수 없음", "Unknown"),
        };
        let join = |items: [Option<String>; 2]| items.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        let row = match self {
            Self::Features => {
                (obj.name("Caption").or_else(|| obj.name("Name"))?, feature_status(obj.number("InstallState"), ko).into())
            }
            Self::Hotfixes => (obj.name("HotFixID")?, join([obj.name("Description"), obj.name("InstalledOn")])),
            Self::Printers => (
                obj.name("Name")?,
                join([
                    (obj.flag("Default") == Some(true)).then(|| word("기본 프린터", "Default printer").into()),
                    obj.name("DriverName"),
                ]),
            ),
            Self::Graphics => {
                let driver = obj.name("DriverVersion").map(|v| format!("{} {v}", word("드라이버", "Driver")));
                (obj.name("Name")?, driver.unwrap_or_default())
            }
            Self::Adapters => {
                (obj.name("NetConnectionID")?, join([obj.name("Name"), Some(switch(obj.flag("NetEnabled")).into())]))
            }
            Self::Disks | Self::Pools => {
                let size =
                    obj.name("Size").and_then(|v| v.parse::<u64>().ok()).map(|n| format!("{:.1} GiB", n as f64 / 1_073_741_824.));
                if self == Self::Disks {
                    (obj.name("Model")?, join([obj.name("InterfaceType"), size]))
                } else {
                    (obj.name("FriendlyName")?, size.unwrap_or_default())
                }
            }
            Self::Encryption => {
                let protected = match obj.number("ProtectionStatus") {
                    Some(0) => Some(false),
                    Some(1) => Some(true),
                    _ => None,
                };
                (obj.name("DriveLetter")?, switch(protected).into())
            }
            Self::Protection => {
                rows.push((word("바이러스 백신", "Antivirus").into(), switch(obj.flag("AntivirusEnabled")).into()));
                (word("실시간 보호", "Real-time protection").into(), switch(obj.flag("RealTimeProtectionEnabled")).into())
            }
            Self::Firewall => {
                let enabled = match obj.number("Enabled") {
                    Some(0) => Some(false),
                    Some(1) => Some(true),
                    _ => None,
                };
                (obj.name("Name")?, switch(enabled).into())
            }
            Self::Restore => (obj.name("Description")?, format!("#{}", obj.number("SequenceNumber")?)),
            Self::Services(_) => {
                let state = obj.name("State")?;
                let state = match state.as_str() {
                    "Running" => word("실행 중", "Running"),
                    "Stopped" => word("중지됨", "Stopped"),
                    "Paused" => word("일시 중지됨", "Paused"),
                    _ => &state,
                };
                (obj.name("DisplayName")?, state.into())
            }
        };
        rows.push(row);
        Some(())
    }

    // Run inside the visit's worker. All COM objects drop before the apartment.
    pub(super) fn read(self, ko: bool) -> Option<Rows> {
        let _visit = Visit::acquire()?;
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().ok()?;
        let _apartment = Apartment;
        let locator: IWbemLocator = unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }.ok()?;
        let none = BSTR::new();
        let server = unsafe {
            locator.ConnectServer(
                &BSTR::from(self.namespace()),
                &none,
                &none,
                &none,
                WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                &none,
                None,
            )
        }
        .ok()?;
        unsafe {
            CoSetProxyBlanket(
                &server,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
        }
        .ok()?;
        let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY;
        let cursor = unsafe { server.ExecQuery(&BSTR::from("WQL"), &BSTR::from(self.query()), flags, None) }.ok()?;
        let end = Instant::now() + Duration::from_secs(5);
        let mut rows = Vec::new();
        let mut block: [Option<IWbemClassObject>; 16] = std::array::from_fn(|_| None);
        let mut incomplete = false;
        loop {
            let mut count = 0;
            let result = unsafe { cursor.Next(500, &mut block, &mut count) };
            result.ok().ok()?;
            for item in &mut block[..count as usize] {
                if self.describe(&Object(item.take()?), ko, &mut rows).is_none() {
                    incomplete = true;
                }
            }
            if result.0 == WBEM_S_FALSE.0 {
                break;
            }
            if Instant::now() >= end || rows.len() >= 1024 {
                incomplete = true;
                break;
            }
        }
        rows.sort_by_cached_key(|(name, _)| name.to_lowercase());
        if incomplete {
            rows.push((
                self.title(ko).into(),
                if ko { "일부 항목을 읽지 못했어요" } else { "Some items could not be read" }.into(),
            ));
        } else if rows.is_empty() {
            rows.push((self.title(ko).into(), if ko { "표시할 항목 없음" } else { "No entries reported" }.into()));
        }
        Some(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_queries_never_start_installers_or_assume_missing_data_is_disabled() {
        assert_eq!(feature_status(Some(1), false), "Enabled");
        assert_eq!(feature_status(Some(2), false), "Disabled");
        assert_eq!(feature_status(Some(3), false), "Absent");
        assert_eq!(feature_status(None, false), "Unknown");
        assert_eq!(feature_status(Some(4), true), "알 수 없음");
        for entry in crate::deeds::windows::ENTRIES {
            if let Some(page) = super::super::catalog::target(entry.action)
                && let Some(job) = Inventory::for_page(page)
            {
                assert!(job.namespace().starts_with(r"ROOT\"));
                assert!(job.query().starts_with("SELECT "));
                assert!(!job.query().contains("Win32_Product"));
            }
        }
    }
}
