//! Recycle and restore by absolute shell ID. A display name is not a unique key.
mod background;
use crate::{
    api::{Failure, Reason},
    engine::lock,
    native::{self, Stamp},
    shell::{Apartment, Pidl, wide},
};
use background::Signal;
#[cfg(test)]
pub(crate) use background::wait_on_failure;
pub(crate) use background::{External, Shell, Shutdown, Worker, wait_for_shell};
use std::{
    collections::HashMap,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, Mutex},
};
use trellis_words::words;
use windows::{
    Win32::{Foundation::*, Storage::FileSystem::GetDriveTypeW, System::Com::*, UI::Shell::*},
    core::*,
};

#[derive(Clone, Debug)]
pub(crate) struct Ticket {
    id: Vec<u8>,
    original: PathBuf,
    expected: Stamp,
    recycled: Option<Stamp>,
}

fn physical(path: &Path) -> Result<PathBuf> {
    // Resolve only the parent. Canonicalizing the leaf could delete a link's target.
    let parent = path.parent().ok_or(E_INVALIDARG)?.canonicalize()?;
    let real = parent.join(path.file_name().ok_or(E_INVALIDARG)?);
    let Some(Component::Prefix(prefix)) = real.components().next() else {
        return Err(E_INVALIDARG.into());
    };
    let drive = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        Prefix::VerbatimUNC(..) | Prefix::UNC(..) => {
            return Err(COPYENGINE_E_RECYCLE_BIN_NOT_FOUND.into());
        }
        _ => return Err(E_INVALIDARG.into()),
    };
    let root = [drive as u16, 58, 92, 0];
    match unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } {
        3 => {}
        2 | 4 => return Err(COPYENGINE_E_RECYCLE_BIN_NOT_FOUND.into()), // Removable or remote.
        0 | 1 => return Err(COPYENGINE_E_PATH_NOT_FOUND_SRC.into()),
        _ => return Err(E_ACCESSDENIED.into()),
    }
    let units = real.as_os_str().encode_wide().collect::<Vec<_>>();
    let body = units.strip_prefix(&[92, 92, 63, 92]).unwrap_or(&units);
    if body.len() >= 260 {
        return Ok(real);
    }
    Ok(PathBuf::from(OsString::from_wide(body)))
}

pub(crate) fn available(path: &Path) -> bool {
    let Ok(dest) = physical(path) else {
        return false;
    };
    query_bin(&dest).is_ok()
}

fn query_bin(dest: &Path) -> Result<()> {
    let root = dest.ancestors().last().ok_or(E_INVALIDARG)?;
    let root = wide(root);
    let root = root.strip_prefix(&[92, 92, 63, 92]).unwrap_or(&root);
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    unsafe { SHQueryRecycleBinW(PCWSTR(root.as_ptr()), &mut info) }.map_err(|e| {
        if e.code() == ERROR_NOT_SUPPORTED.to_hresult() {
            COPYENGINE_E_RECYCLE_BIN_NOT_FOUND.into()
        } else {
            e
        }
    })
}

fn item(path: &Path) -> Result<IShellItem> {
    let id = Pidl::parse(path)?;
    unsafe { SHCreateItemFromIDList(id.0) }
}

fn operation() -> Result<IFileOperation> {
    let op: IFileOperation =
        unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)? };
    unsafe {
        op.SetOperationFlags(
            FOF_NO_UI
                | FOF_NO_CONNECTED_ELEMENTS
                | FOFX_RECYCLEONDELETE
                | FOF_RENAMEONCOLLISION
                | FOF_NORECURSEREPARSE,
        )?
    }
    Ok(op)
}

pub(crate) const CHUNK: usize = 128;
#[cfg(test)]
pub(crate) static ORPHANS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[derive(Clone)]
pub(crate) enum Task {
    Delete(PathBuf, Stamp),
    UndoCopy(PathBuf, Stamp),
    Restore(PathBuf, Ticket),
}
impl Task {
    pub fn path(&self) -> &Path {
        match self {
            Self::Delete(p, _) | Self::UndoCopy(p, _) | Self::Restore(p, _) => p,
        }
    }
    fn error(&self, hr: HRESULT) -> Failure {
        shell_error(self.path(), hr, !matches!(self, Self::Restore(..)))
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Completed {
    Recycled(Ticket),
    Restored(Option<(Stamp, Stamp)>),
}
use Completed::{Recycled, Restored};
pub(crate) type Outcome = native::Result<Completed>;

fn shell_error(path: &Path, hr: HRESULT, deleting: bool) -> Failure {
    let reason = match hr {
        COPYENGINE_E_RECYCLE_BIN_NOT_FOUND
        | COPYENGINE_E_RECYCLE_FORCE_NUKE
        | COPYENGINE_E_RECYCLE_PATH_TOO_LONG
        | COPYENGINE_E_RECYCLE_SIZE_TOO_BIG
            if deleting =>
        {
            Reason::RecycleUnavailable
        }
        COPYENGINE_E_SHARING_VIOLATION_SRC
        | COPYENGINE_E_SHARING_VIOLATION_DEST
        | COPYENGINE_E_DIR_NOT_EMPTY => Reason::InUse,
        COPYENGINE_E_ACCESS_DENIED_SRC
        | COPYENGINE_E_ACCESS_DENIED_DEST
        | COPYENGINE_E_ACCESSDENIED_READONLY
        | COPYENGINE_E_REQUIRES_ELEVATION
        | COPYENGINE_E_BLOCKED_BY_DLP_POLICY
        | COPYENGINE_E_BLOCKED_BY_EDP_POLICY => Reason::AccessDenied,
        // 0x80270035 also means RECYCLE_UNKNOWN_ERROR on deletion.
        COPYENGINE_E_CANT_REACH_SOURCE if !deleting => Reason::NotFound,
        COPYENGINE_E_PATH_NOT_FOUND_SRC
        | COPYENGINE_E_PATH_NOT_FOUND_DEST
        | COPYENGINE_E_NET_DISCONNECT_SRC
        | COPYENGINE_E_NET_DISCONNECT_DEST => Reason::NotFound,
        COPYENGINE_E_DISK_FULL | COPYENGINE_E_DISK_FULL_CLEAN | COPYENGINE_E_REMOVABLE_FULL => {
            Reason::DiskFull
        }
        COPYENGINE_E_ALREADY_EXISTS_NORMAL
        | COPYENGINE_E_ALREADY_EXISTS_SYSTEM
        | COPYENGINE_E_ALREADY_EXISTS_FOLDER
        | COPYENGINE_E_ALREADY_EXISTS_READONLY => Reason::NameTaken,
        COPYENGINE_E_PATH_TOO_DEEP_SRC
        | COPYENGINE_E_PATH_TOO_DEEP_DEST
        | COPYENGINE_E_NEWFILE_NAME_TOO_LONG
        | COPYENGINE_E_NEWFOLDER_NAME_TOO_LONG => Reason::NameInvalid,
        _ if hr.is_err() => return native::win_error(path, hr.into()),
        _ => Reason::Other,
    };
    native::fail(path, reason, hr.0 as u32)
}

fn missing_ticket(path: &Path, hr: HRESULT) -> Failure {
    let mut error = native::fail(path, Reason::Other, hr.0 as u32);
    error.message = words().recycle_unknown.into();
    error
}

#[derive(Default, Clone)]
enum State {
    #[default]
    Waiting,
    Started,
    Vetoed(Failure),
    Finished(Outcome),
}

type Slot = Arc<Mutex<State>>;

fn content_path(item: &IShellItem) -> Result<PathBuf> {
    let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH)? };
    let path = OsString::from_wide(unsafe { name.as_wide() });
    unsafe { CoTaskMemFree(Some(name.0.cast())) };
    Ok(path.into())
}

fn information_path(content: &Path) -> Option<PathBuf> {
    let folder = content.parent()?;
    if !folder.file_name()?.to_str()?.starts_with("S-1-")
        || !folder
            .parent()?
            .file_name()?
            .eq_ignore_ascii_case("$Recycle.Bin")
    {
        return None;
    }
    let mut leaf: Vec<_> = content.file_name()?.encode_wide().collect();
    if !leaf.starts_with(&[36, 82]) || leaf.len() < 3 {
        return None;
    }
    leaf[1] = 73;
    Some(content.with_file_name(OsString::from_wide(&leaf)))
}

fn matches_original(raw: &[u8], original: &Path) -> bool {
    if raw.len() < 28 || !raw.len().is_multiple_of(2) {
        return false;
    }
    let path = match u64::from_le_bytes(raw[..8].try_into().unwrap()) {
        2 if u32::from_le_bytes(raw[24..28].try_into().unwrap()) as usize
            == (raw.len() - 28) / 2 =>
        {
            &raw[28..]
        }
        1 if raw.len() == 544 => &raw[24..],
        _ => return false,
    };
    let units = path
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect::<Vec<_>>();
    let Some(end) = units.iter().position(|u| *u == 0) else {
        return false;
    };
    let expected = original.as_os_str().encode_wide().collect::<Vec<_>>();
    fn ordinary(path: &[u16]) -> &[u16] {
        path.strip_prefix(&[92, 92, 63, 92]).unwrap_or(path)
    }
    units[end..].iter().all(|u| *u == 0) && ordinary(&expected) == ordinary(&units[..end])
}

struct Receipt {
    content: PathBuf,
    stamp: Stamp,
    info: Option<(PathBuf, Stamp)>,
}
impl Receipt {
    fn capture(item: &IShellItem, path: &Path) -> native::Result<Self> {
        let content = content_path(item).map_err(|e| shell_error(path, e.code(), false))?;
        let stamp = Stamp::of(&content).map_err(|mut e| {
            e.path = path.to_owned();
            e
        })?;
        let info = information_path(&content).and_then(|p| Stamp::of(&p).ok().map(|s| (p, s)));
        Ok(Self {
            content,
            stamp,
            info,
        })
    }
    fn finish(&self, path: &Path, ticket: &Ticket) -> Outcome {
        let arrived = native::retry_lock(|| Stamp::shell_destination(path, &self.stamp))?;
        if !self.stamp.same_id(&arrived) || native::entry(&self.content)?.is_some() {
            return Err(native::fail(path, Reason::InUse, 1006));
        }
        let original = &ticket.original;
        let expected = ticket.expected;
        let version = if expected.same_data(&arrived)
            && ticket
                .recycled
                .is_some_and(|bin| bin.same_version(path, &self.stamp))
        {
            arrived
                .after_restore(path, &expected)
                .ok()
                .filter(|now| now.same_data(&expected))
                .map(|now| (expected, now))
        } else {
            None
        };
        // Moving $R out through IFileOperation can leave its matching $I.
        if let Some((info, stamp)) = &self.info
            && stamp.size <= 131072
            && stamp.check(info, true).is_ok()
            && let Ok(meta) = std::fs::symlink_metadata(info)
            && meta.is_file()
            && !native::reparse(&meta)
            && let Ok(raw) =
                native::retry_lock(|| std::fs::read(info).map_err(|e| native::io_error(info, e)))
            && matches_original(&raw, original)
        {
            let _ = native::remove_regular(info, stamp);
        }
        #[cfg(test)]
        if self.info.as_ref().is_some_and(|(path, _)| path.exists()) {
            ORPHANS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(Restored(version))
    }
}

fn vacant(path: &Path) -> native::Result<()> {
    if native::entry(path)?.is_some() {
        return Err(native::fail(path, Reason::NameTaken, 183));
    }
    Ok(())
}

struct Parent {
    id: Pidl,
    folder: IShellFolder,
}

impl Parent {
    fn open(path: &Path) -> Result<Self> {
        let id = Pidl::parse(path)?;
        let folder = unsafe { SHBindToObject(None, id.0, None)? };
        Ok(Self { id, folder })
    }
    fn child(&self, leaf: &Path) -> Result<Pidl> {
        let name = wide(leaf);
        let mut child = Pidl(std::ptr::null_mut());
        let mut flags = 0;
        unsafe {
            self.folder.ParseDisplayName(
                HWND::default(),
                None,
                PCWSTR(name.as_ptr()),
                None,
                &mut child.0,
                &mut flags,
            )?;
            if child.0.is_null() {
                return Err(E_FAIL.into());
            }
            let full = ILCombine(Some(self.id.0), Some(child.0));
            if full.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            Ok(Pidl(full))
        }
    }
}

struct Batch {
    signal: Option<Arc<Signal>>,
    op: IFileOperation,
    bins: HashMap<PathBuf, std::result::Result<(), HRESULT>>,
    folders: HashMap<PathBuf, IShellItem>,
    deletes: Vec<Pidl>,
    parents: HashMap<PathBuf, Parent>,
    guards: HashMap<PathBuf, Watch>,
}

impl Batch {
    fn run(&mut self) -> Result<()> {
        if self.deletes.is_empty() {
            return unsafe { self.op.PerformOperations() };
        }
        let ids = self
            .deletes
            .iter()
            .map(|p| p.0.cast_const())
            .collect::<Vec<_>>();
        let items = unsafe { SHCreateShellItemArrayFromIDLists(&ids)? };
        let guard: IFileOperationProgressSink = Guard {
            single: None,
            group: std::mem::take(&mut self.guards),
        }
        .into();
        unsafe {
            let cookie = self.op.Advise(&guard)?;
            let result = self
                .op
                .DeleteItems(&items)
                .and_then(|_| self.op.PerformOperations());
            let _ = self.op.Unadvise(cookie);
            result
        }
    }
    fn queue(&mut self, task: &Task, output: Slot) -> native::Result<Option<Receipt>> {
        let path = task.path();
        let convert = |e: Error| task.error(e.code());
        let dest = physical(path).map_err(convert)?;
        let parent = dest.parent().ok_or_else(|| task.error(E_INVALIDARG))?;
        match task {
            Task::Delete(_, stamp) | Task::UndoCopy(_, stamp) => {
                let root = dest.ancestors().last().unwrap().to_owned();
                (*self
                    .bins
                    .entry(root)
                    .or_insert_with(|| query_bin(&dest).map_err(|e| e.code())))
                .map_err(|hr| task.error(hr))?;
                native::check_deletable(path)?;
                let checked = if matches!(task, Task::UndoCopy(..)) {
                    stamp.for_copy_undo(&dest)?
                } else {
                    stamp.check(&dest, true)?;
                    *stamp
                };
                if self.guards.contains_key(&dest) {
                    return Err(task.error(E_INVALIDARG));
                }
                // Bind once per folder. Parsing every path from the desktop is expensive.
                if !self.parents.contains_key(parent)
                    && let Ok(folder) = Parent::open(parent)
                {
                    self.parents.insert(parent.to_owned(), folder);
                }
                let leaf = Path::new(dest.file_name().unwrap());
                let id = self
                    .parents
                    .get(parent)
                    .and_then(|folder| folder.child(leaf).ok());
                self.deletes.push(match id {
                    Some(id) => id,
                    None => Pidl::parse(&dest).map_err(convert)?,
                });
                self.guards.insert(
                    dest.clone(),
                    Watch {
                        signal: self.signal.clone(),
                        path: dest,
                        stamp: Some(checked),
                        output,
                    },
                );
                Ok(None)
            }
            Task::Restore(_, ticket) => {
                vacant(&dest)?;
                if !self.folders.contains_key(parent) {
                    self.folders
                        .insert(parent.to_owned(), item(parent).map_err(convert)?);
                }
                let folder = &self.folders[parent];
                let name = wide(Path::new(dest.file_name().unwrap()));
                let recycled: IShellItem =
                    unsafe { SHCreateItemFromIDList(ticket.id.as_ptr().cast()) }
                        .map_err(convert)?;
                let receipt = Receipt::capture(&recycled, path)?;
                if !receipt.stamp.same_id(&ticket.expected) {
                    return Err(native::fail(path, Reason::InUse, 1006));
                }
                let sink: IFileOperationProgressSink = Guard {
                    single: Some(Watch {
                        signal: self.signal.clone(),
                        path: dest.clone(),
                        stamp: None,
                        output,
                    }),
                    group: HashMap::new(),
                }
                .into();
                unsafe {
                    self.op
                        .MoveItem(&recycled, folder, PCWSTR(name.as_ptr()), &sink)
                }
                .map_err(convert)?;
                Ok(Some(receipt))
            }
        }
    }
}

fn reconcile(task: &Task, state: State, receipt: Option<Receipt>, hr: HRESULT) -> Option<Outcome> {
    let result = match state {
        State::Vetoed(failure) if failure.reason != Reason::RecycleUnavailable => {
            return Some(Err(failure));
        }
        State::Vetoed(failure) => Some(Err(failure)),
        State::Finished(done) => Some(done),
        State::Waiting | State::Started => None,
    };
    let path = task.path();
    match task {
        Task::Delete(_, expected) | Task::UndoCopy(_, expected) => {
            if matches!(result, Some(Ok(Recycled(_)))) {
                return result;
            }
            match Stamp::of(path) {
                Ok(now) if !now.same_item(expected) => return Some(Err(missing_ticket(path, hr))),
                Ok(_) if expected.check_in_shell(path).is_err() => {
                    return Some(Err(native::fail(path, Reason::InUse, 1006)));
                }
                Err(e) if e.reason == Reason::NotFound => {
                    return Some(Err(missing_ticket(path, hr)));
                }
                Err(e) => return Some(Err(e)),
                _ => {}
            }
        }
        Task::Restore(_, ticket) => {
            let receipt = receipt.expect("restore queued without a receipt");
            if matches!(result, Some(Ok(_))) {
                return Some(receipt.finish(path, ticket));
            }
            match Stamp::of(&receipt.content) {
                Err(e) if e.reason == Reason::NotFound => {
                    return Some(receipt.finish(path, ticket));
                }
                Err(e) => return Some(Err(e)),
                Ok(now) if now != receipt.stamp => {
                    return Some(Err(native::fail(path, Reason::InUse, 1006)));
                }
                _ => {}
            }
            if let Err(e) = vacant(path) {
                return Some(Err(e));
            }
        }
    }
    result
}

pub(crate) fn perform(tasks: &[Task]) -> Vec<Outcome> {
    let Some(_permit) = background::Permit::acquire(|| true) else {
        return tasks.iter().map(|t| Err(t.error(E_ABORT))).collect();
    };
    process(tasks, None, |batch, _| batch.run())
}

#[cfg(test)]
fn perform_with(
    tasks: &[Task],
    run: impl FnMut(&mut Batch, &[usize]) -> Result<()>,
) -> Vec<Outcome> {
    let Some(_permit) = background::Permit::acquire(|| true) else {
        return tasks.iter().map(|t| Err(t.error(E_ABORT))).collect();
    };
    process(tasks, None, run)
}

fn process(
    tasks: &[Task],
    mut signal: Option<Arc<Signal>>,
    mut run: impl FnMut(&mut Batch, &[usize]) -> Result<()>,
) -> Vec<Outcome> {
    if tasks.is_empty() {
        return Vec::new();
    }
    let _apt = match Apartment::enter() {
        Ok(apt) => apt,
        Err(e) => {
            return tasks
                .iter()
                .map(|t| Err(shell_error(t.path(), e.code(), false)))
                .collect();
        }
    };
    let mut results = vec![None; tasks.len()];
    let mut remaining = (0..tasks.len()).collect::<Vec<_>>();
    let mut error = E_ABORT;
    while !remaining.is_empty() {
        let op = match operation() {
            Ok(op) => op,
            Err(e) => {
                error = e.code();
                break;
            }
        };
        let mut batch = Batch {
            signal: signal.take(),
            op,
            bins: HashMap::new(),
            folders: HashMap::new(),
            deletes: Vec::new(),
            parents: HashMap::new(),
            guards: HashMap::new(),
        };
        let mut queued = Vec::with_capacity(remaining.len());
        for &index in &remaining {
            let slot = Slot::default();
            match batch.queue(&tasks[index], slot.clone()) {
                Ok(receipt) => queued.push((index, slot, receipt)),
                Err(e) => results[index] = Some(Err(e)),
            }
        }
        if queued.is_empty() {
            break;
        }
        if let Some(signal) = &batch.signal {
            signal.arm(&mut queued);
        }
        error = run(&mut batch, &remaining)
            .err()
            .map(|e| e.code())
            .unwrap_or(E_ABORT);
        if let Some(signal) = &batch.signal
            && !signal.reclaim(&mut queued)
        {
            return Vec::new();
        }
        drop(batch);
        let prior = remaining.len();
        remaining.clear();
        for (index, slot, receipt) in queued {
            let state = std::mem::take(&mut *lock(&slot));
            results[index] = reconcile(&tasks[index], state, receipt, error).map(|outcome| {
                outcome.map_err(|mut e| {
                    e.path = tasks[index].path().to_owned();
                    e
                })
            });
            if results[index].is_none() {
                remaining.push(index);
            }
        }
        // Unvisited requests are safe to retry only while the batch shrinks.
        if remaining.len() == prior {
            break;
        }
    }
    results
        .into_iter()
        .zip(tasks)
        .map(|(result, task)| result.unwrap_or_else(|| Err(shell_error(task.path(), error, false))))
        .collect()
}
pub(crate) fn trash(path: &Path, expected: &Stamp) -> native::Result<Ticket> {
    match perform(&[Task::Delete(path.to_owned(), *expected)])
        .pop()
        .unwrap()?
    {
        Recycled(ticket) => Ok(ticket),
        Restored(_) => Err(missing_ticket(path, E_FAIL)),
    }
}
#[cfg(test)]
pub(crate) fn recycle(path: &Path) -> native::Result<Ticket> {
    trash(path, &Stamp::of(path)?)
}
pub(crate) fn restore(path: &Path, ticket: &Ticket) -> native::Result<()> {
    perform(&[Task::Restore(path.to_owned(), ticket.clone())])
        .pop()
        .unwrap()
        .map(drop)
}

#[implement(IFileOperationProgressSink)]
struct Guard {
    single: Option<Watch>,
    group: HashMap<PathBuf, Watch>,
}

struct Watch {
    signal: Option<Arc<Signal>>,
    path: PathBuf,
    stamp: Option<Stamp>,
    output: Slot,
}
impl Guard_Impl {
    fn watch(&self, path: &Path) -> Result<&Watch> {
        if let Some(single) = &self.single {
            return Ok(single);
        }
        if let Some(watch) = self.group.get(path) {
            return Ok(watch);
        }
        let mut choices = self.group.values().filter(|watch| {
            watch
                .path
                .as_os_str()
                .eq_ignore_ascii_case(path.as_os_str())
        });
        let found = choices.next().ok_or(E_ABORT)?;
        if choices.next().is_some() {
            return Err(E_ABORT.into());
        }
        Ok(found)
    }
}
impl Watch {
    fn check(&self, result: native::Result<()>) -> Result<()> {
        let mut state = lock(&self.output);
        if matches!(*state, State::Finished(_)) {
            return Err(E_ABORT.into());
        }
        match result {
            Ok(()) => {
                *state = State::Started;
                Ok(())
            }
            Err(e) => {
                *state = State::Vetoed(e);
                Err(E_ABORT.into())
            }
        }
    }
    fn finish(&self, hr: HRESULT, done: Outcome) {
        let mut state = lock(&self.output);
        if matches!(*state, State::Vetoed(_) | State::Finished(_)) {
            return;
        }
        if matches!(*state, State::Waiting)
            && (matches!(
                hr,
                E_ABORT
                    | COPYENGINE_E_CANCELLED
                    | COPYENGINE_E_USER_CANCELLED
                    | COPYENGINE_S_USER_IGNORED
            ) || hr == ERROR_CANCELLED.to_hresult())
        {
            return;
        }
        let confirmed = match &done {
            Ok(Recycled(ticket)) => ticket
                .recycled
                .is_some_and(|stamp| stamp.same_id(&ticket.expected)),
            Ok(Restored(_)) => true,
            Err(_) => true,
        };
        *state = State::Finished(done);
        drop(state);
        if confirmed && let Some(signal) = &self.signal {
            signal.answered();
        }
    }
}
impl IFileOperationProgressSink_Impl for Guard_Impl {
    fn PreDeleteItem(&self, flags: u32, source: Ref<IShellItem>) -> Result<()> {
        let path = content_path(source.as_ref().ok_or(E_ABORT)?)?;
        let watch = self.watch(&path)?;
        let expected = watch.stamp.ok_or(E_ABORT)?;
        watch.check(expected.check_in_shell(&path).and_then(|_| {
            if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
                return Err(native::fail(
                    &watch.path,
                    Reason::RecycleUnavailable,
                    E_ABORT.0 as u32,
                ));
            }
            Ok(())
        }))
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        source: Ref<IShellItem>,
        hr: HRESULT,
        new_item: Ref<IShellItem>,
    ) -> Result<()> {
        let path = content_path(source.as_ref().ok_or(E_ABORT)?)?;
        let watch = self.watch(&path)?;
        let ticket = || -> Result<Ticket> {
            hr.ok()?;
            let item = new_item.as_ref().ok_or(E_ABORT)?;
            let id = Pidl(unsafe { SHGetIDListFromObject(item)? });
            let bytes = unsafe {
                std::slice::from_raw_parts(id.0.cast::<u8>(), ILGetSize(Some(id.0)) as usize)
            };
            let expected = watch.stamp.ok_or(E_ABORT)?;
            Ok(Ticket {
                id: bytes.to_vec(),
                original: path,
                expected,
                recycled: content_path(item)
                    .ok()
                    .and_then(|p| Stamp::shell_destination(&p, &expected).ok()),
            })
        };
        let done = ticket()
            .map(Recycled)
            .map_err(|e| shell_error(&watch.path, e.code(), true));
        watch.finish(hr, done);
        Ok(())
    }
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Result<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Result<()> {
        let watch = self.single.as_ref().ok_or(E_ABORT)?;
        watch.check(vacant(&watch.path))
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        let watch = self.single.as_ref().ok_or(E_ABORT)?;
        watch.finish(
            hr,
            hr.ok()
                .map(|_| Restored(None))
                .map_err(|e| shell_error(&watch.path, e.code(), false)),
        );
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Result<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Result<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}

#[test]
fn predelete_vetoes_permanent_deletion() {
    let root = crate::tests::Temp::new();
    let path = root.0.join("sample");
    std::fs::write(&path, b"keep").unwrap();
    let _apt = Apartment::enter().unwrap();
    let output = Slot::default();
    let guard: IFileOperationProgressSink = Guard {
        single: Some(Watch {
            signal: None,
            path: path.clone(),
            stamp: Some(Stamp::of(&path).unwrap()),
            output: output.clone(),
        }),
        group: HashMap::new(),
    }
    .into();
    let original = item(&path).unwrap();
    assert_eq!(
        unsafe { guard.PreDeleteItem(0, &original) }
            .unwrap_err()
            .code(),
        E_ABORT
    );
    assert!(matches!(&*lock(&output),State::Vetoed(e) if e.reason==Reason::RecycleUnavailable));
    assert_eq!(std::fs::read(&path).unwrap(), b"keep");
    std::fs::write(&path, b"changed after queueing").unwrap();
    assert_eq!(
        unsafe { guard.PreDeleteItem(TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32, &original) }
            .unwrap_err()
            .code(),
        E_ABORT
    );
    assert!(matches!(&*lock(&output),State::Vetoed(e) if e.reason==Reason::InUse));
}

#[test]
fn restore_removes_only_matching_bin_metadata() {
    let temp = crate::tests::Temp::new();
    let path = temp.0.join("info.dat");
    std::fs::write(&path, b"test").unwrap();
    let ticket = recycle(&path).unwrap();
    let _apt = Apartment::enter().unwrap();
    let item: IShellItem = unsafe { SHCreateItemFromIDList(ticket.id.as_ptr().cast()) }.unwrap();
    let content = content_path(&item).unwrap();
    let info = information_path(&content).unwrap();
    let had_pair = content.is_file() && info.is_file();
    std::fs::write(&path, b"collision").unwrap();
    let blocked = restore(&path, &ticket);
    let kept_pair = content.is_file() && info.is_file();
    std::fs::rename(&path, temp.0.join("other")).unwrap();
    let success = restore(&path, &ticket);
    assert!(had_pair && kept_pair);
    assert_eq!(blocked.unwrap_err().reason, Reason::NameTaken);
    success.unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"test");
    assert!(!content.exists());
    assert!(!info.exists());
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    use crate::tests::Temp;
    use std::{fs, os::windows::fs::OpenOptionsExt};

    fn samples(temp: &Temp, folder: bool) -> Vec<Task> {
        (0..5)
            .map(|n| {
                let path = temp.0.join(format!("item{n}"));
                if folder && n == 2 {
                    fs::create_dir(&path).unwrap();
                    fs::write(path.join("inside"), b"held").unwrap();
                } else {
                    fs::write(&path, [n]).unwrap();
                }
                let stamp = Stamp::of(&path).unwrap();
                Task::Delete(path, stamp)
            })
            .collect()
    }

    fn tickets(tasks: &[Task], results: &[Outcome]) -> Vec<Task> {
        tasks
            .iter()
            .zip(results)
            .filter_map(|(task, result)| match result {
                Ok(Recycled(ticket)) => Some(Task::Restore(task.path().to_owned(), ticket.clone())),
                _ => None,
            })
            .collect()
    }

    fn verify_siblings(tasks: &[Task], results: &[Outcome]) {
        for (n, task) in tasks.iter().enumerate() {
            if n == 2 {
                continue;
            }
            results[n].as_ref().unwrap();
            assert_eq!(fs::read(task.path()).unwrap(), [n as u8]);
        }
    }

    #[test]
    fn only_specific_per_item_failures_can_offer_deletion() {
        let path = Path::new("test");
        for hr in [
            COPYENGINE_E_RECYCLE_BIN_NOT_FOUND,
            COPYENGINE_E_RECYCLE_FORCE_NUKE,
            COPYENGINE_E_RECYCLE_SIZE_TOO_BIG,
            COPYENGINE_E_RECYCLE_PATH_TOO_LONG,
        ] {
            assert_eq!(
                shell_error(path, hr, true).reason,
                Reason::RecycleUnavailable
            );
            assert_eq!(shell_error(path, hr, false).reason, Reason::Other);
        }
        for (hr, reason) in [
            (E_ABORT, Reason::Other),
            (COPYENGINE_E_RECYCLE_UNKNOWN_ERROR, Reason::Other),
            (COPYENGINE_E_ACCESS_DENIED_SRC, Reason::AccessDenied),
            (COPYENGINE_E_ACCESS_DENIED_DEST, Reason::AccessDenied),
            (COPYENGINE_E_SHARING_VIOLATION_SRC, Reason::InUse),
            (COPYENGINE_E_SHARING_VIOLATION_DEST, Reason::InUse),
            (COPYENGINE_E_PATH_NOT_FOUND_SRC, Reason::NotFound),
            (ERROR_SHARING_VIOLATION.to_hresult(), Reason::InUse),
            (ERROR_ACCESS_DENIED.to_hresult(), Reason::AccessDenied),
            (ERROR_FILE_NOT_FOUND.to_hresult(), Reason::NotFound),
        ] {
            assert_eq!(shell_error(path, hr, true).reason, reason);
        }
    }

    #[test]
    fn no_callbacks_stop_without_offering_deletion() {
        let temp = Temp::new();
        let tasks = samples(&temp, false);
        let mut attempts = 0;
        let results = perform_with(&tasks, |_, _| {
            attempts += 1;
            Err(COPYENGINE_E_RECYCLE_SIZE_TOO_BIG.into())
        });
        assert_eq!(attempts, 1);
        for (task, result) in tasks.iter().zip(results) {
            assert_eq!(result.unwrap_err().reason, Reason::Other);
            assert!(task.path().is_file());
        }
    }

    #[test]
    fn lost_callbacks_do_not_replay_completed_items() {
        trellis_words::Language::Korean.select();
        let temp = Temp::new();
        let tasks = samples(&temp, false);
        let mut lost = None;
        let results = perform_with(&tasks, |batch, _| {
            let slot = batch.guards[&physical(tasks[2].path()).unwrap()]
                .output
                .clone();
            batch.run()?;
            lost = Some(std::mem::take(&mut *lock(&slot)));
            Ok(())
        });
        let mut restore = tickets(&tasks, &results);
        let State::Finished(Ok(Recycled(ticket))) = lost.unwrap() else {
            panic!("missing test ticket")
        };
        let path = tasks[2].path();
        restore.push(Task::Restore(path.to_owned(), ticket.clone()));
        let _apt = Apartment::enter().unwrap();
        let item: IShellItem =
            unsafe { SHCreateItemFromIDList(ticket.id.as_ptr().cast()) }.unwrap();
        let receipt = Receipt::capture(&item, path).unwrap();
        for result in perform(&restore) {
            result.unwrap();
        }
        assert!(
            reconcile(
                restore.last().unwrap(),
                State::Started,
                Some(receipt),
                E_ABORT
            )
            .unwrap()
            .is_ok()
        );
        verify_siblings(&tasks, &results);
        assert_eq!(fs::read(path).unwrap(), [2]);
        let error = results[2].as_ref().unwrap_err();
        assert_eq!(error.reason, Reason::Other);
        assert!(error.message.contains("휴지통"));
    }

    #[test]
    fn locked_child_does_not_offer_permanent_deletion() {
        let temp = Temp::new();
        let tasks = samples(&temp, true);
        let child = tasks[2].path().join("inside");
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&child)
            .unwrap();
        let results = perform(&tasks);
        drop(held);
        for result in perform(&tickets(&tasks, &results)) {
            result.unwrap();
        }
        verify_siblings(&tasks, &results);
        assert_eq!(fs::read(child).unwrap(), b"held");
        assert!(matches!(
            results[2].as_ref().unwrap_err().reason,
            Reason::InUse | Reason::AccessDenied
        ));
    }

    #[test]
    fn predelete_veto_preserves_siblings() {
        let temp = Temp::new();
        let tasks = samples(&temp, false);
        let mut rounds = Vec::new();
        let results = perform_with(&tasks, |batch, remaining| {
            if rounds.is_empty() {
                fs::write(tasks[2].path(), b"changed").unwrap();
            }
            rounds.push(remaining.to_owned());
            batch.run()
        });
        for result in perform(&tickets(&tasks, &results)) {
            result.unwrap();
        }
        verify_siblings(&tasks, &results);
        assert_eq!(fs::read(tasks[2].path()).unwrap(), b"changed");
        assert_eq!(results[2].as_ref().unwrap_err().reason, Reason::InUse);
        assert!(rounds.iter().skip(1).all(|r| r.iter().all(|&i| i > 2)));
    }

    #[test]
    fn premove_collision_preserves_siblings() {
        let temp = Temp::new();
        let tasks = samples(&temp, false);
        let deleted = perform(&tasks);
        let restore = tickets(&tasks, &deleted);
        let mut rounds = Vec::new();
        let results = perform_with(&restore, |batch, remaining| {
            if rounds.is_empty() {
                fs::write(tasks[2].path(), b"occupied").unwrap();
            }
            rounds.push(remaining.to_owned());
            batch.run()
        });
        let blocked = fs::read(tasks[2].path()).unwrap();
        fs::rename(tasks[2].path(), temp.0.join("other")).unwrap();
        let retry = restore
            .iter()
            .zip(&results)
            .filter(|(_, r)| r.is_err())
            .map(|(task, _)| task.clone())
            .collect::<Vec<_>>();
        for result in perform(&retry) {
            result.unwrap();
        }
        assert_eq!(blocked, b"occupied");
        assert_eq!(restore.len(), 5);
        verify_siblings(&restore, &results);
        assert_eq!(results[2].as_ref().unwrap_err().reason, Reason::NameTaken);
        assert_eq!(fs::read(tasks[2].path()).unwrap(), [2]);
        assert!(rounds.iter().skip(1).all(|r| r.iter().all(|&i| i > 2)));
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 6);
    }
}
