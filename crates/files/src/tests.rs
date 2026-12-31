use super::*;
use std::{
    ffi::OsString,
    fs,
    os::windows::{ffi::OsStringExt, fs::symlink_dir},
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{Win32::Storage::FileSystem::*, core::PCWSTR};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        // Parallel tests can start on the same Windows clock tick.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "trellis-files-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let canonical = self.0.canonicalize().unwrap();
        let parent = std::env::temp_dir().canonicalize().unwrap();
        assert!(
            canonical.is_absolute()
                && canonical.parent() == Some(&parent)
                && canonical.file_name() == self.0.file_name()
        );
        let start = Instant::now();
        while let Err(error) = fs::remove_dir_all(&canonical) {
            // A thread that ends or a virus scanner can still hold a file.
            assert!(start.elapsed() < Duration::from_secs(5), "{error}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn engine() -> (Files, Receiver<FilesEvent>) {
    let (tx, rx) = mpsc::channel();
    // Exercise the production methods without probing unrelated drives for every test.
    (
        Files {
            sink: Arc::new(move |event| {
                let _ = tx.send(event);
            }),
            state: Arc::default(),
        },
        rx,
    )
}
fn next(rx: &Receiver<FilesEvent>) -> FilesEvent {
    rx.recv_timeout(Duration::from_secs(6)).unwrap()
}

#[test]
fn properties_includes_hidden_children_and_stops_before_a_directory_link() {
    let temp = Temp::new();
    let folder = temp.0.join("sample");
    let elsewhere = temp.0.join("outside");
    fs::create_dir_all(folder.join("inside")).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("excluded"), b"more").unwrap();
    let file = folder.join("inside").join("leaf");
    fs::write(&file, b"abc").unwrap();
    unsafe {
        SetFileAttributesW(
            PCWSTR(scan::path_buf(&file).as_ptr()),
            FILE_ATTRIBUTE_HIDDEN,
        )
        .unwrap();
    }
    let (entry, _) = properties::record(&file).unwrap();
    assert!(entry.hidden);
    assert!(properties::allocation(&file, &entry).is_some());
    assert_eq!(
        properties::allocation(
            &file,
            &Entry {
                online_only: true,
                ..entry
            }
        ),
        None
    );
    let link = symlink_dir(&elsewhere, folder.join("link")).is_ok();
    let mut report = properties::Count::default();
    report.below(vec![folder.clone()], || false, |n| report = n);
    assert_eq!(
        report.totals,
        FolderTotals {
            folders: 1 + u64::from(link),
            files: 1,
            bytes: 3,
            complete: true
        }
    );
    assert!(!report.partial);
    report.below(
        vec![folder],
        || true,
        |_| panic!("sent a result after cancellation"),
    );
}
fn listing(rx: &Receiver<FilesEvent>, id: FolderId) -> Arc<Listing> {
    match next(rx) {
        FilesEvent::Folder {
            id: got,
            state: FolderState::Listing(list),
        } => {
            assert_eq!(got, id, "unexpected listing {list:?}");
            assert!(list.complete);
            list
        }
        other => panic!("{other:?}"),
    }
}
#[test]
fn names_filters_sort_and_notifications() {
    let temp = Temp::new();
    let p = temp.0.join("폴더");
    fs::create_dir(&p).unwrap();
    fs::create_dir(p.join("하위 폴더")).unwrap();
    fs::write(p.join("실험10"), b"ab").unwrap();
    fs::write(p.join("실험2"), b"a").unwrap();
    let hidden = p.join("비공개");
    fs::write(&hidden, b"abc").unwrap();
    let h = scan::path_buf(&hidden);
    unsafe {
        SetFileAttributesW(PCWSTR(h.as_ptr()), FILE_ATTRIBUTE_HIDDEN).unwrap();
    }
    // A copy that is still being written shows only together with the hidden items.
    fs::write(
        p.join(".trellis-B67AAF80-004E-4CEB-946F-6B5BB231BE3E.tmp"),
        b"",
    )
    .unwrap();
    let (files, rx) = engine();
    let id = files.open_folder(&p, FolderView::default());
    let first = listing(&rx, id);
    assert_eq!((first.folders, first.files, first.bytes), (1, 2, 3));
    assert!(first.entries[0].folder);
    assert_eq!(first.entries[1].name, "실험2");
    assert_eq!(first.entries[2].name, "실험10");
    files.change_view(
        id,
        FolderView {
            group: GroupBy::None,
            sort: SortBy::Size,
            descending: true,
            show_hidden: true,
        },
    );
    let second = listing(&rx, id);
    assert!(second.revision > first.revision);
    assert!(second.entries[0].folder);
    assert_eq!(second.entries[1].name, "비공개");
    files.refresh_folder(id);
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    fs::write(p.join("실험3"), b"data").unwrap();
    let third = listing(&rx, id);
    assert_eq!((third.files, third.bytes), (5, 10));
    fs::rename(&p, temp.0.join("옮긴 폴더")).unwrap();
    assert!(
        matches!(next(&rx),FilesEvent::Folder{id:got,state:FolderState::Failed(Failure{reason:Reason::NotFound,..})} if got==id)
    );
    fs::create_dir(&p).unwrap();
    files.refresh_folder(id);
    assert!(listing(&rx, id).entries.is_empty());
    files.close_folder(id);
    fs::write(p.join("실험4"), b"a").unwrap();
    assert!(rx.recv_timeout(Duration::from_millis(220)).is_err());
}

#[test]
fn watch_follows_a_replacement_at_the_same_path() {
    let tmp = Temp::new();
    let path = tmp.0.join("here");
    let replacement = tmp.0.join("new");
    fs::create_dir(&path).unwrap();
    fs::create_dir(&replacement).unwrap();
    fs::write(replacement.join("new.csv"), b"one").unwrap();
    let (files, rx) = engine();
    let id = files.open_folder(&path, FolderView::default());
    assert!(listing(&rx, id).entries.is_empty());
    fs::rename(&path, tmp.0.join("old")).unwrap();
    fs::rename(&replacement, &path).unwrap();
    // The two renames are not atomic. A read between them can report the gap.
    loop {
        match next(&rx) {
            FilesEvent::Folder {
                id: got,
                state: FolderState::Failed(failure),
            } => {
                assert_eq!(got, id);
                assert_eq!(failure.reason, Reason::NotFound);
            }
            FilesEvent::Folder {
                id: got,
                state: FolderState::Listing(list),
            } => {
                assert_eq!(got, id);
                assert_eq!(list.bytes, 3);
                break;
            }
            other => panic!("{other:?}"),
        }
    }
    // No more changes in the parent. Only the new watch can see this write.
    fs::write(path.join("new.csv"), b"longer").unwrap();
    assert_eq!(listing(&rx, id).bytes, 6);
    files.close_folder(id);
}

#[test]
fn long_path_ill_formed_utf16_and_nfd_search() {
    let temp = Temp::new();
    let p = temp.0.join("긴이름".repeat(55)).join("하위".repeat(40));
    fs::create_dir_all(&p).unwrap();
    assert!(scan::wide(p.as_os_str()).len() > 260);
    let mut name = OsString::from_wide(&[0xd835]);
    name.push(" 한글  Trial42");
    fs::write(p.join(&name), b"abc").unwrap();
    fs::write(p.join("trial42"), b"xyz").unwrap();
    let (files, rx) = engine();
    let id = files.open_folder(&p, FolderView::default());
    assert!(listing(&rx, id).entries.iter().any(|e| e.name == name));
    files.close_folder(id);
    let id = files.search(&temp.0, "trial 한글", false);
    let mut names = Vec::new();
    loop {
        let FilesEvent::Search {
            id: got,
            found,
            complete,
            ..
        } = next(&rx)
        else {
            panic!()
        };
        assert_eq!(got, id);
        names.extend(found.into_iter().map(|v| v.entry.name));
        if complete {
            break;
        }
    }
    assert_eq!(names, [name]);
}

#[test]
fn tree_counts_files_once_and_does_not_follow_links() {
    let temp = Temp::new();
    let p = temp.0.join("normal");
    fs::create_dir(&p).unwrap();
    fs::write(p.join("leaf"), b"four").unwrap();
    symlink_dir(&p, temp.0.join("link")).expect("Windows Developer Mode or symlink privilege");
    let (files, rx) = engine();
    let id = files.open_folder(&temp.0, FolderView::default());
    assert!(listing(&rx, id).entries.iter().any(|e| e.link && e.folder));
    files.close_folder(id);
    let id = files.open_folder(&temp.0.join("link"), FolderView::default());
    assert_eq!(listing(&rx, id).bytes, 4);
    files.close_folder(id);
    let id = files.preview(&temp.0, 512);
    assert!(matches!(body(&rx, id).body, PreviewBody::Loading));
    assert!(matches!(body(&rx,id).body,PreviewBody::Folder(t) if !t.complete));
    loop {
        let PreviewBody::Folder(t) = body(&rx, id).body else {
            panic!()
        };
        if t.complete {
            assert_eq!((t.folders, t.files, t.bytes), (2, 1, 4));
            break;
        }
    }
}
fn body(rx: &Receiver<FilesEvent>, id: PreviewId) -> Preview {
    match next(rx) {
        FilesEvent::Preview { id: got, preview } => {
            assert_eq!(id, got);
            preview
        }
        other => panic!("{other:?}"),
    }
}
#[test]
fn text_preview_stops_at_256_kib() {
    let temp = Temp::new();
    let path = temp.0.join("메모.custom");
    fs::write(&path, "가".repeat(100_000)).unwrap();
    let (files, rx) = engine();
    let id = files.preview(&path, 128);
    assert!(matches!(body(&rx, id).body, PreviewBody::Loading));
    let PreviewBody::Text { text, truncated } = body(&rx, id).body else {
        panic!()
    };
    assert!(truncated);
    assert_eq!(text, "가".repeat(256 * 1024 / 3));
}

// Two 16-bit gray samples (black, white), EXIF 6, uncompressed, one strip.
fn tiff() -> Vec<u8> {
    let mut bytes = b"II*\0\x08\0\0\0".to_vec();
    let fields = [
        (256, 4, 2),
        (257, 4, 1),
        (258, 3, 16),
        (259, 3, 1),
        (262, 3, 1),
        (273, 4, 134),
        (274, 3, 6),
        (277, 3, 1),
        (278, 4, 1),
        (279, 4, 4),
    ];
    bytes.extend(10u16.to_le_bytes());
    for (tag, kind, v) in fields {
        bytes.extend((tag as u16).to_le_bytes());
        bytes.extend((kind as u16).to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend((v as u32).to_le_bytes());
    }
    bytes.extend([0, 0, 0, 0, 0, 0, 255, 255]);
    bytes
}
#[test]
fn scanlines_cross_blocks_and_clones_seek_independently() {
    use windows::Win32::{Foundation::*, System::Com::*};
    let temp = Temp::new();
    let path = temp.0.join("rows.bin");
    let data: Vec<_> = (0..204_800).map(|n| (n / 13) as u8).collect();
    fs::write(&path, &data).unwrap();
    let gate = Arc::new(gate::Gate::default());
    let lease = gate.enter(&path, None).unwrap();
    let view = stream::open(&path, &lease).unwrap();
    let mut row = [0u8; 1536];
    unsafe {
        view.Seek(65530, STREAM_SEEK_SET, None).unwrap();
        let copy = view.Clone().unwrap();
        for at in [196200, 135200, 129900, 65530, 1500] {
            view.Seek(at as i64, STREAM_SEEK_SET, None).unwrap();
            assert_eq!(view.Read(row.as_mut_ptr().cast(), 1536, None), S_OK);
            assert_eq!(&row, &data[at..at + 1536]);
        }
        assert_eq!(copy.Read(row.as_mut_ptr().cast(), 1536, None), S_OK);
        assert_eq!(&row, &data[65530..65530 + 1536]);
        gate.rest(true);
        assert_eq!(copy.Read(row.as_mut_ptr().cast(), 1536, None), E_ABORT);
    }
}

#[test]
fn oriented_tiff_preview_and_thumbnail_retry() {
    let temp = Temp::new();
    let path = temp.0.join("테스트.tiff");
    fs::write(&path, tiff()).unwrap();
    let (files, rx) = engine();
    let id = files.preview(&path, 128);
    let loading = body(&rx, id);
    assert_eq!(loading.facts.pixels, Some((1, 2)));
    assert!(matches!(loading.body, PreviewBody::Loading));
    let PreviewBody::Picture(pic) = body(&rx, id).body else {
        panic!()
    };
    assert_eq!((pic.width, pic.height), (1, 2));
    assert_eq!(pic.pixels, [0, 0, 0, 255, 255, 255, 255, 255]);
    let key = ThumbnailKey {
        path,
        modified: FileTime(0),
        size: 138,
        edge: 1,
    };
    for _ in 0..2 {
        files.show_thumbnails(vec![key.clone(), key.clone()]);
        let FilesEvent::Thumbnail {
            key: got,
            result: Thumbnail::Picture(pic),
        } = next(&rx)
        else {
            panic!()
        };
        assert_eq!(got, key);
        assert_eq!((pic.width, pic.height, pic.pixels.len()), (1, 1, 4));
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
    }
}
#[test]
fn cancellation_and_placeholder_flags() {
    let slot = tree::Slot::default();
    let first = slot.replace();
    let latest = slot.replace();
    assert!(!first.current());
    assert!(latest.current());
    slot.cancel();
    assert!(!latest.current());
    for flag in [
        FILE_ATTRIBUTE_OFFLINE,
        FILE_ATTRIBUTE_RECALL_ON_OPEN,
        FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    ] {
        assert!(scan::offline(flag.0 | FILE_ATTRIBUTE_REPARSE_POINT.0));
    }
    assert!(!scan::offline(FILE_ATTRIBUTE_NORMAL.0));
}
#[test]
fn only_wsl_shares_are_read_on_demand() {
    for path in [
        r"\\wsl.localhost\Ubuntu",
        r"\\WSL$\Work\etc",
        r"\\?\UNC\WSL.localhost\Test\",
    ] {
        assert!(is_wsl(Path::new(path)));
    }
    for path in [
        r"C:\wsl.localhost",
        r"\\wsl.localhost.org\Test",
        r"\\network\wsl$",
    ] {
        assert!(!is_wsl(Path::new(path)));
    }
}
#[test]
fn offline_text_never_returns_its_content() {
    let temp = Temp::new();
    let path = temp.0.join("오프라인.txt");
    fs::write(&path, "Text must remain unread.").unwrap();
    let p = scan::path_buf(&path);
    unsafe {
        SetFileAttributesW(PCWSTR(p.as_ptr()), FILE_ATTRIBUTE_OFFLINE).unwrap();
    }
    assert!(scan::offline(scan::attributes(&path).unwrap()));
    let (files, rx) = engine();
    let id = files.preview(&path, 128);
    assert!(matches!(body(&rx, id).body, PreviewBody::Loading));
    assert!(matches!(body(&rx, id).body, PreviewBody::None));
}
#[test]
fn shell_icon_has_premultiplied_pixels() {
    let temp = Temp::new();
    let path = temp.0.join("아이콘.exe");
    let size = fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
    let (files, rx) = engine();
    files.show_thumbnails(vec![ThumbnailKey {
        path,
        modified: FileTime(0),
        size,
        edge: 64,
    }]);
    let FilesEvent::Thumbnail {
        result: Thumbnail::Icon(icon),
        ..
    } = next(&rx)
    else {
        panic!("No shell icon")
    };
    assert!(icon.width > 0 && icon.height > 0 && icon.width.max(icon.height) <= 64);
    assert_eq!(icon.pixels.len(), (icon.width * icon.height * 4) as usize);
    let pixels = icon.pixels.as_chunks::<4>().0;
    assert!(pixels.iter().any(|p| p[3] != 0));
    assert!(pixels.iter().all(|p| p[0].max(p[1]).max(p[2]) <= p[3]));
}

#[test]
fn long_path_tiff_and_unpaired_surrogate() {
    let temp = Temp::new();
    let p = temp.0.join("긴이름".repeat(50)).join("테스트".repeat(30));
    fs::create_dir_all(&p).unwrap();
    let mut file = OsString::from_wide(&[0xd835]);
    file.push("긴경로.tif");
    let path = p.join(file);
    assert!(scan::wide(path.as_os_str()).len() > 260);
    fs::write(&path, tiff()).unwrap();
    let (files, rx) = engine();
    let id = files.preview(&path, 32);
    assert!(matches!(body(&rx, id).body, PreviewBody::Loading));
    let PreviewBody::Picture(pic) = body(&rx, id).body else {
        panic!("No WIC image")
    };
    assert_eq!((pic.width, pic.height), (1, 2));
}

#[test]
fn rename_ancestors_with_three_live_columns() {
    for depth in [0, 1] {
        let tmp = Temp::new();
        let paths = [tmp.0.join("A"), tmp.0.join("A/B"), tmp.0.join("A/B/C")];
        fs::create_dir_all(&paths[2]).unwrap();
        let (files, rx) = engine();
        let ids = paths.each_ref().map(|p| {
            let id = files.open_folder(p, FolderView::default());
            // Windows can report the new folders to a column that is already open.
            loop {
                match next(&rx) {
                    FilesEvent::Folder {
                        id: got,
                        state: FolderState::Listing(list),
                    } if list.complete => {
                        if got == id {
                            break;
                        }
                    }
                    other => panic!("{other:?}"),
                }
            }
            id
        });
        files.release_below(&paths[depth]);
        while rx.try_recv().is_ok() {}
        fs::rename(&paths[depth], paths[depth].with_file_name("moved")).unwrap();
        let mut missing = ids[depth..]
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>();
        while !missing.is_empty() {
            match next(&rx) {
                FilesEvent::Folder {
                    id,
                    state: FolderState::Failed(error),
                } => {
                    assert_eq!(error.reason, Reason::NotFound);
                    assert!(missing.remove(&id));
                }
                FilesEvent::Folder {
                    id,
                    state: FolderState::Listing(_),
                } => assert!(ids[..depth].contains(&id)),
                other => panic!("{other:?}"),
            }
        }
        for id in ids {
            files.close_folder(id);
        }
        files.release_below(&tmp.0);
    }
}
#[test]
fn watch_rearms_after_release_even_if_writer_aborts() {
    let tmp = Temp::new();
    let (files, rx) = engine();
    let id = files.open_folder(&tmp.0, FolderView::default());
    listing(&rx, id);
    files.release_below(&tmp.0);
    fs::write(tmp.0.join("one"), b"first").unwrap();
    assert_eq!(listing(&rx, id).files, 1);
    fs::write(tmp.0.join("two"), b"second").unwrap();
    assert_eq!(listing(&rx, id).files, 2);
    files.close_folder(id);
    files.release_below(&tmp.0);
}

#[test]
fn rename_during_large_tiff_preview() {
    let tmp = Temp::new();
    let src = tmp.0.join("large.tiff");
    let dest = tmp.0.join("renamed.tiff");
    let mut bytes = tiff();
    let (w, h) = (8192u32, 4096u32);
    for (field, value) in [(0, w), (1, h), (8, h), (9, w * h * 2)] {
        let value_at = 10 + 12 * field + 8;
        bytes[value_at..value_at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fs::write(&src, bytes).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&src)
        .unwrap()
        .set_len(134 + u64::from(w * h * 2))
        .unwrap();

    // A decoder is alive before Loading. Rename without releasing it first,
    // then verify WIC can still decode pixels through the open handle.
    let (tx, rx) = mpsc::channel();
    let (resume, wait) = mpsc::sync_channel(0);
    let wait = Mutex::new(wait);
    let files = Files {
        state: Arc::default(),
        sink: Arc::new(move |e| {
            let loading = matches!(
                &e,
                FilesEvent::Preview {
                    preview: Preview {
                        body: PreviewBody::Loading,
                        ..
                    },
                    ..
                }
            );
            let _ = tx.send(e);
            if loading {
                wait.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(6))
                    .unwrap();
            }
        }),
    };
    let id = files.preview(&src, 256);
    let loading = body(&rx, id);
    assert_eq!(loading.facts.pixels, Some((h, w)));
    fs::rename(&src, &dest).unwrap();
    resume.send(()).unwrap();
    let PreviewBody::Picture(pic) = body(&rx, id).body else {
        panic!("Decoder lost the open file")
    };
    assert_eq!((pic.width, pic.height), (128, 256));

    // Exercise the writer's normal callback while a new preview is decoding.
    let id = files.preview(&dest, 2048);
    assert!(matches!(body(&rx, id).body, PreviewBody::Loading));
    resume.send(()).unwrap();
    let start = std::time::Instant::now();
    files.release_below(&dest);
    println!("release large TIFF {:?}", start.elapsed());
    fs::rename(&dest, &src).unwrap();
    let _ = body(&rx, id);
}

#[test]
fn burst_changes_reach_the_final_listing() {
    let tmp = Temp::new();
    let (files, rx) = engine();
    let id = files.open_folder(&tmp.0, FolderView::default());
    listing(&rx, id);
    let start = std::time::Instant::now();
    for n in 0..2_000 {
        fs::File::create_new(tmp.0.join(format!("Item-{n}"))).unwrap();
    }
    let mut received = 0;
    loop {
        let current = listing(&rx, id);
        received += 1;
        if current.files == 2_000 {
            println!(
                "2,000 creates in {:?}, {received} listings",
                start.elapsed()
            );
            break;
        }
    }
    assert!(received < 2_000);
    files.close_folder(id);
    files.release_below(&tmp.0);
}

#[test]
fn release_limit_and_unrelated_path() {
    let tmp = Temp::new();
    let (files, _) = engine();
    let a = tmp.0.join("A");
    let b = tmp.0.join("AB");
    let gate = &files.state.gate;
    let held = gate.enter(&a, None).unwrap();
    let other = gate.enter(&b, None).unwrap();
    let start = std::time::Instant::now();
    files.release_below(&a);
    let waited = start.elapsed();
    println!("reader ignoring cancellation, waited {waited:?}");
    assert!(waited >= Duration::from_millis(300));
    assert!(held.cancelled());
    assert!(!other.cancelled());
    assert!(gate.enter(&a, None).is_err());
    assert!(gate.enter(&b, None).is_ok());
}

#[test]
fn gather_keeps_disk_names_attributes_hidden_links_and_input_order() {
    let tmp = Temp::new();
    let first = tmp.0.join("A");
    let second = tmp.0.join("B");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    let names = [
        "MiXeD.JPG",
        "둘.TXT",
        "Ångström.TIF",
        "숨김.dat",
        "Cloud.txt",
        "lInk",
        "SubFolder",
        "Test42",
        "Last",
    ];
    for name in names {
        let p = first.join(name);
        match name {
            "lInk" => {
                symlink_dir(&second, &p).expect("Windows Developer Mode or symlink privilege")
            }
            "SubFolder" => fs::create_dir(p).unwrap(),
            _ => fs::write(p, name).unwrap(),
        }
    }
    for (file, flags) in [
        ("숨김.dat", FILE_ATTRIBUTE_HIDDEN),
        ("Cloud.txt", FILE_ATTRIBUTE_OFFLINE),
    ] {
        let path = scan::path_buf(&first.join(file));
        unsafe {
            SetFileAttributesW(PCWSTR(path.as_ptr()), flags).unwrap();
        }
    }
    fs::write(second.join("One.JPG"), "단일 조회").unwrap();
    let (files, rx) = engine();
    let folder = files.open_folder(
        &first,
        FolderView {
            show_hidden: true,
            ..Default::default()
        },
    );
    let expected = listing(&rx, folder);
    files.close_folder(folder);
    let requested = [
        "A/last",
        "B/ONE.jpg",
        "A/miXEd.jpg",
        "B/missing",
        "missing/x",
        "A/숨김.DAT",
        "A/cloud.TXT",
        "A/link",
        "A/subFolder",
        "A/ångström.tif",
        "A/둘.txt",
        "A/test42",
        "A/nonexistent",
    ];
    let id = files.gather(requested.iter().map(|s| tmp.0.join(s)).collect());
    let FilesEvent::Search {
        id: got,
        found,
        folders_read,
        complete,
    } = next(&rx)
    else {
        panic!()
    };
    assert_eq!(id, got);
    assert!(complete);
    assert_eq!(folders_read, 2);
    let expected_names = [
        "Last",
        "One.JPG",
        "MiXeD.JPG",
        "숨김.dat",
        "Cloud.txt",
        "lInk",
        "SubFolder",
        "Ångström.TIF",
        "둘.TXT",
        "Test42",
    ];
    assert_eq!(found.len(), expected_names.len());
    for (hit, name) in found.iter().zip(expected_names) {
        assert_eq!(hit.entry.name, name);
        if name == "One.JPG" {
            assert_eq!(hit.folder, second);
        } else {
            assert_eq!(hit.folder, first);
            assert_eq!(
                &hit.entry,
                expected.entries.iter().find(|v| v.name == name).unwrap()
            );
        }
    }
}
#[test]
fn gather_empty_completes_once() {
    let (files, rx) = engine();
    let id = files.gather(Vec::new());
    assert!(
        matches!(next(&rx),FilesEvent::Search{id:got,found,folders_read:0,complete:true} if got==id && found.is_empty())
    );
    assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
}

#[test]
fn extension_groups_keep_order_and_account_for_every_file() {
    let tmp = Temp::new();
    fs::create_dir(tmp.0.join("Dir.csv")).unwrap();
    for (name, size) in [
        ("abc.csv", 1),
        ("def.CSV", 3),
        ("z.tar.gz", 2),
        (".gitignore", 4),
    ] {
        fs::write(tmp.0.join(name), vec![0; size]).unwrap();
    }
    let (files, rx) = engine();
    let mut view = FolderView {
        group: GroupBy::Extension,
        descending: true,
        ..Default::default()
    };
    let id = files.open_folder(&tmp.0, view);
    let list = listing(&rx, id);
    assert_eq!(
        list.entries
            .iter()
            .map(|e| e.name.to_str().unwrap())
            .collect::<Vec<_>>(),
        ["Dir.csv", "def.CSV", "abc.csv", "z.tar.gz", ".gitignore"]
    );
    use SectionKind::*;
    let sections: Vec<_> = list
        .sections
        .iter()
        .map(|s| (s.kind.clone(), s.start, s.count, s.bytes))
        .collect();
    assert_eq!(
        sections,
        [
            (Folders, 0, 1, 0),
            (Extension("csv".into()), 1, 2, 4),
            (Extension("gz".into()), 3, 1, 2),
            (Extension(String::new()), 4, 1, 4)
        ]
    );
    view.group = GroupBy::Modified;
    files.change_view(id, view);
    let list = listing(&rx, id);
    assert_eq!(list.sections[1].kind, Today);
    assert_eq!(list.sections[1].bytes, 10);
    view.group = GroupBy::None;
    files.change_view(id, view);
    assert!(listing(&rx, id).sections.is_empty());
    files.close_folder(id);
}

#[test]
fn rest_releases_watches_and_restores_columns() {
    let tmp = Temp::new();
    let dir = tmp.0.join("parent").join("child");
    fs::create_dir_all(&dir).unwrap();
    let (files, rx) = engine();
    let id = files.open_folder(&dir, FolderView::default());
    assert_eq!(listing(&rx, id).files, 0);
    files.rest(true);
    files.rest(true);
    let moved = tmp.0.join("moved");
    let start = std::time::Instant::now();
    loop {
        if fs::rename(dir.parent().unwrap(), &moved).is_ok() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(10));
    }
    fs::rename(moved.join("child"), moved.join("other")).unwrap();
    fs::remove_dir(moved.join("other")).unwrap();
    fs::remove_dir(&moved).unwrap();
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("new.note"), b"a").unwrap();
    let id2 = files.open_folder(&dir, FolderView::default());
    files.change_view(
        id,
        FolderView {
            group: GroupBy::Extension,
            ..Default::default()
        },
    );
    assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
    files.rest(false);
    files.rest(false);
    let mut outstanding = vec![id, id2];
    while !outstanding.is_empty() {
        if let FilesEvent::Folder {
            id: seen,
            state: FolderState::Listing(l),
        } = next(&rx)
        {
            assert_eq!(l.entries[0].name, "new.note");
            if seen == id {
                assert_eq!(l.sections.len(), 1)
            }
            outstanding.retain(|x| *x != seen);
        }
    }
    files.close_folder(id);
    files.close_folder(id2);
}

#[test]
fn weights_cover_direct_folders_and_skip_links() {
    let tmp = Temp::new();
    fs::create_dir_all(tmp.0.join("A/B")).unwrap();
    fs::create_dir(tmp.0.join("Empty")).unwrap();
    fs::write(tmp.0.join("A/B/abc"), [1, 2, 3]).unwrap();
    fs::write(tmp.0.join("A/def"), [4, 5]).unwrap();
    fs::write(tmp.0.join("ignored"), [0; 10]).unwrap();
    let _ = symlink_dir(tmp.0.join("A"), tmp.0.join("Alias"));
    let (files, rx) = engine();
    let id = files.weigh(&tmp.0);
    let mut all = HashMap::new();
    loop {
        let FilesEvent::Weights {
            id: got,
            weights,
            complete,
            ..
        } = next(&rx)
        else {
            panic!()
        };
        assert_eq!(id, got);
        all.extend(weights);
        if complete {
            break;
        }
    }
    assert_eq!(all.len(), 3);
    let own = all[std::ffi::OsStr::new("")];
    let links = u64::from(tmp.0.join("Alias").exists());
    assert_eq!((own.files, own.bytes, own.folders), (1, 10, 2 + links));
    assert_eq!(
        all[std::ffi::OsStr::new("A")],
        FolderTotals {
            files: 2,
            folders: 1,
            bytes: 5,
            complete: true
        }
    );
    assert_eq!(
        all[std::ffi::OsStr::new("Empty")],
        FolderTotals {
            complete: true,
            ..Default::default()
        }
    );
}

#[cfg(feature = "formats")]
#[test]
fn inside_reports_utf8_ranges_pages_and_lines() {
    let tmp = Temp::new();
    let mut long = "start\n".repeat(55000);
    long.push_str("Prefix 한글 result\n");
    let wide: Vec<_> = "\u{feff}"
        .encode_utf16()
        .chain(long.encode_utf16())
        .flat_map(u16::to_be_bytes)
        .collect();
    fs::write(tmp.0.join("wide.txt"), wide).unwrap();
    fs::write(tmp.0.join("text.txt"), long).unwrap();
    fs::write(tmp.0.join("sheet.csv"), "x,y\n한글,12\n").unwrap();
    let mut reader = content_reader();
    assert!(reader.contains(&tmp.0.join("text.txt"), "한글", &|| true));
    assert!(reader.contains(&tmp.0.join("wide.txt"), "한글", &|| true));
    let path = tmp.0.join("sheet.csv");
    assert!(reader.contains(&path, "한글", &|| true));
    assert!(!reader.contains(&path, "한글", &|| false));
    assert!(!reader.contains(&path, "없음", &|| true));
    fs::write(tmp.0.join("document.md"), "# 제목\n\n찾을 한글 단어\n").unwrap();
    fs::write(tmp.0.join("other.txt"), "다른 단어").unwrap();
    let (files, rx) = engine();
    let id = files.search_inside(&tmp.0, "한글", false);
    let mut all = HashMap::new();
    loop {
        let FilesEvent::Search {
            id: got,
            found,
            complete,
            ..
        } = next(&rx)
        else {
            panic!()
        };
        assert_eq!(got, id);
        for result in found {
            let place = result.place.unwrap();
            assert_eq!(&place.words[place.mark.0..place.mark.1], "한글");
            all.insert(result.entry.name, place);
        }
        if complete {
            break;
        }
    }
    let plain = &all[std::ffi::OsStr::new("text.txt")];
    assert_eq!((plain.page, plain.line), (None, Some(55000)));
    let sheet = &all[std::ffi::OsStr::new("sheet.csv")];
    assert_eq!((sheet.page, sheet.line), (Some(0), Some(1)));
    assert_eq!(all[std::ffi::OsStr::new("document.md")].page, Some(0));
    assert_eq!(all[std::ffi::OsStr::new("wide.txt")].line, Some(55000));
    assert_eq!(all.len(), 4);
}
#[cfg(feature = "formats")]
#[test]
fn page_requests_render_once_and_reenter() {
    let tmp = Temp::new();
    let file = tmp.0.join("test.md");
    fs::write(&file, "# 한글\n\nabc").unwrap();
    let (files, rx) = engine();
    let id = files.preview(&file, 720);
    let mut ready = false;
    while !ready {
        match body(&rx, id).body {
            PreviewBody::Loading => {}
            PreviewBody::Pages(p) => {
                assert!(!p.paper);
                ready = p.complete;
            }
            _ => panic!("page expected"),
        }
    }
    let key = PageKey {
        page: 0,
        width: 360,
    };
    files.show_pages(id, vec![key, key]);
    let FilesEvent::Page {
        picture: Some(pic), ..
    } = next(&rx)
    else {
        panic!()
    };
    assert_eq!(pic.width, 360);
    assert!(pic.pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
    files.show_pages(id, vec![key]);
    assert!(rx.recv_timeout(Duration::from_millis(70)).is_err());
    files.show_pages(id, vec![]);
    std::thread::sleep(Duration::from_millis(30));
    files.show_pages(id, vec![key]);
    assert!(matches!(
        next(&rx),
        FilesEvent::Page {
            picture: Some(_),
            ..
        }
    ));
    files.cancel_preview();
}
