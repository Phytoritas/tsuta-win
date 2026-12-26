//! A window owns a locked journal file. Reopening a window claims only
//! journals with no owner, and keeps the old one until a replacement is durable.
use super::document::{Document, Draft};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::PathBuf;

#[derive(Serialize, Deserialize)]
struct State {
    tabs: Vec<Draft>,
    active: usize,
}

pub struct Journal {
    path: PathBuf,
    _lock: File,
    claimed: Vec<(PathBuf, File)>,
    unavailable: Vec<Draft>,
}

fn claim(path: &std::path::Path) -> io::Result<File> {
    let file = File::options().read(true).write(true).create(true).truncate(false).open(path.with_extension("lock"))?;
    file.try_lock().map_err(io::Error::from)?;
    Ok(file)
}

impl Journal {
    pub fn new() -> io::Result<Self> {
        let folder = crate::frame::home().ok_or(io::ErrorKind::NotFound)?.join("Notepad");
        Self::in_folder(folder)
    }

    pub(super) fn in_folder(folder: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&folder)?;
        let id = std::process::id();
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let path = folder.join(format!("tabs-{id}-{time}.json"));
        let lock = claim(&path)?;
        Ok(Self { path, _lock: lock, claimed: Vec::new(), unavailable: Vec::new() })
    }

    pub fn reopen(&mut self, tabs: &mut Vec<Document>, active: &mut usize) -> io::Result<()> {
        let mut error = None;
        let Some(folder) = self.path.parent() else { return Ok(()) };
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            if !path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("tabs-"))
                || path.extension().is_none_or(|e| e != "json")
            {
                continue;
            }
            let Ok(lock) = claim(&path) else { continue };
            let read = || -> io::Result<State> { Ok(serde_json::from_reader(std::io::BufReader::new(File::open(&path)?))?) };
            match read() {
                Ok(state) => {
                    // An unplugged drive or a changed source must not prevent
                    // recovery of other tabs in the same window.
                    for (index, draft) in state.tabs.into_iter().enumerate() {
                        match Document::restore(draft.clone()) {
                            Ok(doc) => {
                                if index == state.active {
                                    *active = tabs.len();
                                }
                                tabs.push(doc);
                            }
                            Err(e) => {
                                self.unavailable.push(draft);
                                error = Some(e);
                            }
                        }
                    }
                    self.claimed.push((path, lock));
                }
                Err(e) => error = Some(e),
            }
        }
        error.map_or(Ok(()), Err)
    }

    pub fn write(&mut self, tabs: &[Document], active: usize) -> io::Result<()> {
        let temp = self.path.with_extension("partial");
        let state = State { tabs: tabs.iter().map(Document::draft).chain(self.unavailable.iter().cloned()).collect(), active };
        let file = File::create(&temp)?;
        let mut out = std::io::BufWriter::new(file);
        serde_json::to_writer(&mut out, &state)?;
        out.flush()?;
        out.get_ref().sync_all()?;
        drop(out);
        fs::rename(temp, &self.path)?;
        for (path, lock) in self.claimed.drain(..) {
            let _ = fs::remove_file(&path);
            drop(lock);
            let _ = fs::remove_file(path.with_extension("lock"));
        }
        Ok(())
    }
}
