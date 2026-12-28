//! Resolve only the visible slice. Shell icon providers can stall, so they
//! never run on the window or sampling thread. A scroll queues at most one batch.
use super::sample::filetime;
use super::table::Row;
use crate::frame::{image_path, wake};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender};
use trellis_documents::api::Picture;
use tsuta_shell::system::programs::Id;
use tsuta_shell::windows::{Program, icon_of};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};
use windows::core::{Owned, PWSTR, w};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Source {
    Process(Id),
    Startup(Arc<Program>),
}

type Image = Option<Arc<Picture>>;
type Batch = Vec<(Source, Image)>;
const BATCH: usize = 8;

fn tool_id(pid: u32) -> Option<String> {
    let mut after = None;
    while let Ok(hwnd) = unsafe { FindWindowExW(None, after, w!("TsutaTools"), None) } {
        after = Some(hwnd);
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
        if owner == pid {
            return Program::of(hwnd).app_id;
        }
    }
    None
}

fn program(id: Id) -> Option<Program> {
    let handle = unsafe { Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id.pid).ok()?) };
    let (mut started, mut ended, mut kernel, mut user) = Default::default();
    unsafe { GetProcessTimes(*handle, &mut started, &mut ended, &mut kernel, &mut user) }.ok()?;
    if filetime(started) != id.started {
        return None;
    }
    let path = image_path(*handle).ok()?;
    let mut name = [0u16; 256];
    let mut count = name.len() as u32;
    let result = unsafe { GetApplicationUserModelId(*handle, &mut count, Some(PWSTR(name.as_mut_ptr()))) };
    let app_id = if result == ERROR_SUCCESS && count > 1 && count as usize <= name.len() {
        Some(String::from_utf16_lossy(&name[..count as usize - 1]))
    } else if path.file_name()?.eq_ignore_ascii_case("tsuta-tools.exe") {
        tool_id(id.pid)
    } else {
        None
    };
    Some(Program::new(Some(path), app_id))
}

fn load(program: &Program) -> Image {
    let picture = program
        .app_id
        .as_ref()
        .and_then(|id| icon_of(format!(r"shell:AppsFolder\{id}"), 40).ok())
        .or_else(|| icon_of(program.path.as_ref()?, 40).ok())?;
    Some(Arc::new(Picture { width: picture.width, height: picture.height, pixels: picture.pixels.to_vec() }))
}

fn resolve(source: &Source, cache: &mut HashMap<Arc<Program>, Image>) -> Image {
    let app = match source {
        Source::Process(id) => Arc::new(program(*id)?),
        Source::Startup(app) => app.clone(),
    };
    if cache.len() >= 192 {
        cache.clear();
    }
    cache.entry(app).or_insert_with_key(|program| load(program)).clone()
}

struct Worker {
    requests: SyncSender<Vec<Source>>,
    results: Receiver<Batch>,
    busy: bool,
}

impl Worker {
    fn start(hwnd: isize) -> Option<Self> {
        let (requests, read) = mpsc::sync_channel::<Vec<Source>>(1);
        let (post, results) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("task icons".into())
            .spawn(move || {
                let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
                let entered = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                let mut cache = HashMap::new();
                while let Ok(batch) = read.recv() {
                    let reply = batch
                        .into_iter()
                        .map(|source| {
                            let image = resolve(&source, &mut cache);
                            (source, image)
                        })
                        .collect();
                    if post.send(reply).is_err() {
                        break;
                    }
                    wake(hwnd);
                }
                if entered {
                    unsafe { CoUninitialize() };
                }
            })
            .ok()?;
        Some(Self { requests, results, busy: false })
    }
}

#[derive(Default)]
pub(super) struct Icons {
    images: HashMap<Source, Image>,
    worker: Option<Worker>,
}

impl Icons {
    pub fn get(&self, source: &Source) -> Option<&Arc<Picture>> {
        self.images.get(source)?.as_ref()
    }

    pub fn visible(&mut self, hwnd: HWND, rows: &[Row]) {
        if hwnd.0.is_null() {
            return;
        }
        if let Some(worker) = &mut self.worker {
            if let Ok(batch) = worker.results.try_recv() {
                if self.images.len() >= 512 {
                    self.images.retain(|source, _| rows.iter().any(|row| row.icon.as_ref() == Some(source)));
                }
                self.images.extend(batch);
                worker.busy = false;
            }
            if worker.busy {
                return;
            }
        }
        let batch = self.missing(rows);
        if !batch.is_empty() {
            if self.worker.is_none() {
                self.worker = Worker::start(hwnd.0 as isize);
            }
            if let Some(worker) = &mut self.worker {
                worker.busy = worker.requests.try_send(batch).is_ok();
            }
        }
    }

    pub fn missing(&self, rows: &[Row]) -> Vec<Source> {
        let mut batch = Vec::new();
        for source in rows.iter().filter_map(|row| row.icon.as_ref()) {
            if !self.images.contains_key(source) && !batch.contains(source) {
                batch.push(source.clone());
                if batch.len() == BATCH {
                    break;
                }
            }
        }
        batch
    }
}

#[cfg(test)]
pub(super) fn check_child(id: Id) {
    // Invoked only in the existing disposable-runner process fixture.
    let worker = Worker::start(0).unwrap();
    let reused = Id { started: id.started + 1, ..id };
    worker.requests.send(vec![Source::Process(id), Source::Process(reused)]).unwrap();
    let batch = worker.results.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    let picture = batch[0].1.as_ref().expect("executable icon");
    assert!(picture.width > 0 && picture.height > 0);
    assert_eq!(picture.pixels.len(), picture.width as usize * picture.height as usize * 4);
    assert!(picture.pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 0));
    assert!(batch[1].1.is_none());
}
