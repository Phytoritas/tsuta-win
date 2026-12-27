//! Use instance IDs across refreshes. A DEVINST is valid only for the live device tree.
use crate::{
    admin::{Result, msg},
    frame::tr,
};
use std::collections::HashMap;
use windows::{
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::*},
        Foundation::{DEVPROPKEY, ERROR_GEN_FAILURE, ERROR_INSUFFICIENT_BUFFER, ERROR_NO_MORE_ITEMS, HWND},
    },
    core::{BOOL, HSTRING, Owned, PCWSTR},
};

pub struct Device {
    pub id: String,
    pub name: String,
    pub class: String,
    pub maker: String,
    pub problem: Option<u32>,
    pub version: String,
}

impl Device {
    pub fn state(&self) -> String {
        match self.problem {
            Some(0) => tr("정상", "Working").into(),
            Some(n) if n == CM_PROB_DISABLED.0 => tr("사용 안 함", "Disabled").into(),
            Some(n) => format!("{} {n}", tr("코드", "Code")),
            None => tr("연결 안 됨", "Disconnected").into(),
        }
    }

    pub fn disabled(&self) -> bool {
        self.problem == Some(CM_PROB_DISABLED.0)
    }
}

fn check(status: CONFIGRET) -> Result<()> {
    if status == CR_SUCCESS {
        return Ok(());
    }
    let code = unsafe { CM_MapCrToWin32Err(status, ERROR_GEN_FAILURE.0) };
    Err(std::io::Error::from_raw_os_error(code as i32).to_string())
}

fn data() -> SP_DEVINFO_DATA {
    SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() }
}

fn property(set: HDEVINFO, device: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<String> {
    let mut raw = vec![0u8; 256];
    let mut size = 0;
    let mut kind = DEVPROPTYPE::default();
    loop {
        let result = unsafe { SetupDiGetDevicePropertyW(set, device, key, &mut kind, Some(&mut raw), Some(&mut size), 0) };
        match result {
            Ok(()) => break,
            Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => raw.resize(size as usize, 0),
            Err(_) => return None,
        }
    }
    decode(kind, &raw[..size as usize])
}

pub(super) fn decode(kind: DEVPROPTYPE, bytes: &[u8]) -> Option<String> {
    if kind == DEVPROP_TYPE_FILETIME {
        let ticks = u64::from_le_bytes(bytes.try_into().ok()?);
        let t = chrono::DateTime::from_timestamp((ticks / 10_000_000) as i64 - 11_644_473_600, 0)?;
        return Some(t.format("%Y-%m-%d").to_string());
    }
    if !matches!(kind, DEVPROP_TYPE_STRING | DEVPROP_TYPE_STRING_LIST) {
        return None;
    }
    let words: Vec<_> = bytes.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
    let text = String::from_utf16_lossy(&words).trim_end_matches('\0').replace('\0', "\r\n");
    (!text.is_empty()).then_some(text)
}

pub(super) fn localized(id: &str, key: &DEVPROPKEY) -> Option<String> {
    let mut node = 0;
    let found = unsafe { CM_Locate_DevNodeW(&mut node, &HSTRING::from(id), CM_LOCATE_DEVNODE_PHANTOM) };
    if found != CR_SUCCESS {
        return None;
    }
    let mut raw = vec![0; 512];
    let mut kind = DEVPROPTYPE::default();
    loop {
        let mut n = raw.len() as u32;
        match unsafe { CM_Get_DevNode_PropertyW(node, key, &mut kind, Some(raw.as_mut_ptr()), &mut n, 0) } {
            CR_SUCCESS => return decode(kind, &raw[..n as usize]),
            CR_BUFFER_SMALL if n as usize > raw.len() => raw.resize(n as usize, 0),
            _ => return None,
        }
    }
}

fn instance(set: HDEVINFO, device: &SP_DEVINFO_DATA) -> Result<String> {
    let mut id = vec![0; 256];
    let mut length = 0;
    loop {
        match unsafe { SetupDiGetDeviceInstanceIdW(set, device, Some(&mut id), Some(&mut length)) } {
            Ok(()) => return String::from_utf16(&id[..length.saturating_sub(1) as usize]).map_err(msg),
            Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => id.resize(length as usize, 0),
            Err(e) => return Err(msg(e)),
        }
    }
}

fn status(node: u32) -> Option<u32> {
    let mut flags = CM_DEVNODE_STATUS_FLAGS::default();
    let mut problem = CM_PROB::default();
    let result = unsafe { CM_Get_DevNode_Status(&mut flags, &mut problem, node, 0) };
    (result == CR_SUCCESS).then_some(problem.0)
}

pub(super) fn class_name(guid: &windows::core::GUID, fallback: impl FnOnce() -> Option<String>) -> String {
    let mut text = [0; 256];
    if unsafe { SetupDiGetClassDescriptionW(guid, &mut text, None) }.is_ok() {
        String::from_utf16_lossy(&text).trim_end_matches('\0').to_owned()
    } else {
        fallback().unwrap_or_else(|| tr("기타 장치", "Other devices").into())
    }
}

pub fn list(hidden: bool) -> Result<Vec<Device>> {
    let mut items = match super::query::devices(hidden) {
        Ok(items) if !items.is_empty() => items,
        _ => enumerate(hidden)?,
    };
    items.sort_by_cached_key(|v| (v.class.to_lowercase(), v.name.to_lowercase()));
    Ok(items)
}

fn enumerate(hidden: bool) -> Result<Vec<Device>> {
    let mut flags = DIGCF_ALLCLASSES;
    if !hidden {
        flags |= DIGCF_PRESENT;
    }
    let set = unsafe { Owned::new(SetupDiGetClassDevsW(None, PCWSTR::null(), None, flags).map_err(msg)?) };
    let mut classes = HashMap::new();
    let mut all = Vec::new();
    for i in 0.. {
        let mut dev = data();
        match unsafe { SetupDiEnumDeviceInfo(*set, i, &mut dev) } {
            Ok(()) => (),
            Err(e) if e.code() == ERROR_NO_MORE_ITEMS.to_hresult() => break,
            Err(e) => return Err(msg(e)),
        }
        // Removal between enumeration and the instance lookup is normal.
        let Ok(id) = instance(*set, &dev) else {
            continue;
        };
        let read = |key: &DEVPROPKEY| property(*set, &dev, key);
        let class = classes
            .entry(dev.ClassGuid.to_u128())
            .or_insert_with(|| class_name(&dev.ClassGuid, || read(&DEVPKEY_Device_Class)))
            .clone();
        let name = read(&DEVPKEY_Device_FriendlyName)
            .or_else(|| read(&DEVPKEY_Device_DeviceDesc))
            .or_else(|| read(&DEVPKEY_Device_BusReportedDeviceDesc))
            .unwrap_or_else(|| id.clone());
        all.push(Device {
            id,
            name,
            class,
            problem: status(dev.DevInst),
            maker: read(&DEVPKEY_Device_Manufacturer).unwrap_or_default(),
            version: read(&DEVPKEY_Device_DriverVersion).unwrap_or_default(),
        });
    }
    Ok(all)
}

fn open(id: &str) -> Result<(Owned<HDEVINFO>, SP_DEVINFO_DATA)> {
    let set = unsafe { Owned::new(SetupDiCreateDeviceInfoList(None, None).map_err(msg)?) };
    let mut dev = data();
    unsafe { SetupDiOpenDeviceInfoW(*set, &HSTRING::from(id), None, 0, Some(&mut dev)) }.map_err(msg)?;
    if !instance(*set, &dev)?.eq_ignore_ascii_case(id) {
        return Err(tr("장치가 바뀌었어요", "The device changed").into());
    }
    Ok((set, dev))
}

pub fn properties(id: &str) -> Result<String> {
    let (set, dev) = open(id)?;
    let mut text = format!("{}    {id}", tr("인스턴스", "Instance"));
    for (label, key) in [
        (tr("장치", "Device"), DEVPKEY_Device_DeviceDesc),
        (tr("제조업체", "Manufacturer"), DEVPKEY_Device_Manufacturer),
        (tr("위치", "Location"), DEVPKEY_Device_LocationInfo),
        (tr("상위 장치", "Parent"), DEVPKEY_Device_Parent),
        (tr("서비스", "Service"), DEVPKEY_Device_Service),
        (tr("드라이버 공급자", "Driver provider"), DEVPKEY_Device_DriverProvider),
        (tr("드라이버 버전", "Driver version"), DEVPKEY_Device_DriverVersion),
        (tr("드라이버 날짜", "Driver date"), DEVPKEY_Device_DriverDate),
        ("INF", DEVPKEY_Device_DriverInfPath),
        (tr("하드웨어 ID", "Hardware IDs"), DEVPKEY_Device_HardwareIds),
        (tr("호환 ID", "Compatible IDs"), DEVPKEY_Device_CompatibleIds),
    ] {
        if let Some(value) = property(*set, &dev, &key) {
            text.push_str(&format!("\r\n\r\n{label}    {value}"));
        }
    }
    Ok(text)
}

#[derive(Clone, Copy)]
pub enum Action {
    Enable,
    Disable,
    Update,
    Rollback,
    Uninstall,
    Eject,
}

pub fn change(id: &str, action: Action, owner: isize) -> Result<bool> {
    let (set, dev) = open(id)?;
    let mut restart = BOOL::default();
    let hwnd = HWND(owner as _);
    unsafe {
        match action {
            Action::Enable => check(CM_Enable_DevNode(dev.DevInst, 0))?,
            Action::Disable => check(CM_Disable_DevNode(dev.DevInst, CM_DISABLE_PERSIST))?,
            Action::Update => DiShowUpdateDevice(Some(hwnd), *set, &dev, 0, Some(&mut restart)).map_err(msg)?,
            Action::Rollback => {
                DiRollbackDriver(*set, &dev, Some(hwnd), DIROLLBACKDRIVER_FLAGS::default(), Some(&mut restart)).map_err(msg)?
            }
            Action::Uninstall => DiUninstallDevice(hwnd, *set, &dev, 0, Some(&mut restart)).map_err(msg)?,
            Action::Eject => {
                let mut veto = PNP_VETO_TYPE::default();
                let mut reason = [0u16; 260];
                check(CM_Request_Device_EjectW(dev.DevInst, Some(&mut veto), Some(&mut reason), 0))
                    .map_err(|e| format!("{e}\n{}", String::from_utf16_lossy(&reason).trim_end_matches('\0')))?;
            }
        }
    }
    Ok(restart.as_bool())
}

pub fn rescan() -> Result<bool> {
    let mut root = 0;
    unsafe {
        check(CM_Locate_DevNodeW(&mut root, PCWSTR::null(), CM_LOCATE_DEVNODE_NORMAL))?;
        check(CM_Reenumerate_DevNode(root, CM_REENUMERATE_SYNCHRONOUS))?;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, fmt::Debug, time::Instant};

    #[derive(Default)]
    struct Audit {
        errors: usize,
        transitions: usize,
        details: bool,
    }

    impl Audit {
        fn column<T: Eq + Debug>(&mut self, id: &str, name: &str, before: Option<T>, query: T, after: Option<T>) {
            let actual = Some(query);
            if (before.is_none() || after.is_none()) && (before == actual || after == actual) {
                // The hotplug itself is already counted as a change in presence.
                return;
            }
            self.field(id, name, before, actual, after);
        }

        fn field<T: Eq + Debug>(&mut self, id: &str, name: &str, before: T, actual: T, after: T) {
            if before == actual && actual == after {
                return;
            }
            // A device changing in another column cannot excuse a wrong value here.
            let changed = before != after && (actual == before || actual == after);
            let label = if changed {
                self.transitions += 1;
                "transition"
            } else {
                self.errors += 1;
                "mismatch"
            };
            if self.details {
                println!("{label} id={id:?} field={name} setupapi_before={before:?} query={actual:?} setupapi_after={after:?}");
            } else {
                println!("{label} field={name}");
            }
        }
    }

    fn audit(before: &[Device], devices: &[Device], after: &[Device], details: bool) -> Audit {
        let mut audit = Audit { details, ..Default::default() };
        let mut rows = BTreeMap::new();
        for (slot, list) in [before, devices, after].into_iter().enumerate() {
            for d in list {
                let copies = rows.entry(d.id.to_ascii_lowercase()).or_insert([None; 3]);
                if copies[slot].replace(d).is_some() {
                    audit.errors += 1;
                    if details {
                        println!("duplicate id={:?} snapshot={slot}", d.id);
                    }
                }
            }
        }
        for (_, [before, actual, after]) in rows {
            let id = &actual.or(before).or(after).unwrap().id;
            audit.field(id, "present", before.is_some(), actual.is_some(), after.is_some());
            // If the node came or went, its visible fields still have to agree
            // with the reference from the side on which it existed.
            let Some(q) = actual else { continue };
            if before.is_none() && after.is_none() {
                continue;
            }
            let mut column = |name: &str, value: fn(&Device) -> &str| {
                audit.column(id, name, before.map(value), value(q), after.map(value));
            };
            // Without a name the ID stands in for it, and Windows gives its letters in either case.
            column("name", |d| if d.name.eq_ignore_ascii_case(&d.id) { "" } else { &d.name });
            column("class", |d| &d.class);
            column("manufacturer", |d| &d.maker);
            column("driver_version", |d| &d.version);
            audit.column(id, "problem", before.map(|d| d.problem), q.problem, after.map(|d| d.problem));
        }
        audit
    }

    #[test]
    fn hotplug_does_not_hide_a_bad_column_or_an_unexpected_device() {
        let node = |name: &str, problem| Device {
            id: "fixture".into(),
            name: name.into(),
            class: "class".into(),
            maker: "maker".into(),
            version: "1".into(),
            problem: Some(problem),
        };
        let start = [node("one", 0)];
        let end = [node("two", 1)];
        let mixed = [node("one", 1)];
        assert_eq!(audit(&start, &mixed, &end, false).errors, 0);
        assert_eq!(audit(&start, &[], &[], false).errors, 0);
        assert_eq!(audit(&[], &end, &end, false).errors, 0);
        assert_eq!(audit(&[], &end, &end, false).transitions, 1);
        assert_eq!(audit(&[], &mixed, &end, false).errors, 1);
        assert_eq!(audit(&start, &[], &start, false).errors, 1);
        assert_eq!(audit(&[], &mixed, &[], false).errors, 1);
        assert_eq!(audit(&start, &[node("one", 0), node("one", 0)], &start, false).errors, 1);
        assert_eq!(audit(&start, &[node("other", 0)], &end, false).errors, 1);
        assert_eq!(audit(&start, &[node("one", 1)], &start, false).errors, 1);
        let mut wrong = node("one", 0);
        wrong.maker = "other".into();
        assert_eq!(audit(&start, &[wrong], &end, false).errors, 1);
    }

    #[test]
    #[ignore = "reads real devices, reports identities only on a disposable hosted Windows runner"]
    fn enumerate_and_reopen() {
        let details = std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
            && std::env::var("RUNNER_OS").as_deref() == Ok("Windows");
        let started = Instant::now();
        let before = enumerate(false).unwrap();
        println!("setupapi_before={} elapsed={:?}", before.len(), started.elapsed());
        let started = Instant::now();
        let devices = super::super::query::devices(false).unwrap();
        println!("devices={} elapsed={:?}", devices.len(), started.elapsed());
        let started = Instant::now();
        let after = enumerate(false).unwrap();
        println!("setupapi_after={} elapsed={:?}", after.len(), started.elapsed());
        let result = audit(&before, &devices, &after, details);
        println!("mismatches={} transitions={}", result.errors, result.transitions);
        if result.errors != 0 && details {
            // Distinguish the fast translation path from the Windows-localized bulk query.
            // Diagnostics only: a second read can never make an earlier error pass.
            let native = super::super::query::windows_localized().unwrap();
            let last = enumerate(false).unwrap();
            println!("DevQueryFlagLocalize comparison");
            let reference = audit(&after, &native, &last, details);
            println!("native_mismatches={} transitions={}", reference.errors, reference.transitions);
        }
        assert_eq!(result.errors, 0);
        for device in devices {
            assert!(!device.id.is_empty());
            if properties(&device.id).is_ok() {
                return;
            }
            assert!(
                !enumerate(false).unwrap().iter().any(|d| d.id.eq_ignore_ascii_case(&device.id)),
                "could not reopen a present device"
            );
        }
        panic!("no device could be reopened");
    }
}
