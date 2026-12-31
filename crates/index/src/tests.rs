//! Tests of the parts together.

use crate::{
    Answer, Ask, Commands, Event, Finder, Folders, Kind, Kinds, Root, Rules,
    index::{Index, NONE, Wide},
    keys, local_now, saved,
    search::{Question, Search},
    source::{Delivery, Desk, Message, Signals, Source},
    testing::{Folder, Random},
};
use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        mpsc::{Receiver, channel, sync_channel},
    },
    time::{Duration, Instant},
};

/// The index as a list without any cleverness.
#[derive(Clone)]
struct Plain {
    parent: Option<usize>,
    name: String,
    folder: bool,
    size: u64,
    time: i64,
    gone: bool,
}

fn exists(list: &[Plain], at: usize) -> bool {
    !list[at].gone && list[at].parent.is_none_or(|parent| exists(list, parent))
}

fn path(list: &[Plain], at: usize) -> String {
    match list[at].parent {
        Some(parent) => format!("{}\\{}", path(list, parent), list[at].name),
        None => list[at].name.clone(),
    }
}

fn wide(text: &str) -> Wide {
    text.encode_utf16().collect()
}

/// Korean letters taken apart, the way the drawn screen did it.
fn letters(text: &str) -> String {
    const LEADS: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
    const VOWELS: [&str; 21] = [
        "ㅏ", "ㅐ", "ㅑ", "ㅒ", "ㅓ", "ㅔ", "ㅕ", "ㅖ", "ㅗ", "ㅗㅏ", "ㅗㅐ", "ㅗㅣ", "ㅛ", "ㅜ",
        "ㅜㅓ", "ㅜㅔ", "ㅜㅣ", "ㅠ", "ㅡ", "ㅡㅣ", "ㅣ",
    ];
    const ENDINGS: [&str; 28] = [
        "", "ㄱ", "ㄲ", "ㄱㅅ", "ㄴ", "ㄴㅈ", "ㄴㅎ", "ㄷ", "ㄹ", "ㄹㄱ", "ㄹㅁ", "ㄹㅂ", "ㄹㅅ",
        "ㄹㅌ", "ㄹㅍ", "ㄹㅎ", "ㅁ", "ㅂ", "ㅂㅅ", "ㅅ", "ㅆ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ",
        "ㅎ",
    ];
    let mut apart = String::new();
    for letter in text.to_lowercase().chars() {
        match letter {
            '가'..='힣' => {
                let index = letter as usize - 0xac00;
                apart.extend(LEADS.chars().nth(index / 588));
                apart.push_str(VOWELS[index % 588 / 28]);
                apart.push_str(ENDINGS[index % 28]);
            }
            ' ' | '_' | '-' => {}
            _ => apart.push(letter),
        }
    }
    apart
}

fn leads(text: &str) -> String {
    let first = |letter: char| match letter {
        '가'..='힣' => letters(&letter.to_string()).chars().next(),
        ' ' | '_' | '-' => None,
        _ => Some(letter),
    };
    text.chars().filter_map(first).collect()
}

fn holds(name: &str, word: &str) -> bool {
    let one = |word: &str| {
        if word.chars().all(|letter| matches!(letter, 'ㄱ'..='ㅎ')) {
            leads(name).contains(word)
        } else if letters(word).is_empty() {
            name.contains(word)
        } else {
            letters(name).contains(&letters(word))
        }
    };
    let typed = word.chars().filter(char::is_ascii_alphabetic).count();
    let other = keys::other_layout(word).filter(|other| {
        let whole = other
            .chars()
            .filter(|letter| matches!(letter, '가'..='힣'))
            .count();
        let all = other
            .chars()
            .filter(|letter| !letter.is_ascii_digit())
            .count();
        if other.is_ascii() {
            all > 1
        } else {
            typed > 2 && whole > 0 && all - whole < 2
        }
    });
    // A consonant between syllables stands for a syllable, which the simple search cannot do.
    one(word) || other.is_some_and(|other| one(&other))
}

const PIECES: [&str; 24] = [
    "온실",
    "사진",
    "토마토",
    "Report",
    "기록",
    "2026",
    "_",
    " ",
    "-",
    "ab",
    "과",
    "값",
    "X",
    "잎",
    "final",
    ".jpg",
    ".docx",
    ".txt",
    "관찰",
    "의",
    "12",
    "넋",
    "seoul",
    "새",
];

fn name(random: &mut Random) -> String {
    let count = 1 + random.below(5);
    let name: String = (0..count)
        .map(|_| PIECES[random.below(PIECES.len())])
        .collect();
    if name.trim().is_empty() {
        "빈".to_owned()
    } else {
        name
    }
}

fn word(random: &mut Random, list: &[Plain]) -> String {
    let name = &list[random.below(list.len())].name;
    let all: Vec<char> = name
        .chars()
        .filter(|letter| !letter.is_whitespace())
        .collect();
    let begin = random.below(all.len());
    let part: String = all[begin..].iter().take(1 + random.below(5)).collect();
    match random.below(5) {
        0 => {
            let first: String = leads(&part)
                .chars()
                .filter(|c| matches!(c, 'ㄱ'..='ㅎ'))
                .collect();
            if first.is_empty() { part } else { first }
        }
        1 => keys::other_layout(&part)
            .filter(|other| other.is_ascii() || !other.chars().any(|c| matches!(c, 'ㄱ'..='ㅣ')))
            .unwrap_or(part),
        2 => part.to_uppercase(),
        _ => part,
    }
}

fn compare(index: &Index, list: &[Plain], random: &mut Random) {
    let mut expected: Vec<String> = Vec::new();
    for at in (0..list.len()).filter(|&at| exists(list, at)) {
        let path = path(list, at);
        let id = index.find_path(&wide(&path)).expect("a known entry");
        assert_eq!(String::from_utf16_lossy(&index.path(id)), path);
        if list[at].parent.is_some() {
            assert_eq!(index.kind(id) == Kind::Folder, list[at].folder);
            assert_eq!(i64::from(index.time[id as usize]), list[at].time);
            let hit = index.hit(id, 0);
            assert_eq!(hit.size, if list[at].folder { 0 } else { list[at].size });
        }
        expected.push(path);
    }
    let mut paths: Vec<String> = (0..index.len() as u32)
        .filter(|&id| index.exists(id))
        .map(|id| String::from_utf16_lossy(&index.path(id)))
        .collect();
    expected.sort();
    paths.sort();
    assert_eq!(paths, expected);
    assert_eq!(index.count(), expected.len());

    let mut search = Search::default();
    for _ in 0..40 {
        let words: Vec<String> = (0..1 + random.below(3))
            .map(|_| word(random, list))
            .collect();
        let kinds = match random.below(4) {
            0 => Kinds::of(&[Kind::Picture, Kind::Folder]),
            _ => Kinds::default(),
        };
        let time = (random.below(4) == 0).then_some(300..700);
        let mut all: Vec<String> = Vec::new();
        for at in (0..list.len()).filter(|&at| exists(list, at)) {
            let entry = &list[at];
            let folder = entry.folder || entry.parent.is_none();
            let kind = if folder {
                Kind::Folder
            } else {
                Kind::of(entry.name.to_lowercase().as_bytes())
            };
            if !kinds.is_empty() && !kinds.contains(kind)
                || time
                    .as_ref()
                    .is_some_and(|time| !time.contains(&entry.time))
            {
                continue;
            }
            let own = |at: usize, word: &String| {
                let name = &list[at].name;
                holds(name.rsplit('\\').next().unwrap_or(name), word)
            };
            let around = |word: &String| {
                let mut next = Some(at);
                std::iter::from_fn(|| {
                    let at = next?;
                    next = list[at].parent;
                    Some(at)
                })
                .any(|at| own(at, word))
            };
            if words.iter().any(|word| own(at, word)) && words.iter().all(around) {
                all.push(path(list, at));
            }
        }
        let question = Question {
            words,
            kinds,
            time,
            limit: 100_000,
            ..Question::default()
        };
        let found = search
            .run(index, None, &question, 1000, &|| true)
            .unwrap_or_default();
        let mut hits: Vec<String> = found
            .best
            .iter()
            .map(|&(id, _)| String::from_utf16_lossy(&index.path(id)))
            .collect();
        assert_eq!(found.total, hits.len());
        assert!(found.best.is_sorted_by(|a, b| a.1 >= b.1));
        hits.sort();
        all.sort();
        assert_eq!(hits, all, "{question:?}");
        // A short list holds the best of the long one.
        let few = Question {
            limit: 7,
            ..question
        };
        let short = search
            .run(index, None, &few, 1000, &|| true)
            .unwrap_or_default();
        assert_eq!(short.best[..], found.best[..found.best.len().min(7)]);
    }
}

#[test]
fn the_index_agrees_with_a_plain_list_after_many_changes() {
    for seed in 0..12 {
        let mut random = Random::new(seed);
        let mut index = Index::new();
        index.put_root(&["Home"], &wide("C:\\Home"), 0);
        let root = Plain {
            parent: None,
            name: "C:\\Home".to_owned(),
            folder: true,
            size: 0,
            time: 0,
            gone: false,
        };
        let mut list = vec![root];
        for step in 1..=1500 {
            let there: Vec<usize> = (0..list.len()).filter(|&at| exists(&list, at)).collect();
            let at = there[random.below(there.len())];
            let id = index
                .find_path(&wide(&path(&list, at)))
                .expect("a known entry");
            let twin = |list: &[Plain], parent: usize, name: &str| {
                there.iter().copied().find(|&at| {
                    list[at].parent == Some(parent)
                        && list[at].name.to_lowercase() == name.to_lowercase()
                })
            };
            match random.below(20) {
                0 if at > 0 => {
                    index.remove(id);
                    index.sweep();
                    list[at].gone = true;
                }
                1..=3 if at > 0 => {
                    let name = name(&mut random);
                    let parent = list[at].parent.unwrap_or(0);
                    if twin(&list, parent, &name).is_none_or(|twin| twin == at) {
                        index.rename(id, &wide(&name));
                        list[at].name = name;
                    }
                }
                4 if step % 7 == 0 => index = index.compact(),
                _ if list[at].folder => {
                    let (size, time) = (random.below(1 << 27) as u64, random.below(1000) as i64);
                    let folder = random.below(4) == 0;
                    let entry = Plain {
                        parent: Some(at),
                        name: name(&mut random),
                        folder,
                        size,
                        time,
                        gone: false,
                    };
                    let (_, new) = index.put(id, &wide(&entry.name), folder, size, time);
                    index.sweep();
                    match twin(&list, at, &entry.name) {
                        Some(twin) if list[twin].folder == folder => {
                            assert!(!new);
                            list[twin] = entry;
                        }
                        twin => {
                            assert!(new);
                            twin.into_iter().for_each(|twin| list[twin].gone = true);
                            list.push(entry);
                        }
                    }
                }
                _ => {}
            }
            if step % 300 == 0 {
                compare(&index, &list, &mut random);
            }
        }
        let folder = Folder::new("random");
        let file = folder.path().join("index");
        assert!(saved::save(&file, &index.compact(), &[], None).is_ok());
        let loaded = saved::load(&file).index.expect("the saved index");
        compare(&loaded, &list, &mut random);
    }
}

#[test]
fn a_broad_question_over_many_entries_is_complete() {
    let mut index = Index::new();
    let root = index.put_root(&["Home"], &wide("C:\\Home"), 0);
    let mut folder = root;
    for number in 0..70_000u64 {
        if number % 700 == 0 {
            folder = index
                .put(root, &wide(&format!("폴더 {number}")), true, 0, 1)
                .0;
        }
        index.put(
            folder,
            &wide(&format!("사진 {number}.jpg")),
            false,
            number,
            number as i64,
        );
    }
    assert_eq!(index.parent[root as usize], NONE);
    let mut search = Search::default();
    let mut ask = |word: &str, live: bool| {
        let question = Question {
            words: vec![word.to_owned()],
            limit: 5,
            ..Question::default()
        };
        search.run(&index, None, &question, 0, &|| live)
    };
    assert_eq!(ask("ㅅ", true).map(|found| found.total), Some(70_000));
    assert_eq!(ask("폴더", true).map(|found| found.total), Some(100));
    assert!(ask("ㅅ", false).is_none());
}

struct Watched {
    finder: Finder,
    events: Receiver<Event>,
}

impl Watched {
    fn start(file: &Path, root: &Path) -> Watched {
        let folders = Folders::new(vec![Root::new(root, &[], 0)], Rules::default());
        Self::with(file, vec![Box::new(folders)])
    }

    fn with(file: &Path, sources: Vec<Box<dyn Source>>) -> Watched {
        let (sender, events) = channel();
        let report = move |event| {
            let _ = sender.send(event);
        };
        let finder = Finder::start(file, sources, Commands::default(), report);
        Watched {
            finder: finder.expect("threads"),
            events,
        }
    }

    fn answer(&self, text: &str) -> Answer {
        let ask = Ask {
            text: text.to_owned(),
            now: local_now(),
            near: None,
            limit: 50,
        };
        let id = self.finder.ask(ask);
        loop {
            match self.events.recv_timeout(Duration::from_secs(20)) {
                Ok(Event::Answer(answer)) if answer.id == id => return *answer,
                Ok(_) => {}
                Err(error) => panic!("no answer: {error}"),
            }
        }
    }

    /// Asks until the number of answers is right.
    fn expect(&self, text: &str, total: usize) -> Answer {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let answer = self.answer(text);
            if answer.total == total {
                return answer;
            }
            assert!(
                Instant::now() < end,
                "{text}: {} instead of {total}",
                answer.total
            );
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn settled(&self) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.finder.state().reading {
            assert!(Instant::now() < end, "still reading");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn write(path: impl AsRef<Path>) {
    let path = path.as_ref();
    fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
    fs::write(path, "tomato").expect("a file");
}

#[test]
fn replay_forgets_names_in_a_closed_folder_even_without_a_full_walk() {
    use crate::keeper::{Keeper, Shelf};

    let mut index = Index::new();
    let root = index.put_root(&["home"], &wide(r"C:\home"), 0);
    let branch = index.put(root, &wide("closed"), true, 0, 1).0;
    let nested = index.put(branch, &wide("deep"), true, 0, 1).0;
    index.put(nested, &wide("old.txt"), false, 1, 1);
    let kept = index.put(root, &wide("near.txt"), false, 1, 1).0;
    let shelf = Shelf::new(index);
    let mut keeper = Keeper::new(&shelf, Default::default(), 1, saved::Loaded::default());
    keeper.take(0, Delivery::Begin(Vec::new()));
    keeper.take(0, Delivery::Shut(r"C:\home\closed".into()));
    keeper.take(0, Delivery::Scanned);
    shelf.read(|index| {
        assert_eq!(index.count(), 3);
        assert!(index.is_shut(branch) && index.exists(kept));
    });
}

#[test]
fn saving_inside_the_tree_does_not_index_the_save_itself() {
    let dir = Folder::new("own");
    let file = dir.path().join("dbmarker.bin");
    // An unreadable old table is still the keeper's own file.
    write(&file);
    write(dir.path().join("keep").join("dbmarker.bin"));
    for _ in 0..2 {
        let watched = Watched::start(&file, dir.path());
        watched.settled();
        let found = watched.answer("dbmarker");
        assert_eq!(found.total, 1);
        assert!(found.hits[0].path.ends_with(r"keep\dbmarker.bin"));
        watched.finder.save();
        write(dir.path().join("ready.txt"));
        watched.expect("ready.txt", 1);
        assert_eq!(watched.answer("dbmarker").total, 1);
    }
}

#[test]
fn a_folder_search_uses_the_shared_index() {
    struct Shared(Root);
    impl Source for Shared {
        fn serves_folders(&self) -> bool {
            true
        }
        fn run(self: Box<Self>, desk: Desk) {
            desk.signals
                .tables
                .store(true, std::sync::atomic::Ordering::Release);
            desk.deliver(Delivery::Roots(vec![self.0]));
            desk.deliver(Delivery::End);
        }
    }
    let dir = Folder::new("trellis");
    let path = dir.path().join("data");
    let marker = path.join("a").join("온실 day.txt");
    write(&marker);
    write(path.join("b").join("온실 night.txt"));
    let drive = path.ancestors().last().unwrap();
    let ready = Shared(Root::new(drive, &[], 5));
    let source = Folders::new(vec![Root::new(&path, &[], 0)], Rules::default());
    let watched = Watched::with(
        &dir.path().join("index"),
        vec![Box::new(ready), Box::new(source)],
    );
    watched.settled();
    let mut hits = Vec::new();
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        hits.clear();
        match crate::below(
            &path,
            "DAY 온실",
            false,
            || true,
            |paths| hits.extend(paths),
        ) {
            Ok(count) => {
                assert_eq!(count, 3);
                break;
            }
            Err(e) => {
                assert!(Instant::now() < end, "no folder response: {e}");
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
    assert_eq!(hits, [marker]);
}

#[test]
fn content_is_searched_only_for_an_explicit_prefix() {
    let dir = Folder::new("inside");
    let path = dir.path().join("data");
    let marker = path.join("a.txt");
    write(&marker);
    let watched = Watched::start(&dir.path().join("index"), &path);
    watched.settled();
    watched.expect("tomato", 0);
    for query in ["text: Tomato", "내용:tomato"] {
        assert_eq!(watched.expect(query, 1).hits[0].path, marker);
    }
    watched.expect("a.txt", 1);
}

fn hold_directory(path: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

    let held = fs::File::options()
        .read(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
        .unwrap();
    assert!(crate::disk::open_folder(&wide(path.to_str().unwrap()), Default::default()).is_err());
    held
}

#[test]
fn a_busy_branch_does_not_finish_the_first_pass() {
    let folder = Folder::new("busy-branch");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    write(root.join("busy/deep/tomato.txt"));
    write(root.join("free/lettuce.txt"));
    let held = hold_directory(&root.join("busy"));
    let watched = Watched::start(&file, &root);
    watched.expect("lettuce", 1);
    std::thread::sleep(Duration::from_millis(450));
    assert!(watched.finder.state().reading);
    assert!(watched.answer("tomato").building());
    assert!(!file.exists());
    drop(held);
    watched.settled();
    assert_eq!(watched.answer("tomato").total, 1);
}

#[test]
fn a_wider_catch_up_still_owes_the_nested_root() {
    use crate::{folders::Plan, scan::want};
    let outer = wide("C:\\field");
    let inner = wide("C:\\field\\shed\\tools");
    let plan = Plan {
        profiles: None,
        roots: vec![outer.clone(), inner.clone()],
        rules: Rules::default(),
    };
    let mut folders = vec![inner.clone()];
    want(&plan, &mut folders, wide("C:\\field\\shed"));
    want(&plan, &mut folders, outer.clone());
    assert_eq!(folders, [inner.clone(), outer.clone()]);
    let mut folders = vec![outer.clone()];
    want(&plan, &mut folders, inner.clone());
    assert_eq!(folders, [outer, inner]);
}

#[test]
fn closing_during_a_drawing_pause_leaves_the_failed_branch_unfinished() {
    let folder = Folder::new("busy-close");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    write(root.join("busy/deep/tomato.txt"));
    write(root.join("free/lettuce.txt"));
    let held = hold_directory(&root.join("busy"));
    let watched = Watched::start(&file, &root);
    watched.expect("lettuce", 1);
    let drawing = crate::hold_first_build();
    drop(watched);
    drop(drawing);
    drop(held);
    let loaded = saved::load(&file);
    assert!(
        loaded.index.is_none()
            || loaded
                .bookmarks
                .iter()
                .any(|(_, mark)| mark.starts_with(crate::journal::PARTIAL))
    );
    let watched = Watched::start(&file, &root);
    watched.settled();
    assert_eq!(watched.answer("tomato").total, 1);
    assert_eq!(watched.answer("lettuce").total, 1);
}

#[test]
fn a_busy_root_does_not_erase_the_loaded_index() {
    let folder = Folder::new("busy-root");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    write(root.join("deep/tomato.txt"));
    let watched = Watched::start(&file, &root);
    watched.settled();
    drop(watched);
    write(root.join("deep/lettuce.txt"));
    let held = hold_directory(&root);
    let watched = Watched::start(&file, &root);
    assert!(matches!(
        watched.events.recv_timeout(Duration::from_secs(20)),
        Ok(Event::State(state)) if state.entries == 3
    ));
    std::thread::sleep(Duration::from_millis(450));
    assert_eq!(watched.answer("tomato").total, 1);
    assert!(watched.finder.state().reading);
    drop(held);
    watched.settled();
    assert_eq!(watched.answer("lettuce").total, 1);
}

#[test]
fn denied_folders_survive_a_restart_and_return_as_one_batch() {
    use crate::testing::Denied;
    let folder = Folder::new("denied");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    write(root.join("quiet/lettuce.txt"));
    for n in 0..300 {
        write(root.join(format!("closed-{n}/tomato.txt")));
    }
    let denied = Denied::new(&root.join("closed-"), false);
    let watched = Watched::start(&file, &root);
    watched.settled();
    assert_eq!(watched.finder.skipped_folders().0, 300);
    assert_eq!(watched.answer("tomato").total, 0);
    assert!(!watched.answer("lettuce").building());
    assert_eq!(watched.answer("lettuce").total, 1);
    assert_eq!(denied.calls(), 300);
    assert!(file.exists());
    let loaded = saved::load(&file);
    assert_eq!(loaded.index.as_ref().unwrap().count(), 303);
    assert!(
        loaded
            .bookmarks
            .iter()
            .any(|(_, bytes)| bytes.starts_with(b"RetryV1"))
    );
    drop(loaded);
    drop(watched);

    let quiet = Denied::new(&root.join("quiet"), false);
    let watched = Watched::start(&file, &root);
    assert!(
        matches!(watched.events.recv_timeout(Duration::from_secs(20)),
        Ok(Event::State(state)) if state.entries == 303)
    );
    watched.settled();
    let current = crate::journal::drive_of(&wide(root.to_str().unwrap()))
        .and_then(|drive| crate::journal::now(&drive));
    if current.is_some() && crate::journal::is_direct(&wide(root.to_str().unwrap())) {
        assert_eq!(quiet.calls(), 0, "the unrelated branch was read again");
    }
    drop(quiet);
    let end = Instant::now() + Duration::from_secs(20);
    while denied.calls() < 600 {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(20));
    }
    watched.settled();
    assert_eq!(watched.finder.skipped_folders().0, 300);
    std::thread::sleep(Duration::from_millis(450));
    assert_eq!(denied.calls(), 600, "a second quick retry for each denial");
    drop(denied);
    watched.expect("tomato", 300);
    watched.settled();
    assert_eq!(watched.finder.skipped_folders().0, 0);
    drop(watched);
    let loaded = saved::load(&file);
    assert_eq!(loaded.index.unwrap().count(), 603);
    assert!(
        loaded
            .bookmarks
            .iter()
            .all(|(_, bytes)| !bytes.starts_with(b"RetryV1"))
    );
}

#[test]
fn a_denied_root_keeps_its_names_and_catches_up_without_an_event() {
    use crate::testing::Denied;
    let folder = Folder::new("denied-root");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    write(root.join("deep/tomato.txt"));
    let watched = Watched::start(&file, &root);
    watched.settled();
    drop(watched);
    write(root.join("deep/lettuce.txt"));
    let denied = Denied::new(&root, false);
    let watched = Watched::start(&file, &root);
    watched.settled();
    assert_eq!(watched.finder.skipped_folders().0, 1);
    assert_eq!(watched.answer("tomato").total, 1);
    assert_eq!(saved::load(&file).index.unwrap().count(), 3);
    drop(denied);
    watched.expect("lettuce", 1);
    watched.settled();
    assert_eq!(watched.finder.skipped_folders().0, 0);
}

#[test]
fn a_denied_branch_keeps_old_names_while_other_changes_are_saved() {
    let folder = Folder::new("denied-child");
    let root = folder.path().join("root");
    let branch = root.join("closed");
    let file = folder.path().join("index");
    write(branch.join("tomato.txt"));
    let watched = Watched::start(&file, &root);
    watched.settled();
    drop(watched);
    fs::remove_file(branch.join("tomato.txt")).unwrap();
    write(branch.join("lemon.txt"));
    write(root.join("lettuce.txt"));
    let denied = crate::testing::Denied::new(&branch, false);
    let watched = Watched::start(&file, &root);
    watched.settled();
    assert_eq!(watched.answer("tomato").total, 1);
    assert_eq!(watched.answer("lettuce").total, 1);
    assert_eq!(watched.finder.skipped_folders().0, 1);
    drop(watched);
    let loaded = saved::load(&file).index.unwrap();
    assert_eq!(loaded.count(), 4);
    assert!(
        loaded
            .find_path(&wide(branch.join("tomato.txt").to_str().unwrap()))
            .is_some()
    );
    drop(loaded);
    drop(denied);
    let watched = Watched::start(&file, &root);
    watched.expect("lemon", 1);
    watched.settled();
    assert_eq!(watched.answer("tomato").total, 0);
    assert_eq!(watched.answer("lettuce").total, 1);
    assert_eq!(watched.finder.skipped_folders().0, 0);
}

#[test]
fn an_unavailable_watch_has_a_bounded_wait_and_recovers() {
    use crate::testing::Denied;
    let folder = Folder::new("denied-watch");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    write(root.join("deep/tomato.txt"));
    let denied = Denied::new(&root, true);
    let watched = Watched::start(&file, &root);
    watched.settled();
    assert!((1..=6).contains(&denied.calls()));
    assert_eq!(watched.finder.skipped_folders().0, 1);
    assert_eq!(watched.answer("tomato").total, 1);
    write(root.join("deep/lettuce.txt"));
    drop(denied);
    watched.expect("lettuce", 1);
    watched.settled();
    assert_eq!(watched.finder.skipped_folders().0, 0);
    write(root.join("deep/lemon.txt"));
    watched.expect("lemon", 1);
}

#[test]
fn a_move_during_a_failed_listing_still_reads_the_contents() {
    let folder = Folder::new("busy-move");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    let branch = root.join("busy");
    write(branch.join("deep/tomato.txt"));
    write(root.join("free/lettuce.txt"));
    let held = hold_directory(&branch);
    let watched = Watched::start(&file, &root);
    watched.expect("lettuce", 1);
    drop(held);
    fs::rename(&branch, root.join("moved")).unwrap();
    watched.settled();
    let answer = watched.answer("tomato");
    assert_eq!(answer.total, 1);
    assert_eq!(answer.hits[0].path, root.join("moved/deep/tomato.txt"));
}

#[test]
fn a_failed_journal_listing_cannot_advance_the_bookmark() {
    let folder = Folder::new("busy-journal");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    let branch = root.join("busy");
    write(branch.join("tomato.txt"));
    let watched = Watched::start(&file, &root);
    watched.settled();
    drop(watched);
    write(branch.join("lettuce.txt"));
    let held = hold_directory(&branch);
    let watched = Watched::start(&file, &root);
    watched.expect("tomato", 1);
    std::thread::sleep(Duration::from_millis(450));
    assert!(watched.finder.state().reading);
    drop(watched);
    drop(held);
    let watched = Watched::start(&file, &root);
    watched.settled();
    assert_eq!(watched.answer("lettuce").total, 1);
    assert_eq!(watched.answer("tomato").total, 1);
}

#[test]
fn the_finder_follows_a_folder() {
    let folder = Folder::new("follow");
    let root = folder.path().join("root");
    let file = folder.path().join("data").join("index");
    write(root.join("온실").join("여름 사진.jpg"));
    write(root.join("node_modules").join("hidden summer.js"));
    write(root.join(".git").join("hidden config"));
    write(root.join("cache").join("CACHEDIR.TAG"));
    write(root.join("cache").join("hidden object"));
    let watched = Watched::start(&file, &root);
    watched.settled();
    let answer = watched.expect("ㅇㄹㅅㅈ", 1);
    assert_eq!(answer.hits[0].path, root.join("온실").join("여름 사진.jpg"));
    assert_eq!(
        (answer.hits[0].kind, answer.hits[0].size),
        (Kind::Picture, 6)
    );
    watched.expect("hidden", 0);
    watched.expect("오늘 온실 사진", 1);
    watched.expect("cache", 1);

    // New, changed, renamed, moved and removed, one by one and as whole folders.
    write(root.join("새 폴더").join("깊은 곳").join("보고서.docx"));
    watched.expect("보고서", 1);
    fs::write(
        root.join("새 폴더").join("깊은 곳").join("보고서.docx"),
        "longer text",
    )
    .expect("a write");
    let end = Instant::now() + Duration::from_secs(20);
    while watched.answer("보고서").hits[0].size != 11 {
        assert!(Instant::now() < end, "the size stays old");
        std::thread::sleep(Duration::from_millis(50));
    }
    fs::rename(root.join("새 폴더"), root.join("옛 폴더")).expect("a rename");
    watched.expect("새폴더", 0);
    let answer = watched.expect("옛폴더 보고서", 1);
    assert_eq!(
        answer.hits[0].path,
        root.join("옛 폴더").join("깊은 곳").join("보고서.docx")
    );
    fs::rename(
        root.join("옛 폴더").join("깊은 곳"),
        root.join("온실").join("깊은 곳"),
    )
    .expect("a move");
    let answer = watched.expect("온실 보고서", 1);
    assert_eq!(
        answer.hits[0].path,
        root.join("온실").join("깊은 곳").join("보고서.docx")
    );
    fs::remove_dir_all(root.join("온실")).expect("a removal");
    watched.expect("보고서", 0);
    write(root.join("cache").join("hidden again"));
    write(root.join("visible.txt"));
    watched.expect("visible", 1);
    watched.expect("hidden", 0);
}

#[test]
fn changes_while_the_finder_was_closed_are_found() {
    let folder = Folder::new("closed");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    for number in 0..50 {
        write(root.join("그대로").join(format!("stay {number}.txt")));
    }
    write(root.join("bye").join("gone.txt"));
    let watched = Watched::start(&file, &root);
    watched.settled();
    watched.expect("stay", 50);
    watched
        .finder
        .used(&root.join("그대로").join("stay 33.txt"));
    let end = Instant::now() + Duration::from_secs(20);
    while watched.answer("stay").hits[0].name != "stay 33.txt" {
        assert!(Instant::now() < end, "the use has no weight");
    }
    drop(watched);
    assert!(file.exists());

    fs::remove_dir_all(root.join("bye")).expect("a removal");
    write(root.join("hello.txt"));
    let watched = Watched::start(&file, &root);
    // The old index answers at once.
    watched.expect("stay", 50);
    watched.expect("gone", 0);
    watched.expect("hello", 1);
    assert_eq!(watched.answer("stay").hits[0].name, "stay 33.txt");
    drop(watched);

    // A damaged file is made again.
    let mut bytes = fs::read(&file).expect("the index");
    let middle = bytes.len() * 3 / 4;
    bytes[middle] ^= 0xff;
    fs::write(&file, bytes).expect("damage");
    let watched = Watched::start(&file, &root);
    watched.expect("stay", 50);
    watched.settled();
    drop(watched);
    assert!(saved::load(&file).index.is_some());
}

#[test]
fn a_link_in_the_place_of_a_folder_leaves_nothing_of_it() {
    let folder = Folder::new("replaced-by-link");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    let place = root.join("place");
    write(place.join("inner").join("harvest.txt"));
    write(root.join("quiet").join("stays.txt"));
    write(folder.path().join("elsewhere").join("foreign.txt"));
    let watched = Watched::start(&file, &root);
    watched.settled();
    watched.expect("harvest", 1);
    drop(watched);
    fs::remove_dir_all(&place).expect("a removal");
    crate::testing::junction(&place, &folder.path().join("elsewhere"));
    let watched = Watched::start(&file, &root);
    watched.expect("harvest", 0);
    watched.settled();
    watched.expect("place", 1);
    watched.expect("foreign", 0);
    watched.expect("stays", 1);
}

#[test]
fn changes_that_never_stop_are_saved_and_a_crash_among_them_loses_nothing() {
    let folder = Folder::new("endless");
    let root = folder.path().join("root");
    let (file, copy) = (folder.path().join("index"), folder.path().join("copy"));
    for number in 0..200 {
        write(root.join("kept").join(format!("leaf {number}.txt")));
    }
    // Without a journal there is no place to go on from.
    if crate::journal::drive_of(&wide(root.to_str().unwrap()))
        .and_then(|drive| crate::journal::now(&drive))
        .is_none()
    {
        return;
    }
    let watched = Watched::start(&file, &root);
    watched.settled();
    watched.expect("leaf", 200);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let entries = |file: &Path| saved::load(file).index.map_or(0, |index| index.count());
    let first = entries(&file);
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let mut number = 200;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let place = root.join(format!("run {number}"));
                write(place.join("deep").join(format!("leaf {number}.txt")));
                if number % 5 == 0 {
                    fs::remove_dir_all(root.join(format!("run {}", number - 4)))
                        .unwrap_or_default();
                }
                number += 1;
                std::thread::sleep(Duration::from_millis(8));
            }
        });
        let end = Instant::now() + Duration::from_secs(20);
        let mut saves = 0;
        let mut last = first;
        while saves < 3 && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
            let now = entries(&file);
            saves += usize::from(now != last);
            last = now;
        }
        // As a crash would leave it, in the middle of the changes.
        fs::copy(&file, &copy).expect("a copy");
        let _ = fs::copy(crate::ledger::beside(&file), crate::ledger::beside(&copy));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        writer.join().expect("the changes");
        assert_eq!(saves, 3, "nothing was saved while changes went on");
    });
    drop(watched);
    let mut left = 0;
    for run in fs::read_dir(&root).expect("the root").flatten() {
        let deep = run.path().join("deep");
        left += usize::from(deep.exists());
    }
    let watched = Watched::start(&copy, &root);
    watched.settled();
    watched.expect("leaf", 200 + left);
    watched.expect("deep", left);
}

#[test]
fn the_journal_spares_quiet_folders() {
    let folder = Folder::new("spare");
    let root = folder.path().join("root");
    for number in 0..20 {
        write(
            root.join(format!("quiet {number}"))
                .join("deep")
                .join("a.txt"),
        );
    }
    write(root.join("old name").join("inner").join("moved.txt"));
    write(root.join("busy").join("gone.txt"));
    write(root.join("busy").join("grows.txt"));
    // What the source delivers until it is level and its desk closes.
    let run = |bookmark: Option<Vec<u8>>| {
        let (keeper, messages) = sync_channel(10_000);
        let signals = Arc::new(Signals::default());
        let fresh = bookmark.is_none();
        let desk = Desk {
            source: 0,
            signals: signals.clone(),
            keeper,
            fresh,
            bookmark,
        };
        let folders = Folders::new(vec![Root::new(&root, &[], 0)], Rules::default());
        let source = std::thread::spawn(move || Box::new(folders).run(desk));
        let mut all = Vec::new();
        while let Ok(Message::From(_, delivery)) = messages.recv_timeout(Duration::from_secs(20)) {
            if matches!(delivery, Delivery::End) {
                // Another folder may still have to be read as a whole.
                std::thread::sleep(Duration::from_millis(600));
                signals.close();
            }
            all.push(delivery);
        }
        source.join().expect("the source");
        all
    };
    let bookmark = run(None).into_iter().find_map(|delivery| match delivery {
        Delivery::Bookmark(bookmark) => Some(bookmark),
        _ => None,
    });
    // Without a journal on this drive there is nothing to test.
    let Some(bookmark) = bookmark.filter(|bookmark| bookmark.len() > 8) else {
        return;
    };
    fs::remove_file(root.join("busy").join("gone.txt")).expect("a removal");
    fs::write(root.join("busy").join("grows.txt"), "longer than before").expect("a write");
    fs::rename(root.join("old name"), root.join("new name")).expect("a rename");
    let read = |all: &[Delivery], below: &str| {
        all.iter().any(|delivery| {
            matches!(delivery, Delivery::Folder(path, _) | Delivery::Look(path, _) if path.starts_with(root.join(below)))
        })
    };
    let all = run(Some(bookmark));
    assert!(read(&all, "busy") && read(&all, "new name/inner"));
    assert!(
        !(0..20).any(|number| read(&all, &format!("quiet {number}"))),
        "{all:?}"
    );
}

#[test]
fn every_change_while_closed_is_caught_up() {
    let folder = Folder::new("caught");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    for number in 0..30 {
        write(root.join("quiet").join(format!("stay {number}.txt")));
    }
    write(root.join("busy").join("gone.txt"));
    write(root.join("busy").join("deeper").join("gone too.txt"));
    write(root.join("old name").join("inner").join("letter.txt"));
    write(root.join("source").join("moves away.txt"));
    write(
        folder
            .path()
            .join("outside")
            .join("comes in")
            .join("arrival.txt"),
    );
    let watched = Watched::start(&file, &root);
    watched.settled();
    watched.expect("stay", 30);
    write(root.join("while open.txt"));
    watched.expect("while open", 1);
    drop(watched);

    fs::remove_file(root.join("busy").join("gone.txt")).expect("a removal");
    fs::remove_dir_all(root.join("busy").join("deeper")).expect("a removal");
    fs::rename(root.join("old name"), root.join("new name")).expect("a rename");
    fs::rename(
        root.join("source").join("moves away.txt"),
        root.join("quiet").join("moved.txt"),
    )
    .expect("a move");
    fs::rename(
        folder.path().join("outside").join("comes in"),
        root.join("quiet").join("comes in"),
    )
    .expect("a move");
    write(root.join("quiet").join("one").join("two").join("fresh.txt"));
    let watched = Watched::start(&file, &root);
    watched.expect("gone", 0);
    watched.expect("deeper", 0);
    watched.expect("oldname", 0);
    watched.expect("newname letter", 1);
    watched.expect("away", 0);
    watched.expect("moved", 1);
    watched.expect("arrival", 1);
    watched.expect("fresh", 1);
    watched.expect("stay", 30);
    watched.expect("while open", 1);
    drop(watched);
    let loaded = saved::load(&file);
    assert!(loaded.index.is_some_and(|index| index.count() > 30));
}

#[test]
fn too_many_changes_at_once_are_read_again() {
    let folder = Folder::new("many");
    let root = folder.path().join("root");
    write(root.join("first.txt"));
    let watched = Watched::start(&folder.path().join("index"), &root);
    watched.settled();
    // Far more than fits into the buffer of a watch.
    std::thread::scope(|scope| {
        for part in 0..8 {
            let root = &root;
            scope.spawn(move || {
                let long = "long name ".repeat(12);
                let folder = root.join(format!("part {part}"));
                fs::create_dir_all(&folder).expect("a folder");
                for number in 0..400 {
                    fs::write(folder.join(format!("{long}{number}.txt")), "").expect("a file");
                }
            });
        }
    });
    watched.expect("longname", 3200);
    fs::remove_dir_all(root.join("part 3")).expect("a removal");
    watched.expect("longname", 2800);
}

#[test]
fn a_lost_root_comes_back() {
    let folder = Folder::new("lost");
    let root = folder.path().join("root");
    write(root.join("a letter.txt"));
    let watched = Watched::start(&folder.path().join("index"), &root);
    watched.settled();
    watched.expect("letter", 1);
    fs::remove_dir_all(&root).expect("a removal");
    watched.expect("letter", 0);
    write(root.join("a letter.txt"));
    watched.expect("letter", 1);
    // Moving it away tells nothing to a watch on the folder itself.
    fs::rename(&root, folder.path().join("away")).expect("a move");
    watched.expect("letter", 0);
    write(root.join("a poem.txt"));
    watched.expect("poem", 1);
    fs::remove_dir_all(&root).expect("a removal");
    fs::rename(folder.path().join("away"), &root).expect("a move");
    watched.expect("letter", 1);
    watched.expect("poem", 0);
    write(root.join("later").join("a song.txt"));
    watched.expect("song", 1);
}

#[test]
fn a_root_that_returns_while_closed_is_read() {
    let folder = Folder::new("returns");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    let away = folder.path().join("away");
    write(root.join("inner").join("letter.txt"));
    let watched = Watched::start(&file, &root);
    watched.expect("letter", 1);
    watched.settled();
    // Missing at the end of a run.
    fs::rename(&root, &away).expect("a removal");
    watched.expect("letter", 0);
    drop(watched);
    write(root.join("inner").join("letter.txt"));
    let watched = Watched::start(&file, &root);
    watched.expect("letter", 1);
    watched.settled();
    drop(watched);
    // Replaced by another one between two runs.
    fs::remove_dir_all(&root).expect("a removal");
    write(root.join("other").join("deep").join("poem.txt"));
    let watched = Watched::start(&file, &root);
    watched.expect("poem", 1);
    watched.expect("letter", 0);
}

#[test]
fn the_file_can_be_written_at_any_time() {
    let folder = Folder::new("save");
    let root = folder.path().join("root");
    let file = folder.path().join("index");
    write(root.join("first.txt"));
    let watched = Watched::start(&file, &root);
    watched.settled();
    write(root.join("second.txt"));
    watched.expect("second", 1);
    watched.finder.save();
    let end = Instant::now() + Duration::from_secs(20);
    while saved::load(&file)
        .index
        .is_none_or(|index| index.count() < 3)
    {
        assert!(Instant::now() < end, "the file stays old");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn only_the_newest_question_is_answered() {
    let folder = Folder::new("newest");
    let root = folder.path().join("root");
    write(root.join("a.txt"));
    let watched = Watched::start(&folder.path().join("index"), &root);
    watched.settled();
    let ask = |text: String| {
        watched.finder.ask(Ask {
            text,
            now: local_now(),
            near: None,
            limit: 5,
        })
    };
    let last = (0..500).map(|number| ask(format!("a {number}"))).max();
    let mut before = 0;
    loop {
        if let Event::Answer(answer) = watched
            .events
            .recv_timeout(Duration::from_secs(20))
            .expect("an answer")
        {
            assert!(answer.id > before);
            before = answer.id;
            if Some(answer.id) == last {
                break;
            }
        }
    }
    ask("a".to_owned());
    watched.finder.cancel();
    let after = ask("a.txt".to_owned());
    assert_eq!(after, before + 3);
}

#[test]
fn a_closed_first_pass_resumes_only_roots_that_finished() {
    use crate::{
        folders::Plan,
        journal,
        keeper::{Keeper, Shelf},
        scan::Job,
    };
    use std::os::windows::ffi::OsStrExt;

    let folder = Folder::new("first-pass");
    let file = folder.path().join("index");
    let roots: Vec<_> = (0..8)
        .map(|n| {
            let root = folder.path().join(format!("field{n}"));
            write(root.join("tomato.txt"));
            Root::new(root, &[], 0)
        })
        .collect();
    let plan = Plan {
        profiles: None,
        roots: roots
            .iter()
            .map(|root| root.path.as_os_str().encode_wide().collect())
            .collect(),
        rules: Rules::default(),
    };
    let marks: Vec<_> = journal::drive_of(&plan.roots[0])
        .and_then(|drive| journal::now(&drive))
        .into_iter()
        .collect();
    let number = plan.number();
    let usable = !marks.is_empty() && plan.roots.iter().all(|root| journal::is_direct(root));
    let job = Job {
        whole: plan.roots.clone(),
        first: marks,
        ..Job::default()
    };

    // A rendezvous stops each of the readers at its next directory.
    let (keeper, messages) = sync_channel(0);
    let signals = Arc::new(Signals::default());
    let desk = Desk {
        source: 0,
        signals: signals.clone(),
        keeper,
        fresh: true,
        bookmark: None,
    };
    let source = std::thread::spawn(move || job.run(&plan, &desk));
    let mut done = 0u64;
    {
        let shelf = Shelf::new(Index::new());
        let mut keeper = Keeper::new(&shelf, file.clone(), 1, saved::load(&file));
        keeper.take(0, Delivery::Roots(roots.clone()));
        while let Ok(Message::From(_, delivery)) = messages.recv_timeout(Duration::from_secs(20)) {
            if let Delivery::Folder(ref path, _) = delivery {
                signals.close();
                done |= 1 << roots.iter().position(|root| root.path == *path).unwrap();
            }
            assert!(!matches!(delivery, Delivery::End));
            keeper.take(0, delivery);
        }
        source.join().unwrap();
        keeper.save_if_changed();
    }
    assert!((1..8).contains(&done.count_ones()));
    if usable {
        let loaded = saved::load(&file);
        let partial = loaded.bookmarks[0]
            .1
            .strip_prefix(journal::PARTIAL)
            .unwrap();
        let (lost, marks) = journal::read(number, partial);
        assert!(!marks.is_empty());
        assert_eq!(lost, !done);
    } else {
        assert!(!file.exists());
    }

    // One completed root changed between sessions. Both its additions and
    // removals, and all the folders not reached on the first pass, must appear.
    let change = &roots[done.trailing_zeros() as usize].path;
    fs::remove_file(change.join("tomato.txt")).unwrap();
    write(change.join("later").join("cucumber.txt"));
    let (send, events) = channel();
    let source = Folders::new(roots, Rules::default());
    let finder = Finder::start(
        &file,
        vec![Box::new(source)],
        Commands::default(),
        move |event| {
            let _ = send.send(event);
        },
    )
    .unwrap();
    let watched = Watched { finder, events };
    watched.settled();
    let answer = watched.answer("tomato");
    assert!(!answer.building());
    assert_eq!(answer.total, 7);
    assert_eq!(watched.answer("cucumber").total, 1);
}

#[test]
fn an_answer_can_pause_the_first_scan_and_still_be_refreshed() {
    struct Waiting(Receiver<()>);
    impl Source for Waiting {
        fn run(self: Box<Self>, desk: Desk) {
            desk.deliver(Delivery::Roots(Vec::new()));
            desk.deliver(Delivery::Begin(Vec::new()));
            self.0.recv().unwrap();
            if desk.can_scan() {
                desk.deliver(Delivery::End);
            }
        }
    }
    let folder = Folder::new("wait");
    let (send, events) = channel();
    let (resume, wait) = channel();
    let finder = Finder::start(
        &folder.path().join("index"),
        vec![Box::new(Waiting(wait))],
        Commands::default(),
        move |event| {
            let _ = send.send(event);
        },
    )
    .unwrap();
    let watched = Watched { finder, events };
    while !matches!(
        watched
            .events
            .recv_timeout(Duration::from_secs(20))
            .unwrap(),
        Event::State(_)
    ) {}
    let answer = watched.answer("tomato");
    assert!(answer.building());
    answer.interacting();
    resume.send(()).unwrap();
    assert_eq!(watched.answer("tomato").total, 0);
    watched.settled();
    assert!(!answer.building());
}

#[test]
fn nested_screen_draws_pause_the_scan_but_never_the_answer() {
    let folder = Folder::new("draw");
    let root = folder.path().join("root");
    write(root.join("tomato.txt"));
    let outer = crate::hold_first_build();
    let inner = crate::hold_first_build();
    let watched = Watched::start(&folder.path().join("index"), &root);
    let first = watched.answer("tomato");
    assert!(first.building());
    assert_eq!(first.total, 0);
    drop(inner);
    assert_eq!(watched.answer("tomato").total, 0);
    assert_eq!(watched.finder.state().entries, 0);
    drop(outer);
    watched.settled();
    assert!(!first.building());
    assert_eq!(watched.answer("tomato").total, 1);
}

#[test]
fn a_crash_during_the_first_pass_does_not_publish_an_unverified_root() {
    use crate::{
        Details, Listing,
        keeper::{Keeper, Shelf},
    };
    use std::{env, process};

    const CHILD: &str = "TSUTA_INDEX_CRASH_TEST";
    let roots = |base: &Path| ["field", "shed"].map(|name| Root::new(base.join(name), &[], 0));
    if let Some(base) = env::var_os(CHILD) {
        let base = Path::new(&base);
        assert_eq!(base.parent(), Some(crate::testing::ground().as_path()));
        assert!(
            base.file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with("-crash")
        );
        let file = base.join("index");
        let shelf = Shelf::new(Index::new());
        let signals = Signals::default();
        let mut keeper = Keeper::new(&shelf, file.clone(), 1, saved::load(&file));
        keeper.building = Some(&signals);
        let roots = roots(base);
        keeper.take(0, Delivery::Roots(roots.to_vec()));
        keeper.take(
            0,
            Delivery::Begin(roots.iter().map(|r| r.path.clone()).collect()),
        );
        // One large synthetic directory crosses the memory checkpoint. No
        // end, journal or orderly drop before the next save is interrupted.
        let mut listing = Listing::default();
        let details = Details {
            folder: false,
            size: 5,
            modified: 1,
        };
        listing.push(&wide("gone.txt"), details);
        let padding = "x".repeat(190);
        for number in 0..44_000 {
            listing.push(&wide(&format!("ghost-{number}-{padding}.txt")), details);
        }
        keeper.take(0, Delivery::Folder(roots[0].path.clone(), listing));
        assert!(file.exists());
        fs::write(file.with_extension("new"), b"truncated").unwrap();
        process::exit(17);
    }

    let folder = Folder::new("crash");
    let file = folder.path().join("index");
    let roots = roots(folder.path());
    let gone = roots[0].path.join("gone.txt");
    write(&gone);
    write(roots[1].path.join("deep").join("tomato.txt"));
    let status = process::Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::a_crash_during_the_first_pass_does_not_publish_an_unverified_root",
        ])
        .env(CHILD, folder.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(17));
    assert_eq!(
        saved::load(&file).bookmarks,
        [(0, crate::journal::PARTIAL.to_vec())]
    );
    fs::remove_file(gone).unwrap();
    write(roots[0].path.join("new").join("tomato.txt"));
    for restart in 0..2 {
        let hold = crate::hold_first_build();
        let (send, events) = channel();
        let source = Folders::new(roots.to_vec(), Rules::default());
        let finder = Finder::start(
            &file,
            vec![Box::new(source)],
            Commands::default(),
            move |event| {
                let _ = send.send(event);
            },
        )
        .unwrap();
        let watched = Watched { finder, events };
        if restart == 0 {
            while !matches!(
                watched
                    .events
                    .recv_timeout(Duration::from_secs(20))
                    .unwrap(),
                Event::State(_)
            ) {}
            let early = watched.answer("gone");
            assert!(early.building());
            assert_eq!(early.total, 0);
        }
        drop(hold);
        watched.settled();
        assert_eq!(watched.answer("ghost").total, 0);
        assert_eq!(watched.answer("gone").total, 0);
        let answer = watched.answer("tomato");
        assert_eq!(answer.total, 2);
        assert!(!answer.building());
    }
}
