use super::{Drive, registry_text, text};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::GetActiveProcessorCount;
use windows::Win32::System::WindowsProgramming::{DRIVE_FIXED, GetUserNameW};
use windows::core::{PCWSTR, PWSTR, w};

/// Skip network shares and empty readers. Capacity and free bytes both reflect the current user's quota.
pub(super) fn drives() -> Vec<Drive> {
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();
    for (bit, letter) in ('A'..='Z').enumerate() {
        if mask & (1 << bit) == 0 {
            continue;
        }
        let path = [letter as u16, b':' as u16, b'\\' as u16, 0];
        let root = PCWSTR(path.as_ptr());
        if unsafe { GetDriveTypeW(root) } != DRIVE_FIXED {
            continue;
        }
        let (mut free, mut total) = (0, 0);
        let read = unsafe { GetDiskFreeSpaceExW(root, Some(&mut free), Some(&mut total), None) };
        if read.is_ok() && total != 0 && free <= total {
            drives.push(Drive { name: format!("{letter}:"), free, total });
        }
    }
    drives
}

pub(super) fn account() -> Option<String> {
    let mut buffer = [0; 257]; // UNLEN and the terminator
    let mut length = buffer.len() as u32;
    unsafe { GetUserNameW(Some(PWSTR(buffer.as_mut_ptr())), &mut length) }.ok()?;
    let name = text(&buffer);
    (!name.is_empty()).then_some(name)
}

pub(super) fn about(korean: bool) -> Vec<(String, String)> {
    let value = |path, name| registry_text(HKEY_LOCAL_MACHINE, path, name);
    let mut rows = Vec::new();
    let mut add = |ko: &str, en: &str, value: String| {
        rows.push((if korean { ko } else { en }.to_owned(), value));
    };
    let mut name = [0; 256];
    let mut length = name.len() as u32;
    if unsafe { GetComputerNameExW(ComputerNameDnsHostname, Some(PWSTR(name.as_mut_ptr())), &mut length) }.is_ok() {
        add("장치 이름", "Device name", text(&name));
    }
    if let Some(cpu) = value(w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"), w!("ProcessorNameString")) {
        add("프로세서", "Processor", cpu);
    }
    let count = unsafe { GetActiveProcessorCount(u16::MAX) };
    if count != 0 {
        add("논리 프로세서", "Logical processors", count.to_string());
    }
    let mut memory = 0;
    if unsafe { GetPhysicallyInstalledSystemMemory(&mut memory) }.is_ok() && memory != 0 {
        add("설치된 RAM", "Installed RAM", format!("{:.1} GB", memory as f64 / 1_048_576.0));
    }
    let mut system = SYSTEM_INFO::default();
    unsafe { GetNativeSystemInfo(&mut system) };
    let arch = match unsafe { system.Anonymous.Anonymous.wProcessorArchitecture } {
        PROCESSOR_ARCHITECTURE_AMD64 => Some("x64"),
        PROCESSOR_ARCHITECTURE_ARM64 => Some("ARM64"),
        PROCESSOR_ARCHITECTURE_INTEL => Some("x86"),
        PROCESSOR_ARCHITECTURE_ARM => Some("ARM"),
        _ => None,
    };
    if let Some(arch) = arch {
        add("시스템 종류", "System type", arch.to_owned());
    }
    let key = w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    if let Some(version) = value(key, w!("DisplayVersion")) {
        add("Windows 버전", "Windows version", version);
    }
    if let Some(build) = value(key, w!("CurrentBuildNumber")) {
        add("OS 빌드", "OS build", build);
    }
    rows
}
