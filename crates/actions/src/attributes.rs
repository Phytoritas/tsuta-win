//! Only the bits chosen in Properties change. Work on the opened item throughout.
use crate::{
    api::*,
    engine::Job,
    native::*,
    undo::{Step, Versions},
};
use std::{fs::File, io::Read, os::windows::fs::MetadataExt, path::Path};
use trellis_words::words;
use windows::Win32::Storage::FileSystem::*;

const READ: u32 = FILE_ATTRIBUTE_READONLY.0;
const HIDDEN: u32 = FILE_ATTRIBUTE_HIDDEN.0;
const DIR: u32 = FILE_ATTRIBUTE_DIRECTORY.0;

pub(crate) struct Saved {
    before: Stamp,
    pub after: Stamp,
    flags: u32,
    changed: u32,
}

fn different(path: &Path) -> Failure {
    Failure {
        message: words().property_changed.into(),
        ..fail(path, Reason::Changed, 1006)
    }
}

fn write(file: &File, path: &Path, flags: u32) -> Result<()> {
    // Leave all four time fields at zero. Windows maintains the change journal.
    let keep = flags & !FILE_ATTRIBUTE_NORMAL.0;
    set_basic(
        file,
        path,
        &FILE_BASIC_INFO {
            FileAttributes: if keep == 0 {
                FILE_ATTRIBUTE_NORMAL.0
            } else {
                keep
            },
            ..Default::default()
        },
    )
}

fn opened(path: &Path) -> Result<(File, Stamp, u32)> {
    safe_path(path)?;
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(fail(path, Reason::NameInvalid, 123));
    }
    let file = handle(
        path,
        FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0,
        SHARE,
    )?;
    let current = Stamp::read(path, &file)?;
    let flags = file
        .metadata()
        .map_err(|e| io_error(path, e))?
        .file_attributes();
    Ok((file, current, flags))
}

impl Saved {
    pub fn restore(&self, path: &Path, versions: &mut Versions) -> Result<()> {
        let (file, current, flags) = opened(path)?;
        // A different program may have touched other attributes in the meantime.
        if !current.same_item(&self.after) || (flags ^ self.flags) & self.changed != self.changed {
            return Err(different(path));
        }
        write(&file, path, flags ^ self.changed)?;
        if current == self.after
            && let Ok(after) = Stamp::read(path, &file)
        {
            drop(file);
            versions.insert(path.to_owned(), (self.before, after.closed(path)));
        }
        Ok(())
    }
}

fn change(
    item: &Attributes,
    read_only: Option<bool>,
    hidden: Option<bool>,
) -> Result<Option<Saved>> {
    let path = &item.path;
    let (file, before, flags) = opened(path)?;
    let mut next = flags;
    let mut mask = DIR;
    for (bit, choice) in [
        (READ, read_only.filter(|_| flags & DIR == 0)),
        (HIDDEN, hidden),
    ] {
        if let Some(set) = choice {
            mask |= bit;
            if set { next |= bit } else { next &= !bit }
        }
    }
    if before.created() as u64 != item.created || (item.flags ^ flags) & mask != 0 {
        return Err(different(path));
    }
    if flags == next {
        return Ok(None);
    }
    write(&file, path, next)?;
    let after = Stamp::read(path, &file).unwrap_or(before);
    drop(file);
    let after = after.closed(path);
    Ok(Some(Saved {
        before,
        after,
        flags,
        changed: flags ^ next,
    }))
}

pub(crate) fn execute(
    job: &mut Job,
    items: Vec<Attributes>,
    read_only: Option<bool>,
    hidden: Option<bool>,
) {
    job.status.items_total = items.len() as u64;
    job.status.state = ActionState::Running;
    for item in items {
        job.status.current = Some(item.path.clone());
        if job.checkpoint().is_err() {
            break;
        }
        match change(&item, read_only, hidden) {
            Ok(Some(saved)) => {
                job.steps.push(Step::Attributes(item.path.clone(), saved));
                job.status.results.push(item.path);
            }
            Ok(None) => (),
            Err(error) => job.error(error),
        }
        job.status.items_done += 1;
    }
}

/// The opaque stamp keeps the Unblock button tied to the file that was shown.
pub struct InternetMark {
    stamp: Stamp,
    bytes: Vec<u8>,
}

impl std::fmt::Debug for InternetMark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InternetMark")
    }
}

fn from_internet(bytes: &[u8]) -> bool {
    let mut zone = false;
    for line in String::from_utf8_lossy(bytes)
        .trim_start_matches('\u{feff}')
        .lines()
    {
        let line = line.trim();
        if line.starts_with('[') {
            zone = line.eq_ignore_ascii_case("[ZoneTransfer]");
        } else if zone
            && let Some((name, value)) = line.split_once('=')
            && name.trim().eq_ignore_ascii_case("ZoneId")
        {
            return matches!(value.trim(), "3" | "4");
        }
    }
    false
}

fn zone(path: &Path, deleting: bool) -> Option<(File, InternetMark)> {
    safe_path(path).ok()?;
    let mut name = path.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    let stream = handle(
        Path::new(&name),
        FILE_READ_DATA.0 | FILE_READ_ATTRIBUTES.0 | if deleting { DELETE.0 } else { 0 },
        FILE_SHARE_READ.0,
    )
    .ok()?;
    let stamp = Stamp::read(path, &stream).ok()?;
    if stamp.size > 64 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    (&stream).take(stamp.size).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 == stamp.size && from_internet(&bytes))
        .then_some((stream, InternetMark { stamp, bytes }))
}

/// Called on a worker for a local file whose contents are already present.
pub fn internet_mark(path: &Path) -> Option<InternetMark> {
    zone(path, false).map(|(_, mark)| mark)
}

/// Remove only the stream the user chose to discard, by its own handle.
pub fn unblock(path: &Path, shown: &InternetMark) -> bool {
    let Some((stream, mark)) = zone(path, true) else {
        return false;
    };
    if !mark.stamp.same_item(&shown.stamp) || mark.bytes != shown.bytes {
        return false;
    }
    let info = FILE_DISPOSITION_INFO {
        DeleteFile: true.into(),
    };
    unsafe {
        SetFileInformationByHandle(
            raw(&stream),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )
    }
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{Client, Temp};
    use std::fs;

    fn shown(path: &Path) -> Attributes {
        let meta = fs::metadata(path).unwrap();
        Attributes {
            path: path.into(),
            flags: meta.file_attributes(),
            created: meta.creation_time(),
        }
    }

    #[test]
    fn attributes_and_undo_touch_the_selection_only() {
        let tmp = Temp::new();
        let folder = tmp.0.join("표본");
        let file = tmp.0.join("사진.jpg");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("other"), "inside").unwrap();
        fs::write(&file, b"image").unwrap();
        let before = fs::metadata(&file).unwrap();
        let names = vec![shown(&file), shown(&folder)];
        let client = Client::new();
        let result = client.success(
            Request::Attributes {
                items: names.clone(),
                read_only: Some(true),
                hidden: Some(true),
            },
            None,
        );
        assert_eq!(client.actions.history()[0].id, result.id);
        let changed = fs::metadata(&file).unwrap();
        assert_eq!(
            changed.file_attributes(),
            before.file_attributes() | READ | HIDDEN
        );
        assert_eq!(changed.creation_time(), before.creation_time());
        assert_eq!(changed.last_write_time(), before.last_write_time());
        assert_eq!(changed.last_access_time(), before.last_access_time());
        assert_eq!(shown(&folder).flags, names[1].flags | HIDDEN);
        assert_eq!(shown(&folder.join("other")).flags & (READ | HIDDEN), 0);
        client.undo();
        assert_eq!(shown(&file), names[0]);
        assert_eq!(shown(&folder), names[1]);
    }

    #[test]
    fn undo_respects_another_edit_and_a_replacement() {
        let tmp = Temp::new();
        let path = tmp.0.join("item");
        fs::write(&path, "text").unwrap();
        let item = shown(&path);
        let saved = change(&item, None, Some(true)).unwrap().unwrap();
        change(&shown(&path), None, Some(false)).unwrap().unwrap();
        assert!(saved.restore(&path, &mut Versions::new()).is_err());
        let saved = change(&item, None, Some(true)).unwrap().unwrap();
        fs::rename(&path, tmp.0.join("moved")).unwrap();
        fs::write(&path, "next").unwrap();
        let other = change(&shown(&path), None, Some(true)).unwrap().unwrap();
        assert!(saved.restore(&path, &mut Versions::new()).is_err());
        other.restore(&path, &mut Versions::new()).unwrap();
    }

    #[test]
    fn unblock_checks_the_stream_again_and_keeps_the_file() {
        assert!(!from_internet(b"[ZoneTransfer]\nZoneId=2"));
        assert!(!from_internet(b"[Other]\nZoneId=3"));
        assert!(from_internet(
            b"\xef\xbb\xbf[ZoneTransfer]\r\nZoneId = 4\r\n"
        ));
        let tmp = Temp::new();
        let path = tmp.0.join("item.txt");
        let stream = tmp.0.join("item.txt:Zone.Identifier");
        fs::write(&path, "content").unwrap();
        if fs::write(&stream, "[ZoneTransfer]\r\nZoneId=3\r\n").is_err() {
            return;
        }
        let mark = internet_mark(&path).unwrap();
        fs::write(&stream, "[ZoneTransfer]\r\nZoneId=4\r\n").unwrap();
        assert!(!unblock(&path, &mark));
        assert!(unblock(&path, &internet_mark(&path).unwrap()));
        assert!(!stream.exists());
        assert_eq!(fs::read(path).unwrap(), b"content");
    }
}
