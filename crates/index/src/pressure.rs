//! Opt-in Windows measurement, in a fresh test process. No enumeration of the host's files.
use crate::{
    Delivery, Details, Listing, Root,
    index::Index,
    keeper::{Keeper, Shelf},
    saved,
    search::{Question, Search},
    testing::Folder,
};
use std::{os::windows::ffi::OsStrExt, path::Path, time::Instant};
use windows::Win32::System::{
    ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
    Threading::{GetCurrentProcess, GetProcessHandleCount},
};

fn sample(label: &str, shelf: &Shelf, started: Instant) {
    let m = shelf.read(Index::memory);
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    let mut handles = 0;
    unsafe {
        let process = GetCurrentProcess();
        GetProcessMemoryInfo(
            process,
            (&raw mut counters).cast(),
            size_of_val(&counters) as u32,
        )
        .unwrap();
        GetProcessHandleCount(process, &mut handles).unwrap();
    }
    let mib = |size: usize| size as f64 / 1048576.0;
    println!(
        "phase={label} items={} index={:.2} private={:.2} ws={:.2} peak_private={:.2} peak_ws={:.2} handles={handles} time_ms={}",
        shelf.read(Index::count),
        mib(m.names + m.rest),
        mib(counters.PrivateUsage),
        mib(counters.WorkingSetSize),
        mib(counters.PeakPagefileUsage),
        mib(counters.PeakWorkingSetSize),
        started.elapsed().as_millis()
    );
}

fn verify(index: &Index, root: &Path, batches: usize) {
    assert_eq!(index.count(), 1 + batches * (FILES + 1));
    for batch in 0..batches {
        let folder = root.join(format!("run-{batch:04}"));
        let key = folder.join(format!("sample-{:04}-leaf.csv", FILES - 1));
        let wide = key.as_os_str().encode_wide().collect::<Vec<_>>();
        let id = index.find_path(&wide).unwrap();
        assert_eq!(index.path(id), wide);
    }
    let question = Question {
        words: vec!["leaf".to_owned()],
        limit: 5,
        ..Default::default()
    };
    let found = Search::default()
        .run(index, None, &question, 0, &|| true)
        .unwrap();
    assert_eq!(found.total, batches * FILES);
}

const FILES: usize = 4096;

#[test]
#[ignore = "Builds a large mapped index to check the background save policy"]
fn small_walks_never_publish_a_bookmark_ahead_of_its_entries() {
    let temp = Folder::new("save-burst");
    let file = temp.path().join("index.bin");
    let root = Path::new(r"C:\SyntheticCanopy");
    let leaf = Details {
        folder: false,
        size: 4,
        modified: 2,
    };
    let shelf = Shelf::new(Index::new());
    let mut keeper = Keeper::new(&shelf, file.clone(), 1, saved::Loaded::default());
    keeper.take(0, Delivery::Roots(vec![Root::new(root, &[], 0)]));
    keeper.take(0, Delivery::Begin(vec![root.into()]));
    let mut listing = Listing::default();
    for i in 0..725_000 {
        listing.push(
            &format!("garden-measurement-{i:06}.csv")
                .encode_utf16()
                .collect::<Vec<_>>(),
            leaf,
        );
    }
    keeper.take(0, Delivery::Folder(root.into(), listing));
    keeper.take(0, Delivery::Scanned);
    keeper.take(0, Delivery::Bookmark(vec![1, 0]));
    keeper.take(0, Delivery::End);
    assert!(file.metadata().unwrap().len() > 64 << 20);
    let check = |n: u8| {
        let loaded = saved::load(&file);
        assert_eq!(loaded.bookmarks, [(0, vec![1, n])]);
        assert_eq!(loaded.index.unwrap().count(), 725_001 + usize::from(n));
    };
    let mut deadline = None;
    for i in 1..=10 {
        keeper.take(0, Delivery::Begin(Vec::new()));
        assert!(keeper.save_deadline().is_none());
        keeper.take(0, Delivery::Put(root.join(format!("new-{i}.csv")), leaf));
        keeper.take(0, Delivery::Scanned);
        keeper.take(0, Delivery::Bookmark(vec![1, i]));
        keeper.take(0, Delivery::End);
        assert_eq!(shelf.read(Index::count), 725_001 + usize::from(i));
        let due = keeper.save_deadline().unwrap();
        assert_eq!(*deadline.get_or_insert(due), due);
    }
    check(0);
    keeper.save_if_changed();
    assert!(keeper.save_deadline().is_none());
    check(10);
}

#[test]
#[ignore = "Large warm index update. Measure alone in a release-mode test process"]
fn loaded_index_under_pressure() {
    let batches: usize = std::env::var("TSUTA_LOAD_BATCHES").map_or(512, |v| v.parse().unwrap());
    assert!((8..=4096).contains(&batches));
    let temp = Folder::new("pressure");
    let file = temp.path().join("index.bin");
    let root = Path::new(r"C:\SyntheticCanopy");
    let roots = || Delivery::Roots(vec![Root::new(root, &[], 0)]);
    let folder = Details {
        folder: true,
        size: 0,
        modified: 1,
    };
    let leaf = Details {
        folder: false,
        size: 32768,
        modified: 2,
    };
    let seed = Shelf::new(Index::new());
    {
        let mut keeper = Keeper::new(&seed, file.clone(), 1, saved::load(&file));
        keeper.take(0, roots());
        keeper.take(0, Delivery::Put(root.join("obsolete.txt"), leaf));
        keeper.take(0, Delivery::End);
    }
    drop(seed);
    let mut loaded = saved::load(&file);
    let shelf = Shelf::new(loaded.index.take().unwrap());
    let mut keeper = Keeper::new(&shelf, file.clone(), 1, loaded);
    keeper.take(0, roots());
    let mut dirs = Listing::default();
    for batch in 0..batches {
        dirs.push(
            &format!("run-{batch:04}").encode_utf16().collect::<Vec<_>>(),
            folder,
        );
    }
    let mut listing = Listing::default();
    for n in 0..FILES {
        listing.push(
            &format!("sample-{n:04}-leaf.csv")
                .encode_utf16()
                .collect::<Vec<_>>(),
            leaf,
        );
    }
    let started = Instant::now();
    sample("start", &shelf, started);
    keeper.take(0, Delivery::Begin(vec![root.into()]));
    keeper.take(0, Delivery::Folder(root.into(), dirs));
    for batch in 0..batches {
        let path = root.join(format!("run-{batch:04}"));
        keeper.take(0, Delivery::Folder(path, listing.clone()));
    }
    sample("loaded", &shelf, started);
    keeper.take(0, Delivery::Scanned);
    sample("scanned", &shelf, started);
    keeper.take(0, Delivery::End);
    sample("saved", &shelf, started);
    for batch in 0..6 {
        let path = root.join(format!("run-{batch:04}"));
        keeper.take(0, Delivery::Begin(vec![path.clone()]));
        keeper.take(0, Delivery::Folder(path, listing.clone()));
        keeper.take(0, Delivery::Scanned);
        keeper.take(0, Delivery::End);
        sample("again", &shelf, started);
    }
    shelf.read(|index| verify(index, root, batches));
    drop(keeper);
    drop(shelf);
    sample("released", &Shelf::new(Index::new()), started);
    verify(&saved::load(&file).index.unwrap(), root, batches);
}
