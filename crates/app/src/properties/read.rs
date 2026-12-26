//! The same snapshot supplies the labels, the mixed check marks and the
//! directory records checked again before Windows changes an attribute.
use super::{Details, Reply, Tick};
use crate::{
    engine::{Event, Results},
    goal,
    model::same_path,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use trellis_actions::{api::Attributes, internet_mark};
use trellis_files::{api::Entry, properties as files};
use trellis_words::words;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY};

fn same_type(first: &Entry, entry: &Entry) -> bool {
    let extension = |e: &Entry| Path::new(&e.name).extension().map(|ext| ext.to_ascii_lowercase());
    first.folder == entry.folder && (first.folder || extension(first) == extension(entry))
}

pub(super) fn inspect(paths: &[PathBuf], stop: Arc<AtomicBool>, results: &Results) {
    let cancelled = || stop.load(Ordering::Relaxed);
    let send = |reply| {
        if !cancelled() {
            results.push(Event::Properties(stop.clone(), reply))
        }
    };
    let one = paths.len() == 1;
    if one && paths[0].parent().is_none() {
        let volume = files::volume(&paths[0]);
        send(volume.map_or(Reply::Native, Reply::Drive));
        return;
    }
    let mut details = Details::default();
    let mut folders = Vec::new();
    let first = &paths[0];
    let mut location = first.parent();
    let mut common = true;
    let selected: HashSet<_> = paths.iter().map(PathBuf::as_path).collect();
    for path in paths {
        if cancelled() {
            return;
        }
        let Some((entry, accessed)) = files::record(path).filter(|(e, _)| !e.link) else {
            send(Reply::Native);
            return;
        };
        if location.is_some_and(|parent| !path.parent().is_some_and(|p| same_path(parent, p))) {
            location = None;
        }
        if !path.ancestors().skip(1).any(|p| selected.contains(p)) {
            if !one || !entry.folder {
                details.count.add(&entry);
            }
            if entry.folder {
                if entry.online_only {
                    details.count.partial = true;
                } else {
                    folders.push(path.clone());
                }
            }
        }
        if !entry.folder {
            Tick::include(&mut details.read_only, entry.attributes & FILE_ATTRIBUTE_READONLY.0 != 0);
        }
        Tick::include(&mut details.hidden, entry.attributes & FILE_ATTRIBUTE_HIDDEN.0 != 0);
        details.items.push(Attributes { path: path.clone(), flags: entry.attributes, created: entry.created.0 });
        if let Some(initial) = &details.entry {
            common &= same_type(initial, &entry);
        } else {
            details.accessed = accessed;
            details.entry = Some(entry);
        }
    }
    let entry = details.entry.as_ref().expect("a selection");
    details.location = location.map(Path::to_owned);
    details.kind = if !common {
        words().file_various.to_owned()
    } else if entry.folder {
        words().folder.to_owned()
    } else {
        let name = files::file_type(first, entry.attributes);
        if name.is_empty() {
            first
                .extension()
                .map_or_else(|| words().file.into(), |ext| (words().file_type)(&ext.to_string_lossy().to_uppercase()))
        } else {
            name
        }
    };
    if one && !entry.folder {
        details.disk = files::allocation(first, entry);
        let shortcut = first.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));
        if !entry.online_only && !cancelled() {
            if shortcut {
                details.target = goal::shortcut_target(first);
                if details.target.is_none() {
                    send(Reply::Native);
                    return;
                }
            }
            if !trellis_files::is_wsl(first) {
                details.mark = internet_mark(first);
            }
        }
        if !shortcut && first.extension().is_some() {
            details.program = Some(files::opens_with(first).unwrap_or_else(|| "—".into()));
        }
    }
    details.count.totals.complete = folders.is_empty();
    let count = details.count;
    send(Reply::Items(Box::new(details)));
    if !folders.is_empty() && !cancelled() {
        count.below(folders, cancelled, |n| send(Reply::Count(n)));
    }
}
