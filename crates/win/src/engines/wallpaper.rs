//! One record survives every change of scene, including a restart and a monitor coming back.

mod desktop;

use super::personal::{self, Result, allowed, save};
use crate::assets;
use crate::scenery::Scene;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::UI::Shell::DWPOS_FILL;

/// Belongs to the names of the files. A higher number replaces the ones of an earlier version.
const PICTURES: u32 = 2;

#[derive(Clone, Debug)]
struct Monitor {
    id: String,
    width: u32,
    height: u32,
    path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Slideshow {
    items: Vec<String>,
    options: i32,
    milliseconds: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Style {
    position: i32,
    colour: u32,
    slideshow: Option<Slideshow>,
}

trait Desktop {
    fn monitors(&self) -> Result<Vec<Monitor>>;
    fn style(&self) -> Result<Style>;
    fn set(&mut self, id: &str, path: &Path) -> Result<()>;
    fn position(&mut self, position: i32) -> Result<()>;
    fn colour(&mut self, colour: u32) -> Result<()>;
    fn slideshow(&mut self, show: &Slideshow) -> Result<()>;
}

#[derive(Clone, Serialize, Deserialize)]
struct Picture {
    path: PathBuf,
    copy: PathBuf,
}

/// Files made for a change that has not reached the record yet.
#[derive(Default)]
struct Preparing(Vec<PathBuf>);

impl Drop for Preparing {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

impl Picture {
    fn keep(folder: &Path, path: &Path, preparing: &mut Preparing) -> Result<Self> {
        let mut copy = PathBuf::new();
        if !path.as_os_str().is_empty() {
            for number in 0.. {
                copy = folder.join(format!("previous-{number}"));
                if let Some(extension) = path.extension() {
                    copy.set_extension(extension);
                }
                if !copy.try_exists()? {
                    break;
                }
            }
            preparing.0.push(copy.clone());
            fs::copy(path, &copy)?;
        }
        Ok(Self { path: path.to_owned(), copy })
    }

    fn usable(&self) -> &Path {
        if self.path.is_file() { &self.path } else { &self.copy }
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    style: Style,
    before: BTreeMap<String, Picture>,
    made: Vec<PathBuf>,
    restoring: bool,
    changed: bool,
    applying: bool,
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

fn in_use(path: &Path, monitors: &[Monitor]) -> bool {
    monitors.iter().any(|monitor| same(&monitor.path, path))
}

fn discard(path: &Path, folder: &Path, prefix: &str) {
    if path.parent() == Some(folder) && path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(prefix)) {
        let _ = fs::remove_file(path);
    }
}

impl Record {
    fn ours(&self, path: &Path) -> bool {
        self.made.iter().any(|made| same(made, path))
    }

    fn complete(&self, monitors: &[Monitor]) -> bool {
        self.before.keys().all(|id| monitors.iter().any(|monitor| monitor.id == *id))
    }

    fn tidy(&mut self, folder: &Path, monitors: &[Monitor]) {
        if self.complete(monitors) {
            self.made.retain(|made| {
                if in_use(made, monitors) {
                    return true;
                }
                discard(made, folder, "scene-");
                false
            });
        }
    }

    fn show(&mut self, desk: &mut impl Desktop, monitors: &[Monitor], scene: Scene, file: &Path, folder: &Path) -> Result<bool> {
        if self.restoring || monitors.iter().any(|m| self.before.contains_key(&m.id) && !self.ours(&m.path)) {
            return Ok(false);
        }
        let mut preparing = Preparing::default();
        let mut wanted = Vec::new();
        let mut new = false;
        for monitor in monitors.iter().filter(|m| m.width > 0 && m.height > 0) {
            let (width, height) = (monitor.width, monitor.height);
            let kind = if assets::exact(scene, width, height).is_some() { "jpg" } else { "png" };
            let path = folder.join(format!("scene-{scene:?}-{width}x{height}-{PICTURES}.{kind}"));
            if !path.try_exists()? {
                preparing.0.push(path.with_extension("new"));
                desktop::paint(&path, scene, monitor.width, monitor.height)?;
                preparing.0.push(path.clone());
            }
            if !self.before.contains_key(&monitor.id) {
                // Windows sometimes gives a new monitor the picture of an existing one.
                let picture = if self.ours(&monitor.path) {
                    monitors
                        .iter()
                        .filter(|m| same(&monitor.path, &m.path))
                        .find_map(|m| self.before.get(&m.id))
                        .or_else(|| self.before.values().next())
                        .ok_or("no original")?
                        .clone()
                } else {
                    Picture::keep(folder, &monitor.path, &mut preparing)?
                };
                self.before.insert(monitor.id.clone(), picture);
                new = true;
            }
            if !self.ours(&path) {
                self.made.push(path.clone());
                new = true;
            }
            if !same(&path, &monitor.path) {
                wanted.push((monitor, path));
            }
        }
        if new {
            self.applying = !wanted.is_empty();
            save(file, self)?;
        }
        preparing.0.clear();
        if !wanted.is_empty() {
            // Painting a large monitor can take long enough for a user to pick another picture.
            let now = desk.monitors()?;
            if wanted.iter().any(|(m, _)| !now.iter().any(|n| n.id == m.id && same(&n.path, &m.path))) {
                return Ok(false);
            }
            for (monitor, path) in &wanted {
                desk.set(&monitor.id, path)?;
            }
            if desk.style()?.position != DWPOS_FILL.0 {
                desk.position(DWPOS_FILL.0)?;
            }
            let now = desk.monitors()?;
            if wanted.iter().any(|(m, path)| !now.iter().any(|n| n.id == m.id && same(&n.path, path))) {
                return Err("wallpaper did not change".into());
            }
            let count = self.made.len();
            self.tidy(folder, &now);
            if self.applying || self.made.len() != count {
                self.applying = false;
                save(file, self)?;
            }
        }
        Ok(true)
    }

    fn restore(&mut self, desk: &mut impl Desktop, monitors: &[Monitor], file: &Path, folder: &Path) -> Result<()> {
        let current = desk.style()?;
        let resumed = self.restoring
            && self
                .style
                .slideshow
                .as_ref()
                .is_some_and(|show| current.slideshow.as_ref().is_some_and(|now| now.items == show.items));
        if !resumed {
            self.changed |= monitors.iter().filter(|m| self.before.contains_key(&m.id) || m.width > 0).any(|m| {
                !self.ours(&m.path)
                    && self.before.get(&m.id).is_none_or(|old| {
                        (!self.restoring && !self.applying) || (!same(&m.path, &old.path) && !same(&m.path, &old.copy))
                    })
            });
        }
        self.restoring = true;
        save(file, self)?;
        let mut expected = Vec::new();
        if !self.changed
            && let Some(show) = &self.style.slideshow
        {
            if current.slideshow.as_ref() != Some(show) {
                desk.slideshow(show)?;
            }
        } else {
            let mut owned: Vec<_> = monitors.iter().filter(|m| self.ours(&m.path)).collect();
            // A detached display can still have a picture but refuse a change until it returns.
            owned.sort_by_key(|m| m.width == 0 || m.height == 0);
            for monitor in owned {
                let original = self.before.get(&monitor.id).or_else(|| self.before.values().next()).ok_or("no original")?;
                let path = original.usable();
                desk.set(&monitor.id, path)?;
                expected.push((&monitor.id, path));
            }
        }
        // A slideshow, position and colour belong to the whole desktop.
        if !self.changed {
            if current.position != self.style.position {
                desk.position(self.style.position)?;
            }
            if current.colour != self.style.colour {
                desk.colour(self.style.colour)?;
            }
            if desk.style()? != self.style {
                return Err("desktop style not restored".into());
            }
        }
        let now = desk.monitors()?;
        if !self.complete(&now)
            || now.iter().any(|m| self.ours(&m.path))
            || expected.iter().any(|(id, path)| !now.iter().any(|m| &m.id == *id && same(&m.path, path)))
        {
            return Err("wallpaper still in use".into());
        }
        fs::remove_file(file)?;
        self.tidy(folder, &now);
        for old in self.before.values() {
            if !in_use(&old.copy, &now) {
                discard(&old.copy, folder, "previous-");
            }
        }
        Ok(())
    }
}

const RECORD: &str = "wallpaper.json";

/// Seed the very first native frame before the desktop thread starts. Do not
/// open the Windows wallpaper server or write the Explorer restoration record.
pub fn prepare_desktop(home: &Path) {
    let selected = fs::read(home.join(crate::settings::SETTINGS))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<crate::settings::Settings>(&bytes).ok())
        .filter(|s| s.wallpaper)
        .map(|s| assets::original(s.scenery.unwrap_or_default().scene));
    tsuta_shell::desktop::set_scene(selected);
}

pub(super) fn pending(home: &Path) -> bool {
    home.join(RECORD).exists()
}

fn change(desk: &mut impl Desktop, home: &Path, scene: Option<Scene>) -> Result<bool> {
    let file = home.join(RECORD);
    let folder = home.join("wallpaper");
    let mut record: Record = if file.try_exists()? {
        serde_json::from_slice(&fs::read(&file)?)?
    } else {
        if scene.is_none() {
            return Ok(false);
        }
        fs::create_dir_all(&folder)?;
        Record {
            style: desk.style()?,
            before: BTreeMap::new(),
            made: Vec::new(),
            restoring: false,
            changed: false,
            applying: false,
        }
    };
    let monitors = desk.monitors()?;
    if let Some(scene) = scene {
        record.show(desk, &monitors, scene, &file, &folder)
    } else {
        record.restore(desk, &monitors, &file, &folder)?;
        Ok(false)
    }
}

pub(super) fn sync(home: &Path, scene: Option<Scene>) -> Result<bool> {
    if !allowed(true) || (scene.is_none() && !home.join(RECORD).try_exists()?) {
        return Ok(false);
    }
    let changed = change(&mut desktop::open()?, home, scene);
    tsuta_shell::desktop::wallpaper_changed();
    changed
}

fn switch_off(home: &Path) -> Result<()> {
    personal::switch_off(home, "wallpaper")
}

/// The background from before the landscapes, in this size. None for a plain colour. Belongs on a worker.
pub fn former_wallpaper(size: (u32, u32)) -> Option<Arc<trellis_files::api::Picture>> {
    use windows::Win32::System::Com::*;
    let kept = || -> Option<PathBuf> {
        let record: Record = serde_json::from_slice(&fs::read(crate::settings::home().join(RECORD)).ok()?).ok()?;
        record.before.values().next().map(|picture| picture.usable().to_owned())
    };
    let now = || -> Option<PathBuf> {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Some(desktop::open().ok()?.monitors().ok()?.first()?.path.clone())
    };
    let path = kept().or_else(now).filter(|path| !path.as_os_str().is_empty())?;
    assets::decoded(&fs::read(path).ok()?, Some(size)).ok()
}

pub fn forget_wallpaper(home: &Path, trial: bool) -> bool {
    if !allowed(!trial) {
        return true;
    }
    use windows::Win32::System::Com::*;
    let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let off = switch_off(home).is_ok();
    let done = sync(home, None).is_ok() && off;
    if entered {
        unsafe { CoUninitialize() };
    }
    done
}

#[cfg(test)]
mod tests;
