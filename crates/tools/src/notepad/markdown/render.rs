//! Only this worker owns the parser, fonts and DirectWrite page layouts.
//! Open a bounded slice around a distant scroll, not every page before it.
use super::*;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use trellis_documents::api::{Ink, Picture};
use trellis_documents::markup::Markdown;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Request {
    pub generation: u64,
    pub ink: Ink,
    pub pixels: u32,
    pub height: u16,
    pub top: usize,
}

struct Job {
    request: Request,
    doc: Document,
    hwnd: isize,
    typing: bool,
}

pub(super) struct Worker {
    pending: Arc<Mutex<Option<Job>>>,
    wake: SyncSender<()>,
    pub replies: Receiver<(Request, Option<Frame>)>,
}

impl Worker {
    pub fn new() -> Option<Self> {
        let pending = Arc::new(Mutex::new(None::<Job>));
        let inbox = pending.clone();
        let (wake, jobs) = mpsc::sync_channel(1);
        let (answers, replies) = mpsc::channel();
        std::thread::Builder::new()
            .name("markdown".into())
            .spawn(move || {
                let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                let mut cache = None;
                'worker: while let Ok(()) = jobs.recv() {
                    let Some(mut job) = inbox.lock().unwrap().take() else { continue };
                    // A burst of keystrokes costs just one layout. Scrolling doesn't wait.
                    while job.typing {
                        match jobs.recv_timeout(Duration::from_millis(80)) {
                            Ok(()) => {
                                if let Some(next) = inbox.lock().unwrap().take() {
                                    job = next;
                                }
                            }
                            Err(RecvTimeoutError::Disconnected) => break 'worker,
                            Err(RecvTimeoutError::Timeout) => break,
                        }
                    }
                    let result = initialized.then(|| render(&mut cache, &job)).flatten();
                    if inbox.lock().unwrap().is_some() {
                        continue;
                    }
                    if answers.send((job.request, result)).is_err() {
                        break;
                    }
                    crate::frame::wake(job.hwnd);
                }
                drop(cache);
                if initialized {
                    unsafe { CoUninitialize() };
                }
            })
            .ok()?;
        Some(Self { pending, wake, replies })
    }

    pub fn submit(&self, request: Request, doc: &Document, hwnd: isize, typing: bool) -> bool {
        // Keep just one pending snapshot even if a page includes a large local image.
        *self.pending.lock().unwrap() = Some(Job { request, doc: doc.snapshot(), hwnd, typing });
        !matches!(self.wake.try_send(()), Err(TrySendError::Disconnected(())))
    }
}

pub(super) struct Glyph {
    pub area: Rect,
    pub file: Range<usize>,
    pub bytes: Range<usize>,
    pub link: Option<Arc<str>>,
}

pub(super) struct Sheet {
    pub index: usize,
    pub top: f32,
    pub height: f32,
    pub picture: Arc<Picture>,
    pub text: String,
    pub glyphs: Vec<Glyph>,
    pub span: Range<usize>,
}

pub(super) struct Frame {
    pub pages: Vec<Arc<Sheet>>,
    pub offset: f32,
    pub last: bool,
}

struct PageMap {
    top: f32,
    height: f32,
    offsets: Vec<usize>,
}

struct Cache {
    request: Request,
    slice: Range<usize>,
    source: String,
    offsets: Vec<usize>,
    cursor: usize,
    document: Markdown,
    pages: Vec<PageMap>,
    recent: VecDeque<Arc<Sheet>>,
    finished: bool,
}

impl Cache {
    fn new(job: &Job) -> Option<Self> {
        let Job { doc, request, .. } = job;
        let top = request.top;
        let start = if top < 8192 { 0 } else { doc.nearby_start(top.saturating_sub(2048), 1536) };
        let end = doc.boundary((top + 32 * 1024).min(doc.len()));
        let mut source = String::new();
        let mut offsets = vec![start];
        let bytes = doc.bytes(start..end);
        let mut at = 0;
        while at < bytes.len() {
            let (ch, n) = doc.encoding().scalar(&bytes[at..]);
            source.push(ch);
            offsets.resize(source.len(), start + at);
            at += n;
            offsets.push(start + at);
        }
        let mut plain = String::new();
        let mut mapped = Vec::new();
        let mut trace = |text: &str, span: Range<usize>| {
            plain.push_str(text);
            if let Some(pos) = source[span.clone()].find(text) {
                let i = span.start + pos;
                mapped.extend_from_slice(&offsets[i..i + text.len()]);
            } else {
                // Entities, task marks and escaped punctuation are single source tokens.
                mapped.resize(plain.len(), offsets[span.start]);
            }
        };
        let document = Markdown::tracked(&source, doc.path()?, request.ink, request.height as f32, &mut trace).ok()?;
        mapped.push(end);
        Some(Self {
            request: *request,
            slice: start..end,
            source: plain,
            offsets: mapped,
            cursor: 0,
            document,
            pages: Vec::new(),
            recent: VecDeque::new(),
            finished: false,
        })
    }

    fn covers(&self, request: Request, len: usize) -> bool {
        let Range { start, end } = self.slice;
        Request { top: request.top, ..self.request } == request
            && (start == 0 || start + 512 < request.top)
            && (end == len || request.top + 8192 < end)
    }

    fn ensure(&mut self, index: usize) -> bool {
        while self.pages.len() <= index {
            let Some((text, (_, height))) = self.document.page(self.pages.len()) else {
                self.finished = true;
                return false;
            };
            let top = self.pages.last().map_or(0., |p| p.top + p.height);
            let offsets = anchors(&self.source, &self.offsets, &mut self.cursor, text);
            self.pages.push(PageMap { top, height, offsets });
        }
        true
    }

    fn sheet(&mut self, index: usize) -> Option<Arc<Sheet>> {
        if let Some(page) = self.recent.iter().find(|p| p.index == index) {
            return Some(page.clone());
        }
        let info = self.pages.get(index)?;
        let (text, _) = self.document.page(index)?;
        let text = text.to_owned();
        let span = info.offsets[0]..*info.offsets.last()?;
        let glyphs = self
            .document
            .hits(index)
            .into_iter()
            .map(|hit| {
                let r = hit.area;
                Glyph {
                    area: Rect::new(r.x, info.top + r.y, r.w, r.h),
                    file: info.offsets[hit.bytes.start]..info.offsets[hit.bytes.end],
                    bytes: hit.bytes,
                    link: hit.link,
                }
            })
            .collect();
        let picture = Arc::new(self.document.draw(index, self.request.pixels)?);
        let page = Arc::new(Sheet { index, top: info.top, height: info.height, picture, text, glyphs, span });
        self.recent.push_back(page.clone());
        while self.recent.len() > 4
            || (self.recent.len() > 1 && self.recent.iter().map(|p| p.picture.pixels.len()).sum::<usize>() > 48 << 20)
        {
            self.recent.pop_front();
        }
        Some(page)
    }
}

// The raw file is the common coordinate space for search, the source pane and the
// scrollbar. Omitted punctuation and generated bullets aren't editable characters.
fn anchors(source: &str, file: &[usize], cursor: &mut usize, text: &str) -> Vec<usize> {
    let mut result = Vec::with_capacity(text.len() + 1);
    for (i, ch) in text.char_indices() {
        let tail = &source[*cursor..];
        let n = tail.floor_char_boundary(256.min(tail.len()));
        let matched = if tail.starts_with(ch) {
            Some(0)
        } else if ch.is_whitespace() {
            tail.starts_with(char::is_whitespace).then_some(0)
        } else if matches!(ch, '☐' | '☑' | '•' | '.') || ch.is_ascii_digit() && !tail.starts_with(char::is_whitespace) {
            None
        } else {
            tail[..n].find(ch)
        };
        if let Some(skip) = matched {
            *cursor += skip;
        }
        result.resize(i + ch.len_utf8(), file[*cursor]);
        if matched.is_some() {
            *cursor += source[*cursor..].chars().next().map_or(0, char::len_utf8);
        }
    }
    result.push(file[*cursor]);
    result
}

fn render(cache: &mut Option<Cache>, job: &Job) -> Option<Frame> {
    let request = job.request;
    if !cache.as_ref().is_some_and(|c| c.covers(request, job.doc.len())) {
        *cache = Cache::new(job);
    }
    let cache = cache.as_mut()?;
    let mut index = 0;
    while cache.ensure(index) && *cache.pages[index].offsets.last()? <= request.top && request.top != 0 {
        if !cache.ensure(index + 1) {
            break;
        }
        index += 1;
    }
    let current = cache.sheet(index)?;
    let mut offset = if request.top == 0 {
        0.
    } else {
        current.glyphs.iter().find(|g| g.file.end > request.top).map_or(current.top, |g| (g.area.y - 5.).max(current.top))
    };
    let mut pages = Vec::new();
    if index > 0 {
        pages.push(cache.sheet(index - 1)?);
    }
    pages.push(current);
    while pages.last()?.top + pages.last()?.height < offset + request.height as f32 * 1.25 && cache.ensure(index + 1) {
        index += 1;
        pages.push(cache.sheet(index)?);
    }
    let last = cache.finished && index + 1 == cache.pages.len() && *cache.offsets.last()? == job.doc.len();
    if last {
        offset = offset.min((pages.last()?.top + pages.last()?.height - request.height as f32).max(0.));
    }
    Some(Frame { pages, offset, last })
}
