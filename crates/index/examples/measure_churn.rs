//! Keeps an index of every drive, or of the user folder, up to date for a while and tells what that costs.
//! Prints counts and times and never a name. Run two builds side by side to compare them under the same changes.
//!
//! measure_churn FILE SECONDS [--user | FOLDER...]
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tsuta_index::*;
use windows::Win32::{
    Foundation::FILETIME,
    System::Threading::{GetCurrentProcess, GetProcessIoCounters, GetProcessTimes, IO_COUNTERS},
};

/// Processor seconds and written bytes of this process.
fn spent() -> (f64, u64) {
    let (mut begin, mut end, mut kernel, mut user) =
        <(FILETIME, FILETIME, FILETIME, FILETIME)>::default();
    let mut counters = IO_COUNTERS::default();
    unsafe {
        let process = GetCurrentProcess();
        GetProcessTimes(process, &mut begin, &mut end, &mut kernel, &mut user).unwrap();
        GetProcessIoCounters(process, &mut counters).unwrap();
    }
    let seconds = |time: FILETIME| {
        (u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)) as f64 / 1e7
    };
    (seconds(kernel) + seconds(user), counters.WriteTransferCount)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let file = PathBuf::from(&args[0]);
    let length = Duration::from_secs(args[1].parse().expect("SECONDS"));
    let folders = if args.iter().any(|arg| arg == "--user") {
        Folders::of_user()
    } else if args.len() > 2 {
        let roots = args[2..].iter().map(|path| Root::new(path, &[], 0));
        let rules = Rules {
            skip: Vec::new(),
            skip_dots: false,
        };
        Folders::new(roots.collect(), rules)
    } else {
        Folders::with_tables()
    };
    let started = Instant::now();
    let finder =
        Finder::start(&file, vec![Box::new(folders)], Commands::default(), |_| {}).unwrap();
    // The state is quiet for a moment before the sources begin.
    std::thread::sleep(Duration::from_secs(2));
    while finder.state().reading {
        std::thread::sleep(Duration::from_millis(200));
    }
    println!(
        "ready pid={} after={:.1}s entries={}",
        std::process::id(),
        started.elapsed().as_secs_f64(),
        finder.state().entries
    );
    let (cpu, written) = spent();
    let begin = Instant::now();
    let mut last = (cpu, written);
    while begin.elapsed() < length {
        std::thread::sleep(Duration::from_secs(30).min(length));
        let now = spent();
        let state = finder.state();
        println!(
            "t={:.0}s cpu+{:.1}s write+{:.1}MiB entries={} private={:.1}MiB",
            begin.elapsed().as_secs_f64(),
            now.0 - last.0,
            (now.1 - last.1) as f64 / 1048576.0,
            state.entries,
            (state.memory.names + state.memory.rest) as f64 / 1048576.0
        );
        last = now;
    }
    let now = spent();
    println!(
        "total cpu={:.1}s of {:.0}s write={:.1}MiB",
        now.0 - cpu,
        begin.elapsed().as_secs_f64(),
        (now.1 - written) as f64 / 1048576.0
    );
    let closing = Instant::now();
    drop(finder);
    println!("closed in {:.1}s", closing.elapsed().as_secs_f64());
}
