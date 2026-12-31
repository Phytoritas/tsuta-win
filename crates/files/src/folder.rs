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
    Visible(bool),
}
pub(crate) struct Handle {
    tx: Sender<Command>,
    wake: Option<Arc<Wake>>,
    closed: Arc<AtomicBool>,
    visible: bool,
}
impl Handle {
    pub fn set_visible(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.send(Command::Visible(visible));
        }
    }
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

fn compare(
    x: &Entry,
    y: &Entry,
    view: FolderView,
    kind: impl FnOnce() -> std::cmp::Ordering,
    name: impl FnOnce() -> std::cmp::Ordering,
) -> std::cmp::Ordering {
    y.folder.cmp(&x.folder).then_with(|| {
        let order = match view.sort {
            SortBy::Name => std::cmp::Ordering::Equal,
            SortBy::Size => x.size.cmp(&y.size),
            SortBy::Modified => x.modified.cmp(&y.modified),
            SortBy::Kind => kind(),
        }
        .then_with(name)
        .then_with(|| x.name.cmp(&y.name));
        if view.descending {
            order.reverse()
        } else {
            order
        }
    })
}

fn sort(entries: &mut [Entry], view: FolderView, previous: &mut Previous) -> Vec<Section> {
    let parts = prepare(entries, view.sort == SortBy::Kind);
    let mut keys = Vec::with_capacity(entries.len());
    keys.extend(parts.iter().flat_map(Keys::pairs));
    let mut shown: Vec<_> = (0..entries.len()).collect();
    let compare = |&a: &usize, &b: &usize| {
        compare(
            &entries[a],
            &entries[b],
            view,
            || keys[a].1.cmp(keys[b].1),
            || keys[a].0.cmp(keys[b].0),
        )
    };
    let sections = if view.group == GroupBy::None {
        shown.sort_unstable_by(compare);
        Vec::new()
    } else {
        groups::arrange(&mut shown, entries, view.group, |rows| {
            rows.sort_unstable_by(compare)
        })
    };
    previous.view = view;
    previous.order.clone_from(&shown);
    reorder(entries, &mut shown);
    sections
}

// A directory scan need not be in display order, or even the same order twice.
// Keep only the permutation, and verify every name and type before using it.
// Calendar groups can move even when no timestamp changed.
#[derive(Default)]
struct Previous {
    view: FolderView,
    order: Vec<usize>,
}

enum Update {
    Unchanged,
    Ordered(Vec<Section>),
}

impl Previous {
    // An ungrouped listing already gives the exact Windows order, including its
    // tie-breaks. Regrouping or reversing it doesn't need another set of sort keys.
    fn rearrange(&mut self, old: &Listing, view: FolderView) -> Option<(Vec<Entry>, Vec<Section>)> {
        let before = self.view;
        if !old.complete
            || before.group != GroupBy::None
            || before.sort != view.sort
            || before.show_hidden != view.show_hidden
            || self.order.len() != old.entries.len()
        {
            return None;
        }
        let mut rows: Vec<_> = (0..old.entries.len()).collect();
        if before.descending != view.descending {
            rows[..old.folders].reverse();
            rows[old.folders..].reverse();
        }
        let sections = if view.group == GroupBy::None {
            Vec::new()
        } else {
            groups::arrange(&mut rows, &old.entries, view.group, |_| {})
        };
        let entries = rows.iter().map(|&i| old.entries[i].clone()).collect();
        self.order = rows.into_iter().map(|i| self.order[i]).collect();
        self.view = view;
        Some((entries, sections))
    }

    fn update(&mut self, entries: &[Entry], view: FolderView, old: &Listing) -> Option<Update> {
        if self.view != view
            || view.group == GroupBy::Modified
            || !old.complete
            || self.order.len() != entries.len()
            || old.entries.len() != entries.len()
        {
            return None;
        }
        let mut changed = false;
        let mut moving = None;
        for (row, (before, &i)) in old.entries.iter().zip(&self.order).enumerate() {
            let after = &entries[i];
            if before.name != after.name || before.folder != after.folder {
                return None;
            }
            changed |= before != after;
            let moves = match view.sort {
                SortBy::Modified => before.modified != after.modified,
                SortBy::Size => before.size != after.size,
                _ => false,
            };
            if moves && moving.replace(row).is_some() {
                return None;
            }
        }
        if !changed {
            return Some(Update::Unchanged);
        }
        // Everything except this one row is still sorted within its section.
        let mut sections = old.sections.clone();
        if let Some(row) = moving {
            let range = sections
                .iter()
                .find(|s| (s.start..s.start + s.count).contains(&row))
                .map_or(0..entries.len(), |s| s.start..s.start + s.count);
            let row = row - range.start;
            let group = &mut self.order[range];
            let item = group[row];
            let name = |entry: &Entry| key(&entry.name.encode_wide().collect::<Vec<_>>());
            let earlier = |&i: &usize| {
                let (x, y) = (&entries[i], &entries[item]);
                compare(x, y, view, || unreachable!(), || name(x).cmp(&name(y))).is_lt()
            };
            let start = group[..row].partition_point(earlier);
            if start != row {
                group[start..=row].rotate_right(1);
            } else {
                let end = row + group[row + 1..].partition_point(earlier);
                group[row..=end].rotate_left(1);
            }
        }
        for section in &mut sections {
            section.bytes = self.order[section.start..section.start + section.count]
                .iter()
                .map(|&i| &entries[i])
                .filter(|e| !e.folder)
                .fold(0u64, |sum, e| sum.saturating_add(e.size));
        }
        Some(Update::Ordered(sections))
    }
}

fn listing(
    entries: Vec<Entry>,
    path: &Path,
    sections: Vec<Section>,
    complete: bool,
    revision: u64,
) -> Listing {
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
    previous: Previous,
    visible: bool,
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
    fn publish(&mut self, mut entries: Vec<Entry>, complete: bool) {
        let update = match &self.last {
            Some(FolderState::Listing(old)) if complete => {
                self.previous.update(&entries, self.view, old)
            }
            _ => None,
        };
        let sections = match update {
            Some(Update::Unchanged) => return,
            Some(Update::Ordered(sections)) => {
                reorder(&mut entries, &mut self.previous.order.clone());
                sections
            }
            None => sort(&mut entries, self.view, &mut self.previous),
        };
        let list = listing(entries, &self.path, sections, complete, self.revision + 1);
        self.send(FolderState::Listing(Arc::new(list)));
    }

    // The watcher only needs to keep entries omitted from the published listing.
    fn change_view(&mut self, hidden: &mut Vec<Entry>) {
        let Some(FolderState::Listing(list)) = &self.last else {
            return;
        };
        if let Some((entries, sections)) = self.previous.rearrange(list, self.view) {
            let list = listing(entries, &self.path, sections, true, self.revision + 1);
            self.send(FolderState::Listing(Arc::new(list)));
            return;
        }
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
                self.commands(&rx);
                continue;
            }
            match gate.enter(&self.path, Some(wake.clone())) {
                Ok(lease) => self.watch(&rx, &wake, &lease),
                Err(end) => {
                    // Closing a column must also interrupt the writer's grace period.
                    unsafe {
                        WaitForMultipleObjects(&[wake.handle()], false, timeout(Some(end)));
                    }
                    self.commands(&rx);
                }
            }
        }
    }

    fn commands(&mut self, rx: &Receiver<Command>) -> bool {
        let mut refresh = false;
        for command in rx.try_iter() {
            match command {
                Command::View(view) => self.view = view,
                Command::Refresh => refresh = true,
                Command::Visible(visible) => self.visible = visible,
            }
        }
        refresh
    }

    // Never leave a handle or a retry timer on a WSL share. Even a dormant tab
    // would otherwise keep Linux running. F5 explicitly asks for a fresh listing.
    fn on_demand(&mut self, rx: Receiver<Command>, gate: Arc<Gate>, wake: Arc<Wake>) {
        let mut hidden = None;
        let mut refresh = true;
        while !self.closed() {
            let old = self.view;
            refresh |= self.commands(&rx);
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
        let mut due = None;
        let mut pace = Pace::default();
        while !self.closed() && !lease.cancelled() {
            let poll = remote
                || watch.is_none()
                || data.is_none()
                || (parent.is_none() && self.path.parent().is_some());
            let deadline = due.or_else(|| poll.then_some(check));
            let mut handles = [wake.handle(), HANDLE::default(), HANDLE::default()];
            let mut len = 1;
            let mut parent_index = None;
            if due.is_none() {
                // Check the parent first even if the old directory stays busy.
                if let Some(p) = &parent {
                    parent_index = Some(len as u32);
                    handles[len] = p.0;
                    len += 1;
                }
                if let Some(w) = &watch {
                    handles[len] = w.0;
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
                let (old, visible) = (self.view, self.visible);
                force = self.commands(rx);
                if !visible && self.visible {
                    force |= due.is_some() || poll;
                    pace = Pace::default();
                }
                if !force
                    && self.view != old
                    && let Some(hidden) = data.as_mut()
                {
                    self.change_view(hidden);
                }
            } else if result == WAIT_TIMEOUT {
                if due.is_none() {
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
                // A replacement may already exist at the same path. Reopen its
                // watch before reading it, even if the path still looks valid.
                watch = None;
                due = Some(pace.changed(Instant::now(), self.visible));
            } else if result.0 == len as u32 - 1 && watch.is_some() {
                due = Some(pace.changed(Instant::now(), self.visible));
            } else {
                // Broken redirects can invalidate notification handles.
                watch = None;
                parent = None;
                force = true;
            }
            if force || due.is_some_and(|at| Instant::now() >= at) {
                if self.closed() || lease.cancelled() {
                    return;
                }
                // While waiting, changes coalesce on the signalled handle.
                // Rearm just before the scan so nothing during it is lost.
                if watch.is_none() || (due.is_some() && !watch.as_ref().is_some_and(Watch::rearm)) {
                    watch = Watch::new(&self.path, false);
                }
                let start = Instant::now();
                data = self.read(lease);
                if data.is_none() {
                    watch = None;
                }
                pace.read(start, Instant::now());
                check = Instant::now() + RETRY;
                due = None;
            }
        }
    }
}

#[derive(Default)]
struct Pace {
    last: Option<Instant>,
    rest: Duration,
}
impl Pace {
    fn changed(&mut self, now: Instant, visible: bool) -> Instant {
        // Merge the create and first write. A quiet folder never waits for
        // the long interval left over from an earlier burst.
        let first = now + Duration::from_millis(8);
        let Some(last) = self
            .last
            .filter(|&end| now.duration_since(end) < Duration::from_millis(250))
        else {
            self.rest = Duration::ZERO;
            return first;
        };
        let rest = if visible { self.rest } else { self.rest * 4 };
        first.max(last + rest.min(Duration::from_secs(3)))
    }

    fn read(&mut self, start: Instant, end: Instant) {
        let cost = (end.duration_since(start) * 3).min(Duration::from_secs(2));
        self.rest = (self.rest * 2)
            .clamp(Duration::from_millis(65), Duration::from_millis(750))
            .max(cost);
        self.last = Some(end);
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
        previous: Previous::default(),
        visible: true,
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
    Handle {
        tx,
        closed,
        wake,
        visible: true,
    }
}

#[test]
fn a_changed_row_keeps_the_same_order_and_totals_as_a_full_sort() {
    let sample: Vec<_> = [
        "item10.csv",
        "report.txt",
        "item2.CSV",
        "folder",
        "item1.csv",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, name)| Entry {
        name: name.into(),
        folder: name == "folder",
        size: i as u64,
        modified: FileTime(i as u64),
        created: FileTime(0),
        attributes: 0,
        hidden: false,
        link: false,
        online_only: false,
    })
    .collect();
    for group in [GroupBy::None, GroupBy::Extension] {
        for by in [SortBy::Name, SortBy::Kind, SortBy::Modified, SortBy::Size] {
            for descending in [false, true] {
                let view = FolderView {
                    group,
                    sort: by,
                    descending,
                    show_hidden: true,
                };
                let mut disk = sample.clone();
                let mut previous = Previous::default();
                let mut entries = disk.clone();
                let sections = sort(&mut entries, view, &mut previous);
                let mut old = listing(entries, Path::new("sample"), sections, true, 1);
                assert!(matches!(
                    previous.update(&disk, view, &old),
                    Some(Update::Unchanged)
                ));
                for n in [u64::MAX, 0, 2, 3, 4] {
                    disk[0].size = n;
                    disk[0].modified = FileTime(n);
                    disk[0].hidden = !disk[0].hidden;
                    let Some(Update::Ordered(sections)) = previous.update(&disk, view, &old) else {
                        panic!("missed a one-row change");
                    };
                    let mut entries = disk.clone();
                    reorder(&mut entries, &mut previous.order.clone());
                    let mut expected = disk.clone();
                    let full = sort(&mut expected, view, &mut Previous::default());
                    assert_eq!(entries, expected);
                    assert_eq!(sections, full);
                    old = listing(
                        entries,
                        Path::new("sample"),
                        sections,
                        true,
                        old.revision + 1,
                    );
                }
                disk.swap(0, 1);
                assert!(previous.update(&disk, view, &old).is_none());
            }
        }
    }
}

#[test]
fn regrouping_keeps_folder_order_and_the_next_disk_permutation() {
    let sample: Vec<_> = ["r10.png", "folder2", "r2.PNG", "folder10", "가", "나.txt"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| Entry {
            name: name.into(),
            folder: name.starts_with("folder"),
            size: i as u64 % 2,
            modified: FileTime(0),
            created: FileTime(0),
            attributes: 0,
            hidden: false,
            link: false,
            online_only: false,
        })
        .collect();
    for sort_by in [SortBy::Name, SortBy::Kind, SortBy::Size, SortBy::Modified] {
        let view = FolderView {
            sort: sort_by,
            ..Default::default()
        };
        for group in [GroupBy::None, GroupBy::Extension, GroupBy::Modified] {
            let mut previous = Previous::default();
            let mut entries = sample.clone();
            let sections = sort(&mut entries, view, &mut previous);
            let old = listing(entries, Path::new("sample"), sections, true, 1);
            let next = FolderView {
                group,
                descending: true,
                ..view
            };
            let (entries, sections) = previous.rearrange(&old, next).unwrap();
            let mut expected = sample.clone();
            let mut full = Previous::default();
            assert_eq!(sections, sort(&mut expected, next, &mut full));
            assert_eq!(entries, expected);
            assert_eq!(previous.order, full.order);
        }
    }
}

#[test]
fn sustained_changes_slow_down_but_a_lone_change_does_not() {
    let mut pace = Pace::default();
    let mut now = Instant::now();
    let first = pace.changed(now, true) - now;
    assert_eq!(first, Duration::from_millis(8));
    for expected in [65, 130, 260, 520, 750, 750] {
        pace.read(now, now);
        let due = pace.changed(now, true);
        assert_eq!(due - now, Duration::from_millis(expected));
        assert!(pace.changed(now, false) > due);
        now = due;
    }
    assert_eq!(pace.changed(now, false) - now, first);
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
    sort(
        &mut entries,
        FolderView::default(),
        &mut Previous::default(),
    );
    assert!(entries.iter().enumerate().all(|(i, e)| i as u64 == e.size));
    let view = FolderView {
        sort: SortBy::Kind,
        descending: true,
        ..Default::default()
    };
    sort(&mut entries, view, &mut Previous::default());
    assert!(
        entries
            .iter()
            .rev()
            .is_sorted_by_key(|entry| (entry.size % 23, entry.size))
    );
}
