//! The service knows no client paths. One byte asks if the reader is ready
//! (0), or names a local volume (A to Z). For a volume the reply is a stream
//! of directory numbers, parents before children, in little-endian batches.
//! A zero count ends a level and an empty level ends the table.
//! FAIL instead of the first word carries a Win32 code and a stage name.

use crate::{
    disk::{self, Buffer, Owned, open_folder, path_buf},
    folders::Plan,
    index::{Wide, starts_with_path},
    journal, mft,
    pipe::{self, at, invalid},
    profiles::Profiles,
    scan::Failure,
    source::{Delivery, Desk, Root},
};
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Write},
    os::windows::ffi::OsStrExt,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_DELETE_PENDING, ERROR_FILE_NOT_FOUND,
            ERROR_INVALID_PARAMETER, ERROR_PATH_NOT_FOUND, ERROR_PIPE_BUSY,
        },
        Storage::FileSystem::*,
        System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
    },
    core::PCWSTR,
};

const ROLE: &str = "FileTables";

pub(crate) fn local(root: &[u16]) -> bool {
    let name: Vec<_> = root.iter().copied().chain([0]).collect();
    matches!(
        unsafe { GetDriveTypeW(PCWSTR(name.as_ptr())) },
        DRIVE_FIXED | DRIVE_REMOVABLE
    )
}

/// Runs the file table reader until the task is stopped.
pub fn serve(owner_sid: &str) -> io::Result<()> {
    run(owner_sid).inspect_err(log)
}

fn log(error: &io::Error) {
    let _ = writeln!(io::stderr(), "File table reader: {error}");
}

fn run(owner_sid: &str) -> io::Result<()> {
    if pipe::owner()? != pipe::SYSTEM || owner_sid == pipe::SYSTEM {
        return Err(at("verify reader and owner SIDs")(
            io::ErrorKind::PermissionDenied,
        ));
    }
    let mut listener = pipe::Listener::new(ROLE, pipe::SYSTEM, owner_sid)?;
    crate::scan::below_normal();
    loop {
        if let Err(error) = listener.accept(|file| {
            let mut command = [0; 1];
            file.read_exact(&mut command)
                .map_err(at("read reader command"))?;
            let result = Profiles::open(owner_sid).and_then(|profiles| match command[0] {
                0 => file.write_all(b"MFT1").map_err(at("write reader status")),
                letter => mft::send(
                    &profiles,
                    letter,
                    BufWriter::with_capacity(65536, &mut *file),
                ),
            });
            // Only an authenticated client reaches this point.
            if let Err(error) = result {
                log(&error);
                failure(file, &error)?;
            }
            Ok(())
        }) {
            log(&error);
        }
    }
}

fn failure(mut out: impl Write, error: &io::Error) -> io::Result<()> {
    let (stage, code) = pipe::details(error);
    let length = u8::try_from(stage.len()).map_err(|_| invalid())?;
    out.write_all(b"FAIL")?;
    out.write_all(&code.unwrap_or(0).to_le_bytes())?;
    out.write_all(&[length])?;
    out.write_all(stage.as_bytes())
}

fn word(stream: &mut impl Read) -> io::Result<[u8; 4]> {
    let mut value = [0; 4];
    stream
        .read_exact(&mut value)
        .map_err(at("read reader reply"))?;
    if value != *b"FAIL" {
        return Ok(value);
    }
    let mut length = [0; 1];
    stream
        .read_exact(&mut value)
        .map_err(at("read reader error code"))?;
    stream
        .read_exact(&mut length)
        .map_err(at("read stage length"))?;
    let mut bytes = vec![0; length[0] as usize];
    stream
        .read_exact(&mut bytes)
        .map_err(at("read reader stage"))?;
    if bytes.is_empty() || bytes.iter().any(|b| !matches!(b, b' '..=b'~')) {
        return Err(invalid());
    }
    let stage = String::from_utf8_lossy(&bytes);
    let code = i32::from_le_bytes(value);
    if code == 0 {
        return Err(io::Error::other(format!("reader failed at {stage}")));
    }
    Err(io::Error::new(
        io::Error::from_raw_os_error(code).kind(),
        format!("reader failed at {stage} (Win32 {code})"),
    ))
}

fn request(letter: u8) -> io::Result<BufReader<File>> {
    let sid = pipe::owner()?;
    // FlushFileBuffers can return just after the client reads the final
    // word. The next drive may arrive before DisconnectNamedPipe.
    let start = Instant::now();
    let mut file = loop {
        match pipe::connect(ROLE, pipe::SYSTEM, &sid) {
            Err(e)
                if pipe::details(&e).1 == Some(ERROR_PIPE_BUSY.0 as i32)
                    && start.elapsed() < Duration::from_millis(500) =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => break other?,
        }
    };
    file.write_all(&[letter])
        .map_err(at("write reader command"))?;
    Ok(BufReader::with_capacity(65536, file))
}

pub(crate) fn drives(places: &mut Vec<Root>) -> io::Result<Profiles> {
    let mut reader = request(0)?;
    if word(&mut reader)? != *b"MFT1" {
        return Err(at("verify reader handshake")(invalid()));
    }
    let owner = Profiles::open(&pipe::owner()?)?;
    places.retain(|root| owner.allows(&root.path.as_os_str().encode_wide().collect::<Wide>()));
    mounted(places);
    Ok(owner)
}

/// Use the established scope on a device notification. The one reader pipe
/// may still be delivering an earlier drive at this point.
pub(crate) fn mounted(places: &mut Vec<Root>) {
    let drives = unsafe { GetLogicalDrives() };
    for letter in b'A'..=b'Z' {
        let root = [u16::from(letter), 58, 92];
        if drives & (1 << (letter - b'A')) != 0 && local(&root) {
            let path = path_buf(&root);
            if places.iter().all(|place| place.path != path) {
                places.push(Root::new(path, &[], 5));
            }
        }
    }
}

/// Try NTFS only. Another file system or an unavailable reader takes the
/// ordinary path, subject to the very same profile and reparse-point rules.
/// Folders that could not be listed are told, and do not make the whole drive fail.
pub(crate) fn read(
    plan: &Plan,
    desk: &Desk,
    drive: &[u16],
    missed: &mut Vec<Failure>,
) -> io::Result<()> {
    let [letter, 58, 92] = drive else {
        return Err(invalid());
    };
    let mut fs = [0u16; 32];
    let mut name = drive.to_vec();
    name.push(0);
    unsafe { GetVolumeInformationW(PCWSTR(name.as_ptr()), None, None, None, None, Some(&mut fs)) }?;
    if !fs.starts_with(&[78, 84, 70, 83, 0]) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let stream = request(u8::try_from(*letter).map_err(|_| invalid())?)?;
    let volume = open_folder(drive, FILE_FLAGS_AND_ATTRIBUTES(0))?;
    levels(
        stream,
        || desk.can_scan(),
        |first, level| {
            if first {
                let listing = disk::all(plan, desk, drive, &volume, &mut Buffer::new(), |_| {})?;
                desk.deliver(Delivery::Folder(path_buf(drive), listing));
            } else {
                missed.extend(read_level(plan, desk, &volume, drive, level)?);
            }
            Ok(())
        },
    )
}

fn levels(
    mut stream: impl Read,
    current: impl Fn() -> bool,
    mut visit: impl FnMut(bool, &[u64]) -> io::Result<()>,
) -> io::Result<()> {
    let mut level = Vec::new();
    let mut first = true;
    loop {
        let count = u32::from_le_bytes(word(&mut stream)?);
        if count > 4096 || !current() {
            return Err(invalid());
        }
        if count != 0 {
            for _ in 0..count {
                let mut bytes = [0; 8];
                stream
                    .read_exact(&mut bytes)
                    .map_err(at("read directory ID"))?;
                level.push(u64::from_le_bytes(bytes));
            }
        } else if first && level.len() != 1 {
            return Err(invalid());
        } else if level.is_empty() {
            return Ok(());
        } else {
            visit(first, &level)?;
            first = false;
            level.clear();
        }
    }
}

fn read_level(
    plan: &Plan,
    desk: &Desk,
    volume: &Owned,
    root: &[u16],
    entries: &[u64],
) -> io::Result<Vec<Failure>> {
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let threads = crate::scan::readers().min(entries.len().div_ceil(128));
    let error = Mutex::new(None);
    let missed = Mutex::new(Vec::new());
    let work = || {
        let mut buffer = Buffer::new();
        while !failed.load(Ordering::Relaxed) && desk.signals.yield_to_input() {
            let begin = next.fetch_add(32, Ordering::Relaxed);
            if begin >= entries.len() {
                break;
            }
            for &id in &entries[begin..(begin + 32).min(entries.len())] {
                match list(plan, desk, volume, root, id, &mut buffer) {
                    Ok(None) => {}
                    Ok(Some(failure)) => missed
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(failure),
                    // A directory can disappear between enumeration and open.
                    // A denied directory must not expose an earlier listing.
                    Err(e) if is_gone(&e) => {}
                    Err(e) => {
                        *error.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
                        failed.store(true, Ordering::Relaxed);
                        return;
                    }
                }
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            let _ = std::thread::Builder::new()
                .stack_size(1 << 18)
                .spawn_scoped(scope, || {
                    crate::scan::background();
                    work();
                });
        }
        work();
    });
    match error.into_inner().unwrap_or_else(PoisonError::into_inner) {
        Some(e) => Err(e.into()),
        None => Ok(missed.into_inner().unwrap_or_else(PoisonError::into_inner)),
    }
}

/// Windows calls the number of a folder that is gone an invalid parameter.
fn is_gone(error: &windows::core::Error) -> bool {
    [
        ERROR_ACCESS_DENIED,
        ERROR_FILE_NOT_FOUND,
        ERROR_PATH_NOT_FOUND,
        ERROR_INVALID_PARAMETER,
        ERROR_DELETE_PENDING,
    ]
    .iter()
    .any(|code| error.code() == code.to_hresult())
}

fn list(
    plan: &Plan,
    desk: &Desk,
    volume: &Owned,
    root: &[u16],
    id: u64,
    buffer: &mut Buffer,
) -> windows::core::Result<Option<Failure>> {
    let number = FILE_ID_DESCRIPTOR {
        dwSize: size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: id as i64 },
    };
    let folder = Owned(unsafe {
        OpenFileById(
            volume.0,
            &number,
            FILE_LIST_DIRECTORY.0 | FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        )
    }?);
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            folder.0,
            FileAttributeTagInfo,
            (&raw mut tag).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    }?;
    if tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 == 0
        || disk::away(tag.FileAttributes, tag.ReparseTag)
    {
        return Ok(None);
    }
    let Some(path) = journal::real_path(&folder) else {
        // It may have been deleted while it was open.
        let error = windows::core::Error::from_thread();
        return Err(if is_gone(&error) {
            error
        } else {
            windows::Win32::Foundation::ERROR_INVALID_DATA.into()
        });
    };
    if starts_with_path(&path, root) && plan.holds(&path) {
        match disk::all(plan, desk, &path, &folder, buffer, |_| {}) {
            Ok(listing) => {
                desk.deliver(Delivery::Folder(path_buf(&path), listing));
            }
            Err(error)
                if is_gone(&error) && error.code() != ERROR_INVALID_PARAMETER.to_hresult() => {}
            Err(error) => {
                // Keep the last good listing until another try.
                desk.deliver(Delivery::Unreadable(path_buf(&path)));
                return Ok(Some(Failure::new(path, &error)));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{folders::known_folder, source::Message, testing::Folder};
    use std::{fs, sync::mpsc::sync_channel};
    use windows::Win32::UI::Shell::FOLDERID_UserProfiles;

    fn number(path: &[u16]) -> io::Result<u64> {
        let folder = open_folder(path, FILE_FLAGS_AND_ATTRIBUTES(0))?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(folder.0, &mut info) }?;
        Ok(u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow))
    }

    #[test]
    fn the_reader_reports_only_the_stage_and_windows_code() {
        let mut bytes = Vec::new();
        let error = at("open ProfileList")(io::Error::from_raw_os_error(5));
        failure(&mut bytes, &error).unwrap();
        assert_eq!(bytes, b"FAIL\x05\0\0\0\x10open ProfileList");
        let error = word(&mut bytes.as_slice()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("open ProfileList (Win32 5)"));
        let mut bytes = Vec::new();
        failure(&mut bytes, &io::Error::other("private detail")).unwrap();
        let error = word(&mut bytes.as_slice()).unwrap_err();
        assert!(!error.to_string().contains("private detail"));
        assert!(word(&mut &b"FAIL\x05\0\0\0\x01\n"[..]).is_err());
        assert_eq!(word(&mut &b"MFT1"[..]).unwrap(), *b"MFT1");
    }

    #[test]
    fn a_folder_that_vanished_does_not_fail_the_drive() {
        let folder = Folder::new("vanished");
        let path: Wide = folder.path().as_os_str().encode_wide().collect();
        fs::write(folder.path().join("tomato.txt"), "leaf").unwrap();
        let gone = folder.path().join("gone");
        fs::create_dir(&gone).unwrap();
        let ids = [
            number(&gone.as_os_str().encode_wide().collect::<Wide>()).unwrap(),
            number(&path).unwrap(),
        ];
        fs::remove_dir(&gone).unwrap();
        let drive = journal::drive_of(&path).unwrap();
        let volume = open_folder(&drive, FILE_FLAGS_AND_ATTRIBUTES(0)).unwrap();
        let (keeper, messages) = sync_channel(4);
        let desk = Desk {
            source: 0,
            signals: Default::default(),
            keeper,
            fresh: true,
            bookmark: None,
        };
        let plan = Plan {
            roots: vec![drive.clone()],
            rules: crate::Rules {
                skip: Vec::new(),
                skip_dots: false,
            },
            profiles: None,
        };
        let missed = read_level(&plan, &desk, &volume, &drive, &ids).unwrap();
        assert!(missed.is_empty());
        let Ok(Message::From(_, Delivery::Folder(listed, _))) = messages.try_recv() else {
            panic!("the folder that stayed was not listed");
        };
        let listed: Wide = listed.as_os_str().encode_wide().collect();
        assert!(crate::index::same_path(
            &listed,
            &journal::real_path(&open_folder(&path, FILE_FLAGS_AND_ATTRIBUTES(0)).unwrap())
                .unwrap()
        ));
    }

    #[test]
    #[ignore = "Requires the installed reader on a disposable hosted Windows runner"]
    fn hosted_reader() -> io::Result<()> {
        assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        assert_eq!(
            std::env::var("RUNNER_ENVIRONMENT").as_deref(),
            Ok("github-hosted")
        );
        let mut places = Vec::new();
        let profiles = drives(&mut places)?;
        println!("Verified SYSTEM pipe owner, client SID, MFT1 and both profile lists");
        let folder = Folder::new("hosted");
        let marker = folder.path().join("온실.txt");
        fs::write(&marker, "greenhouse").map_err(at("write marker"))?;
        let path: Wide = folder.path().as_os_str().encode_wide().collect();
        let drive = journal::drive_of(&path).expect("resolve the marker volume");
        let default = known_folder(&FOLDERID_UserProfiles)
            .expect("locate the profiles directory")
            .join("Default");
        let other: Wide = default.as_os_str().encode_wide().collect();
        println!(
            "path={:?} other={default:?} drive={:?}",
            folder.path(),
            path_buf(&drive)
        );
        profiles.show_hosted();
        assert!(
            starts_with_path(&other, &drive),
            "marker and template on different volumes"
        );
        assert!(profiles.allows(&path), "the owner's marker was excluded");
        assert!(!profiles.allows(&other), "the Default profile was allowed");
        let wanted = number(&path).map_err(at("read marker directory ID"))?;
        let private = number(&other).map_err(at("read private profile ID"))?;
        println!("Reading MFT with marker ID {wanted} and excluded profile ID {private}");
        let mut found = false;
        let mut count = 0;
        levels(
            request(drive[0] as u8)?,
            || true,
            |_, ids| {
                count += ids.len();
                found |= ids.contains(&wanted);
                assert!(
                    !ids.contains(&private),
                    "private profile in the reader reply"
                );
                Ok(())
            },
        )?;
        assert!(found, "own folder absent from the MFT");
        println!("MFT directories {count}, own ID included, other profile excluded");

        let (keeper, messages) = sync_channel(4);
        let desk = Desk {
            source: 0,
            signals: Default::default(),
            keeper,
            fresh: true,
            bookmark: None,
        };
        let plan = Plan {
            roots: vec![drive.clone()],
            rules: crate::Rules {
                skip: Vec::new(),
                skip_dots: false,
            },
            profiles: Some(profiles),
        };
        let volume =
            open_folder(&drive, FILE_FLAGS_AND_ATTRIBUTES(0)).map_err(at("open marker volume"))?;
        // On a live drive, read_level skips deleted or denied folders. This
        // marker must be readable, so keep the Windows error if it is not.
        list(&plan, &desk, &volume, &drive, wanted, &mut Buffer::new())
            .map_err(at("list by directory ID"))?;
        let Message::From(_, Delivery::Folder(parent, listing)) =
            messages.try_recv().expect("directory listing by ID")
        else {
            return Err(invalid());
        };
        assert!(
            crate::index::same_path(&parent.as_os_str().encode_wide().collect::<Wide>(), &path),
            "directory ID opened {parent:?}, expected the marker directory"
        );
        let name = "온실.txt".encode_utf16().collect::<Wide>();
        assert!(
            listing
                .iter()
                .any(|(found, details)| found == name && details.size == 10),
            "marker file missing or wrong length"
        );
        println!("Listed the marker by directory ID");

        let mark = journal::now(&drive).expect("no NTFS journal on the hosted system drive");
        fs::rename(&marker, folder.path().join("renamed.txt")).map_err(at("rename marker"))?;
        let changes = journal::since(&mark, &|| false, &|p| crate::index::same_path(p, &path))
            .expect("failed to resume the journal");
        assert!(
            !changes.touched.is_empty(),
            "journal did not report the marker rename"
        );
        println!("Resumed the journal after the marker rename");
        Ok(())
    }
}
