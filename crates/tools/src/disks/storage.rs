//! Read both the Storage provider and the underlying device. Numbers alone can be
//! recycled when a drive is unplugged, and a volume can span more than one disk.
use super::provider::{Provider, incomplete};
use crate::{
    admin::{Result, msg},
    frame::tr,
};
use windows::{
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, GENERIC_READ, HANDLE},
        Storage::FileSystem::*,
        System::{IO::DeviceIoControl, Ioctl::*, Variant::VARIANT},
    },
    core::{HSTRING, Owned},
};

const BASIC: &str = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7";
const RECOVERY: &str = "de94bba4-06d1-4d40-a16a-bfd50179d6ac";
const EFI: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
const RESERVED: &str = "e3c9e316-0b5c-4db8-817d-f92df00215ae";

#[derive(Clone, Default)]
pub struct Disk {
    pub number: u32,
    pub name: String,
    pub size: u64,
    pub available: u64,
    pub style: u32,
    pub health: u32,
    pub writable: bool,
    pub system: bool,
    pub partitions: Vec<Partition>,
    pub path: String,
    pub identity: String,
}

impl Disk {
    pub fn layout(&self) -> &'static str {
        match self.style {
            0 => "RAW",
            1 => "MBR",
            2 => "GPT",
            _ => "—",
        }
    }
    pub fn title(&self) -> String {
        format!("{} {} · {}", tr("디스크", "Disk"), self.number, self.name)
    }
}

#[derive(Clone, Default)]
pub struct Partition {
    pub number: u32,
    pub offset: u64,
    pub size: u64,
    pub letter: Option<char>,
    pub volume: Option<Volume>,
    pub role: Role,
    pub writable: bool,
    pub path: String,
    pub guid: String,
}

impl Partition {
    pub fn title(&self) -> String {
        let drive = self.letter.map_or_else(String::new, |c| format!("{c}:  "));
        let label = self.volume.as_ref().map_or("", |v| v.label.as_str());
        format!("{drive}{} {}   {label}", tr("파티션", "Partition"), self.number)
    }
}

#[derive(Clone, Default)]
pub struct Volume {
    pub label: String,
    pub system: String,
    pub free: Option<u64>,
    pub path: String,
    pub device: String,
}

fn handle(device: &str, access: u32) -> Result<Owned<HANDLE>> {
    let name = HSTRING::from(device.trim_end_matches('\\'));
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    unsafe {
        CreateFileW(&name, access, share, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES::default(), None)
            .map(|h| Owned::new(h))
            .map_err(msg)
    }
}

fn read<T: Default>(handle: HANDLE, code: u32) -> Result<T> {
    let mut data = T::default();
    let mut used = 0;
    let size = size_of::<T>() as u32;
    unsafe { DeviceIoControl(handle, code, None, 0, Some((&raw mut data).cast()), size, Some(&mut used), None) }.map_err(msg)?;
    if used < size {
        return Err(incomplete());
    }
    Ok(data)
}

fn extent(device: &str) -> Result<(u32, u64)> {
    if !device.starts_with(r"\\?\Volume{") {
        return Err(incomplete());
    }
    let h = handle(device, 0)?;
    let data: VOLUME_DISK_EXTENTS = read(*h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS)?;
    if data.NumberOfDiskExtents != 1 {
        return Err(incomplete());
    }
    let e = data.Extents[0];
    Ok((e.DiskNumber, e.StartingOffset as u64))
}

fn guid(id: &str) -> String {
    id.trim_matches(['{', '}']).to_ascii_lowercase()
}

fn legacy_data(tag: u32) -> bool {
    matches!(tag, 1 | 4 | 6 | 7 | 11 | 12 | 14)
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Recovery,
    Efi,
    Reserved,
    System,
    Boot,
    Data,
    #[default]
    Protected,
}

impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Self::Recovery => tr("복구", "Recovery"),
            Self::Efi => "EFI",
            Self::Reserved => "MSR",
            Self::System => tr("시스템", "System"),
            Self::Boot => tr("부팅", "Boot"),
            Self::Data => tr("데이터", "Data"),
            Self::Protected => tr("보호됨", "Protected"),
        }
    }
}

fn partition_role(gpt: &str, mbr: Option<u32>, system: Option<bool>, boot: Option<bool>) -> Role {
    match (gpt, mbr) {
        (RECOVERY, _) | (_, Some(0x27)) => Role::Recovery,
        (EFI, _) => Role::Efi,
        (RESERVED, _) => Role::Reserved,
        _ if system == Some(true) => Role::System,
        _ if boot == Some(true) => Role::Boot,
        _ if system == Some(false)
            && boot == Some(false)
            && (gpt == BASIC || (gpt.is_empty() && mbr.is_some_and(legacy_data))) =>
        {
            Role::Data
        }
        _ => Role::Protected,
    }
}

pub fn list() -> Result<Vec<Disk>> {
    inventory(&Provider::open()?)
}

fn inventory(provider: &Provider) -> Result<Vec<Disk>> {
    // Start independent provider queries before waiting for the first result set.
    let disk_rows = provider.query(
        "MSFT_Disk",
        concat!(
            "Number, UniqueId, IsReadOnly, IsOffline, FriendlyName, Size, LargestFreeExtent, ",
            "PartitionStyle, HealthStatus, IsSystem, IsBoot, Guid, Signature"
        ),
    )?;
    let partition_rows = provider.query(
        "MSFT_Partition",
        concat!(
            "DiskNumber, PartitionNumber, Offset, Size, GptType, MbrType, IsSystem, ",
            "IsBoot, IsActive, IsHidden, IsReadOnly, IsShadowCopy, IsOffline, DriveLetter, Guid"
        ),
    )?;
    let volume_rows = provider.query("MSFT_Volume", "Path, FileSystemLabel, FileSystem, SizeRemaining")?;
    let mut disks = Vec::new();
    for d in disk_rows.collect()? {
        let Some(number) = d.number("Number") else { continue };
        let unique = d.string("UniqueId");
        let path = d.string("__RELPATH");
        let writable =
            d.flag("IsReadOnly") == Some(false) && d.flag("IsOffline") == Some(false) && !unique.is_empty() && !path.is_empty();
        disks.push(Disk {
            number,
            name: d.string("FriendlyName"),
            size: d.size("Size").unwrap_or_default(),
            available: d.size("LargestFreeExtent").unwrap_or_default(),
            style: d.number("PartitionStyle").unwrap_or(u32::MAX),
            health: d.number("HealthStatus").unwrap_or(u32::MAX),
            writable,
            system: d.flag("IsSystem") != Some(false) || d.flag("IsBoot") != Some(false),
            partitions: Vec::new(),
            path,
            identity: format!("{}|{}|{}", unique, d.string("Guid"), d.string("Signature")),
        });
    }
    let mut volumes = std::collections::HashMap::new();
    for v in volume_rows.collect()? {
        let device = v.string("Path");
        let Ok(key) = extent(&device) else {
            continue;
        };
        let volume = Volume {
            label: v.string("FileSystemLabel"),
            system: v.string("FileSystem"),
            free: v.size("SizeRemaining"),
            path: v.string("__RELPATH"),
            device,
        };
        volumes.insert(key, volume);
    }
    for p in partition_rows.collect()? {
        let Some(n) = p.number("DiskNumber") else { continue };
        let Some(disk) = disks.iter_mut().find(|d| d.number == n) else { continue };
        let Some(number) = p.number("PartitionNumber") else { continue };
        let offset = p.size("Offset").ok_or_else(incomplete)?;
        let size = p.size("Size").ok_or_else(incomplete)?;
        let gpt = guid(&p.string("GptType"));
        let role = partition_role(&gpt, p.number("MbrType"), p.flag("IsSystem"), p.flag("IsBoot"));
        let writable = disk.writable
            && role == Role::Data
            && p.flag("IsActive") != Some(true)
            && p.flag("IsHidden") == Some(false)
            && p.flag("IsReadOnly") == Some(false)
            && p.flag("IsShadowCopy") != Some(true)
            && p.flag("IsOffline") != Some(true);
        let letter = p.number("DriveLetter").and_then(char::from_u32).filter(char::is_ascii_alphabetic);
        disk.partitions.push(Partition {
            number,
            offset,
            size,
            letter,
            volume: volumes.remove(&(n, offset)),
            role,
            writable,
            path: p.string("__RELPATH"),
            guid: guid(&p.string("Guid")),
        });
    }
    for disk in &mut disks {
        disk.partitions.sort_by_key(|p| p.offset);
    }
    disks.sort_by_key(|d| d.number);
    Ok(disks)
}

pub enum Action {
    Initialize(u16),
    Create(Option<u64>),
    Resize(u64),
    AddLetter(char),
    RemoveLetter(char),
    Format { system: &'static str, label: String, full: bool },
    Label(String),
    Delete,
}

pub fn protected() -> String {
    tr("보호된 파티션이거나 디스크가 바뀌었어요", "This partition is protected or the disk has changed.").into()
}

fn layout(disk: HANDLE) -> Result<Vec<PARTITION_INFORMATION_EX>> {
    // PartitionEntry is a variable-length array. Preserve natural alignment and
    // check the size returned by the driver before borrowing any records.
    let mut data = vec![0u64; 512];
    let mut used = 0;
    loop {
        let size = u32::try_from(size_of_val(&data[..])).map_err(msg)?;
        let result = unsafe {
            DeviceIoControl(
                disk,
                IOCTL_DISK_GET_DRIVE_LAYOUT_EX,
                None,
                0,
                Some(data.as_mut_ptr().cast()),
                size,
                Some(&mut used),
                None,
            )
        };
        match result {
            Ok(()) => break,
            Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() || e.code() == ERROR_MORE_DATA.to_hresult() => {
                data.resize(data.len() * 2, 0);
            }
            Err(e) => return Err(msg(e)),
        }
    }
    let offset = std::mem::offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    let used = used as usize;
    if used < offset || used > size_of_val(&data[..]) {
        return Err(incomplete());
    }
    let header = data.as_ptr().cast::<DRIVE_LAYOUT_INFORMATION_EX>();
    let count = unsafe { (*header).PartitionCount } as usize;
    if count > (used - offset) / size_of::<PARTITION_INFORMATION_EX>() {
        return Err(incomplete());
    }
    let items = unsafe { std::slice::from_raw_parts(data.as_ptr().byte_add(offset).cast::<PARTITION_INFORMATION_EX>(), count) };
    Ok(items.to_vec())
}

fn verify_partition(disk: HANDLE, part: &Partition) -> Result<()> {
    let info = layout(disk)?.into_iter().find(|p| p.PartitionNumber == part.number).ok_or_else(protected)?;
    if info.StartingOffset as u64 != part.offset || info.PartitionLength as u64 != part.size || info.IsServicePartition != 0 {
        return Err(protected());
    }
    let allowed = match info.PartitionStyle {
        PARTITION_STYLE_GPT => {
            let gpt = unsafe { info.Anonymous.Gpt };
            let forbidden = GPT_ATTRIBUTE_PLATFORM_REQUIRED.0
                | GPT_ATTRIBUTE_LEGACY_BIOS_BOOTABLE
                | GPT_ATTRIBUTE_NO_BLOCK_IO_PROTOCOL
                | GPT_BASIC_DATA_ATTRIBUTE_SERVICE
                | GPT_BASIC_DATA_ATTRIBUTE_OFFLINE
                | GPT_BASIC_DATA_ATTRIBUTE_HIDDEN.0
                | GPT_BASIC_DATA_ATTRIBUTE_READ_ONLY.0
                | GPT_BASIC_DATA_ATTRIBUTE_SHADOW_COPY.0;
            gpt.PartitionType == PARTITION_BASIC_DATA_GUID
                && guid(&format!("{:?}", gpt.PartitionId)) == part.guid
                && gpt.Attributes.0 & forbidden == 0
        }
        PARTITION_STYLE_MBR => {
            let mbr = unsafe { info.Anonymous.Mbr };
            legacy_data(mbr.PartitionType.into()) && mbr.BootIndicator == 0
        }
        _ => false,
    };
    if !allowed {
        return Err(protected());
    }
    Ok(())
}

fn size_arg(bytes: u64) -> VARIANT {
    VARIANT::from(bytes.to_string().as_str())
}

pub fn change(expected: Disk, index: Option<usize>, action: Action) -> Result<()> {
    let provider = Provider::open()?;
    let current = inventory(&provider)?
        .into_iter()
        .find(|disk| {
            disk.writable
                && disk.number == expected.number
                && disk.identity == expected.identity
                && disk.path == expected.path
                && disk.size == expected.size
                && disk.style == expected.style
        })
        .ok_or_else(protected)?;
    let disk = handle(&format!(r"\\.\PhysicalDrive{}", current.number), GENERIC_READ.0)?;
    let identity: STORAGE_DEVICE_NUMBER = read(*disk, IOCTL_STORAGE_GET_DEVICE_NUMBER)?;
    if identity.DeviceNumber != current.number {
        return Err(protected());
    }
    let Some(original) = index.and_then(|i| expected.partitions.get(i)) else {
        drop(disk);
        if index.is_some() || current.system || current.available != expected.available {
            return Err(protected());
        }
        return match action {
            Action::Initialize(style @ (1 | 2)) if current.style == 0 && current.partitions.is_empty() => {
                provider.call("MSFT_Disk", &current.path, "Initialize", &[("PartitionStyle", VARIANT::from(i32::from(style)))])
            }
            Action::Create(size) if matches!(current.style, 1 | 2) && current.available > 0 => {
                let mut args = vec![("AssignDriveLetter", VARIANT::from(true))];
                match size {
                    Some(n) if n > 0 && n <= current.available => args.push(("Size", size_arg(n))),
                    None => args.push(("UseMaximumSize", VARIANT::from(true))),
                    _ => return Err(incomplete()),
                }
                provider.call("MSFT_Disk", &current.path, "CreatePartition", &args)
            }
            _ => Err(protected()),
        };
    };
    let part = current
        .partitions
        .iter()
        .find(|p| {
            p.writable
                && p.number == original.number
                && p.guid == original.guid
                && p.path == original.path
                && p.offset == original.offset
                && p.size == original.size
                && p.letter == original.letter
                && p.volume.as_ref().map(|v| (&v.path, &v.device, &v.label, &v.system))
                    == original.volume.as_ref().map(|v| (&v.path, &v.device, &v.label, &v.system))
        })
        .ok_or_else(protected)?;
    verify_partition(*disk, part)?;
    drop(disk);
    let call = |method: &str, values: &[(&str, VARIANT)]| provider.call("MSFT_Partition", &part.path, method, values);
    match action {
        Action::Delete => call("DeleteObject", &[]),
        Action::Resize(n) if n > 0 => call("Resize", &[("Size", size_arg(n))]),
        Action::AddLetter(letter) if letter.is_ascii_uppercase() && part.letter.is_none() => {
            call("AddAccessPath", &[("AccessPath", VARIANT::from(format!("{letter}:\\").as_str()))])
        }
        Action::RemoveLetter(letter) if part.letter == Some(letter) => {
            call("RemoveAccessPath", &[("AccessPath", VARIANT::from(format!("{letter}:\\").as_str()))])
        }
        Action::Format { .. } | Action::Label(_) => {
            let volume = part.volume.as_ref().ok_or_else(incomplete)?;
            if extent(&volume.device)? != (current.number, part.offset) {
                return Err(protected());
            }
            match action {
                Action::Format { system, label, full } => provider.call(
                    "MSFT_Volume",
                    &volume.path,
                    "Format",
                    &[
                        ("FileSystem", VARIANT::from(system)),
                        ("FileSystemLabel", VARIANT::from(label.as_str())),
                        ("Full", VARIANT::from(full)),
                        ("Force", VARIANT::from(false)),
                    ],
                ),
                Action::Label(label) => provider.call(
                    "MSFT_Volume",
                    &volume.path,
                    "SetFileSystemLabel",
                    &[("FileSystemLabel", VARIANT::from(label.as_str()))],
                ),
                _ => unreachable!(),
            }
        }
        _ => Err(protected()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_identified_data_partitions_can_change() {
        let no = Some(false);
        let yes = Some(true);
        assert_eq!(partition_role(BASIC, None, no, no), Role::Data);
        assert_eq!(partition_role("", Some(7), no, no), Role::Data);
        for (gpt, mbr, system, boot) in [
            (RECOVERY, None, no, no),
            (EFI, None, no, no),
            (RESERVED, None, no, no),
            ("", Some(0x27), no, no),
            (BASIC, None, no, yes),
            (BASIC, None, yes, no),
            (BASIC, None, None, no),
            ("", None, no, no),
            ("", Some(0xef), no, no),
        ] {
            assert_ne!(partition_role(gpt, mbr, system, boot), Role::Data);
        }
    }

    #[test]
    #[ignore = "read-only inventory of real storage, emits counts only"]
    fn storage_inventory() {
        let started = std::time::Instant::now();
        let disks = list().unwrap();
        let partitions: usize = disks.iter().map(|d| d.partitions.len()).sum();
        let volumes = disks.iter().flat_map(|d| &d.partitions).filter(|p| p.volume.is_some()).count();
        println!("disks={} partitions={} volumes={} elapsed={:?}", disks.len(), partitions, volumes, started.elapsed());
        assert!(!disks.is_empty());
        assert!(disks.iter().all(|d| !d.path.is_empty()));
        assert!(disks.iter().flat_map(|d| &d.partitions).all(|p| !p.path.is_empty() && p.size > 0));
    }

    #[test]
    #[ignore = "disposable hosted VHDX only"]
    fn hosted_disk() {
        let Ok(number) = std::env::var("TSUTA_ADMIN_VHD") else {
            return;
        };
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(std::env::var("RUNNER_ENVIRONMENT").as_deref(), Ok("github-hosted"));
        let number = number.parse::<u32>().unwrap();
        let unique = std::env::var("TSUTA_ADMIN_DISK_ID").unwrap();
        assert!(!unique.is_empty());
        let current = || {
            let disk = list().unwrap().into_iter().find(|d| d.number == number).unwrap();
            assert!(!disk.system && disk.writable && disk.size == 256 * 1024 * 1024);
            assert!(disk.identity.starts_with(&format!("{unique}|")));
            disk
        };
        let disk = current();
        assert!(disk.style == 0 && disk.partitions.is_empty());
        change(disk, None, Action::Initialize(2)).unwrap();
        let disk = current();
        assert_eq!(disk.style, 2);
        change(disk, None, Action::Create(Some(128 * 1024 * 1024))).unwrap();
        let mut disk = current();
        let index = disk.partitions.iter().position(|p| p.writable && p.size == 128 * 1024 * 1024).unwrap();
        for _ in 0..20 {
            if disk.partitions[index].volume.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            disk = current();
        }
        assert!(disk.partitions[index].volume.is_some());
        let mut stale = disk.clone();
        stale.partitions[index].offset += 1;
        assert!(change(stale, Some(index), Action::Delete).is_err());
        change(disk, Some(index), Action::Format { system: "NTFS", label: "TsutaTest".into(), full: false }).unwrap();
        let disk = current();
        let volume = disk.partitions[index].volume.as_ref().unwrap();
        assert!(volume.system.eq_ignore_ascii_case("NTFS") && volume.label == "TsutaTest");
        change(disk, Some(index), Action::Label("Verified".into())).unwrap();
        let disk = current();
        assert_eq!(disk.partitions[index].volume.as_ref().unwrap().label, "Verified");
        change(disk, Some(index), Action::Resize(160 * 1024 * 1024)).unwrap();
        let disk = current();
        assert_eq!(disk.partitions[index].size, 160 * 1024 * 1024);
        let id = disk.partitions[index].guid.clone();
        change(disk, Some(index), Action::Delete).unwrap();
        assert!(current().partitions.iter().all(|p| p.guid != id));
    }
}
