//! Windowless side of scripts/benchmark.ps1. Each invocation has a fresh private-byte high-water mark.
use serde_json::{Value, json};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use trellis_actions::Actions;
use trellis_actions::api::{ActionEvent, ActionState, Gather, Request};
use trellis_files::Files;
use trellis_files::api::{FilesEvent, FolderState, FolderView, Thumbnail, ThumbnailKey};
use tsuta_index::{Ask, Commands, Delivery, Desk, Details, Event, Finder, Listing, Root, Source};
use windows::Win32::System::{
    ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
    Threading::{GetCurrentProcess, GetProcessIoCounters, GetProcessTimes, IO_COUNTERS},
};

const WAIT: Duration = Duration::from_secs(300);

fn memory() -> PROCESS_MEMORY_COUNTERS_EX {
    let mut info = PROCESS_MEMORY_COUNTERS_EX::default();
    unsafe {
        GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut info).cast(), size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32)
            .expect("private memory");
    }
    info
}

fn io() -> IO_COUNTERS {
    let mut counts = IO_COUNTERS::default();
    unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut counts).expect("I/O counters") };
    counts
}

fn cpu() -> u64 {
    use windows::Win32::Foundation::FILETIME;
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe {
        GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user).expect("CPU counters");
    }
    ticks(kernel) + ticks(user)
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

fn fixture(root: &Path, count: usize, copies: usize, size: usize) {
    let source = root.join("source");
    let folder = root.join("list");
    let images = root.join("images");
    for dir in [&source, &folder, &images] {
        fs::create_dir(dir).unwrap();
    }
    for i in 0..count {
        let name = ["Notes", "보고서", "실험", "Figure", "Budget", "data", "Leaf"][i % 7];
        fs::File::create_new(folder.join(format!("{name} {}.txt", (i * 37) % count * count + i))).unwrap();
    }
    let mut bytes = vec![0; size];
    for i in 0..copies {
        for (n, byte) in bytes.iter_mut().enumerate() {
            *byte = (n.wrapping_mul(i + 1) >> 3) as u8;
        }
        fs::write(source.join(format!("item-{i:06}.bin")), &bytes).unwrap();
    }
    // Standard 24-bit BMP. 512x384 leaves no padding at the end of a scan line.
    let mut bmp = vec![0; 54 + 512 * 384 * 3];
    let len = bmp.len() as u32;
    bmp[..2].copy_from_slice(b"BM");
    for (at, value) in [(2, len), (10, 54), (14, 40), (18, 512), (22, 384), (26, 1 | (24 << 16))] {
        bmp[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    for (i, byte) in bmp[54..].iter_mut().enumerate() {
        *byte = (i / 31) as u8;
    }
    for i in 0..48 {
        bmp[54] = i;
        fs::write(images.join(format!("photo-{i}.bmp")), &bmp).unwrap();
    }
}

fn read(root: &Path, images: bool) -> Value {
    let (tx, rx) = mpsc::channel();
    let files = Files::start(move |event| {
        if !matches!(event, FilesEvent::Drives(_)) {
            let _ = tx.send(event);
        }
    });
    let mut first = None;
    if images {
        let keys: Vec<_> = fs::read_dir(root.join("images"))
            .unwrap()
            .map(|p| {
                let path = p.unwrap().path();
                let e = trellis_files::named(&path).unwrap();
                ThumbnailKey { path, modified: e.modified, size: e.size, edge: 64 }
            })
            .collect();
        let count = keys.len();
        let begin = Instant::now();
        files.show_thumbnails(keys);
        for _ in 0..count {
            let FilesEvent::Thumbnail { result: Thumbnail::Picture(picture), .. } = rx.recv_timeout(WAIT).unwrap() else {
                panic!("missing thumbnail");
            };
            first.get_or_insert_with(|| ms(begin));
            assert_eq!((picture.width, picture.height), (64, 48));
        }
        return json!({"ms":ms(begin), "firstMs":first, "count":count});
    }
    let folder = root.join("list");
    let begin = Instant::now();
    let id = files.open_folder(&folder, FolderView::default());
    loop {
        let FilesEvent::Folder { state: FolderState::Listing(list), .. } = rx.recv_timeout(WAIT).unwrap() else {
            panic!("failed to list fixture");
        };
        first.get_or_insert_with(|| ms(begin));
        if list.complete {
            let elapsed = ms(begin);
            let private = memory().PrivateUsage;
            let mut order = DefaultHasher::new();
            for entry in &list.entries {
                entry.name.hash(&mut order);
            }
            files.close_folder(id);
            return json!({"ms":elapsed, "firstMs":first, "count":list.entries.len(), "listedBytes":private,
                          "order":format!("{:016x}",order.finish())});
        }
    }
}

// Explorer's own copy engine. An archive is a folder in the Shell namespace.
fn explorer(root: &Path, kind: &str, output: &Path) -> windows::core::Result<Value> {
    use windows::Win32::System::{Com::*, Ole::OleInitialize};
    use windows::Win32::UI::Shell::*;
    use windows::core::{HSTRING, PCWSTR};
    unsafe {
        OleInitialize(None)?;
        let source = root.join(if kind == "unzip" { r"fixture.zip\source" } else { "source" });
        let begin = Instant::now();
        if kind == "zip" {
            use std::io::Write;
            fs::File::create_new(output).unwrap().write_all(b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0").unwrap();
        }
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(source.as_path()), None)?;
        let dest: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(output), None)?;
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        op.SetOperationFlags(FOF_NO_UI | FOF_NO_CONNECTED_ELEMENTS | FOFX_EARLYFAILURE)?;
        op.CopyItem(&item, &dest, PCWSTR::null(), None)?;
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() {
            return Ok(json!({"unavailable":"cancelled"}));
        }
        Ok(json!({"ms":ms(begin)}))
    }
}

fn action(root: &Path, kind: &str, output: &Path) -> Value {
    if let Some(operation) = kind.strip_prefix("explorer-") {
        return explorer(root, operation, output).unwrap_or_else(|e| json!({"unavailable":"Shell copy", "hresult":e.code().0}));
    }
    let sources = vec![root.join("source")];
    let into = output.to_path_buf();
    let request = match kind {
        "copy" => Request::Copy { sources, into },
        "zip" => Request::Pack { sources, archive: into },
        "unzip" => Request::Unpack { archive: root.join("fixture.zip"), into, gather: Gather::Never },
        _ => panic!("unknown action"),
    };
    let (tx, rx) = mpsc::channel();
    let actions = Actions::start(
        move |e| {
            if let ActionEvent::Status(s) = e
                && matches!(s.state, ActionState::Finished | ActionState::Cancelled | ActionState::Asking(_))
            {
                let _ = tx.send(s);
            }
        },
        |_| {},
        Some(root.join("journal")),
    );
    let begin = Instant::now();
    actions.run(request);
    let status = rx.recv_timeout(WAIT).expect("action did not finish");
    let elapsed = ms(begin);
    assert!(status.state == ActionState::Finished && status.failures.is_empty() && status.stayed.is_empty());
    json!({"ms":elapsed, "items":status.items_done, "bytes":status.bytes_done})
}

// A fixed mix of names. No personal path or document goes into the index or the report.
struct Names(usize);

impl Source for Names {
    fn run(self: Box<Self>, desk: Desk) {
        let root = PathBuf::from(r"C:\Generated");
        desk.deliver(Delivery::Roots(vec![Root::new(&root, &[], 0)]));
        desk.deliver(Delivery::Begin(vec![root.clone()]));
        let mut dirs = Listing::default();
        let details = Details { folder: false, size: 4096, modified: 1_798_000_000 };
        let folders = self.0.div_ceil(500);
        for i in 0..folders {
            dirs.push(&format!("folder-{i}").encode_utf16().collect::<Vec<_>>(), Details { folder: true, ..details });
        }
        desk.deliver(Delivery::Folder(root.clone(), dirs));
        let mut file = 0;
        for i in 0..folders {
            let mut list = Listing::default();
            for _ in 0..500.min(self.0 - folders - file) {
                let base = ["Leaf", "보고서", "draft", "실험 사진", "청구서", "Invoice", "Meeting", "토마토", "온실", "final"]
                    [file % 10];
                let ext = ["png", "pdf", "xlsx", "txt", "jpg", "hwp", "docx"][file % 7];
                let name = format!("{base} {}.{ext}", file.wrapping_mul(2654435761));
                list.push(&name.encode_utf16().collect::<Vec<_>>(), details);
                file += 1;
            }
            desk.deliver(Delivery::Folder(root.join(format!("folder-{i}")), list));
        }
        desk.deliver(Delivery::End);
    }
}

fn index(root: &Path, count: usize, runs: usize) -> Value {
    let path = root.join("index");
    assert!(!path.exists());
    let (tx, rx) = mpsc::channel();
    let start = Instant::now();
    // The source root occupies one entry of its own.
    let finder = Finder::start(&path, vec![Box::new(Names(count - 1))], Commands::default(), move |event| {
        let _ = tx.send(event);
    })
    .expect("finder");
    loop {
        if let Event::State(state) = rx.recv_timeout(WAIT).expect("index did not settle")
            && !state.reading
            && state.entries > 0
        {
            break;
        }
        assert!(start.elapsed() < WAIT);
    }
    let built = ms(start);
    let ready = memory();
    let state = finder.state();
    assert_eq!(state.entries, count, "incomplete index fixture");
    let mut keys = Vec::new();
    let now = tsuta_index::local_now();
    for _ in 0..runs {
        for word in ["Leaf", "보고서", "실험 사진", "invoice", "온실", "93167", "토마토", "xyzq"] {
            let mut text = String::new();
            for ch in word.chars() {
                text.push(ch);
                let ask = Ask { text: text.clone(), now, near: None, limit: 50 };
                let begin = Instant::now();
                let id = finder.ask(ask);
                loop {
                    if let Event::Answer(a) = rx.recv_timeout(WAIT).expect("search")
                        && a.id == id
                    {
                        keys.push(json!({"key":text,"ms":ms(begin),"engineMs":a.took.as_secs_f64()*1000.0,"hits":a.total}));
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
    drop(finder);
    let saved = fs::metadata(path).map(|m| m.len()).ok();
    json!({"buildMs":built,"count":state.entries,"readyBytes":ready.PrivateUsage,
           "readyResidentBytes":ready.WorkingSetSize,"indexFileBytes":saved,"keys":keys})
}

// The running Finder serves this client. Missing drives invalidate a comparison.
fn below(word: &str) -> Value {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows::core::HSTRING;
    let bits = unsafe { GetLogicalDrives() };
    let roots: Vec<_> = (0..26)
        .filter(|i| bits & (1 << i) != 0)
        .map(|i| PathBuf::from(format!("{}:\\", char::from(b'A' + i))))
        .filter(|root| matches!(unsafe { GetDriveTypeW(&HSTRING::from(root.as_path())) }, 2 | 3))
        .collect();
    let begin = Instant::now();
    let mut first = None;
    let mut searched = 0;
    for root in &roots {
        if tsuta_index::below(
            root,
            word,
            true,
            || begin.elapsed() < WAIT,
            |paths| {
                if first.is_none() && paths.iter().any(|p| p.file_name().is_some_and(|f| f == word)) {
                    first = Some(ms(begin));
                }
            },
        )
        .is_ok()
        {
            searched += 1;
        }
    }
    if first.is_none() || searched != roots.len() {
        return json!({"unavailable":"incomplete index or marker missing","queried":searched,"volumes":roots.len()});
    }
    json!({"ms":first,"completeMs":ms(begin),"volumes":roots.len()})
}

fn main() {
    let mut args = std::env::args().skip(1);
    let kind = args.next().expect("operation");
    let root = PathBuf::from(args.next().expect("fixture"));
    let mut take = || args.next().expect("argument");
    let before = memory().PrivateUsage;
    let start = io();
    let ticks = cpu();
    let mut sample = match kind.as_str() {
        "prepare" => {
            fixture(&root, take().parse().unwrap(), take().parse().unwrap(), take().parse().unwrap());
            json!({})
        }
        "list" | "thumbnails" => read(&root, kind == "thumbnails"),
        "below" => below(&take()),
        "index" => index(&root, take().parse().unwrap(), take().parse().unwrap()),
        _ => action(&root, &kind, Path::new(&take())),
    };
    let end = io();
    // Process counters include opening and closing the engine but not work in other processes.
    sample["probeCpuMs"] = ((cpu() - ticks) as f64 / 10_000.0).into();
    let after = memory();
    sample["version"] = env!("CARGO_PKG_VERSION").into();
    sample["beforeBytes"] = before.into();
    sample["afterBytes"] = after.PrivateUsage.into();
    sample["peakBytes"] = after.PeakPagefileUsage.into();
    sample["peakResidentBytes"] = after.PeakWorkingSetSize.into();
    sample["reads"] = (end.ReadOperationCount - start.ReadOperationCount).into();
    sample["readBytes"] = (end.ReadTransferCount - start.ReadTransferCount).into();
    sample["writes"] = (end.WriteOperationCount - start.WriteOperationCount).into();
    sample["writtenBytes"] = (end.WriteTransferCount - start.WriteTransferCount).into();
    sample["otherIo"] = (end.OtherOperationCount - start.OtherOperationCount).into();
    println!("{sample}");
}
