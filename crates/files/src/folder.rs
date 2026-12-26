use crate::{
    Sink,
    api::*,
    gate::{Gate, Lease, Wake},
    scan,
};
use std::{
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::*,
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Globalization::*,
        Storage::FileSystem::*,
        System::Threading::{INFINITE, WaitForMultipleObjects},
    },
    core::{PCWSTR, w},
};

pub(crate) enum Command {
    View(FolderView),
    Refresh,
}
pub(crate) struct Handle {
    tx: Sender<Command>,
    wake: Option<Arc<Wake>>,
    closed: Arc<AtomicBool>,
}
impl Handle {
    pub fn resume(&self) {
        if let Some(w) = &self.wake {
            w.signal()
        }
    }
    pub fn send(&self, cmd: Command) {
        if self.tx.send(cmd).is_ok()
            && let Some(w) = &self.wake
        {
            w.signal();
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        if let Some(w) = &self.wake {
            w.signal();
        }
    }
}

struct Watch(HANDLE);
impl Watch {
    fn new(p: &Path, parent: bool) -> Option<Self> {
        let path = scan::path_buf(p);
        let changes = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_ATTRIBUTES
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_CREATION;
        unsafe {
            FindFirstChangeNotificationW(
                PCWSTR(path.as_ptr()),
                false,
                if parent {
                    FILE_NOTIFY_CHANGE_DIR_NAME
                } else {
                    changes
                },
            )
        }
        .ok()
        .map(Self)
    }
    fn rearm(&self) -> bool {
        unsafe { FindNextChangeNotification(self.0) }.is_ok()
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = FindCloseChangeNotification(self.0);
        }
    }
}

// LCMapStringEx takes and returns byte counts for LCMAP_SORTKEY.
fn append_key(name: &[u16], buf: &mut [u16], into: &mut Vec<u8>) {
    if name.is_empty() {
        return;
    }
    let n = unsafe {
        LCMapStringEx(
            w!("ko-KR"),
            LCMAP_SORTKEY | SORT_DIGITSASNUMBERS.0 | NORM_IGNORECASE.0 | NORM_IGNOREWIDTH.0,
            name,
            Some(buf),
            None,
            None,
            Default::default(),
        )
    };
    if n <= 0 {
        into.extend(name.iter().flat_map(|c| c.to_be_bytes()));
    } else {
        let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), n as usize) };
        into.extend_from_slice(bytes);
    }
}

fn key(name: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::new();
    append_key(name, &mut [0; 1024], &mut bytes);
    bytes
}

mod groups;

// One contiguous set of collation keys per worker. None outlive a sort.
struct Keys {
    bytes: Vec<u8>,
    ends: Vec<(usize, usize)>,
}
impl Keys {
    fn for_entries(entries: &[Entry], by_kind: bool) -> Self {
        let mut bytes = Vec::with_capacity(entries.len() * 24);
        let mut ends = Vec::with_capacity(entries.len() + 1);
        let mut wide = Vec::with_capacity(256);
        let mut buf = [0; 1024];
        ends.push((0, 0));
        for entry in entries {
            wide.clear();
            wide.extend(entry.name.encode_wide());
            append_key(&wide, &mut buf, &mut bytes);
            let name_end = bytes.len();
            if by_kind && let Some(extension) = Path::new(&entry.name).extension() {
                wide.clear();
                wide.extend(extension.encode_wide());
                append_key(&wide, &mut buf, &mut bytes);
            }
            ends.push((name_end, bytes.len()));
        }
        Self { bytes, ends }
    }
    fn pairs(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        self.ends.windows(2).map(|pair| {
            let (middle, end) = pair[1];
            (&self.bytes[pair[0].1..middle], &self.bytes[middle..end])
        })
    }
}

fn prepare(entries: &[Entry], by_kind: bool) -> Vec<Keys> {
    let fill = |entries: &[Entry]| Keys::for_entries(entries, by_kind);
    const GRAIN: usize = 2048;
    if entries.len() < 2 * GRAIN {
        return vec![fill(entries)];
    }
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let workers = threads.min(entries.len() / GRAIN);
    std::thread::scope(|scope| {
        let mut chunks = entries.chunks(entries.len().div_ceil(workers));
        let first = chunks.next().unwrap();
        let handles: Vec<_> = chunks
            .map(|chunk| {
                std::thread::Builder::new()
                    .name("trellis-sort".into())
                    .spawn_scoped(scope, move || fill(chunk))
                    .map_err(|_| chunk)
            })
            .collect();
        let mut parts = Vec::with_capacity(workers);
        parts.push(fill(first));
        parts.extend(handles.into_iter().map(|handle| match handle {
            Ok(handle) => handle.join().unwrap(),
            Err(chunk) => fill(chunk),
        }));
        parts
    })
}

// Move each name into place once. The listing itself is shared between the watcher and the window.
fn reorder<T>(entries: &mut [T], order: &mut [usize]) {
    for start in 0..order.len() {
        let mut next = start;
        while order[next] != start {
            let from = std::mem::replace(&mut order[next], next);
            entries.swap(next, from);
            next = from;
        }
        order[next] = next;
    }
}

fn sort(entries: &mut [Entry], view: FolderView) -> Vec<Section> {
    let parts = prepare(entries, view.sort == SortBy::Kind);
    let mut keys = Vec::with_capacity(entries.len());
    keys.extend(parts.iter().flat_map(Keys::pairs));
    let mut shown: Vec<_> = (0..entries.len()).collect();
    let compare = |&a: &usize, &b: &usize| {
        let (x, y) = (&entries[a], &entries[b]);
        y.folder.cmp(&x.folder).then_with(|| {
            let order = match view.sort {
                SortBy::Name => std::cmp::Ordering::Equal,
                SortBy::Size => x.size.cmp(&y.size),
                SortBy::Modified => x.modified.cmp(&y.modified),
                SortBy::Kind => keys[a].1.cmp(keys[b].1),
            }
            .then_with(|| keys[a].0.cmp(keys[b].0))
            .then_with(|| x.name.cmp(&y.name));
            if view.descending {
                order.reverse()
            } else {
                order
            }
        })
    };
    let sections = if view.group == GroupBy::None {
        shown.sort_unstable_by(compare);
        Vec::new()
    } else {
        groups::arrange(&mut shown, entries, view.group, compare)
    };
    reorder(entries, &mut shown);
    sections
}

fn listing(
    mut entries: Vec<Entry>,
    path: &Path,
    view: FolderView,
    complete: bool,
    revision: u64,
) -> Listing {
    let sections = sort(&mut entries, view);
    let (mut folders, mut bytes) = (0, 0u64);
    for entry in &entries {
        if entry.folder {
            folders += 1;
        } else {
            bytes = bytes.saturating_add(entry.size);
        }
    }
    Listing {
        sections,
        path: path.to_owned(),
        folders,
        files: entries.len() - folders,
        entries,
        bytes,
        complete,
        revision,
    }
}
struct Session {
    sink: Sink,
    id: FolderId,
    path: PathBuf,
    closed: Arc<AtomicBool>,
    view: FolderView,
    revision: u64,
    last: Option<FolderState>,
}
impl Session {
    fn closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }
    fn send(&mut self, state: FolderState) {
        if self.closed() {
            return;
        }
        match (&self.last, &state) {
            (Some(FolderState::Listing(a)), FolderState::Listing(b))
                if a.complete == b.complete
                    && a.sections == b.sections
                    && a.entries == b.entries =>
            {
                return;
            }
            (Some(FolderState::Failed(a)), FolderState::Failed(b)) if a == b => return,
            _ => {}
        }
        self.revision += 1;
        self.last = Some(state.clone());
        (self.sink)(FilesEvent::Folder { id: self.id, state });
    }
    fn publish(&mut self, entries: Vec<Entry>, complete: bool) {
        let list = listing(entries, &self.path, self.view, complete, self.revision + 1);
        self.send(FolderState::Listing(Arc::new(list)));
    }

    // The watcher only needs to keep entries omitted from the published listing.
    fn change_view(&mut self, hidden: &mut Vec<Entry>) {
        let Some(FolderState::Listing(list)) = &self.last else {
            return;
        };
        let mut entries = list.entries.clone();
        if self.view.show_hidden {
            entries.append(hidden);
        } else {
            hidden.extend(entries.extract_if(.., |entry| entry.hidden));
        }
        self.publish(entries, true);
    }

    fn read(&mut self, lease: &Lease) -> Option<Vec<Entry>> {
        if self.closed() || lease.cancelled() {
            return None;
        }
        let mut hidden = Vec::new();
        let mut entries = Vec::new();
        let start = Instant::now();
        let path = self.path.clone();
        let result = scan::column(&path, |entry, _| {
            if self.closed() || lease.cancelled() {
                return false;
            }
            if !self.view.show_hidden && entry.hidden {
                hidden.push(entry);
                return true;
            }
            entries.push(entry);
            // Give the first frame a page of names without sorting the whole folder twice.
            if self.last.is_none()
                && (entries.len() >= 2048
                    || (entries.len() >= 64 && start.elapsed() >= Duration::from_millis(8)))
            {
                let page = entries.len().min(256);
                self.publish(entries[..page].to_vec(), false);
            }
            true
        });
        if self.closed() || lease.cancelled() {
            return None;
        }
        match result {
            Ok(()) => {
                self.publish(entries, true);
                Some(hidden)
            }
            Err(e) => {
                self.send(FolderState::Failed(e));
                None
            }
        }
    }

    fn run(mut self, rx: Receiver<Command>, gate: Arc<Gate>, wake: Arc<Wake>) {
        if scan::is_wsl(&self.path)
            || (!is_network(&self.path)
                && scan::named(&self.path).is_some_and(|entry| entry.online_only))
        {
            return self.on_demand(rx, gate, wake);
        }
        while !self.closed() {
            if gate.resting() {
                unsafe {
                    WaitForMultipleObjects(&[wake.handle()], false, INFINITE);
                }
                for command in rx.try_iter() {
                    if let Command::View(view) = command {
                        self.view = view
                    }
                }
                continue;
            }
            match gate.enter(&self.path, Some(wake.clone())) {
                Ok(lease) => self.watch(&rx, &wake, &lease),
                Err(end) => {
                    // Closing a column must also interrupt the writer's grace period.
                    unsafe {
                        WaitForMultipleObjects(&[wake.handle()], false, timeout(Some(end)));
                    }
                    for command in rx.try_iter() {
                        if let Command::View(view) = command {
                            self.view = view;
                        }
                    }
                }
            }
        }
    }

    // Never leave a handle or a retry timer on a WSL share. Even a dormant tab
    // would otherwise keep Linux running. F5 explicitly asks for a fresh listing.
    fn on_demand(&mut self, rx: Receiver<Command>, gate: Arc<Gate>, wake: Arc<Wake>) {
        let mut hidden = None;
        let mut refresh = true;
        while !self.closed() {
            let old = self.view;
            for cmd in rx.try_iter() {
                match cmd {
                    Command::View(view) => self.view = view,
                    Command::Refresh => refresh = true,
                }
            }
            let mut due = None;
            if refresh && !gate.resting() {
                match gate.enter(&self.path, Some(wake.clone())) {
                    Ok(lease) => {
                        hidden = self.read(&lease);
                        refresh = lease.cancelled();
                    }
                    Err(end) => due = Some(end),
                }
            } else if self.view != old
                && let Some(hidden) = &mut hidden
            {
                self.change_view(hidden);
            }
            unsafe {
                WaitForMultipleObjects(&[wake.handle()], false, timeout(due));
            }
        }
    }

    fn watch(&mut self, rx: &Receiver<Command>, wake: &Wake, lease: &Lease) {
        const RETRY: Duration = Duration::from_secs(5);
        let remote = is_network(&self.path);
        if self.closed() || lease.cancelled() {
            return;
        }
        let mut watch = Watch::new(&self.path, false);
        if self.closed() || lease.cancelled() {
            return;
        }
        // A directory handle stays attached to its object after renaming. Watch
        // the parent too, so a change to the directory's own name wakes us.
        let mut parent = if remote {
            None
        } else {
            self.path.parent().and_then(|p| Watch::new(p, true))
        };
        let mut data = self.read(lease);
        let mut check = Instant::now() + RETRY;
        let mut next_read = Instant::now();
        let mut dirty = false;
        while !self.closed() && !lease.cancelled() {
            let poll = remote
                || watch.is_none()
                || data.is_none()
                || (parent.is_none() && self.path.parent().is_some());
            let deadline = if dirty {
                Some(next_read)
            } else {
                poll.then_some(check)
            };
            let mut handles = [wake.handle(), HANDLE::default(), HANDLE::default()];
            let mut len = 1;
            let mut parent_index = None;
            if !dirty {
                if let Some(w) = &watch {
                    handles[len] = w.0;
                    len += 1;
                }
                if let Some(p) = &parent {
                    parent_index = Some(len as u32);
                    handles[len] = p.0;
                    len += 1;
                }
            }
            let result =
                unsafe { WaitForMultipleObjects(&handles[..len], false, timeout(deadline)) };
            if self.closed() || lease.cancelled() {
                return;
            }
            let mut force = false;
            if result == WAIT_OBJECT_0 {
                let old = self.view;
                for cmd in rx.try_iter() {
                    match cmd {
                        Command::View(view) => self.view = view,
                        Command::Refresh => force = true,
                    }
                }
                if !force
                    && self.view != old
                    && let Some(hidden) = data.as_mut()
                {
                    self.change_view(hidden);
                }
            } else if result == WAIT_TIMEOUT {
                if !dirty {
                    force = true;
                    if data.is_none() {
                        watch = None;
                    }
                    if parent.is_none() && !remote {
                        parent = self.path.parent().and_then(|p| Watch::new(p, true));
                    }
                }
            } else if Some(result.0) == parent_index {
                if !parent.as_ref().is_some_and(Watch::rearm) {
                    parent = None;
                }
                if data.is_none() || !self.path.is_dir() {
                    watch = None;
                    force = true;
                }
            } else if result.0 == 1 {
                if !watch.as_ref().is_some_and(Watch::rearm) {
                    watch = None;
                }
                // Merge the create and first write from a single file operation.
                next_read = next_read.max(Instant::now() + Duration::from_millis(8));
                dirty = true;
            } else {
                // Broken redirects can invalidate notification handles.
                watch = None;
                parent = None;
                check = Instant::now() + RETRY;
                continue;
            }
            if force || (dirty && Instant::now() >= next_read) {
                if self.closed() || lease.cancelled() {
                    return;
                }
                if watch.is_none() {
                    watch = Watch::new(&self.path, false);
                }
                let start = Instant::now();
                data = self.read(lease);
                if data.is_none() {
                    watch = None;
                }
                let rest =
                    (start.elapsed() * 3).clamp(Duration::from_millis(65), Duration::from_secs(2));
                next_read = Instant::now() + rest;
                check = Instant::now() + RETRY;
                dirty = false;
            }
        }
    }
}

fn timeout(deadline: Option<Instant>) -> u32 {
    deadline.map_or(INFINITE, |t| {
        t.saturating_duration_since(Instant::now())
            .as_nanos()
            .div_ceil(1_000_000)
            .min((INFINITE - 1) as u128) as u32
    })
}

fn is_network(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                let root = [d as u16, 58, 92, 0];
                unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == 4 }
            }
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn open(
    sink: Sink,
    id: FolderId,
    path: PathBuf,
    view: FolderView,
    gate: Arc<Gate>,
) -> Handle {
    let (tx, rx) = channel();
    let closed = Arc::new(AtomicBool::new(false));
    let mut session = Session {
        sink,
        id,
        path,
        view,
        closed: closed.clone(),
        revision: 0,
        last: None,
    };
    let wake = match Wake::new() {
        Ok(w) => {
            let event = w.clone();
            crate::worker("folder", move || session.run(rx, gate, event));
            Some(w)
        }
        Err(error) => {
            crate::worker("folder", move || {
                session.send(FolderState::Failed(scan::failure(error)))
            });
            None
        }
    };
    Handle { tx, closed, wake }
}

#[test]
fn parallel_keys_follow_their_own_rows() {
    let mut entries: Vec<_> = (0..8191u64)
        .map(|i| {
            let number = i * 37 % 8191;
            Entry {
                name: format!("보고서 {number}.k{}", number % 23).into(),
                folder: false,
                size: number,
                modified: FileTime(0),
                created: FileTime(0),
                attributes: 0,
                hidden: false,
                link: false,
                online_only: false,
            }
        })
        .collect();
    sort(&mut entries, FolderView::default());
    assert!(entries.iter().enumerate().all(|(i, e)| i as u64 == e.size));
    let view = FolderView {
        sort: SortBy::Kind,
        descending: true,
        ..Default::default()
    };
    sort(&mut entries, view);
    assert!(
        entries
            .iter()
            .rev()
            .is_sorted_by_key(|entry| (entry.size % 23, entry.size))
    );
}
