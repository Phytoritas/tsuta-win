use crate::{
    api::*,
    copy::Stage,
    engine::Job,
    fresh, line,
    native::*,
    recycle,
    undo::{Step, trash},
};
use std::{
    fs::{self, Metadata},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use trellis_words::words;

/// With a full batch of one-mebibyte files keep the same total buffer space.
pub(crate) const LANES: usize = 16;

struct Node {
    src: PathBuf,
    meta: Metadata,
    is_link: bool,
    // Exclusive end of the contiguous subtree in traversal order.
    end: usize,
}
impl Node {
    fn branch(&self) -> bool {
        folder(&self.meta) && !self.is_link
    }
}

fn plan(job: &mut Job, path: PathBuf, into: &Path) -> Result<Vec<Node>> {
    safe_path(&path)?;
    if path.file_name().is_none() || !path.is_absolute() {
        return Err(fail(&path, Reason::NameInvalid, 123));
    }
    enum Visit {
        Enter(PathBuf, Metadata),
        Leave(usize),
    }
    let root = required(&path)?;
    let mut work = vec![Visit::Enter(path, root)];
    let mut nodes: Vec<Node> = Vec::new();
    while let Some(visit) = work.pop() {
        job.checkpoint()?;
        match visit {
            Visit::Leave(index) => nodes[index].end = nodes.len(),
            Visit::Enter(src, meta) => {
                safe_path(&src)?;
                let is_link = link(&src, &meta)?;
                if folder(&meta) && !is_link {
                    if nodes.is_empty() {
                        let resolved = src.canonicalize().map_err(|e| io_error(&src, e))?;
                        if into.starts_with(&resolved) {
                            return Err(fail(&src, Reason::IntoItself, 87));
                        }
                    }
                    work.push(Visit::Leave(nodes.len()));
                    let entries = fs::read_dir(&src).map_err(|e| io_error(&src, e))?;
                    for item in entries {
                        job.checkpoint()?;
                        let item = item.map_err(|e| io_error(&src, e))?;
                        let metadata = item.metadata().map_err(|e| io_error(&item.path(), e))?;
                        work.push(Visit::Enter(item.path(), metadata));
                    }
                }
                nodes.push(Node {
                    src,
                    meta,
                    is_link,
                    end: nodes.len() + 1,
                });
            }
        }
    }
    Ok(nodes)
}

struct Replacement {
    stamp: Stamp,
    recoverable: bool,
}
struct Destination {
    path: PathBuf,
    report: bool,
    merge: bool,
    replace: Option<Replacement>,
}
fn target(job: &mut Job, node: &Node, parent: &Path, top: bool) -> Result<Option<Destination>> {
    let path = parent.join(node.src.file_name().unwrap());
    let Some(meta) = entry(&path)? else {
        return Ok(Some(Destination {
            path,
            report: top,
            merge: false,
            replace: None,
        }));
    };
    let stamp = Stamp::of(&path)?;
    let same = stamp.same_item(&Stamp::of(&node.src)?);
    let merge = node.branch() && folder(&meta) && !link(&path, &meta)?;
    let recoverable = !same && !folder(&meta) && !folder(&node.meta) && recycle::available(&path);
    let choice = if same {
        if top && job.status.kind == ActionKind::Copy {
            Choice::KeepBoth
        } else {
            return Err(fail(&node.src, Reason::IntoItself, 87));
        }
    } else {
        job.ask(Conflict {
            source: side(&node.src, &node.meta),
            target: side(&path, &meta),
            recoverable,
        })?
    };
    match choice {
        Choice::Skip => Ok(None),
        Choice::KeepBoth => {
            for i in 2.. {
                job.checkpoint()?;
                let name = numbered(&path, folder(&node.meta), i);
                if entry(&name)?.is_none() {
                    return Ok(Some(Destination {
                        path: name,
                        report: true,
                        merge: false,
                        replace: None,
                    }));
                }
            }
            unreachable!()
        }
        Choice::Replace => {
            stamp.check(&path, true)?;
            if !merge && (folder(&meta) || folder(&node.meta)) {
                return Err(fail(&path, Reason::NameTaken, 183));
            }
            Ok(Some(Destination {
                path,
                report: top,
                merge,
                replace: (!merge).then_some(Replacement { stamp, recoverable }),
            }))
        }
    }
}

fn verify_streams(from: &Path, to: &Path) -> Result<()> {
    let source = streams(from)?;
    if !source.is_empty() && source != streams(to)? {
        return Err(fail(to, Reason::Other, 50));
    }
    Ok(())
}

pub(crate) fn cross_back(
    path: &Path,
    original: &Path,
    stamp: Stamp,
    journal: Option<std::sync::Arc<crate::journal::Journal>>,
) -> Result<Stamp> {
    let meta = required(path)?;
    let is_link = link(path, &meta)?;
    if folder(&meta) && !is_link {
        return Err(fail(path, Reason::Other, 17));
    }
    let mut stage = Stage::receive(path, original, &meta, is_link, None, journal)?;
    if !is_link {
        verify_streams(path, &stage.path)?;
        stage.flush(&meta)?
    }
    let source = Deletion::claim(path, &stamp, false)?;
    let copied = stage.publish(original, false)?;
    if let Err(mut e) = source.remove(path) {
        // A disconnect can mean the deletion succeeded but the reply was
        // lost. Roll back only if the original version is still present.
        if stamp.check(path, true).is_err() || remove_verified(original, &copied).is_err() {
            e.message = (words().copy_possible)(&e.message, &original.to_string_lossy());
        }
        return Err(e);
    }
    Ok(copied)
}

// This short commit must run to completion even if cancellation arrives.
// If another writer wins the name, keep the restore ticket for a retry.
fn commit(
    stage: Stage,
    dst: &Path,
    replacement: Option<Replacement>,
    steps: &mut Vec<Step>,
) -> Result<(Stamp, bool)> {
    let mut backup = None;
    let mut overwrite = false;
    if let Some(replace) = replacement {
        replace.stamp.check(dst, true)?;
        if replace.recoverable {
            backup = Some(Step::Restore(dst.to_owned(), trash(dst, &replace.stamp)?))
        } else {
            overwrite = true
        }
    }
    let stamp = match stage.publish(dst, overwrite) {
        Ok(stamp) => stamp,
        Err(e) => {
            if let Some(step) = backup
                && let Err(mut restore_error) = step.apply(None, &mut Default::default())
            {
                steps.push(step);
                restore_error.message =
                    (words().restore_failed)(&e.message, &restore_error.message);
                return Err(restore_error);
            }
            return Err(e);
        }
    };
    if let Some(backup) = backup {
        steps.push(backup)
    }
    Ok((stamp, overwrite))
}

struct Prepared {
    stage: Stage,
    original: Stamp,
}
fn prepare(node: &Node, dst: &Path, job: Option<&mut Job>, durable: bool) -> Result<Prepared> {
    let src = &node.src;
    let original = Stamp::of(src)?;
    if !node.is_link && original.size != size(&node.meta) {
        return Err(fail(src, Reason::InUse, 1006));
    }
    let journal = job.as_deref().and_then(Job::journal);
    let mut stage = Stage::receive(src, dst, &node.meta, node.is_link, job, journal)?;
    if !node.is_link {
        verify_streams(src, &stage.path)?;
        if durable {
            stage.flush(&node.meta)?
        }
    }
    Ok(Prepared { stage, original })
}
fn finish_file(job: &mut Job, node: &Node, dest: Destination, prepared: Prepared) -> Result<()> {
    let moving = job.status.kind == ActionKind::Move;
    let Prepared { stage, original } = prepared;
    let src = &node.src;
    let dst = dest.path;
    job.checkpoint()?;
    let claimed = if moving && dest.replace.is_none() && !node.is_link {
        Some(Deletion::claim(src, &original, false)?)
    } else {
        original.check(src, true)?;
        None
    };
    if dest.replace.is_some() {
        job.make_way(&dst);
        job.checkpoint()?;
    }
    // A replacement may need a synchronous rollback through the shell.
    let _guard = if dest.replace.as_ref().is_some_and(|r| r.recoverable) {
        Some(job.guard_replacement(&dst)?)
    } else {
        None
    };
    let (stamp, overwrite) = commit(stage, &dst, dest.replace, &mut job.steps)?;
    if moving {
        let deleted = match claimed {
            Some(claimed) => claimed.remove(src),
            None => remove_verified(src, &original),
        };
        if let Err(mut e) = deleted {
            e.message = (words().copy_left)(&e.message, &dst.to_string_lossy());
            if original.check(src, true).is_ok() {
                job.steps.push(Step::Copy(dst, stamp));
            }
            return Err(e);
        }
        job.steps.push(Step::Move {
            path: dst,
            original: src.clone(),
            stamp,
            previous: Some(original),
        });
    } else if !overwrite {
        job.steps.push(Step::Copy(dst, stamp));
    } else {
        job.gone.push(dst);
    }
    Ok(())
}

struct Directory {
    index: usize,
    path: PathBuf,
    created: bool,
    complete: bool,
    journal: usize,
}

fn finish_directory(job: &mut Job, node: &Node, dir: &Directory, moving: bool) -> Result<()> {
    let template = if dir.created {
        // The Empty step precedes all of this directory's descendants.
        let Some(Step::Empty(path, stamp)) = job.steps.get_mut(dir.journal - 1) else {
            return Err(fail(&dir.path, Reason::InUse, 1006));
        };
        if *path != dir.path {
            return Err(fail(&dir.path, Reason::InUse, 1006));
        }
        *stamp = stamp.set_folder_meta(path, &node.meta)?;
        Some((path.clone(), *stamp))
    } else {
        None
    };
    if moving && dir.complete {
        if !dir.created && !streams(&node.src)?.is_empty() {
            return Err(fail(&node.src, Reason::InUse, 32));
        }
        if dir.created {
            verify_streams(&node.src, &dir.path)?
        }
        let source = Stamp::of(&node.src)?;
        retry_lock(|| {
            source.check(&node.src, true)?;
            fs::remove_dir(&node.src).map_err(|e| io_error(&node.src, e))
        })?;
        // Undo recreates the source first, then moves children back and
        // restores timestamps only after the final child has arrived.
        let identity = std::sync::Arc::new(std::sync::OnceLock::new());
        job.steps.insert(
            dir.journal,
            Step::DirectoryTimes {
                from: dir.path.clone(),
                path: node.src.clone(),
                meta: node.meta.clone(),
                previous: source,
                identity: identity.clone(),
            },
        );
        job.steps.push(Step::Recreate {
            path: node.src.clone(),
            template,
            identity,
        });
    }
    Ok(())
}

enum Outcome {
    Enter(Directory),
    Done(PathBuf),
    Skip,
}
fn visit(job: &mut Job, node: &Node, parent: &Path, index: usize, moving: bool) -> Result<Outcome> {
    let Some(dest) = target(job, node, parent, index == 0)? else {
        return Ok(Outcome::Skip);
    };
    job.checkpoint()?;
    if moving && index == 0 {
        job.make_way(&node.src);
        job.checkpoint()?;
    }
    if moving && !dest.merge && dest.replace.is_none() {
        let stamp = Stamp::of(&node.src)?;
        match rename(&node.src, &dest.path, false) {
            Ok(()) => {
                job.steps
                    .push(Step::moved(dest.path.clone(), node.src.clone(), stamp));
                if dest.report {
                    job.arrived(&node.src, &dest.path);
                }
                return Ok(Outcome::Done(dest.path));
            }
            Err(e) if e.code == 17 => {}
            Err(e) => return Err(e),
        }
    }
    if node.branch() {
        if !dest.merge {
            create(job, node, &dest.path)?;
        }
        if dest.report {
            job.arrived(&node.src, &dest.path);
        }
        return Ok(Outcome::Enter(Directory {
            index,
            path: dest.path,
            created: !dest.merge,
            complete: true,
            journal: job.steps.len(),
        }));
    }
    let report = dest.report;
    let path = dest.path.clone();
    let prepared = prepare(node, &path, Some(job), moving || dest.replace.is_some())?;
    finish_file(job, node, dest, prepared)?;
    if report {
        job.arrived(&node.src, &path);
    }
    Ok(Outcome::Done(path))
}

fn small(node: &Node) -> bool {
    !folder(&node.meta) && !reparse(&node.meta) && size(&node.meta) <= 256 * 1024
}

fn create(job: &mut Job, node: &Node, path: &Path) -> Result<()> {
    directory(&node.src, path)?;
    job.steps
        .push(Step::Empty(path.to_owned(), Stamp::of(path)?));
    Ok(())
}

fn copy_new(node: &Node, path: PathBuf, new_folder: bool) -> Result<Step> {
    if let Some(stamp) = fresh::copy(&node.src, &path, &node.meta, new_folder) {
        return Ok(Step::Copy(path, stamp));
    }
    let Prepared { stage, original } = prepare(node, &path, None, false)?;
    original.check(&node.src, true)?;
    let stamp = stage.publish(&path, false)?;
    Ok(Step::Copy(path, stamp))
}

// At most one outstanding file per lane. Drain in selection order before a
// question or cancellation so every published name has its undo step.
fn copy_selection(job: &mut Job, nodes: &[Node], parent: &Path) {
    use std::{collections::VecDeque, sync::mpsc};
    const LANES: usize = 6;
    std::thread::scope(|scope| {
        let lanes = (0..LANES)
            .map(|_| {
                let (submit, work) = mpsc::sync_channel::<(&Node, PathBuf)>(1);
                let (reply, results) = mpsc::channel();
                scope.spawn(move || {
                    for (node, dst) in work {
                        let result = std::panic::catch_unwind(|| copy_new(node, dst, false))
                            .unwrap_or_else(|_| Err(fail(&node.src, Reason::Other, 0)));
                        if reply.send(result).is_err() {
                            break;
                        }
                    }
                });
                (submit, results)
            })
            .collect::<Vec<_>>();
        let mut pending = VecDeque::<(usize, String)>::new();
        let record = |job: &mut Job, i: usize| {
            let node = &nodes[i];
            match lanes[i % LANES].1.recv() {
                Ok(Ok(step)) => {
                    job.arrived(&node.src, step.path());
                    job.status.results.push(step.path().to_owned());
                    job.steps.push(step);
                }
                Ok(Err(e)) => job.error(e),
                Err(_) => job.error(fail(&node.src, Reason::Other, 0)),
            }
            job.status.items_done += 1;
            job.status.bytes_done += size(&node.meta);
        };
        for (i, node) in nodes.iter().enumerate() {
            if pending.len() == LANES {
                record(job, pending.pop_front().unwrap().0);
            }
            job.status.current = Some(node.src.clone());
            if job.checkpoint().is_err() {
                break;
            }
            let leaf = node.src.file_name().unwrap();
            let dst = parent.join(leaf);
            let key = leaf.to_string_lossy().to_uppercase();
            let repeated = pending.iter().any(|(_, name)| name == &key);
            if repeated || !matches!(entry(&dst), Ok(None)) {
                for (index, _) in pending.drain(..) {
                    record(job, index);
                }
                run_tree(job, std::slice::from_ref(node), parent);
                if job.cancelled {
                    break;
                }
                continue;
            }
            if lanes[i % LANES].0.send((node, dst)).is_err() {
                job.error(fail(&node.src, Reason::Other, 0));
                break;
            }
            pending.push_back((i, key));
        }
        for (index, _) in pending {
            record(job, index);
        }
    });
}

// Cross-volume moves retire their sources on the job thread in order.
fn move_batch(job: &mut Job, nodes: &[Node], parent: &Path, top: bool) -> bool {
    let mut complete = true;
    const LANES: usize = 4;
    std::thread::scope(|scope| {
        let lanes = (0..LANES)
            .map(|lane| {
                let (tx, rx) = std::sync::mpsc::sync_channel(0);
                scope.spawn(move || {
                    for node in nodes.iter().skip(lane).step_by(LANES) {
                        let dst = parent.join(node.src.file_name().unwrap());
                        if tx.send(prepare(node, &dst, None, true)).is_err() {
                            break;
                        }
                    }
                });
                rx
            })
            .collect::<Vec<_>>();
        for (index, node) in nodes.iter().enumerate() {
            job.status.current = Some(node.src.clone());
            if job.checkpoint().is_err() {
                return false;
            }
            let destination = target(job, node, parent, top);
            if job.cancelled {
                return false;
            }
            let prepared = lanes[index % LANES].recv().expect("move worker");
            let result = destination.and_then(|destination| {
                let Some(dest) = destination else {
                    return Ok(false);
                };
                if top {
                    job.make_way(&node.src);
                }
                let prepared = prepared?;
                let path = dest.report.then(|| dest.path.clone());
                finish_file(job, node, dest, prepared)?;
                if let Some(path) = path {
                    job.arrived(&node.src, &path);
                    if top {
                        job.status.results.push(path);
                    }
                }
                Ok(true)
            });
            if job.cancelled {
                return false;
            }
            if !matches!(result, Ok(true)) {
                complete = false;
                if !top {
                    job.stayed.push(node.src.clone());
                }
                if let Err(e) = result {
                    job.error(e);
                }
            }
            job.status.items_done += 1;
            job.status.bytes_done += size(&node.meta);
        }
        complete
    })
}

/// Files that are copied together at most.
const BATCH: usize = 4096;

/// Small enough to be held in memory while it is copied.
fn light(node: &Node) -> bool {
    !folder(&node.meta) && !reparse(&node.meta) && size(&node.meta) <= 1024 * 1024
}

/// Copies files into new folders, also into several folders at once. Nothing there can ask a question.
/// Returns the first node that is left.
fn copy_batch(job: &mut Job, nodes: &[Node], start: usize, dirs: &mut Vec<Directory>) -> usize {
    let Some(outer) = dirs.iter().find(|dir| dir.created) else {
        return start;
    };
    let end = nodes[outer.index].end;
    let ahead = nodes[start..end]
        .iter()
        .take_while(|node| light(node) || node.branch())
        .filter(|node| light(node));
    if ahead.take(12).count() < 12 {
        return start;
    }
    let mut index = start;
    let mut ended = Vec::new();
    let mut files = Vec::new();
    while index < end && files.len() < BATCH {
        while dirs.last().is_some_and(|dir| nodes[dir.index].end <= index) {
            ended.extend(dirs.pop());
        }
        let node = &nodes[index];
        let (Some(dir), Some(name)) = (dirs.last(), node.src.file_name()) else {
            break;
        };
        let path = dir.path.join(name);
        if light(node) {
            files.push((dir.index, node, path));
            index += 1;
        } else if node.branch() && matches!(entry(&path), Ok(None)) {
            job.status.current = Some(node.src.clone());
            if job.checkpoint().is_err() {
                break;
            }
            index = match create(job, node, &path) {
                Ok(()) => {
                    dirs.push(Directory {
                        index,
                        path,
                        created: true,
                        complete: true,
                        journal: job.steps.len(),
                    });
                    index + 1
                }
                Err(e) => {
                    job.stayed.push(node.src.clone());
                    job.error(e);
                    node.end
                }
            };
        } else {
            break;
        }
    }
    let weigh = |nodes: &[Node]| nodes.iter().map(|n| size(&n.meta)).sum::<u64>();
    let bytes = files.iter().map(|(_, n, _)| size(&n.meta)).sum::<u64>();
    job.status.items_done += (index - start - files.len()) as u64;
    job.status.bytes_done += weigh(&nodes[start..index]) - bytes;
    let order = line::spread(files.iter().map(|(folder, ..)| folder));
    let largest = files
        .iter()
        .map(|(_, n, _)| size(&n.meta))
        .max()
        .unwrap_or(0);
    let threads = line::threads(files.len(), bytes)
        .min(files.len().div_ceil(4))
        .min(LANES * 1024 * 1024 / (largest as usize).max(1));
    let stopped = AtomicBool::new(job.cancelled);
    line::run(
        line::Size {
            count: files.len(),
            threads,
            window: threads * 2,
        },
        || (),
        |_, i, _| {
            let (_, node, path) = &files[order[i]];
            (!stopped.load(Ordering::Relaxed)).then(|| copy_new(node, path.clone(), true))
        },
        |i| Some(Err(fail(&files[order[i]].1.src, Reason::Other, 0))),
        |event| {
            let line::Event::Done(i, outcome) = event else {
                return true;
            };
            let node = files[order[i]].1;
            match outcome {
                Some(Ok(step)) => job.steps.push(step),
                Some(Err(e)) => {
                    job.stayed.push(node.src.clone());
                    job.error(e);
                }
                None => {
                    job.stayed.push(node.src.clone());
                    return true;
                }
            }
            job.status.items_done += 1;
            job.status.bytes_done += size(&node.meta);
            // Files already in work still get their undo step after a cancel, so the rest is read too.
            if !job.cancelled {
                job.status.current = Some(node.src.clone());
                if job.checkpoint().is_err() {
                    stopped.store(true, Ordering::Relaxed);
                }
            }
            true
        },
    );
    for dir in ended {
        if let Err(e) = finish_directory(job, &nodes[dir.index], &dir, false) {
            job.error(e);
        }
    }
    index
}

fn run_tree(job: &mut Job, nodes: &[Node], into: &Path) {
    let moving = job.status.kind == ActionKind::Move;
    let mut dirs: Vec<Directory> = Vec::new();
    let mut index = 0;
    loop {
        while dirs.last().is_some_and(|dir| nodes[dir.index].end <= index) {
            let dir = dirs.pop().unwrap();
            if let Err(e) = finish_directory(job, &nodes[dir.index], &dir, moving) {
                job.error(e);
                for parent in &mut dirs {
                    parent.complete = false
                }
            }
        }
        let Some(node) = nodes.get(index) else { break };
        job.status.current = Some(node.src.clone());
        if job.checkpoint().is_err() {
            break;
        }
        if !moving {
            let next = copy_batch(job, nodes, index, &mut dirs);
            if next > index {
                index = next;
                continue;
            }
        } else if let Some(dir) = dirs.last()
            && dir.created
        {
            let parent = &dir.path;
            let rest = &nodes[index..nodes[dir.index].end];
            let count = rest.iter().take_while(|n| small(n)).count();
            if count >= 12 {
                let before = job.status.items_done;
                if !move_batch(job, &rest[..count], parent, false) {
                    for dir in &mut dirs {
                        dir.complete = false;
                    }
                }
                if job.cancelled {
                    index += (job.status.items_done - before) as usize;
                    break;
                }
                index += count;
                continue;
            }
        }
        let parent = dirs.last().map(|d| d.path.as_path()).unwrap_or(into);
        let bytes = job.status.bytes_done;
        let mut next = node.end;
        match visit(job, node, parent, index, moving) {
            Ok(Outcome::Enter(dir)) => {
                if index == 0 {
                    job.status.results.push(dir.path.clone())
                }
                dirs.push(dir);
                next = index + 1;
            }
            Ok(Outcome::Done(path)) => {
                if index == 0 {
                    job.status.results.push(path)
                }
            }
            outcome => {
                if let Err(e) = outcome {
                    job.error(e)
                }
                if job.cancelled {
                    break;
                }
                if index != 0 {
                    job.stayed.push(node.src.clone());
                }
                for dir in &mut dirs {
                    dir.complete = false
                }
            }
        }
        job.status.items_done += (next - index) as u64;
        job.status.bytes_done = bytes
            + nodes[index..next]
                .iter()
                .map(|n| size(&n.meta))
                .sum::<u64>();
        index = next;
    }
    // Only the first node of each unvisited subtree is an exception.
    if job.cancelled && index != 0 {
        while let Some(node) = nodes.get(index) {
            job.stayed.push(node.src.clone());
            index = node.end;
        }
    }
}

pub(crate) fn execute(job: &mut Job, sources: Vec<PathBuf>, into: PathBuf) {
    if let Err(e) = safe_path(&into) {
        job.error(e);
        return;
    }
    job.status.into = Some(into.clone());
    let resolved = match into.canonicalize() {
        Ok(p) => p,
        Err(e) => {
            job.error(io_error(&into, e));
            return;
        }
    };
    let mut trees = Vec::new();
    for source in sources {
        job.status.current = Some(source.clone());
        match plan(job, source, &resolved) {
            Ok(tree) => {
                job.status.items_total += tree.len() as u64;
                job.status.bytes_total += tree.iter().map(|n| size(&n.meta)).sum::<u64>();
                trees.push(tree)
            }
            Err(e) => job.error(e),
        }
        if job.cancelled {
            return;
        }
    }
    job.status.state = ActionState::Running;
    if trees.len() >= 12
        && trees.iter().all(|tree| {
            tree.len() == 1 && small(&tree[0]) && tree[0].src.parent() == trees[0][0].src.parent()
        })
        && (job.status.kind == ActionKind::Copy
            || matches!((Stamp::of(&trees[0][0].src), Stamp::of(&resolved)), (Ok(from), Ok(dest)) if !from.same_volume(&dest)))
    {
        let files = trees.into_iter().flatten().collect::<Vec<_>>();
        if job.status.kind == ActionKind::Copy {
            copy_selection(job, &files, &into);
        } else {
            move_batch(job, &files, &into, true);
        }
        return;
    }
    for tree in trees {
        run_tree(job, &tree, &into);
        if job.cancelled {
            break;
        }
    }
}

#[test]
fn publish_failure_restores_recycled_original() {
    let root = crate::tests::Temp::new();
    let from = root.0.join("source");
    let to = root.0.join("target");
    fs::write(&from, b"new data").unwrap();
    fs::write(&to, b"old data").unwrap();
    let stage = Stage::receive(&from, &to, &required(&from).unwrap(), false, None, None).unwrap();
    let stage_name = stage.path.clone();
    // Deny rename only after a complete copy has been received.
    use std::os::windows::fs::OpenOptionsExt;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&stage_name)
        .unwrap();
    let prior = Replacement {
        stamp: Stamp::of(&to).unwrap(),
        recoverable: true,
    };
    let mut journal = Vec::new();
    let result = commit(stage, &to, Some(prior), &mut journal);
    assert!(result.is_err());
    drop(lock);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while stage_name.exists() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!stage_name.exists());
    assert_eq!(fs::read(&to).unwrap(), b"old data");
    assert_eq!(fs::read(from).unwrap(), b"new data");
    assert!(journal.is_empty());
}

#[test]
fn staged_moves_stop_at_conflicts_and_keep_partial_undo_in_order() {
    use std::{sync::mpsc, time::Duration};
    let temp = crate::tests::Temp::new();
    let dest = temp.0.join("target");
    fs::create_dir(&dest).unwrap();
    let nodes = (0..18)
        .map(|i| {
            let src = temp.0.join(format!("{i}.dat"));
            fs::write(&src, [i as u8]).unwrap();
            Node {
                meta: required(&src).unwrap(),
                src,
                is_link: false,
                end: i + 1,
            }
        })
        .collect::<Vec<_>>();
    for i in [2, 8] {
        fs::write(dest.join(format!("{i}.dat")), b"old").unwrap();
    }
    let (tx, rx) = mpsc::channel();
    let change = nodes[5].src.clone();
    let actions = crate::Actions::start(
        move |event| {
            if let ActionEvent::Status(status) = event
                && matches!(status.state, ActionState::Asking(_))
            {
                tx.send(status).unwrap()
            }
        },
        move |path| {
            if path == change {
                fs::write(path, b"changed").unwrap();
            }
        },
        None,
    );
    let mut job = actions.move_job();
    job.status.state = ActionState::Running;
    std::thread::scope(|scope| {
        let responder = scope.spawn(move || {
            let skip = rx.recv_timeout(Duration::from_secs(60)).unwrap();
            actions.answer(
                skip.id,
                Answer {
                    choice: Choice::Skip,
                    for_all: false,
                },
            );
            let cancel = rx.recv_timeout(Duration::from_secs(60)).unwrap();
            actions.cancel(cancel.id);
            (skip, cancel)
        });
        assert!(!move_batch(&mut job, &nodes, &dest, true));
        let (skip, cancel) = responder.join().unwrap();
        assert_eq!(skip.items_done, 2);
        assert_eq!(cancel.items_done, 8);
    });
    assert!(job.cancelled);
    assert_eq!(job.status.items_done, 8);
    assert_eq!(job.status.bytes_done, 8);
    assert_eq!(job.status.failures.len(), 1);
    assert_eq!(job.status.failures[0].path, nodes[5].src);
    let moved = [0, 1, 3, 4, 6, 7];
    assert_eq!(
        job.status.results,
        moved.map(|i| dest.join(format!("{i}.dat")))
    );
    assert_eq!(job.steps.len(), moved.len());
    for (i, node) in nodes.iter().enumerate() {
        assert_eq!(node.src.exists(), !moved.contains(&i));
    }
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 8);
    for step in job.steps.iter().rev() {
        step.apply(None, &mut Default::default()).unwrap();
    }
    for (i, node) in nodes.iter().enumerate() {
        let expected = if i == 5 {
            b"changed".to_vec()
        } else {
            vec![i as u8]
        };
        assert_eq!(fs::read(&node.src).unwrap(), expected);
    }
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
    for i in [2, 8] {
        assert_eq!(fs::read(dest.join(format!("{i}.dat"))).unwrap(), b"old");
    }
}
