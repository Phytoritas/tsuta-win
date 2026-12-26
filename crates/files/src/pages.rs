use crate::{
    Sink,
    api::*,
    gate::Lease,
    host::{Host, Reply, Request, Stamp},
    tree::Ticket,
};
use std::{
    collections::HashSet,
    io::Read,
    os::windows::fs::MetadataExt,
    path::Path,
    sync::{Arc, Mutex, mpsc::*},
    time::Duration,
};
use trellis_documents::api::Trouble;
use trellis_words::words;

const MAX_INPUT: u64 = 192 * 1024 * 1024;
pub(super) fn read(
    path: &Path,
    lease: &Lease,
    ticket: &Ticket,
) -> Result<(Stamp, Vec<u8>), &'static str> {
    read_while(path, || ticket.current() && !lease.cancelled())
}

pub(super) fn read_while(
    path: &Path,
    current: impl Fn() -> bool,
) -> Result<(Stamp, Vec<u8>), &'static str> {
    let error = words().file_read;
    let mut file = crate::stream::file(path, 0).map_err(|_| error)?;
    let meta = file.metadata().map_err(|_| error)?;
    if meta.len() > MAX_INPUT {
        return Err(words().too_large);
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    let mut part = vec![0; 128 * 1024];
    while current() {
        let n = file.read(&mut part).map_err(|_| error)?;
        if n == 0 {
            return Ok((
                Stamp(path.to_owned(), meta.len(), meta.last_write_time()),
                buf,
            ));
        }
        if (buf.len() + n) as u64 > MAX_INPUT {
            return Err(words().too_large);
        }
        buf.extend_from_slice(&part[..n]);
    }
    Err(error)
}
pub(super) struct Input {
    pub gate: Arc<crate::gate::Gate>,
    pub stamp: Stamp,
    pub ticket: Ticket,
    pub facts: Facts,
    pub bytes: Arc<Vec<u8>>,

    pub edge: u32,
    pub sink: Sink,
}

#[derive(Default)]
pub(super) struct Controller {
    state: Mutex<Queue>,
}
#[derive(Default)]
struct Queue {
    shutdown: bool,
    sender: Option<Sender<()>>,
    next: Option<Input>,
    visible: Option<(PreviewId, Vec<PageKey>)>,
    dropped: HashSet<PageKey>,
    current: Option<PreviewId>,
    wanted: Vec<PageKey>,
    ink: Ink,
}
impl Controller {
    pub fn set_ink(&self, ink: Ink) {
        self.state.lock().unwrap().ink = ink;
    }
    pub fn ink(&self) -> Ink {
        self.state.lock().unwrap().ink
    }
    pub fn show(&self, id: PreviewId, keys: Vec<PageKey>) {
        let mut queue = self.state.lock().unwrap();
        if queue.current != Some(id) {
            return;
        }
        let old = std::mem::replace(&mut queue.wanted, keys.clone());
        queue
            .dropped
            .extend(old.into_iter().filter(|k| !keys.contains(k)));
        queue.visible = Some((id, keys));
        if let Some(tx) = &queue.sender {
            let _ = tx.send(());
        }
    }
    pub fn shutdown(&self) {
        let mut q = self.state.lock().unwrap();
        q.shutdown = true;
        if let Some(tx) = &q.sender {
            let _ = tx.send(());
        }
    }
    pub fn wake(&self, current: Option<PreviewId>) {
        let mut queue = self.state.lock().unwrap();
        queue.current = current;
        queue.wanted.clear();
        queue.dropped.clear();
        queue.next = None;
        queue.visible = None;
        if let Some(tx) = &queue.sender {
            let _ = tx.send(());
        }
    }
    pub fn open(self: &Arc<Self>, input: Input) {
        let mut q = self.state.lock().unwrap();
        if !input.ticket.current() {
            return;
        }
        // A new selection may already have requested page zero while its
        // bytes were arriving and the previous document was closing.
        q.visible = Some((PreviewId(input.ticket.id), q.wanted.clone()));
        q.next = Some(input);
        if q.sender.as_ref().is_some_and(|tx| tx.send(()).is_ok()) {
            return;
        }
        let (tx, rx) = channel();
        q.sender = Some(tx);
        let me = Arc::downgrade(self);
        crate::worker("pages", move || {
            let _apt = crate::images::Apartment::enter();
            let mut host = Host::default();
            let mut active: Option<Active> = None;
            loop {
                let Some(owner) = me.upgrade() else { break };
                let mut q = owner.state.lock().unwrap();
                while rx.try_recv().is_ok() {}
                let shutdown = std::mem::take(&mut q.shutdown);
                let next = q.next.take();
                let visible = q.visible.take();
                let dropped = std::mem::take(&mut q.dropped);
                let ink = q.ink;
                drop(q);
                drop(owner);
                if shutdown {
                    host = Host::default();
                    active = None;
                }
                if active.as_ref().is_some_and(|a| !a.input.ticket.current()) {
                    active = None;
                    host.close();
                }
                if let Some(input) = next {
                    active = Active::open(input, ink, &mut host);
                }
                if let Some(a) = active.as_mut() {
                    if let Some((id, keys)) = visible
                        && id.0 == a.input.ticket.id
                    {
                        a.answered
                            .retain(|k| keys.contains(k) && !dropped.contains(k));
                        a.wanted = keys;
                    }
                    if a.step(&mut host, &me) {
                        continue;
                    }
                }
                match rx.recv_timeout(Duration::from_secs(60)) {
                    Ok(_) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {
                        host = Host::default();
                        if let Some(a) = active.as_mut() {
                            a.sleeping = true;
                        }
                        if rx.recv().is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
}

struct Active {
    input: Input,
    sleeping: bool,
    ink: Ink,
    last_page: std::time::Instant,
    sizes: Vec<(f32, f32)>,
    complete: bool,
    answered: HashSet<PageKey>,
    wanted: Vec<PageKey>,
}
impl Active {
    fn open(input: Input, ink: Ink, host: &mut Host) -> Option<Self> {
        let mut a = Self {
            input,
            sleeping: false,
            ink,
            last_page: std::time::Instant::now(),
            sizes: Vec::new(),
            complete: false,
            answered: HashSet::new(),
            wanted: Vec::new(),
        };
        a.load(host).then_some(a)
    }
    fn load(&mut self, host: &mut Host) -> bool {
        self.sleeping = false;
        self.complete = false;
        self.sizes.clear();
        self.last_page = std::time::Instant::now();
        let req = Request::Open {
            path: std::os::windows::ffi::OsStrExt::encode_wide(self.input.stamp.0.as_os_str())
                .collect(),
            bytes: self.input.bytes.clone(),
            ink: self.ink,
            edge: self.input.edge,
        };
        self.update(host, req)
    }
    fn send(&self, body: PreviewBody) {
        let i = &self.input;
        if i.ticket.current() {
            (i.sink)(FilesEvent::Preview {
                id: PreviewId(i.ticket.id),
                preview: Preview {
                    path: i.stamp.0.clone(),
                    facts: i.facts.clone(),
                    body,
                },
            })
        }
    }
    fn update(&mut self, host: &mut Host, req: Request) -> bool {
        let i = &mut self.input;
        let lease = if matches!(req, Request::Open { .. }) {
            let Ok(lease) = i.gate.enter(&i.stamp.0, None) else {
                return false;
            };
            Some(lease)
        } else {
            None
        };
        let result = host.call_guarded(req, &i.stamp, &i.ticket, lease.as_ref());
        drop(lease);
        let body = match result {
            Some(Reply::Pages {
                sizes,
                complete,
                paper,
            }) => {
                self.complete = complete;
                if sizes.is_empty() && !complete {
                    if self.last_page.elapsed() > Duration::from_secs(6) {
                        host.fail(&i.stamp);
                        self.send(PreviewBody::Message(words().layout_failed.into()));
                        return false;
                    }
                    return true;
                }
                self.last_page = std::time::Instant::now();
                self.sizes.extend(sizes);
                if self.sizes.is_empty() {
                    self.send(PreviewBody::Message(words().no_pages.into()));
                    return false;
                }
                i.facts.pages = Some(self.sizes.len() as u32);
                self.send(PreviewBody::Pages(Pages {
                    sizes: self.sizes.clone().into(),
                    complete,
                    paper,
                }));
                return true;
            }
            Some(Reply::Tables(tables)) => {
                i.facts.pages = Some(tables.len() as u32);
                PreviewBody::Tables(tables.into())
            }
            Some(Reply::Text(text)) => {
                i.facts.pages = Some(1 + text.bytes().filter(|&b| b == 12).count() as u32);
                PreviewBody::Text {
                    text,
                    truncated: false,
                }
            }
            Some(Reply::Picture(pic)) => {
                i.facts.pages = Some(1);
                i.facts.pixels = Some((pic.width, pic.height));
                PreviewBody::Picture(Arc::new(pic))
            }
            Some(Reply::Trouble(Trouble::Locked)) => PreviewBody::Message(words().protected.into()),
            Some(Reply::Trouble(Trouble::Broken)) => {
                PreviewBody::Message(words().unsupported_document.into())
            }
            Some(Reply::Trouble(Trouble::Unsupported)) => {
                let (gate, ticket, sink, path, edge, facts) = (
                    i.gate.clone(),
                    i.ticket.clone(),
                    i.sink.clone(),
                    i.stamp.0.clone(),
                    i.edge,
                    i.facts.clone(),
                );
                crate::worker("document-fallback", move || {
                    let _apt = crate::images::Apartment::enter();
                    let body = if let Ok(lease) = gate.enter(&path, None)
                        && ticket.current()
                        && !lease.cancelled()
                        && let Some(attr) = crate::scan::attributes(&path)
                        && let Some(pic) =
                            crate::images::shell(&path, edge, false, crate::scan::offline(attr))
                    {
                        PreviewBody::Picture(Arc::new(pic))
                    } else {
                        PreviewBody::Message(words().unsupported_preview.into())
                    };
                    if ticket.current() {
                        sink(FilesEvent::Preview {
                            id: PreviewId(ticket.id),
                            preview: Preview { path, facts, body },
                        })
                    }
                });
                return false;
            }
            _ => PreviewBody::Message(words().preview_stopped.into()),
        };
        self.send(body);
        false
    }
    fn step(&mut self, host: &mut Host, controller: &std::sync::Weak<Controller>) -> bool {
        if !self.input.ticket.current() {
            return true;
        }
        if let Some(&key) = self.wanted.iter().find(|k| {
            !self.answered.contains(k) && (self.complete || (k.page as usize) < self.sizes.len())
        }) {
            if self.sleeping {
                if self.load(host) {
                    return true;
                }
                self.complete = true;
            }
            self.answered.insert(key);
            let i = &self.input;
            let picture = match host.call(Request::Draw(key.page, key.width), &i.stamp, &i.ticket) {
                Some(Reply::Drawn(pic)) => pic.map(Arc::new),
                _ => None,
            };
            if i.ticket.current()
                && controller.upgrade().is_some_and(|owner| {
                    let q = owner.state.lock().unwrap();
                    q.current == Some(PreviewId(i.ticket.id))
                        && q.wanted.contains(&key)
                        && !q.dropped.contains(&key)
                })
            {
                (i.sink)(FilesEvent::Page {
                    id: PreviewId(i.ticket.id),
                    key,
                    picture,
                })
            }
            return true;
        }
        if !self.complete {
            if !self.update(host, Request::More) {
                self.complete = true
            }
            return true;
        }
        false
    }
}
