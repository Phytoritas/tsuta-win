//! Measures the index over artificial names, or read-only over the real user folder with --user.
//! The second prints counts and times and never a name.
//! Use --entries 1000000, 3000000 or 10000000 for larger artificial file tables.
//! Set TSUTA_INDEX_IDLE_SECONDS for a longer sample when one processor tick matters.
use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};
use tsuta_index::*;
use windows::Win32::System::{
    ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX},
    Threading::{GetCurrentProcess, GetProcessTimes},
};

fn entries() -> usize {
    let mut args = std::env::args();
    if args.any(|arg| arg == "--entries") {
        args.next()
            .and_then(|value| value.parse().ok())
            .expect("--entries COUNT")
    } else {
        200_000
    }
}
const KOREAN: [&str; 48] = [
    "온실",
    "사진",
    "보고서",
    "토마토",
    "회의록",
    "관찰",
    "기록",
    "여름",
    "겨울",
    "실험",
    "결과",
    "초안",
    "최종",
    "수정본",
    "안내서",
    "화방",
    "모종",
    "수확",
    "세미나",
    "발표",
    "자료",
    "논문",
    "그림",
    "예산",
    "계획서",
    "잎",
    "뿌리",
    "광합성",
    "증산",
    "온도",
    "습도",
    "일지",
    "표지",
    "참고",
    "양식",
    "신청서",
    "연구",
    "분석",
    "가족",
    "여행",
    "영수증",
    "계약서",
    "강의",
    "과제",
    "시험",
    "음악",
    "백업",
    "새 폴더",
];
const ENGLISH: [&str; 40] = [
    "report",
    "final",
    "draft",
    "Figure",
    "tomato",
    "Leaf",
    "data",
    "IMG",
    "Screenshot",
    "notes",
    "Meeting",
    "budget",
    "model",
    "analysis",
    "README",
    "supplement",
    "Table",
    "stomata",
    "photosynthesis",
    "canopy",
    "greenhouse",
    "template",
    "backup",
    "export",
    "Untitled",
    "paper",
    "review",
    "response",
    "manuscript",
    "index",
    "main",
    "config",
    "summary",
    "raw",
    "plot",
    "season",
    "Invoice",
    "scan",
    "project",
    "archive",
];
const ENDS: [&str; 20] = [
    "jpg", "jpg", "png", "docx", "docx", "xlsx", "pdf", "pdf", "pptx", "hwp", "hwpx", "txt", "csv",
    "py", "json", "mp4", "zip", "md", "R", "tif",
];

struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ value >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ value >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((value ^ value >> 31) % end as u64) as usize
    }

    fn one<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }

    fn name(&mut self) -> String {
        let mut name = String::new();
        for part in 0..1 + self.below(4) {
            if part > 0 {
                name.push_str(self.one(&[" ", "_", " ", "-"]));
            }
            name.push_str(if self.below(5) < 3 {
                self.one(&KOREAN)
            } else {
                self.one(&ENGLISH)
            });
        }
        match self.below(4) {
            0 => name += &format!(" 2026-{:02}-{:02}", 1 + self.below(12), 1 + self.below(28)),
            1 => name += &format!("_{:04}", self.below(10_000)),
            2 => name += &format!(" ({})", self.below(300)),
            _ => {}
        }
        name
    }
}

/// Delivers made-up folders in the way a real source does.
struct Artificial;

impl Source for Artificial {
    fn run(self: Box<Self>, desk: Desk) {
        let root = PathBuf::from("C:\\Artificial");
        desk.deliver(Delivery::Roots(vec![Root::new(&root, &[], 0)]));
        // No changes on this synthetic volume since it was written.
        if !desk.is_fresh() {
            desk.deliver(Delivery::End);
            return;
        }
        desk.deliver(Delivery::Begin(vec![root.clone()]));
        let mut random = Random(1);
        let mut folders = vec![root];
        let mut made = 0;
        let mut next = 0;
        let count = entries();
        while made < count {
            let folder = folders[next].clone();
            next += 1;
            let mut listing = Listing::default();
            for number in 0..(5 + random.below(40)).min(count - made) {
                // Numbers keep the names of one folder apart.
                let name = format!("{}{number}", random.name());
                let is_folder = number < 3 || random.below(12) == 0;
                let name = if is_folder {
                    folders.push(folder.join(&name));
                    name
                } else {
                    format!("{name}.{}", random.one(&ENDS))
                };
                let age = random.below(3 * 365 * 86_400) as i64;
                let details = Details {
                    folder: is_folder,
                    size: random.below(1 << 26) as u64,
                    modified: 1_798_000_000 - age,
                };
                listing.push(&name.encode_utf16().collect::<Vec<_>>(), details);
                made += 1;
            }
            desk.deliver(Delivery::Folder(folder, listing));
        }
        desk.deliver(Delivery::End);
    }
}

fn memory() -> (f64, f64) {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let read = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        )
    };
    read.map_or((0.0, 0.0), |()| {
        (
            megabytes(counters.PrivateUsage),
            megabytes(counters.PeakPagefileUsage),
        )
    })
}

/// Seconds of processor time this process has used.
fn processor() -> f64 {
    let [mut created, mut ended, mut kernel, mut user] = [Default::default(); 4];
    let read = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut ended,
            &mut kernel,
            &mut user,
        )
    };
    let seconds = |time: windows::Win32::Foundation::FILETIME| {
        (u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)) as f64 / 1e7
    };
    read.map_or(0.0, |()| seconds(kernel) + seconds(user))
}

fn start(file: &std::path::Path, user: bool) -> (Finder, Receiver<Event>, Duration) {
    let sources: Vec<Box<dyn Source>> = if user {
        vec![Box::new(Folders::of_user()), Box::new(Apps)]
    } else {
        vec![Box::new(Artificial)]
    };
    let (sender, events) = channel();
    let begin = Instant::now();
    let finder = Finder::start(file, sources, Commands::default(), move |event| {
        let _ = sender.send(event);
    })
    .expect("threads");
    // The first report comes when the file has been read.
    let _ = events.recv();
    (finder, events, begin.elapsed())
}

fn settle(finder: &Finder, begin: Instant) -> Duration {
    while finder.state().reading {
        std::thread::sleep(Duration::from_millis(2));
    }
    begin.elapsed()
}

struct Measured {
    whole: Vec<f64>,
    inner: Vec<f64>,
    hits: usize,
}

fn measure(finder: &Finder, events: &Receiver<Event>, lines: &[String]) -> Measured {
    let mut measured = Measured {
        whole: Vec::new(),
        inner: Vec::new(),
        hits: 0,
    };
    let now = local_now();
    for line in lines {
        let begin = Instant::now();
        let id = finder.ask(Ask {
            text: line.clone(),
            now,
            near: None,
            limit: 50,
        });
        loop {
            match events.recv() {
                Ok(Event::Answer(answer)) if answer.id == id => {
                    measured.whole.push(begin.elapsed().as_secs_f64() * 1e3);
                    measured.inner.push(answer.took.as_secs_f64() * 1e3);
                    measured.hits += answer.total;
                    break;
                }
                Ok(_) => {}
                Err(_) => return measured,
            }
        }
        // The next key does not come at once, and by then the thread sleeps.
        std::thread::sleep(Duration::from_micros(300));
    }
    measured
}

fn show(title: &str, mut measured: Measured) {
    let part = |list: &mut Vec<f64>| {
        list.sort_by(f64::total_cmp);
        let at = |share: f64| list[((list.len() - 1) as f64 * share) as usize];
        format!(
            "{:.2} / {:.2} / {:.2} / {:.2}",
            at(0.5),
            at(0.95),
            at(0.99),
            at(1.0)
        )
    };
    let count = measured.whole.len();
    println!(
        "{title:<22} {count:>5} questions, {:>7} hits on average, ms at 50/95/99/100 %: {} (search alone {})",
        measured.hits / count.max(1),
        part(&mut measured.whole),
        part(&mut measured.inner),
    );
}

fn questions(random: &mut Random) -> Vec<(&'static str, Vec<String>)> {
    let cut = |text: String, random: &mut Random| -> String {
        text.trim()
            .chars()
            .take(1 + random.below(12))
            .collect::<String>()
            .trim()
            .to_owned()
    };
    let leads = |text: &str| -> String {
        const LEADS: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
        text.chars()
            .filter(|letter| matches!(letter, '가'..='힣'))
            .filter_map(|letter| LEADS.chars().nth((letter as usize - 0xac00) / 588))
            .collect()
    };
    let names = (0..500).map(|_| cut(random.name(), random)).collect();
    let single = "ㄱㄴㅅㅇㅈㅎaeionrst012._-ㅏ온사토보회기"
        .chars()
        .map(String::from)
        .collect::<Vec<_>>();
    let first = (0..250)
        .map(|_| {
            let word = format!("{}{}", random.one(&KOREAN), random.one(&KOREAN));
            let leads = leads(&word);
            leads.chars().take(1 + random.below(5)).collect()
        })
        .collect();
    let mut typed = Vec::new();
    for word in [
        "온실 사진",
        "report final",
        "토마토 보고서",
        "dhstlf tkwls",
        "stomata",
    ] {
        let all: Vec<char> = word.chars().collect();
        typed.extend((1..=all.len()).map(|length| all[..length].iter().collect::<String>()));
    }
    let several = (0..250)
        .map(|_| {
            let words = [
                random.one(&KOREAN),
                random.one(&ENGLISH),
                random.one(&KOREAN),
            ];
            words[..2 + random.below(2)]
                .join(" ")
                .chars()
                .take(12)
                .collect()
        })
        .collect();
    let nothing = (0..100).map(|number| format!("없는말zq{number}")).collect();
    let lines = [
        "지난주 온실 사진",
        "이번 달 보고서",
        "사진",
        "어제",
        "올해 토마토 표",
        "문서",
        "12월 회의록",
        "",
    ];
    let lines = lines
        .iter()
        .cycle()
        .take(160)
        .map(|line| (*line).to_owned())
        .collect();
    vec![
        ("parts of names", names),
        ("one letter", single),
        ("first consonants", first),
        ("typed letter by letter", typed),
        ("several words", several),
        ("nothing to find", nothing),
        ("whole lines", lines),
    ]
}

/// Builds the index, then starts again in a process of its own, as after a restart of the PC.
fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let user = arguments.iter().any(|argument| argument == "--user");
    if let Some(at) = arguments.iter().position(|argument| argument == "--again") {
        again(&PathBuf::from(&arguments[at + 1]), user);
        return;
    }
    // An interrupted run may have left a table under a reused process ID.
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let folder =
        std::env::temp_dir().join(format!("tsuta-measure-index-{}-{run}", std::process::id()));
    std::fs::create_dir(&folder).expect("a new measurement folder");
    let file = folder.join("index");
    let begin = Instant::now();
    let (finder, _events, _) = start(&file, user);
    let build = settle(&finder, begin);
    let state = finder.state();
    let used = processor();
    println!(
        "build                  {} entries in {build:.0?}, {used:.2} s of processor time",
        state.entries
    );
    if user {
        let (pending, caches) = finder.skipped_folders();
        println!("folders deferred       {pending}, {caches} excluded caches");
    }
    std::thread::sleep(Duration::from_secs(2));
    let (after, peak) = memory();
    println!("memory after building  {after:.1} MB private, highest {peak:.1} MB");
    let begin = Instant::now();
    drop(finder);
    let size = std::fs::metadata(&file).map_or(0, |file| file.len() as usize);
    println!(
        "end                    {:.0?}, file {:.2} MB",
        begin.elapsed(),
        megabytes(size)
    );
    let program = std::env::current_exe().expect("this program");
    let mut next = std::process::Command::new(program);
    if user {
        next.arg("--user");
    } else {
        next.arg("--entries").arg(entries().to_string());
    }
    let done = next.arg("--again").arg(&file).status();
    let _ = std::fs::remove_dir_all(folder);
    assert!(done.is_ok_and(|status| status.success()));
}

fn megabytes(bytes: usize) -> f64 {
    bytes as f64 / 1_048_576.0
}

fn again(file: &std::path::Path, user: bool) {
    let (before, _) = memory();
    let begin = Instant::now();
    let (finder, events, load) = start(file, user);
    println!(
        "load                   {} entries in {load:.1?}",
        finder.state().entries
    );
    let quiet = settle(&finder, begin);
    println!(
        "catching up            {quiet:.0?} in the background, {:.2} s of processor time",
        processor()
    );
    let state = finder.state();
    println!("after catching up      {} entries", state.entries);
    if !user {
        assert_eq!(state.entries, entries() + 1, "entries plus the root");
    }
    println!(
        "index memory           names {:.2} MB, the rest {:.2} MB",
        megabytes(state.memory.names),
        megabytes(state.memory.rest)
    );

    let mut random = Random(9);
    let mut all = Measured {
        whole: Vec::new(),
        inner: Vec::new(),
        hits: 0,
    };
    for (title, lines) in questions(&mut random) {
        let measured = measure(&finder, &events, &lines);
        all.whole.extend(&measured.whole);
        all.inner.extend(&measured.inner);
        all.hits += measured.hits;
        show(title, measured);
    }
    show("all", all);
    println!("after questions        {} entries", finder.state().entries);
    finder.rest();
    let seconds = std::env::var("TSUTA_INDEX_IDLE_SECONDS")
        .ok()
        .and_then(|text| text.parse::<u32>().ok())
        .filter(|&seconds| seconds > 0)
        .unwrap_or(10);
    let used = processor();
    std::thread::sleep(Duration::from_secs(seconds.into()));
    println!(
        "idle                   {:.3} % of one core over {seconds} s",
        (processor() - used) * 100.0 / f64::from(seconds)
    );
    let (after, peak) = memory();
    println!(
        "private memory         {after:.1} MB, {:.1} MB of it for the finder, highest {peak:.1} MB",
        after - before
    );
    let first = measure(&finder, &events, &["보고서".to_owned()]);
    println!("first after a rest     {:.2} ms", first.whole[0]);
    let begin = Instant::now();
    drop(finder);
    println!("end                    {:.0?}", begin.elapsed());
}
