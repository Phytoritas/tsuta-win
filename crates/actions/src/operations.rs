use crate::{
    api::*,
    archive,
    engine::Job,
    native::*,
    recycle::{self, Task},
    rename, transfer,
    undo::Step,
};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn create(parent: &Path, name: &OsStr) -> Result<(Step, PathBuf)> {
    safe_path(parent)?;
    let base = named(parent, name)?;
    let mut path = base.clone();
    for i in 2.. {
        match fs::create_dir(&path) {
            Ok(()) => return Ok((Step::Empty(path.clone(), Stamp::of(&path)?), path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                path = numbered(&base, true, i)
            }
            Err(e) => return Err(io_error(&path, e)),
        }
    }
    unreachable!()
}

fn change_name(path: &Path, name: &OsStr) -> Result<(Step, PathBuf)> {
    safe_path(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| fail(path, Reason::NameInvalid, 123))?;
    let dest = named(parent, name)?;
    if path == dest {
        return Err(fail(path, Reason::NameTaken, 183));
    }
    let stamp = Stamp::of(path)?;
    rename(path, &dest, false)?;
    Ok((Step::moved(dest.clone(), path.to_owned(), stamp), dest))
}

#[cfg(test)]
thread_local! {
    pub(crate) static BEFORE_DELETE_OPEN: std::cell::Cell<Option<fn(&Path)>> = const {std::cell::Cell::new(None)};
}

fn delete(job: &mut Job, item: &Doomed) -> Result<()> {
    let path = &item.path;
    safe_path(path)?;
    if path.file_name().is_none() || !path.is_absolute() {
        return Err(fail(path, Reason::NameInvalid, 123));
    }
    job.make_way(path);
    job.checkpoint()?;
    // Opening a hard link can refresh its directory record. Compare before the first handle.
    if let Some(shown) = item.shown
        && directory_record(path)? != shown
    {
        return Err(fail(path, Reason::Changed, 1006));
    }
    #[cfg(test)]
    if let Some(hook) = BEFORE_DELETE_OPEN.take() {
        hook(path);
    }
    let original = Stamp::for_delete(path, item.shown)?;
    let meta = required(path)?;
    if folder(&meta) && !link(path, &meta)? {
        // Never follow a reparse point encountered beneath a selected directory.
        retry_lock(|| {
            original.check(path, false)?;
            fs::remove_dir_all(path).map_err(|e| io_error(path, e))
        })?;
    } else {
        remove_verified(path, &original)?;
    }
    Ok(())
}

fn recycle_paths(job: &mut Job, paths: Vec<PathBuf>) {
    job.status.items_total = paths.len() as u64;
    job.status.state = ActionState::Running;
    for chunk in paths.chunks(recycle::CHUNK) {
        let mut tasks = Vec::with_capacity(chunk.len());
        for path in chunk {
            job.status.current = Some(path.clone());
            if job.checkpoint().is_err() {
                return;
            }
            let prepare = || {
                safe_path(path)?;
                if path.file_name().is_none() || !path.is_absolute() {
                    return Err(fail(path, Reason::NameInvalid, 123));
                }
                job.make_way(path);
                Stamp::of(path)
            };
            match prepare() {
                Ok(stamp) => tasks.push(Task::Delete(path.clone(), stamp)),
                Err(e) => {
                    job.error(e);
                    job.status.items_done += 1;
                }
            }
        }
        if job.checkpoint().is_err() {
            return;
        }
        let Some(results) = job.shell_batch(&tasks) else {
            return;
        };
        for (task, result) in tasks.iter().zip(results) {
            match result {
                Ok(recycle::Completed::Recycled(ticket)) => job
                    .steps
                    .push(Step::Restore(task.path().to_owned(), ticket)),
                Ok(recycle::Completed::Restored(_)) => {
                    job.error(fail(task.path(), Reason::Other, 50))
                }
                Err(e) => job.error(e),
            }
            job.status.items_done += 1;
        }
    }
}

pub(crate) fn execute(job: &mut Job, request: Request) {
    match request {
        Request::Copy { sources, into } | Request::Move { sources, into } => {
            transfer::execute(job, sources, into)
        }
        Request::Recycle { paths } => recycle_paths(job, paths),
        Request::Attributes {
            items,
            read_only,
            hidden,
        } => crate::attributes::execute(job, items, read_only, hidden),
        Request::RenameMany { items } => rename::execute(job, items),
        Request::Pack { sources, archive } => archive::pack::execute(job, sources, archive),
        Request::Unpack {
            archive,
            into,
            gather,
        } => archive::unpack::execute(job, archive, into, gather),
        Request::DeleteForever { items } => {
            job.status.items_total = items.len() as u64;
            job.status.state = ActionState::Running;
            for item in items {
                job.status.current = Some(item.path.clone());
                if job.checkpoint().is_err() {
                    break;
                }
                match delete(job, &item) {
                    Ok(()) => job.gone.push(item.path),
                    Err(e) => job.error(e),
                }
                job.status.items_done += 1;
            }
        }
        single => {
            job.status.items_total = 1;
            job.status.state = ActionState::Running;
            if job.checkpoint().is_err() {
                return;
            }
            let result = match single {
                Request::NewFolder { parent, name } => create(&parent, &name),
                Request::Rename { path, name } => {
                    job.make_way(&path);
                    change_name(&path, &name)
                }
                _ => unreachable!(),
            };
            match result {
                Ok((step, result)) => {
                    if let Step::Move { original, .. } = &step {
                        job.arrived(original, &result);
                    }
                    job.steps.push(step);
                    job.status.results.push(result)
                }
                Err(e) => job.error(e),
            }
            job.status.items_done = 1;
        }
    }
}
