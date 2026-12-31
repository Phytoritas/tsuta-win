use super::{format::*, layout::Layout, *};
use crate::{
    api::*,
    native::{KEPT, required},
    tests::{Client, Temp, dir},
};
use std::{
    fs,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
    process::Command,
    time::{Duration, UNIX_EPOCH},
};

#[test]
fn numbering_respects_literal_names_case_and_folder_boundaries() {
    let mut names = Names::default();
    let mut take = |parent, name: &str, folder, expected: &str| {
        assert_eq!(
            names.free(parent, name.as_ref(), folder),
            Path::new(expected)
        );
    };
    take(0, "a.txt", false, "a.txt");
    take(0, "A.TXT", false, "A (2).TXT");
    take(0, "a.txt", false, "a (3).txt");
    take(0, "a (4).txt", false, "a (4).txt");
    take(0, "a.txt", false, "a (5).txt");
    take(0, "a.txt", true, "a.txt (2)");
    take(1, "a.txt", false, "a.txt");
    take(1, "a.txt", false, "a (2).txt");
}

/// Bytes that do not get smaller.
fn noise(count: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let next = |_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as u8
    };
    (0..count).map(next).collect()
}
fn prose(count: usize) -> Vec<u8> {
    let text = (0..).flat_map(|i| format!("잎의 온도 {} at day {i}\n", i * 7 % 31).into_bytes());
    text.take(count).collect()
}

type Kept = (PathBuf, Option<(usize, u32)>, u64, u32);

/// All entries below a folder with everything that has to survive.
fn contents(root: &Path) -> Vec<Kept> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for item in fs::read_dir(folder).unwrap() {
            let path = item.unwrap().path();
            let meta = required(&path).unwrap();
            let bytes = (!meta.is_dir()).then(|| {
                let bytes = fs::read(&path).unwrap();
                (bytes.len(), zlib_rs::crc32::crc32(0, &bytes))
            });
            found.push((
                path.strip_prefix(root).unwrap().to_owned(),
                bytes,
                meta.last_write_time(),
                meta.file_attributes() & KEPT,
            ));
            if meta.is_dir() {
                folders.push(path);
            }
        }
    }
    found.sort();
    found
}
fn names(folder: &Path) -> Vec<String> {
    let mut names = fs::read_dir(folder)
        .unwrap()
        .map(|item| item.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    names.sort();
    names
}
fn pack(sources: &[PathBuf], archive: &Path) -> Request {
    Request::Pack {
        sources: sources.to_vec(),
        archive: archive.to_owned(),
    }
}
fn unpack(archive: &Path, into: &Path, gather: Gather) -> Request {
    Request::Unpack {
        archive: archive.to_owned(),
        into: into.to_owned(),
        gather,
    }
}

fn sample(root: &Path) -> PathBuf {
    let tree = dir(root.join("관찰 기록"));
    dir(tree.join("empty"));
    dir(tree.join("photos"));
    fs::write(tree.join("nothing.txt"), b"").unwrap();
    fs::write(tree.join("일지.txt"), prose(5000)).unwrap();
    fs::write(tree.join("long.csv"), prose(3 * 1024 * 1024 + 77)).unwrap();
    fs::write(tree.join("exact.txt"), prose(2 * 1024 * 1024)).unwrap();
    fs::write(tree.join("long.dat"), noise(2 * 1024 * 1024 + 5)).unwrap();
    fs::write(tree.join(r"photos\잎.jpg"), noise(40_000)).unwrap();
    let old = tree.join(r"photos\old.txt");
    fs::write(&old, b"old").unwrap();
    let file = fs::File::options().write(true).open(&old).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_millis(1_000_000_000_123))
        .unwrap();
    drop(file);
    set_readonly(&old, true);
    tree
}
fn set_readonly(path: &Path, readonly: bool) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(readonly);
    fs::set_permissions(path, permissions).unwrap();
}

#[test]
fn a_folder_survives_the_round_trip_and_both_ways_can_be_undone() {
    let tmp = Temp::new();
    let tree = sample(&tmp.0);
    let archive = tmp.0.join("기록.zip");
    let into = dir(tmp.0.join("into"));
    let client = Client::new();
    let packed = client.success(pack(std::slice::from_ref(&tree), &archive), None);
    assert_eq!(packed.results, std::slice::from_ref(&archive));
    assert_eq!(client.actions.deed(packed.id), Some(Deed::Pack));

    let directory = read_directory(&unpack::open(&archive).unwrap(), &archive).unwrap();
    let method = |name: &str| {
        let name = format!("관찰 기록/{name}");
        let found = directory.entries.iter().find(|e| e.name == name);
        found.unwrap().method
    };
    assert_eq!(method("photos/잎.jpg"), STORED);
    assert_eq!(method("long.dat"), STORED);
    assert_eq!(method("일지.txt"), DEFLATED);
    assert_eq!(method("long.csv"), DEFLATED);
    let told = inspect(&archive).unwrap();
    assert_eq!((told.files, told.folders, told.sealed), (7, 3, false));
    assert_eq!(told.bytes, packed.bytes_total);
    assert_eq!(told.top, [("관찰 기록".to_owned(), true)]);

    let status = client.success(unpack(&archive, &into, Gather::Several), None);
    let out = into.join("관찰 기록");
    assert_eq!(status.results, std::slice::from_ref(&out));
    assert_eq!(contents(&out), contents(&tree));
    let created = |path: &Path| required(path).unwrap().creation_time();
    assert_eq!(
        created(&out.join("일지.txt")),
        created(&tree.join("일지.txt"))
    );
    let past = client.actions.history();
    assert_eq!((past[0].deed, past[0].items), (Deed::Unpack, 7));
    assert_eq!(past[0].from, Some(archive.clone()));
    assert_eq!((past[1].deed, past[1].items), (Deed::Pack, 1));

    client.undo();
    assert_eq!(names(&into), [""; 0]);
    client.undo();
    assert_eq!(names(&tmp.0), ["into", "관찰 기록"]);
    set_readonly(&tree.join(r"photos\old.txt"), false);
}

#[test]
fn the_windows_tar_reads_what_was_packed() {
    let tmp = Temp::new();
    let archive = tmp.0.join("a.zip");
    let into = dir(tmp.0.join("into"));
    // The tar of Windows knows only the letters of the code page and leaves everything else out.
    let page = unsafe { windows::Win32::Globalization::GetACP() };
    let korean = matches!(page, 949 | 65001);
    let tree = if korean {
        sample(&tmp.0)
    } else {
        let tree = dir(tmp.0.join("record"));
        dir(tree.join("photos"));
        fs::write(tree.join("long.csv"), prose(3 * 1024 * 1024 + 77)).unwrap();
        fs::write(tree.join(r"photos\leaf.jpg"), noise(40_000)).unwrap();
        fs::write(tree.join(r"photos\old.txt"), b"old").unwrap();
        tree
    };
    let client = Client::new();
    client.success(pack(std::slice::from_ref(&tree), &archive), None);
    let answer = Command::new(r"C:\Windows\System32\tar.exe")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(&into)
        .output()
        .unwrap();
    assert!(answer.status.success(), "{:?}", answer.stderr);
    let bytes = |root: &Path| {
        let all = contents(root).into_iter();
        all.map(|(path, bytes, ..)| (path, bytes))
            .collect::<Vec<_>>()
    };
    let out = into.join(tree.file_name().unwrap());
    assert_eq!(bytes(&out), bytes(&tree));
    set_readonly(&tree.join(r"photos\old.txt"), false);
    set_readonly(&out.join(r"photos\old.txt"), false);
}

#[test]
fn taken_and_equal_names_get_numbers() {
    let tmp = Temp::new();
    let archive = tmp.0.join("a.zip");
    fs::write(&archive, b"another file").unwrap();
    let sources = ["one", "two"].map(|folder| dir(tmp.0.join(folder)).join("x.txt"));
    for (index, path) in sources.iter().enumerate() {
        fs::write(path, index.to_string()).unwrap();
    }
    let client = Client::new();
    let status = client.success(pack(&sources, &archive), None);
    let made = tmp.0.join("a (2).zip");
    assert_eq!(status.results, std::slice::from_ref(&made));
    assert_eq!(fs::read(&archive).unwrap(), b"another file");

    // Several entries at the top get a folder, and that finds a free name as well.
    let into = dir(tmp.0.join("into"));
    dir(into.join("a (2)"));
    let status = client.success(unpack(&made, &into, Gather::Several), None);
    let folder = into.join("a (2) (2)");
    assert_eq!(status.results, std::slice::from_ref(&folder));
    assert_eq!(names(&folder), ["x (2).txt", "x.txt"]);
    assert_eq!(fs::read(folder.join("x (2).txt")).unwrap(), b"1");
    client.undo();
    assert_eq!(names(&into), ["a (2)"]);

    fs::write(into.join("x.txt"), b"mine").unwrap();
    let status = client.success(unpack(&made, &into, Gather::Never), None);
    assert_eq!(status.results.len(), 2);
    assert_eq!(names(&into).len(), 4);
    assert_eq!(fs::read(into.join("x.txt")).unwrap(), b"mine");
    client.undo();
    assert_eq!(names(&into), ["a (2)", "x.txt"]);
}

#[test]
fn a_locked_file_leaves_no_archive() {
    let tmp = Temp::new();
    let tree = dir(tmp.0.join("tree"));
    for i in 0..200 {
        fs::write(tree.join(format!("{i:03}.txt")), prose(3000)).unwrap();
    }
    let locked = [40, 150].map(|i| tree.join(format!("{i:03}.txt")));
    let held = locked.each_ref().map(|path| {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(path)
            .unwrap()
    });
    let client = Client::new();
    let request = pack(&[tree], &tmp.0.join("a.zip"));
    let status = client.finish(client.actions.run(request), None);
    drop(held);
    let named = status.failures.iter().map(|f| (&f.path, f.reason));
    assert!(named.eq(locked.iter().map(|path| (path, Reason::InUse))));
    assert!(status.results.is_empty());
    assert_eq!(names(&tmp.0), ["tree"]);
    assert!(client.actions.history().is_empty());
}

#[test]
fn cancel_halfway_leaves_nothing() {
    let tmp = Temp::new();
    let tree = dir(tmp.0.join("tree"));
    for i in 0..300 {
        let folder = dir(tree.join((i % 7).to_string()));
        fs::write(folder.join(i.to_string()), prose(2000)).unwrap();
    }
    let archive = tmp.0.join("a.zip");
    let into = dir(tmp.0.join("into"));
    let client = Client::new();
    let halfway = |request| {
        let status = client.finish(client.actions.run_until(request, 100), None);
        assert_eq!(status.state, ActionState::Cancelled);
        assert!(status.results.is_empty() && status.failures.is_empty());
        assert!(status.items_done >= 100);
    };
    halfway(pack(std::slice::from_ref(&tree), &archive));
    assert_eq!(names(&tmp.0), ["into", "tree"]);
    client.success(pack(&[tree], &archive), None);
    halfway(unpack(&archive, &into, Gather::Several));
    assert_eq!(names(&into), [""; 0]);
    assert_eq!(client.actions.history().len(), 1);
}

#[test]
fn packing_can_pause_inside_long_files() {
    let tmp = Temp::new();
    let big = tmp.0.join("big.txt");
    fs::write(&big, prose(64 * 1024 * 1024)).unwrap();
    let archive = tmp.0.join("a.zip");
    let client = Client::new();
    let id = client.actions.run(pack(&[big], &archive));
    client.actions.pause(id);
    let paused = loop {
        let status = client.next(id);
        if status.state == ActionState::Paused {
            break status;
        }
    };
    std::thread::sleep(Duration::from_millis(150));
    assert!(paused.bytes_done < 64 * 1024 * 1024 && !archive.exists());
    client.actions.resume(id);
    let status = client.finish(id, None);
    assert_eq!(status.failures, Vec::new());
    assert!(archive.exists());
}

/// One entry of an archive made by hand. What differs from an honest one is set apart.
struct Entry {
    name: Vec<u8>,
    data: Vec<u8>,
    raw: Vec<u8>,
    method: u16,
    flags: u16,
    size: Option<u32>,
    mode: u32,
    extra: Vec<u8>,
}
impl Entry {
    fn new(name: impl AsRef<[u8]>, raw: &[u8]) -> Self {
        Self {
            name: name.as_ref().to_vec(),
            data: raw.to_vec(),
            raw: raw.to_vec(),
            method: STORED,
            flags: 0,
            size: None,
            mode: 0,
            extra: Vec::new(),
        }
    }
    fn deflated(name: &str, raw: &[u8]) -> Self {
        let mut data = vec![0; zlib_rs::compress_bound(raw.len())];
        let mut deflate = zlib_rs::Deflate::new(6, false, 15);
        deflate
            .compress(raw, &mut data, zlib_rs::DeflateFlush::Finish)
            .unwrap();
        data.truncate(deflate.total_out() as usize);
        Self {
            data,
            method: DEFLATED,
            ..Self::new(name, raw)
        }
    }
    fn common(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for value in [20, self.flags, self.method, 0, 0x5d99] {
            out.extend(value.to_le_bytes());
        }
        let size = self.size.unwrap_or(self.raw.len() as u32);
        let crc = zlib_rs::crc32::crc32(0, &self.raw);
        for value in [crc, self.data.len() as u32, size] {
            out.extend(value.to_le_bytes());
        }
        out.extend((self.name.len() as u16).to_le_bytes());
        out.extend((self.extra.len() as u16).to_le_bytes());
        out
    }
}
fn build(path: &Path, entries: &[Entry]) {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for entry in entries {
        let offset = out.len() as u32;
        out.extend(0x0403_4b50u32.to_le_bytes());
        out.extend(entry.common());
        out.extend(&entry.name);
        out.extend(&entry.extra);
        out.extend(&entry.data);
        central.extend(0x0201_4b50u32.to_le_bytes());
        // Made on Unix, so that the mode counts.
        central.extend((3u16 << 8 | 20).to_le_bytes());
        central.extend(entry.common());
        central.extend([0; 6]);
        central.extend((entry.mode << 16).to_le_bytes());
        central.extend(offset.to_le_bytes());
        central.extend(&entry.name);
        central.extend(&entry.extra);
    }
    let start = out.len() as u64;
    out.extend(&central);
    put_end(&mut out, entries.len() as u64, start, central.len() as u64);
    fs::write(path, out).unwrap();
}

/// Unpacks into an own folder and tells what is there afterwards.
fn attempt(entries: &[Entry]) -> (ActionStatus, Vec<String>, Temp) {
    let tmp = Temp::new();
    let archive = tmp.0.join("a.zip");
    let into = dir(tmp.0.join("into"));
    build(&archive, entries);
    let client = Client::new();
    let request = unpack(&archive, &into, Gather::Never);
    let status = client.finish(client.actions.run(request), None);
    assert_eq!(names(&tmp.0), ["a.zip", "into"]);
    let left = names(&into);
    (status, left, tmp)
}
fn refused(entries: &[Entry], reason: Reason) {
    let (status, left, _tmp) = attempt(entries);
    assert_eq!(left, [""; 0]);
    assert_eq!(status.failures.len(), 1);
    assert_eq!(status.failures[0].reason, reason);
    assert!(status.results.is_empty());
}

#[test]
fn no_name_leads_out_of_the_folder() {
    let evil = [
        "../x",
        "a/../../x",
        r"..\x",
        "/x",
        r"\x",
        r"\\server\share\x",
        "C:/x",
        r"C:\x",
        "a/..",
    ];
    for name in evil {
        refused(
            &[Entry::new("fine", b"1"), Entry::new(name, b"2")],
            Reason::Unsafe,
        );
    }
}

#[test]
fn names_windows_does_not_allow_are_changed_and_links_stay() {
    let link = Entry {
        mode: 0o120_777,
        ..Entry::new("link", b"../../secret")
    };
    let (status, left, tmp) = attempt(&[
        Entry::new("CON", b"1"),
        Entry::new("file:stream", b"2"),
        Entry::new("dots. .", b"3"),
        Entry::new("a.txt", b"4"),
        Entry::new("A.txt", b"5"),
        Entry::new("./in//deep.txt", b"6"),
        Entry::new("in/", b""),
        link,
    ]);
    assert_eq!(status.failures, Vec::new());
    assert_eq!(
        left,
        ["A (2).txt", "_CON", "a.txt", "dots___", "file_stream", "in"]
    );
    assert_eq!(names(&tmp.0.join(r"into\in")), ["deep.txt"]);
    assert_eq!(status.stayed, [tmp.0.join(r"a.zip\link")]);
}

#[test]
fn damaged_archives_leave_nothing() {
    let good = || Entry::deflated("good.txt", &prose(4000));
    let wrong = Entry {
        raw: b"other".to_vec(),
        ..Entry::new("bad.txt", b"bytes")
    };
    refused(&[good(), wrong], Reason::Damaged);
    for size in [3999, 4001] {
        let lying = Entry {
            size: Some(size),
            ..good()
        };
        refused(&[Entry::new("a", b"1"), lying], Reason::Damaged);
    }
    let huge = Entry {
        size: Some(4_000_000_000),
        ..good()
    };
    refused(&[huge], Reason::Damaged);
    // Long files go another way.
    let long = prose(5 * 1024 * 1024);
    let cut = Entry {
        size: Some(long.len() as u32 - 1),
        ..Entry::deflated("long.txt", &long)
    };
    refused(&[cut], Reason::Damaged);
    let other = Entry {
        raw: noise(long.len()),
        ..Entry::deflated("long.txt", &long)
    };
    refused(&[other], Reason::Damaged);

    let tmp = Temp::new();
    let archive = tmp.0.join("a.zip");
    build(&archive, &[good()]);
    let bytes = fs::read(&archive).unwrap();
    for length in [0, 10, bytes.len() / 2, bytes.len() - 1] {
        fs::write(&archive, &bytes[..length]).unwrap();
        assert_eq!(inspect(&archive).unwrap_err().reason, Reason::Damaged);
    }
}

fn found(name: &str, offset: u64, packed: u64, size: u64) -> Found {
    Found {
        name: name.into(),
        times: Times::default(),
        attributes: 0,
        mode: None,
        method: DEFLATED,
        sealed: false,
        crc: 0,
        packed,
        size,
        offset,
        name_length: name.len(),
    }
}

#[test]
fn bombs_are_refused_before_anything_is_written() {
    const GIB: u64 = 1 << 30;
    let check = |entries| {
        let directory = Directory {
            entries,
            start: 1 << 40,
        };
        Layout::new(&directory, Path::new(r"C:\a.zip"))
            .map(|_| ())
            .map_err(|e| e.reason)
    };
    // Honest ones, also very dense and very large ones.
    assert_eq!(check(vec![found("a", 0, GIB / 500, GIB)]), Ok(()));
    assert_eq!(check(vec![found("a", 0, GIB, 100 * GIB)]), Ok(()));
    // Too dense for its size, and denser than deflate can be.
    assert_eq!(
        check(vec![found("a", 0, GIB, 500 * GIB)]),
        Err(Reason::Unsafe)
    );
    assert_eq!(check(vec![found("a", 0, 1000, GIB)]), Err(Reason::Damaged));
    // Many entries from the same bytes.
    assert_eq!(
        check(vec![found("a", 0, 5000, 9000), found("b", 100, 4900, 9000)]),
        Err(Reason::Unsafe)
    );
    assert_eq!(
        check(vec![found("a", u64::MAX - 5, 10, 10)]),
        Err(Reason::Damaged)
    );
}

#[test]
fn sealed_and_unknown_archives_say_so() {
    let tmp = Temp::new();
    let sealed = || Entry {
        flags: 1,
        ..Entry::new("secret.txt", b"xxxxxxxxxxxxxxxx")
    };
    refused(&[Entry::new("a", b"1"), sealed()], Reason::Encrypted);
    let archive = tmp.0.join("a.zip");
    build(&archive, &[sealed()]);
    assert!(inspect(&archive).unwrap().sealed);
    let lzma = Entry {
        method: 14,
        ..Entry::new("a", b"1")
    };
    refused(&[lzma], Reason::Unsupported);
}

#[test]
fn names_of_older_programs_are_read() {
    // 한글 and 보고서.txt in code page 949.
    let korean = b"\xc7\xd1\xb1\xdb/\xba\xb8\xb0\xed\xbc\xad.txt";
    let (_, left, tmp) = attempt(&[Entry::new(korean, b"1")]);
    assert_eq!(left, ["한글"]);
    assert_eq!(names(&tmp.0.join(r"into\한글")), ["보고서.txt"]);
    // UTF-8 without the flag that says so, as from a Mac.
    let (_, left, _tmp) = attempt(&[Entry::new("온실.txt", b"1")]);
    assert_eq!(left, ["온실.txt"]);
    // The name in UTF-8 beside another one counts while it belongs to that.
    let raw = b"\x81\x99.txt";
    let extra = |crc: u32| {
        let name = "ü.txt".as_bytes();
        let mut extra = 0x7075u16.to_le_bytes().to_vec();
        extra.extend((5 + name.len() as u16).to_le_bytes());
        extra.push(1);
        extra.extend(crc.to_le_bytes());
        extra.extend(name);
        extra
    };
    let (_, left, _tmp) = attempt(&[Entry {
        extra: extra(zlib_rs::crc32::crc32(0, raw)),
        ..Entry::new(raw, b"1")
    }]);
    assert_eq!(left, ["ü.txt"]);
    let (_, left, _tmp) = attempt(&[Entry {
        extra: extra(1),
        ..Entry::new("plain.txt", b"1")
    }]);
    assert_eq!(left, ["plain.txt"]);
}

#[test]
fn files_from_a_downloaded_archive_stay_marked() {
    let tmp = Temp::new();
    let archive = tmp.0.join("a.zip");
    build(&archive, &[Entry::new("setup.exe", b"1")]);
    let zone = b"[ZoneTransfer]\r\nZoneId=3\r\n";
    fs::write(tmp.0.join("a.zip:Zone.Identifier"), zone).unwrap();
    let client = Client::new();
    client.success(unpack(&archive, &tmp.0, Gather::Always), None);
    let mark = tmp.0.join(r"a\setup.exe:Zone.Identifier");
    assert_eq!(fs::read(mark).unwrap(), zone);
    client.undo();
    assert!(!tmp.0.join("a").exists());
}

#[test]
fn large_numbers_get_the_longer_records() {
    // More entries than the short record at the end can count.
    const COUNT: u64 = 70_000;
    let tmp = Temp::new();
    let path = tmp.0.join("a.zip");
    let mut out = Vec::new();
    let mut record = Record {
        name: "큰 파일.bin".into(),
        method: DEFLATED,
        crc: 7,
        packed: 5 << 30,
        ..Default::default()
    };
    record.expect(6 << 30);
    assert!(record.large);
    record.put_local(&mut out);
    assert_eq!(local_length(&out), Some(out.len()));
    let start = out.len() as u64;
    for index in 0..COUNT {
        record.offset = index << 20;
        record.put_central(&mut out);
    }
    let size = out.len() as u64 - start;
    put_end(&mut out, COUNT, start, size);
    fs::write(&path, out).unwrap();
    let directory = read_directory(&unpack::open(&path).unwrap(), &path).unwrap();
    assert_eq!(directory.entries.len() as u64, COUNT);
    let last = directory.entries.last().unwrap();
    assert_eq!((last.packed, last.size), (5 << 30, 6 << 30));
    assert_eq!(last.offset, (COUNT - 1) << 20);
    assert_eq!(last.name, "큰 파일.bin");
}
