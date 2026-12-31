//! Read side of Trellis. See [`api`] for the contract.

pub mod api;
pub use scan::{is_wsl, named};

use api::*;
mod drives;
mod folder;
mod gate;
mod gather;
mod host;
mod images;
mod inside;
mod name;
mod pages;
mod preview;
pub mod properties;
mod scan;
mod stream;
mod text;

// windows::implement looks up generated bindings by this absolute name.
extern crate self as windows_core;
use windows::core::*;
mod thumbnails;
mod tree;
mod weights;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

type Sink = Arc<dyn Fn(FilesEvent) + Send + Sync>;
fn worker(name: &str, run: impl FnOnce() + Send + 'static) {
    // Detached threads unwind independently. No joining on a UI caller.
    let _ = std::thread::Builder::new()
        .name(format!("trellis-{name}"))
        .spawn(run);
}

#[derive(Default)]
struct State {
    gate: Arc<gate::Gate>,
    next: AtomicU64,
    search: tree::Slot,
    weigh: tree::Slot,
    preview: tree::Slot,
    reads: preview::Reads,
    pages: Arc<pages::Controller>,
    thumbnails: thumbnails::Thumbnails,
    drives: OnceLock<drives::Controller>,
    folders: Mutex<HashMap<FolderId, folder::Handle>>,
}

/// Handle to the read engine. Cheap to clone and usable from any thread.
#[derive(Clone)]
pub struct Files {
    state: Arc<State>,
    sink: Sink,
}

impl Files {
    pub fn start(sink: impl Fn(FilesEvent) + Send + Sync + 'static) -> Files {
        let files = Self {
            state: Arc::default(),
            sink: Arc::new(sink),
        };
        files.refresh_drives();
        files
    }

    /// Suspend all readers and keep each column's last listing until the window returns.
    pub fn rest(&self, resting: bool) {
        if !self.state.gate.rest(resting) {
            return;
        }
        if resting {
            self.cancel_search();
            self.cancel_weigh();
            self.cancel_preview();
            self.state.pages.shutdown();
            self.state
                .thumbnails
                .replace(Vec::new(), self.sink.clone(), self.state.gate.clone());
        } else {
            for h in self.state.folders.lock().unwrap().values() {
                h.resume()
            }
            self.refresh_drives();
        }
    }
    /// Reads the drives again, for example after Windows reported a device change.
    pub fn refresh_drives(&self) {
        if self.state.gate.resting() {
            return;
        }
        self.state
            .drives
            .get_or_init(|| drives::Controller::start(self.sink.clone()))
            .all();
    }

    /// Refreshes the space and metadata of a listed drive without waking other volumes.
    pub fn refresh_drive(&self, letter: char) {
        if self.state.gate.resting() {
            return;
        }
        if let Some(drives) = self.state.drives.get() {
            drives.one(letter);
        }
    }

    /// Lists a folder and keeps watching it until [`Files::close_folder`].
    pub fn open_folder(&self, path: &Path, view: FolderView) -> FolderId {
        let id = FolderId(self.state.next.fetch_add(1, Ordering::Relaxed) + 1);
        let mut folders = self.state.folders.lock().unwrap();
        let h = folder::open(
            self.sink.clone(),
            id,
            path.to_owned(),
            view,
            self.state.gate.clone(),
        );
        folders.insert(id, h);
        id
    }

    /// Sorts or filters an open folder again without reading the disk again.
    pub fn change_view(&self, id: FolderId, view: FolderView) {
        if let Some(h) = self.state.folders.lock().unwrap().get(&id) {
            h.send(folder::Command::View(view));
        }
    }

    pub fn refresh_folder(&self, id: FolderId) {
        if let Some(h) = self.state.folders.lock().unwrap().get(&id) {
            h.send(folder::Command::Refresh);
        }
    }

    /// Only these columns are in sight in the foreground window. Other columns
    /// still follow changes, but can merge longer bursts before reading again.
    pub fn set_visible_folders(&self, visible: &[FolderId]) {
        for (id, handle) in self.state.folders.lock().unwrap().iter_mut() {
            handle.set_visible(visible.contains(id));
        }
    }

    pub fn close_folder(&self, id: FolderId) {
        self.state.folders.lock().unwrap().remove(&id);
    }

    /// Closes every handle this engine holds at or below the path (watches, previews, thumbnails, search)
    /// and returns once they are closed or after a short limit. Called from engine threads of
    /// trellis-actions right before an item is renamed, moved, replaced or deleted. Never called on the window thread.
    /// Watching starts again by itself soon afterwards, on the same path if it still exists.
    pub fn release_below(&self, path: &Path) {
        self.state.gate.release(path);
    }

    /// The thumbnails now on screen, most important first. Work that is no longer wanted is dropped.
    pub fn show_thumbnails(&self, wanted: Vec<ThumbnailKey>) {
        if self.state.gate.resting() {
            return;
        }
        self.state
            .thumbnails
            .replace(wanted, self.sink.clone(), self.state.gate.clone());
    }

    /// Starts a preview and drops the previous one. `edge` is the longest side in physical pixels.
    pub fn preview(&self, path: &Path, edge: u32) -> PreviewId {
        let ticket = self.state.preview.replace();
        let pages = self.state.pages.clone();
        pages.wake(Some(PreviewId(ticket.id)));
        let id = PreviewId(ticket.id);
        if self.state.gate.resting() {
            return id;
        }
        let sink = self.sink.clone();
        let file = path.to_owned();
        let gate = self.state.gate.clone();
        self.state.reads.submit(path, move || {
            preview::run(file, edge, ticket, sink, gate, pages)
        });
        id
    }

    pub fn cancel_preview(&self) {
        self.state.preview.cancel();
        self.state.pages.wake(None);
    }

    /// Finds names that contain every word of `text`, below `root`. Drops the previous search.
    pub fn search(&self, root: &Path, text: &str, show_hidden: bool) -> SearchId {
        let ticket = self.state.search.replace();
        let id = SearchId(ticket.id);
        if self.state.gate.resting() {
            return id;
        }
        let sink = self.sink.clone();
        let root = root.to_owned();
        let text = text.to_owned();
        let gate = self.state.gate.clone();
        worker("search", move || {
            name::run(root, text, show_hidden, ticket, sink, gate)
        });
        id
    }

    /// Reports the given files and folders like a search that found them. Drops the previous search.
    pub fn gather(&self, paths: Vec<PathBuf>) -> SearchId {
        let ticket = self.state.search.replace();
        let id = SearchId(ticket.id);
        if self.state.gate.resting() {
            return id;
        }
        let sink = self.sink.clone();
        let gate = self.state.gate.clone();
        worker("gather", move || gather::run(paths, ticket, gate, sink));
        id
    }

    /// Replace the visible page set, in descending priority, for this preview.
    pub fn show_pages(&self, id: PreviewId, wanted: Vec<PageKey>) {
        self.state.pages.show(id, wanted)
    }
    /// Colours for subsequently opened transparent documents.
    pub fn set_ink(&self, ink: Ink) {
        self.state.pages.set_ink(ink)
    }
    /// Stream updated totals for direct subfolders, and under an empty name what lies in the folder itself, so that
    /// all of them together are the whole folder. Replaces the previous calculation.
    pub fn weigh(&self, folder: &Path) -> WeighId {
        let ticket = self.state.weigh.replace();
        let id = WeighId(ticket.id);
        if !self.state.gate.resting() {
            let (sink, gate, folder) = (
                self.sink.clone(),
                self.state.gate.clone(),
                folder.to_owned(),
            );
            worker("weights", move || weights::run(folder, ticket, sink, gate));
        }
        id
    }
    pub fn cancel_weigh(&self) {
        self.state.weigh.cancel();
    }
    /// Search for a phrase in file contents. Shares the name-search and gather slot. Pages are counted for the
    /// current ink.
    pub fn search_inside(&self, root: &Path, text: &str, show_hidden: bool) -> SearchId {
        let ticket = self.state.search.replace();
        let id = SearchId(ticket.id);
        if !self.state.gate.resting() {
            let (sink, gate, root, text) = (
                self.sink.clone(),
                self.state.gate.clone(),
                root.to_owned(),
                text.to_owned(),
            );
            let ink = self.state.pages.ink();
            worker("inside", move || {
                inside::run(root, text, show_hidden, ink, ticket, sink, gate)
            });
        }
        id
    }
    pub fn cancel_search(&self) {
        self.state.search.cancel();
    }
}

#[cfg(test)]
mod tests;

pub use host::{keep_shell_apart, serve_pages};
pub use inside::content_reader;
