//! Runs the services that only listen and tells how much they cost.
//!
//! cargo run --release -p tsuta-shell --example watch -- [seconds] [--load] [--trellis] [service ...]
//!
//! Without names every listening service runs except the link to Trellis, which announces itself to all windows
//! and therefore wants --trellis. Only kinds and counts are printed, never titles, names or copied things.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tsuta_shell::system::media::MediaChange;
use tsuta_shell::windows::WindowChange;
use tsuta_shell::{Event, Options, Service, Shell};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;

/// The time in which the services find out how things stand.
const SETTLE: Duration = Duration::from_secs(8);

type Counts = BTreeMap<String, usize>;

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let seconds = words
        .iter()
        .find_map(|word| word.parse().ok())
        .unwrap_or(60);
    let has = |name: &str| words.iter().any(|word| word.eq_ignore_ascii_case(name));
    let name_of = |service: &Service| format!("{service:?}");
    let some_named = Service::LISTENING
        .iter()
        .any(|service| has(&name_of(service)));
    let is_wanted = |service: &Service| match service {
        Service::Trellis => has("--trellis"),
        _ => !some_named || has(&name_of(service)),
    };

    let home = std::env::temp_dir().join(format!("tsuta-shell-watch-{}", std::process::id()));
    let counts: Arc<Mutex<Counts>> = Arc::default();
    let counted = counts.clone();
    let sink = Arc::new(move |event: Event| {
        *counted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(kind(&event))
            .or_default() += 1;
    });
    let empty = Cost::now();
    let mut shell = Shell::new(&home, Options::default(), sink);
    for service in Service::LISTENING.into_iter().filter(is_wanted) {
        shell.start(service);
    }
    let watch = has("--load").then(|| shell.load().watch());
    std::thread::sleep(SETTLE);
    let take = || std::mem::take(&mut *counts.lock().unwrap_or_else(PoisonError::into_inner));
    let start = Cost::now();
    println!("before the start    {:.2} MB private", empty.private_mb());
    println!(
        "start, {} s          {:.1} ms of processor time",
        SETTLE.as_secs(),
        start.since(&empty).as_secs_f64() * 1e3
    );
    print(&take());

    std::thread::sleep(Duration::from_secs(seconds));
    let end = Cost::now();
    let used = end.since(&start).as_secs_f64();
    let share = 100.0 * used / (end.at - start.at).as_secs_f64();
    println!(
        "then, {seconds} s          {:.2} ms by cycles, {:.4} % of a core",
        used * 1e3,
        share
    );
    println!(
        "                    {:.1} ms by GetProcessTimes",
        (end.times - start.times).as_secs_f64() * 1e3
    );
    println!(
        "memory              {:.2} MB private, {:.2} MB private and in use",
        end.private_mb(),
        end.working_mb()
    );
    print(&take());

    drop(watch);
    let before = Instant::now();
    drop(shell);
    println!(
        "end of all services {:.0} ms",
        before.elapsed().as_secs_f64() * 1e3
    );
    let _ = std::fs::remove_dir_all(home);
}

fn kind(event: &Event) -> String {
    let kind = match event {
        Event::Start => "Start",
        Event::Notifications => "Win+N",
        Event::QuickSettings => "Win+A",
        Event::TaskView => "Win+Tab",
        Event::SystemMenu => "Win+X",
        Event::Shortcut(_) => "Bar shortcut",
        Event::Desktop(_) => "Desktop shortcut",
        Event::Switch(_) => "Switcher",
        Event::Refused { service, error } => {
            return format!("{service:?} refused {:08x}", error.code().0);
        }
        Event::Windows(change) => match change {
            WindowChange::Opened(_) => "Windows opened",
            WindowChange::Changed(_) => "Windows changed",
            WindowChange::Closed(_) => "Windows closed",
            WindowChange::Active(_) => "Windows active",
            WindowChange::Calls => "Windows calls",
            WindowChange::Ready => "Windows ready",
            WindowChange::Refused { .. } => "Windows refused",
        },
        Event::Media(MediaChange::Track(_)) => "Media track",
        Event::Media(MediaChange::Progress(_)) => "Media progress",
        Event::Sound(_) => "Sound",
        Event::Network(_) => "Network",
        Event::Links(_) => "Connections",
        Event::Power(_) => "Power",
        Event::Input(_) => "Input",
        Event::Load(_) => "Load",
        Event::Clipboard(_) => "Clipboard",
        Event::Alerts(_) => "Alerts",
        Event::Quiet(_) => "Quiet",
        Event::Tray(_) => "Tray",
        Event::Received(_) => "Received",
        Event::Trellis(_) => "Trellis",
        Event::Bars(_)
        | Event::Tidy(_)
        | Event::Snap(_)
        | Event::Day(_)
        | Event::Desk(_)
        | Event::DeskMenu(_) => "Other",
    };
    kind.into()
}

fn print(counts: &Counts) {
    for (kind, count) in counts {
        println!("  {count:>6}  {kind}");
    }
}

/// What this process has used so far. Windows counts its times in steps of 15.6 ms, so the cycles tell more.
struct Cost {
    at: Instant,
    cycles: u64,
    clock: u64,
    times: Duration,
    memory: PROCESS_MEMORY_COUNTERS_EX2,
}

impl Cost {
    fn now() -> Cost {
        let mut cycles = 0;
        let mut memory = PROCESS_MEMORY_COUNTERS_EX2::default();
        let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        unsafe {
            let this = GetCurrentProcess();
            let _ = QueryProcessCycleTime(this, &mut cycles);
            let _ = GetProcessTimes(this, &mut made, &mut ended, &mut kernel, &mut user);
            let _ = GetProcessMemoryInfo(
                this,
                (&raw mut memory).cast::<PROCESS_MEMORY_COUNTERS>(),
                size,
            );
        }
        let steps =
            |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
        let times = Duration::from_nanos(100 * (steps(kernel) + steps(user)));
        Cost {
            at: Instant::now(),
            cycles,
            clock: unsafe { core::arch::x86_64::_rdtsc() },
            times,
            memory,
        }
    }

    /// The processor time between the two, from cycles and the speed of the clock that counts them.
    fn since(&self, earlier: &Cost) -> Duration {
        let speed = (self.clock - earlier.clock) as f64 / (self.at - earlier.at).as_secs_f64();
        Duration::from_secs_f64((self.cycles - earlier.cycles) as f64 / speed)
    }

    fn private_mb(&self) -> f64 {
        self.memory.PrivateUsage as f64 / 1_048_576.0
    }

    fn working_mb(&self) -> f64 {
        self.memory.PrivateWorkingSetSize as f64 / 1_048_576.0
    }
}
