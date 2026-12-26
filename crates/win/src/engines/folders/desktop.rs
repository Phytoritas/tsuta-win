//! Folders on the desktop. Windows draws previews into its own yellow picture of a folder with something in it, and
//! only an icon in its desktop.ini comes before that. An icon somebody chose stays.

use super::super::personal::{Result, save};
use super::known::{self, read, stays_here, write};
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, IShellItem, IThumbnailCache, LocalThumbnailCache, SHCreateItemFromParsingName, SHFILEINFOW,
    SHGFI_ICONLOCATION, SHGetFileInfoW, WTS_FORCEEXTRACTION,
};
use windows::core::HSTRING;

const RECORD: &str = "desktop-folders.json";
const INI: &str = "desktop.ini";

/// What a folder was like. Windows knows it by its number, too, when it was moved.
#[derive(Serialize, Deserialize)]
struct Dressed {
    folder: PathBuf,
    number: u64,
    /// It had a desktop.ini, and that had the part for icons.
    file: bool,
    part: bool,
    /// We marked the folder as one with a desktop.ini.
    marked: bool,
}

pub(super) fn place() -> Option<PathBuf> {
    known::place(&FOLDERID_Desktop)
}

fn recorded(home: &Path) -> Result<Vec<Dressed>> {
    let file = home.join(RECORD);
    Ok(if file.try_exists()? { serde_json::from_slice(&fs::read(file)?)? } else { Vec::new() })
}

/// Only for its times, its number and its place.
fn open(folder: &Path) -> std::io::Result<fs::File> {
    let rights = FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES;
    fs::OpenOptions::new().access_mode(rights.0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(folder)
}

fn number(folder: &fs::File) -> Result<u64> {
    let mut about = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(folder.as_raw_handle()), &mut about)? };
    Ok(u64::from(about.nFileIndexHigh) << 32 | u64::from(about.nFileIndexLow))
}

/// The user may sort the desktop by time, so a folder keeps its own.
fn in_its_time<T>(folder: &fs::File, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let about = folder.metadata()?;
    let times = fs::FileTimes::new().set_modified(about.modified()?).set_accessed(about.accessed()?);
    let done = work();
    let _ = folder.set_times(times);
    done
}

/// Not links, not what is only in a cloud, and nothing empty, for that already has the colour of plain folders.
/// In a Git repository the file would appear as a change.
fn wants(entry: &fs::DirEntry) -> bool {
    let elsewhere =
        FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    let folder = entry.path();
    entry.file_type().is_ok_and(|kind| kind.is_dir())
        && entry.metadata().is_ok_and(|about| about.file_attributes() & elsewhere.0 == 0)
        && fs::read_dir(&folder).is_ok_and(|mut inside| inside.any(|entry| entry.is_ok_and(|entry| entry.file_name() != INI)))
        && !folder.join(".git").exists()
        && ["IconResource", "IconFile"].iter().all(|key| read(&folder, key).is_none())
}

/// Dresses the folders that have something in them and returns those that look different now.
pub(super) fn apply(home: &Path, desktop: &Path, icon: &str) -> Result<Vec<PathBuf>> {
    if !stays_here(desktop) {
        return Ok(Vec::new());
    }
    let found: Vec<_> = fs::read_dir(desktop)?.flatten().filter(wants).map(|entry| entry.path()).collect();
    if found.is_empty() {
        return Ok(found);
    }
    let mut record = recorded(home)?;
    let mut fresh = Vec::new();
    for folder in found {
        let Ok(number) = open(&folder).map_err(Into::into).and_then(|open| number(&open)) else { continue };
        // Somebody may have taken our icon away. What was there before us still counts.
        fresh.push(match record.iter().position(|known| known.number == number) {
            Some(place) => Dressed { folder, ..record.swap_remove(place) },
            None => {
                let (file, part) = (folder.join(INI).exists(), known::has_part(&folder));
                Dressed { folder, number, file, part, marked: false }
            }
        });
    }
    let from = record.len();
    record.extend(fresh);
    save(&home.join(RECORD), &record)?;
    let mut changed = Vec::new();
    let mut marked = false;
    for one in &mut record[from..] {
        if dress(one, icon).is_ok() {
            marked |= one.marked;
            changed.push(one.folder.clone());
        }
    }
    if marked {
        save(&home.join(RECORD), &record)?;
    }
    Ok(changed)
}

fn dress(one: &mut Dressed, icon: &str) -> Result<()> {
    let folder = open(&one.folder)?;
    let ini = one.folder.join(INI);
    in_its_time(&folder, || {
        write(&one.folder, "IconResource", Some(icon))?;
        if !one.file {
            let how = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
            unsafe { SetFileAttributesW(&HSTRING::from(ini.as_path()), how)? };
        }
        Ok(())
    })?;
    // Older versions of Windows look into the file only when the folder is marked.
    let flags = folder.metadata()?.file_attributes();
    if flags & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_SYSTEM).0 == 0 && !shows(&one.folder, icon) {
        one.marked |= mark(&one.folder, flags | FILE_ATTRIBUTE_READONLY.0).is_ok();
    }
    preview_again(&one.folder);
    Ok(())
}

/// Windows finds the preview it once made of a folder by the time of the last change, which stays as it was. So the
/// yellow one would remain on the desktop. Making it again throws the old one away, even when nothing comes of it.
fn preview_again(folder: &Path) {
    let again = || -> windows::core::Result<()> {
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(folder), None)?;
            let kept: IThumbnailCache = CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER)?;
            kept.GetThumbnail(&item, 96, WTS_FORCEEXTRACTION, None, None, None)
        }
    };
    let _ = again();
}

fn mark(folder: &Path, flags: u32) -> windows::core::Result<()> {
    let known = FILE_ATTRIBUTE_READONLY
        | FILE_ATTRIBUTE_HIDDEN
        | FILE_ATTRIBUTE_SYSTEM
        | FILE_ATTRIBUTE_ARCHIVE
        | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
    let flags = FILE_FLAGS_AND_ATTRIBUTES(flags) & known;
    let flags = if flags.0 == 0 { FILE_ATTRIBUTE_NORMAL } else { flags };
    unsafe { SetFileAttributesW(&HSTRING::from(folder), flags) }
}

fn shows(folder: &Path, icon: &str) -> bool {
    let mut about = SHFILEINFOW::default();
    let (path, size) = (HSTRING::from(folder), size_of::<SHFILEINFOW>() as u32);
    let found = unsafe { SHGetFileInfoW(&path, Default::default(), Some(&mut about), size, SHGFI_ICONLOCATION) };
    let end = about.szDisplayName.iter().position(|letter| *letter == 0).unwrap_or(0);
    let shown = String::from_utf16_lossy(&about.szDisplayName[..end]);
    found != 0 && icon.rsplit_once(',').is_some_and(|(file, _)| file.eq_ignore_ascii_case(&shown))
}

/// Takes our icons away again, also from folders that were moved. What somebody else wrote since then stays.
pub(super) fn restore(home: &Path, icon: &str) -> Result<Vec<PathBuf>> {
    let mut changed = Vec::new();
    for mut one in recorded(home)? {
        let ours = |folder: &Path| read(folder, "IconResource").is_some_and(|now| now.eq_ignore_ascii_case(icon));
        if !ours(&one.folder) {
            match moved(&one).filter(|folder| ours(folder)) {
                Some(folder) => one.folder = folder,
                None => continue,
            }
        }
        if undress(&one).is_ok() {
            changed.push(one.folder);
        }
    }
    if home.join(RECORD).try_exists()? {
        fs::remove_file(home.join(RECORD))?;
    }
    Ok(changed)
}

fn undress(one: &Dressed) -> Result<()> {
    let folder = open(&one.folder)?;
    let ini = one.folder.join(INI);
    in_its_time(&folder, || {
        write(&one.folder, "IconResource", None)?;
        if !one.part && !known::has_part(&one.folder) {
            known::remove_part(&one.folder)?;
        }
        if !one.file && fs::metadata(&ini)?.len() == 0 {
            unsafe { SetFileAttributesW(&HSTRING::from(ini.as_path()), FILE_ATTRIBUTE_NORMAL)? };
            fs::remove_file(&ini)?;
        }
        Ok(())
    })?;
    if one.marked {
        mark(&one.folder, folder.metadata()?.file_attributes() & !FILE_ATTRIBUTE_READONLY.0)?;
    }
    preview_again(&one.folder);
    Ok(())
}

/// Where a folder is now, as long as it is on the same drive.
fn moved(one: &Dressed) -> Option<PathBuf> {
    let near = one.folder.ancestors().skip(1).find_map(|near| open(near).ok())?;
    let id = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: one.number as i64 },
    };
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    unsafe {
        let near = HANDLE(near.as_raw_handle());
        let found = OpenFileById(near, &id, FILE_READ_ATTRIBUTES.0, share, None, FILE_FLAG_BACKUP_SEMANTICS).ok()?;
        let found = fs::File::from_raw_handle(found.0);
        let mut letters = vec![0; 1 << 15];
        let length = GetFinalPathNameByHandleW(HANDLE(found.as_raw_handle()), &mut letters, FILE_NAME_NORMALIZED) as usize;
        let path = String::from_utf16(letters.get(..length)?).ok()?;
        Some(PathBuf::from(path.strip_prefix(r"\\?\")?)).filter(|path| path.is_dir())
    }
}

struct Signal(HANDLE);

unsafe impl Send for Signal {}
unsafe impl Sync for Signal {}

impl Drop for Signal {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Dresses folders that get to the desktop later, until it is dropped.
pub(in super::super) struct Watch(Arc<Signal>);

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = unsafe { SetEvent(self.0.0) };
    }
}

/// Time for a new folder to get its name and what belongs into it.
const CALM: u32 = 6_000;

impl Watch {
    pub fn start(home: PathBuf) -> Option<Watch> {
        let leave = Arc::new(Signal(unsafe { CreateEventW(None, true, false, None) }.ok()?));
        let watch = Watch(leave.clone());
        let run = move || {
            use windows::Win32::System::Com::*;
            let entered = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
            let _ = follow(&home, &leave);
            if entered {
                unsafe { CoUninitialize() }
            }
        };
        std::thread::Builder::new().name("desktop folders".to_owned()).stack_size(512 * 1024).spawn(run).ok()?;
        Some(watch)
    }
}

fn follow(home: &Path, leave: &Signal) -> Result<()> {
    let desktop = place().ok_or("no desktop")?;
    let what = FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;
    let changed = unsafe { FindFirstChangeNotificationW(&HSTRING::from(desktop.as_path()), false, what)? };
    let look = || {
        let mut again = false;
        loop {
            if unsafe { WaitForSingleObject(leave.0, CALM) } != WAIT_TIMEOUT {
                return;
            }
            if again && unsafe { FindNextChangeNotification(changed) }.is_err() {
                return;
            }
            again = true;
            {
                let _turn = super::turn();
                if unsafe { WaitForSingleObject(leave.0, 0) } != WAIT_TIMEOUT {
                    return;
                }
                let icon = super::Common::here().map(|common| common.icon());
                if let Ok(folders) = icon.and_then(|icon| apply(home, &desktop, &icon)) {
                    super::tell(&folders);
                }
            }
            let woken = unsafe { WaitForMultipleObjects(&[leave.0, changed], false, INFINITE) };
            if woken.0 != WAIT_OBJECT_0.0 + 1 {
                return;
            }
        }
    };
    look();
    let _ = unsafe { FindCloseChangeNotification(changed) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn only_folders_without_an_icon_are_dressed_and_nothing_of_it_stays() {
        let home = std::env::temp_dir().join(format!("tsuta-desktop-folders-{}", std::process::id()));
        let desktop = home.join("바탕 화면");
        let make = |name: &str, ini: Option<&[u8]>| {
            let folder = desktop.join(name);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("잎.txt"), "leaf").unwrap();
            if let Some(ini) = ini {
                fs::write(folder.join(INI), ini).unwrap();
            }
            let old = SystemTime::now() - Duration::from_secs(86_400 * 30);
            open(&folder).unwrap().set_times(fs::FileTimes::new().set_modified(old)).unwrap();
            folder
        };
        let (view, own) = (b"[ViewState]\r\nMode=\r\nVid=\r\n", b"[.ShellClassInfo]\r\nIconFile=D:\\mine.ico\r\n");
        let plain = make("새 폴더", None);
        let seen = make("seen", Some(view));
        let chosen = make("chosen", Some(own));
        let code = make("code", None);
        fs::create_dir(code.join(".git")).unwrap();
        fs::create_dir(desktop.join("empty")).unwrap();
        let icon = r"C:\Program Files\Tsuta Win\icons\folder.ico,0";
        let time = |folder: &Path| fs::metadata(folder).unwrap().modified().unwrap();
        let before = [time(&plain), time(&seen)];
        let mut dressed = apply(&home, &desktop, icon).unwrap();
        dressed.sort();
        assert_eq!(dressed, [seen.clone(), plain.clone()]);
        assert_eq!([time(&plain), time(&seen)], before);
        let ini = fs::metadata(plain.join(INI)).unwrap().file_attributes();
        assert_eq!(ini & 6, 6);
        assert_eq!(read(&plain, "IconResource").as_deref(), Some(icon));
        assert!(apply(&home, &desktop, icon).unwrap().is_empty());
        // One of them is put away before the original icons come back.
        let away = home.join("elsewhere");
        fs::rename(&plain, &away).unwrap();
        assert_eq!(restore(&home, icon).unwrap().len(), 2);
        assert!(!away.join(INI).exists() && !home.join(RECORD).exists());
        assert_eq!(fs::read(seen.join(INI)).unwrap(), view);
        assert_eq!(fs::read(chosen.join(INI)).unwrap(), own);
        assert_eq!([time(&away), time(&seen)], before);
        assert_eq!(fs::metadata(&away).unwrap().file_attributes() & 1, 0);
        fs::remove_dir_all(home).unwrap();
    }
}
