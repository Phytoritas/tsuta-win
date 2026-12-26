use crate::{
    Sink,
    api::*,
    images::{self, Apartment, Decoder},
    scan, text,
    tree::{self, Ticket},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

// A blocked redirector must not consume one thread for every arrow press.
// Keep at most two reads and one replaceable request per drive or UNC share.
type Job = Box<dyn FnOnce() + Send>;
#[derive(Default)]
struct Lane {
    active: usize,
    next: Option<Job>,
}
#[derive(Default)]
pub(crate) struct Reads(Arc<std::sync::Mutex<std::collections::HashMap<Vec<u16>, Lane>>>);
impl Reads {
    pub fn submit(&self, path: &Path, start: impl FnOnce() + Send + 'static) {
        let volume = crate::gather::volume(path);
        {
            let mut all = self.0.lock().unwrap();
            let lane = all.entry(volume.clone()).or_default();
            if lane.active == 2 {
                lane.next = Some(Box::new(start));
                return;
            }
            lane.active += 1;
        }
        let all = self.0.clone();
        crate::worker("preview", move || {
            let mut job: Job = Box::new(start);
            loop {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                let mut all = all.lock().unwrap();
                let lane = all.get_mut(&volume).unwrap();
                if let Some(next) = lane.next.take() {
                    job = next;
                    continue;
                }
                lane.active -= 1;
                if lane.active == 0 {
                    all.remove(&volume);
                }
                return;
            }
        });
    }
}

#[test]
fn a_blocked_volume_only_keeps_the_latest_preview() {
    use std::sync::mpsc::*;
    use std::time::Duration;
    let reads = Reads::default();
    let (reply, rx) = channel();
    let mut unblock = Vec::new();
    for _ in 0..2 {
        let (tx, wait) = channel::<()>();
        unblock.push(tx);
        reads.submit(Path::new(r"S:\old"), move || {
            let _ = wait.recv_timeout(Duration::from_secs(5));
        });
    }
    for id in 0..300 {
        let reply = reply.clone();
        reads.submit(Path::new(r"S:\next"), move || {
            reply.send(id).unwrap();
        });
    }
    reads.submit(Path::new(r"C:\local"), move || {
        reply.send(-1).unwrap();
    });
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(-1));
    drop(unblock);
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(299));
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)),
        Err(RecvTimeoutError::Disconnected)
    );
}

pub(super) fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}
pub(super) fn image(ext: &str) -> bool {
    matches!(
        ext,
        "jpg"
            | "jpeg"
            | "jpe"
            | "jfif"
            | "png"
            | "bmp"
            | "gif"
            | "tiff"
            | "tif"
            | "webp"
            | "heic"
            | "heif"
            | "avif"
            | "ico"
            | "jxr"
            | "dng"
            | "cr2"
            | "nef"
            | "arw"
            | "raw"
    )
}
fn media(ext: &str) -> bool {
    matches!(
        ext,
        "mp4"
            | "mov"
            | "avi"
            | "wmv"
            | "mkv"
            | "m4v"
            | "webm"
            | "mpg"
            | "mpeg"
            | "mp3"
            | "flac"
            | "wav"
            | "m4a"
            | "pdf"
            | "doc"
            | "docx"
            | "docm"
            | "ppt"
            | "pptx"
            | "pptm"
            | "xls"
            | "xlsx"
            | "xlsm"
            | "hwp"
            | "hwpx"
            | "odt"
            | "odp"
            | "ods"
    )
}

pub(crate) fn thumbnail(
    key: &ThumbnailKey,
    lease: &crate::gate::Lease,
    decoder: &mut Decoder,
) -> Thumbnail {
    let path = &key.path;
    if scan::is_wsl(path) {
        return Thumbnail::None;
    }
    let Some(flags) = scan::attributes(path) else {
        return Thumbnail::None;
    };
    let ext = extension(path);
    let cached = scan::offline(flags);
    if flags & windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
        return Thumbnail::None;
    }
    let icon = matches!(ext.as_str(), "exe" | "lnk" | "url" | "scr" | "cpl");
    if icon && !cached {
        return images::shell(path, key.edge, true, false)
            .map(|v| Thumbnail::Icon(Arc::new(v)))
            .unwrap_or(Thumbnail::None);
    }
    if !cached
        && image(&ext)
        && let Some(pic) = decoder
            .open(path, None, lease)
            .and_then(|photo| photo.render(key.edge))
    {
        return Thumbnail::Picture(Arc::new(pic));
    }
    if lease.cancelled() {
        return Thumbnail::None;
    }
    images::shell(path, key.edge, false, cached)
        .map(|v| Thumbnail::Picture(Arc::new(v)))
        .unwrap_or(Thumbnail::None)
}

pub(crate) fn run(
    path: PathBuf,
    edge: u32,
    ticket: Ticket,
    sink: Sink,
    gate: Arc<crate::gate::Gate>,
    pages: Arc<crate::pages::Controller>,
) {
    if !ticket.current() {
        return;
    }
    let lease = loop {
        match gate.enter(&path, None) {
            Ok(l) => break l,
            Err(_) if gate.resting() => return,
            Err(t) => std::thread::sleep(
                t.saturating_duration_since(std::time::Instant::now())
                    .min(std::time::Duration::from_millis(25)),
            ),
        }
        if !ticket.current() {
            return;
        }
    };
    let _apartment = Apartment::enter();
    let meta = scan::attributes(&path);
    let attributes = meta.unwrap_or_default();
    let folder = attributes & windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    let cached = scan::offline(attributes);
    let ext = extension(&path);
    let mut facts = Facts {
        type_name: images::type_name(&path, attributes),
        ..Default::default()
    };
    let local = meta.is_some() && !cached && !folder;
    let document = local
        && (trellis_documents::supports(&ext)
            || (!image(&ext) && trellis_documents::has_filter(&ext)));
    if local && !document && (image(&ext) || media(&ext)) {
        images::properties(&path, &mut facts);
    }
    if !ticket.current() || lease.cancelled() {
        return;
    }
    let photo = if local && image(&ext) {
        Decoder::default().open(&path, Some(&mut facts), &lease)
    } else {
        None
    };
    let emit = |body| {
        if ticket.current() {
            sink(FilesEvent::Preview {
                id: PreviewId(ticket.id),
                preview: Preview {
                    path: path.clone(),
                    facts: facts.clone(),
                    body,
                },
            });
        }
    };
    emit(PreviewBody::Loading);
    if !ticket.current() {
        return;
    }
    if lease.cancelled() || meta.is_none() {
        emit(PreviewBody::None);
        return;
    }
    if document {
        let loaded = crate::pages::read(&path, &lease, &ticket);
        drop(lease);
        match loaded {
            Ok((stamp, bytes)) => pages.open(crate::pages::Input {
                gate,
                stamp,
                bytes: Arc::new(bytes),
                sink,
                ticket,
                facts,
                edge,
            }),
            Err(reason) => emit(PreviewBody::Message(reason.into())),
        }
        return;
    }
    if folder && !cached {
        drop(lease);
        tree::totals(path.clone(), &ticket, &gate, emit);
        return;
    }
    if let Some(pic) = photo.and_then(|p| p.render(edge)) {
        emit(PreviewBody::Picture(Arc::new(pic)));
        return;
    }
    if !ticket.current() {
        return;
    }
    if lease.cancelled() {
        emit(PreviewBody::None);
        return;
    }
    if local
        && !image(&ext)
        && !media(&ext)
        && !matches!(
            ext.as_str(),
            "exe" | "lnk" | "dll" | "sys" | "zip" | "rar" | "7z"
        )
        && let Some(body) = text::read(&path)
    {
        emit(body);
        return;
    }
    if !ticket.current() {
        return;
    }
    if lease.cancelled() {
        emit(PreviewBody::None);
        return;
    }
    if let Some(pic) = images::shell(&path, edge, false, cached) {
        emit(PreviewBody::Picture(Arc::new(pic)));
    } else if !cached
        && ticket.current()
        && let Some(icon) = images::shell(&path, edge, true, false)
    {
        emit(PreviewBody::Icon(Arc::new(icon)));
    } else {
        emit(PreviewBody::None);
    }
}
