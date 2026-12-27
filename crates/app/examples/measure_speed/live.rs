//! The desktop probes use only the generated file name. Never write a list of the user's files.
use super::{memory, ms};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};
use tsuta_index::{Ask, Commands, Event, Finder, Folders};
use windows::{
    Win32::System::{Com::*, Ole::OleInitialize, Search::*},
    core::{HSTRING, w},
};

fn fixture(word: &str) -> Option<PathBuf> {
    let id = word.strip_prefix("TsutaSample")?;
    (id.len() == 12 && id.bytes().all(|c| c.is_ascii_hexdigit())).then(|| PathBuf::from(format!(r"C:\TsutaSpeed-{id}")))
}

// The PowerShell caller has the same gate. Do not make a general-purpose
// command for changing the scope of Windows Search.
pub(super) fn scope(root: &Path, word: &str) -> Value {
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        || std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
        || std::env::var("RUNNER_OS").as_deref() != Ok("Windows")
        || fixture(word).as_deref() != Some(root)
        || !root.join("indexed").is_dir()
        || !root.join("drive").is_dir()
    {
        return json!({"unavailable":"not a disposable hosted fixture"});
    }
    set_scope(root).unwrap_or_else(|e| json!({"unavailable":"Windows Search scope","hresult":e.code().0}))
}

fn set_scope(root: &Path) -> windows::core::Result<Value> {
    let url = |name: &str| HSTRING::from(format!(r"file:///{}\{name}", root.display()));
    let indexed = url(r"indexed\");
    let drive = url(r"drive\");
    unsafe {
        OleInitialize(None)?;
        let manager: ISearchManager = CoCreateInstance(&CSearchManager, None, CLSCTX_ALL)?;
        let catalog = manager.GetCatalog(w!("SystemIndex"))?;
        let scope = catalog.GetCrawlScopeManager()?;
        let add = !scope.IncludedInCrawlScope(&indexed)?.as_bool();
        let exclude = scope.IncludedInCrawlScope(&drive)?.as_bool();
        if add {
            scope.AddUserScopeRule(&indexed, true, false, FF_INDEXCOMPLEXURLS.0 as u32)?;
        }
        if exclude {
            scope.AddUserScopeRule(&url(r"drive\*"), false, false, 0)?;
        }
        if add || exclude {
            scope.SaveAll()?;
        }
        Ok(json!({"added":add, "excluded":exclude,
                  "folderIncluded":scope.IncludedInCrawlScope(&indexed)?.as_bool(),
                  "targetExcluded":!scope.IncludedInCrawlScope(&url(r"drive\items\"))?.as_bool()}))
    }
}

// A separate, initially absent file measures the actual volume build, not the
// shell startup delay. One first query and the warm repetitions have separate rows.
pub(super) fn finder(root: &Path, word: &str, runs: usize) -> Value {
    let Some(place) = fixture(word) else {
        return json!({"unavailable":"invalid marker"});
    };
    let expected = place.join("drive").join("items").join(word);
    let file = root.join("cold-index.bin");
    if file.exists() || !expected.is_file() {
        return json!({"unavailable":"fresh index and marker required"});
    }
    let (tx, rx) = mpsc::channel();
    let start = Instant::now();
    let sources = vec![Box::new(Folders::with_tables()) as Box<dyn tsuta_index::Source>];
    let Ok(finder) = Finder::start(&file, sources, Commands::default(), move |event| {
        let _ = tx.send(event);
    }) else {
        return json!({"unavailable":"could not start Finder"});
    };
    let entries = loop {
        let left = Duration::from_secs(240).saturating_sub(start.elapsed());
        if left.is_zero() {
            return json!({"unavailable":"index build timeout","lowerBoundMs":ms(start)});
        }
        match rx.recv_timeout(left) {
            Ok(Event::State(state)) if !state.reading && state.entries > 0 => break state.entries,
            Ok(_) => (),
            Err(_) => return json!({"unavailable":"index build incomplete","lowerBoundMs":ms(start)}),
        }
    };
    let built = ms(start);
    let ready = memory();
    let now = tsuta_index::local_now();
    let mut queries = Vec::new();
    for _ in 0..=runs {
        let ask = Ask { text: word.to_owned(), now, near: None, limit: 50 };
        let begin = Instant::now();
        let id = finder.ask(ask);
        let sample = loop {
            let left = Duration::from_secs(5).saturating_sub(begin.elapsed());
            match rx.recv_timeout(left) {
                Ok(Event::Answer(a)) if a.id == id => {
                    let elapsed = ms(begin);
                    if a.building() || !a.hits.iter().any(|hit| hit.path == expected) {
                        return json!({"unavailable":"C: marker absent from completed index","entries":entries, "elapsedMs":built});
                    }
                    break json!({"ms":elapsed,"engineMs":a.took.as_secs_f64()*1000.0,"hits":a.total});
                }
                Ok(_) if !left.is_zero() => (),
                _ => break json!({"unavailable":"answer timeout","lowerBoundMs":ms(begin)}),
            }
        };
        queries.push(sample);
    }
    drop(finder);
    json!({"buildMs":built,"entries":entries,"queries":queries,
           "readyBytes":ready.PrivateUsage,"readyResidentBytes":ready.WorkingSetSize,
           "indexFileBytes":file.metadata().ok().map(|m|m.len())})
}

// The pipe refuses incomplete indexes and roots outside the running reader's coverage.
pub(super) fn below(word: &str) -> Value {
    let begin = Instant::now();
    let mut first = None;
    let count = tsuta_index::below(
        Path::new(r"C:\"),
        word,
        true,
        || begin.elapsed() < Duration::from_secs(10),
        |paths| {
            if first.is_none() && paths.iter().any(|p| p.file_name().is_some_and(|f| f == word)) {
                first = Some(ms(begin));
            }
        },
    );
    match (first, count) {
        (Some(first), Ok(folders)) => json!({"ms":first,"completeMs":ms(begin),"folders":folders}),
        _ => json!({"unavailable":"C: index incomplete or marker missing"}),
    }
}
