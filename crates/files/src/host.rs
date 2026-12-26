//! One request in flight per reader. The app owns the input handle only while
//! copying bytes. The parser inherits no document handles.
use crate::{api::*, images::Apartment, tree::Ticket};
use bincode::Options;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::{self, BufReader, BufWriter, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Command, Stdio},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::*,
    },
    time::{Duration, Instant},
};
use trellis_documents::{
    Opened,
    api::{Document, Trouble},
};
use windows::Win32::{
    Foundation::HANDLE,
    System::{
        JobObjects::*,
        Threading::{CREATE_NO_WINDOW, GetCurrentProcess, TerminateProcess},
    },
};

const ARG: &str = "--trellis-page-reader-v1";
const LIMIT: u64 = 256 * 1024 * 1024;
static ISOLATE: AtomicBool = AtomicBool::new(false);

// Keep an immutable snapshot so an idle host can exit and later pick up a
// newly requested page without touching the original file again.
mod shared {
    use serde::{Deserializer, Serializer};
    use std::sync::Arc;
    pub fn serialize<S: Serializer>(bytes: &Arc<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(bytes)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<Vec<u8>>, D::Error> {
        serde_bytes::deserialize(d).map(Arc::new)
    }
}

#[derive(Serialize, Deserialize)]
pub(super) enum Request {
    Open {
        path: Vec<u16>,
        #[serde(with = "shared")]
        bytes: std::sync::Arc<Vec<u8>>,
        ink: Ink,
        edge: u32,
    },
    Find {
        path: Vec<u16>,
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
        query: String,
        ink: Ink,
    },
    More,
    Draw(u32, u32),
    Close,
    Shell {
        path: Vec<u16>,
        edge: u32,
        icon: bool,
        cached: bool,
    },
}
#[derive(Serialize, Deserialize)]
pub(super) enum Reply {
    Pages {
        sizes: Vec<(f32, f32)>,
        complete: bool,
        paper: bool,
    },
    Drawn(Option<Picture>),
    Tables(Vec<Table>),
    Picture(Picture),
    Text(String),
    Trouble(Trouble),
    Closed,
    Found(Option<Place>),
    Shown(Option<Picture>),
}

#[derive(Default)]
struct State {
    doc: Option<Box<dyn Document>>,
    complete: bool,
    count: usize,
}
impl State {
    fn handle(&mut self, request: Request) -> Reply {
        match request {
            Request::Find {
                path,
                bytes,
                query,
                ink,
            } => {
                use std::os::windows::ffi::OsStringExt;
                let path = std::ffi::OsString::from_wide(&path);
                let place = crate::inside::document(Path::new(&path), &bytes, &query, ink);
                return Reply::Found(place);
            }
            Request::Open {
                path,
                bytes,
                ink,
                edge,
            } => {
                *self = Self::default();
                use std::os::windows::ffi::OsStringExt;
                let path = std::ffi::OsString::from_wide(&path);
                match trellis_documents::open(Path::new(&path), &bytes, ink, edge) {
                    Ok(Opened::Pages(doc)) => self.doc = Some(doc),
                    Ok(Opened::Tables(sheets)) => return Reply::Tables(sheets),
                    Ok(Opened::Text(text)) => return Reply::Text(text),
                    Ok(Opened::Picture(pic)) => return Reply::Picture(pic),
                    Err(e) => return Reply::Trouble(e),
                }
            }
            Request::More => {
                if let Some(doc) = self.doc.as_mut() {
                    self.complete = !doc.more();
                }
            }
            Request::Draw(page, width) => {
                let pic = self.doc.as_mut().and_then(|d| {
                    let &(w, h) = d.sizes().get(page as usize)?;
                    if width == 0
                        || width > 8192
                        || !w.is_finite()
                        || !h.is_finite()
                        || w <= 0.
                        || h <= 0.
                        || width as f32 * width as f32 * h / w > 24_000_000.
                    {
                        return None;
                    }
                    d.draw(page as usize, width)
                });
                return Reply::Drawn(pic);
            }
            Request::Shell {
                path,
                edge,
                icon,
                cached,
            } => {
                use std::os::windows::ffi::OsStringExt;
                let path = std::ffi::OsString::from_wide(&path);
                let pic = crate::images::shell_here(Path::new(&path), edge, icon, cached);
                return Reply::Shown(pic);
            }
            Request::Close => {
                *self = Self::default();
                return Reply::Closed;
            }
        }
        let Some(doc) = self.doc.as_ref() else {
            return Reply::Trouble(Trouble::Broken);
        };
        let sizes = doc.sizes()[self.count..].to_vec();
        self.count += sizes.len();
        Reply::Pages {
            sizes,
            complete: self.complete,
            paper: doc.paper(),
        }
    }
}
fn receive<T: serde::de::DeserializeOwned>(input: &mut impl Read) -> Option<T> {
    bincode::options()
        .with_limit(LIMIT)
        .deserialize_from(input)
        .ok()
}
fn send<T: Serialize>(out: &mut impl Write, v: &T) -> Option<()> {
    bincode::options().serialize_into(&mut *out, v).ok()?;
    out.flush().ok()
}
/// Call first in main, before initializing the window or checking for another instance.
pub fn serve_pages() -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(ARG)) {
        ISOLATE.store(true, Ordering::Release);
        return false;
    }
    let _apt = Apartment::enter();
    let mut state = State::default();
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = BufWriter::new(io::stdout().lock());
    // Readers are reused across changes to the display language.
    while let Some((code, request)) = receive::<(String, Request)>(&mut input) {
        trellis_words::Language::from_code(&code)
            .unwrap_or_else(trellis_words::Language::windows)
            .select();
        if send(&mut output, &state.handle(request)).is_none() {
            break;
        }
    }
    // The PDF library of Windows breaks off with an exception when it is
    // unloaded at the usual end of a process. Nothing is left to save here.
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
    true
}

struct Process {
    _job: OwnedHandle,
    tx: Sender<Request>,
    rx: Receiver<Reply>,
}
impl Process {
    fn start(request: &Request) -> Option<Self> {
        // The child waits for its first request before opening any document.
        let job = unsafe {
            let handle = CreateJobObjectW(None, None).ok()?;
            let job = OwnedHandle::from_raw_handle(handle.0);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            // Only shell thumbnail handlers may start programs of their own.
            if !matches!(request, Request::Shell { .. }) {
                limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
                limits.BasicLimitInformation.ActiveProcessLimit = 1;
            }
            limits.ProcessMemoryLimit = 1024 * 1024 * 1024;
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
            .ok()?;
            job
        };
        let mut program = std::env::current_exe().ok()?;
        // Win links only the system filters. Its sibling has the full Office readers.
        if !cfg!(feature = "formats") && matches!(request, Request::Find { .. }) {
            let reader = program.with_file_name("tsuta-trellis.exe");
            if reader.is_file() {
                program = reader;
            }
        }
        let mut child = Command::new(program)
            .arg(ARG)
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        if unsafe {
            AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(child.as_raw_handle()))
        }
        .is_err()
        {
            drop(child.stdin.take());
            return None;
        }
        let mut out = BufWriter::with_capacity(64 * 1024, child.stdin.take()?);
        let mut input = BufReader::with_capacity(64 * 1024, child.stdout.take()?);
        let (tx, commands) = channel();
        let (results, rx) = channel();
        crate::worker("reader-pipe", move || {
            while let Ok(cmd) = commands.recv() {
                if send(&mut out, &(trellis_words::Language::current().code(), &cmd)).is_none() {
                    break;
                }
                drop(cmd);
                let Some(reply) = receive(&mut input) else {
                    break;
                };
                if results.send(reply).is_err() {
                    break;
                }
            }
        });
        Some(Self { _job: job, tx, rx })
    }
}

/// Handlers of other programs draw the thumbnails of the shell and bring large libraries along, up to the driver of the
/// graphics card. A program that wants to stay small has them loaded in a reader, which ends soon after the last picture.
pub fn keep_shell_apart() {
    APART.store(true, Ordering::Release);
}
static APART: AtomicBool = AtomicBool::new(false);
/// How long a reader waits for the next picture.
const RESTS: Duration = Duration::from_secs(4);
/// The slowest handler that is worth waiting for.
const SLOWEST: Duration = Duration::from_secs(6);
/// Readers without work, and whether a thread is there that ends them.
static READERS: Mutex<(Vec<(Process, Instant)>, bool)> = Mutex::new((Vec::new(), false));

/// None when this program draws the thumbnails itself.
pub(super) fn shell_apart(
    path: &Path,
    edge: u32,
    icon: bool,
    cached: bool,
) -> Option<Option<Picture>> {
    if !APART.load(Ordering::Acquire) || !ISOLATE.load(Ordering::Acquire) {
        return None;
    }
    let request = Request::Shell {
        path: std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).collect(),
        edge,
        icon,
        cached,
    };
    let ready = READERS.lock().unwrap().0.pop();
    let process = match ready {
        Some((process, _)) => process,
        None => Process::start(&request)?,
    };
    // A reader that hangs or broke down is dropped, which ends it.
    let answer = process
        .tx
        .send(request)
        .is_ok()
        .then(|| process.rx.recv_timeout(SLOWEST));
    let Some(Ok(Reply::Shown(pic))) = answer else {
        return Some(None);
    };
    let mut readers = READERS.lock().unwrap();
    readers.0.push((process, Instant::now()));
    if !std::mem::replace(&mut readers.1, true) {
        crate::worker("reader-rest", end_readers);
    }
    Some(pic)
}

fn end_readers() {
    loop {
        std::thread::sleep(RESTS);
        let mut readers = READERS.lock().unwrap();
        readers.0.retain(|(_, used)| used.elapsed() < RESTS);
        if readers.0.is_empty() {
            readers.1 = false;
            return;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Stamp(pub std::path::PathBuf, pub u64, pub u64);
static FAILED: LazyLock<Mutex<HashSet<Stamp>>> = LazyLock::new(Default::default);
#[derive(Default)]
pub(super) struct Host {
    process: Option<Process>,
    local: State,
}
impl Host {
    pub fn fail(&mut self, stamp: &Stamp) {
        self.process = None;
        self.local = State::default();
        FAILED.lock().unwrap().insert(stamp.clone());
    }
    pub fn close(&mut self) {
        self.local = State::default();
        if let Some(p) = &self.process
            && (p.tx.send(Request::Close).is_err()
                || p.rx.recv_timeout(Duration::from_millis(100)).is_err())
        {
            self.process = None
        }
    }
    pub fn call(&mut self, request: Request, stamp: &Stamp, ticket: &Ticket) -> Option<Reply> {
        self.call_guarded(request, stamp, ticket, None)
    }
    pub fn call_guarded(
        &mut self,
        request: Request,
        stamp: &Stamp,
        ticket: &Ticket,
        guard: Option<&crate::gate::Lease>,
    ) -> Option<Reply> {
        self.call_while(request, stamp, || {
            ticket.current() && !guard.is_some_and(|l| l.cancelled())
        })
    }
    pub fn call_while(
        &mut self,
        request: Request,
        stamp: &Stamp,
        valid: impl Fn() -> bool,
    ) -> Option<Reply> {
        if !valid() || FAILED.lock().unwrap().contains(stamp) {
            return None;
        }
        if !ISOLATE.load(Ordering::Acquire) {
            return std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.local.handle(request)
            }))
            .ok();
        }
        if self.process.is_none() {
            self.process = Some(Process::start(&request)?);
        }
        let proc = self.process.as_ref()?;
        let begin = Instant::now();
        if proc.tx.send(request).is_ok() {
            loop {
                match proc.rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(reply) => return Some(reply),
                    Err(RecvTimeoutError::Timeout)
                        if begin.elapsed() < Duration::from_secs(6) && valid() =>
                    {
                        continue;
                    }
                    _ => break,
                }
            }
        }
        self.process = None;
        if valid() {
            FAILED.lock().unwrap().insert(stamp.clone());
        }
        None
    }
}
