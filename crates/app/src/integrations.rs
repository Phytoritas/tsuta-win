//! Places and programs discovered on workers. The UI uses a snapshot and the
//! same commands for mouse, keyboard and accessibility.
mod colour;
mod menu;

use crate::app::{App, Command, Target};
use crate::engine::Event;
use crate::geometry::Point;
use crate::icons::Icon;
use crate::model::same_path;
use crate::system::{self, devices, places};
use std::path::{Path, PathBuf};
use trellis_words::words;
use tsuta_ui::emblems::Tone;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Cloud(usize),
    Device(usize),
    Linux(usize),
}

impl Place {
    pub fn sign(self) -> Icon {
        match self {
            Self::Cloud(_) => Icon::CloudDrive,
            Self::Device(_) => Icon::Phone,
            Self::Linux(_) => Icon::Terminal,
        }
    }
}

#[derive(Debug)]
pub enum Reply {
    Places(places::Places),
    Bin(Option<bool>),
    Documents(u64, Vec<(String, Option<std::sync::Arc<trellis_files::api::Picture>>)>),
    Devices(Vec<devices::Device>),
    LaunchFailed,
    DeviceFailed,
    Colours(u64, Vec<(PathBuf, Option<Tone>)>),
    Changed(usize),
}

#[derive(Default)]
pub struct Integrations {
    pub places: Option<places::Places>,
    pub devices: Vec<devices::Device>,
    reading: bool,
    reading_devices: bool,
    reading_bin: bool,
    bin_again: bool,
    again: bool,
    colours: colour::Colours,
}

impl Integrations {
    pub fn folder(&self, item: Place) -> Option<PathBuf> {
        let places = self.places.as_ref()?;
        match item {
            Place::Linux(i) => Some(places::distribution(places.distributions.get(i)?)),
            Place::Cloud(i) => places.clouds.get(i).cloned(),
            Place::Device(_) => None,
        }
    }

    pub fn name(&self, item: Place) -> Option<String> {
        match item {
            Place::Cloud(_) => {
                let folder = self.folder(item)?;
                Some(folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned())
            }
            Place::Device(i) => Some(self.devices.get(i)?.name.clone()),
            Place::Linux(i) => self.places.as_ref()?.distributions.get(i).cloned(),
        }
    }
}

impl App {
    pub(crate) fn read_places(&mut self) {
        if self.hidden || system::trial() {
            return;
        }
        self.read_devices();
        if !self.integrations.reading {
            self.integrations.reading = self.engine.ask(|results| results.push(Event::Windows(Reply::Places(places::read()))));
        }
    }

    pub(crate) fn read_devices(&mut self) {
        if self.choosing.is_some() || self.hidden || system::trial() {
            return;
        }
        if self.integrations.reading_devices {
            self.integrations.again = true;
        } else {
            self.integrations.reading_devices =
                self.engine.ask(|results| results.push(Event::Windows(Reply::Devices(devices::read()))));
        }
    }

    pub(crate) fn read_bin(&mut self) {
        if self.hidden || system::trial() || self.integrations.places.is_none() {
            return;
        }
        if self.integrations.reading_bin {
            self.integrations.bin_again = true;
        } else {
            self.integrations.reading_bin = self.engine.ask(|results| {
                let full = tsuta_shell::session::Bin::read().ok().map(|bin| bin.items > 0);
                results.push(Event::Windows(Reply::Bin(full)));
            });
        }
    }

    pub(crate) fn windows_result(&mut self, result: Reply) {
        if matches!(result, Reply::Places(_) | Reply::Devices(_)) {
            // A just-connected device can change the indices under the pointer.
            self.press.take_if(|p| matches!(p.target, Target::Place(_)));
            self.menu.take_if(|m| m.entries.iter().any(|e| matches!(e.command, Command::Visit(_))));
        }
        match result {
            Reply::Bin(full) => {
                self.integrations.reading_bin = false;
                if let (Some(places), Some(full)) = (&mut self.integrations.places, full) {
                    self.dirty |= places.bin_full != full;
                    places.bin_full = full;
                }
                if std::mem::take(&mut self.integrations.bin_again) {
                    self.read_bin();
                }
            }
            Reply::Documents(generation, entries) => self.integrations.colours.documents(generation, entries),
            Reply::Places(places) => {
                self.integrations.reading = false;
                self.integrations.places = Some(places);
            }
            Reply::Devices(devices) => {
                self.integrations.devices = devices;
                self.integrations.reading_devices = false;
                if std::mem::take(&mut self.integrations.again) {
                    self.read_devices();
                }
            }
            Reply::LaunchFailed => self.say(words().launch_failed, None, true),
            Reply::DeviceFailed => self.say(words().device_failed, None, true),
            Reply::Colours(generation, items) => self.integrations.colours.received(generation, items),
            Reply::Changed(failed) => {
                self.reset_colours();
                for column in self.tab().panes.iter().flat_map(|p| &p.columns) {
                    if !trellis_files::is_wsl(&column.path) {
                        self.engine.files.refresh_folder(column.id);
                    }
                }
                if failed > 0 {
                    self.say((words().colour_failed)(failed), None, true);
                }
            }
        }
    }

    pub(crate) fn extra_places(&self) -> (Vec<Place>, Vec<Place>) {
        let mut locations = Vec::new();
        let mut linux = Vec::new();
        if let Some(places) = &self.integrations.places {
            for (i, path) in places.clouds.iter().enumerate() {
                let favorite = self.settings.favorites.iter().any(|f| same_path(Path::new(&f.path), path));
                let drive =
                    self.drives.iter().any(|d| same_path(&d.root, path) || d.target.as_ref().is_some_and(|p| same_path(p, path)));
                let recent = self.choosing.as_ref().is_some_and(|c| c.recent.iter().any(|p| same_path(p, path)));
                if !favorite && !drive && !recent {
                    locations.push(Place::Cloud(i));
                }
            }
            linux.extend((0..places.distributions.len()).map(Place::Linux));
        }
        if self.choosing.is_none() {
            locations.extend((0..self.integrations.devices.len()).map(Place::Device));
        }
        (locations, linux)
    }

    pub(crate) fn visit(&mut self, item: Place) {
        if let Some(folder) = self.integrations.folder(item) {
            let pane = self.tab().active;
            self.go_to(pane, &folder, &folder, false);
        } else if let Place::Device(i) = item
            && self.choosing.is_none()
            && let Some(device) = self.integrations.devices.get(i)
        {
            let parsing = device.parsing.clone();
            self.launch(Reply::DeviceFailed, move || devices::open(&parsing));
        }
    }

    pub(crate) fn places_menu(&mut self) -> bool {
        let (locations, linux) = self.extra_places();
        let mut entries: Vec<_> = locations
            .into_iter()
            .chain(linux)
            .filter_map(|item| {
                let name = self.integrations.name(item)?;
                Some(self.entry(Command::Visit(item), &name, item.sign(), ""))
            })
            .collect();
        entries.insert(0, self.entry(Command::Computer, words().computer, Icon::Computer, ""));
        self.show_menu(Point { x: 10.0, y: self.sidebar_area.y }, entries, None);
        self.menu.as_mut().unwrap().lead = Some(0);
        true
    }

    pub(crate) fn launch(&mut self, failure: Reply, run: impl FnOnce() -> bool + Send + 'static) {
        if !system::trial()
            && !self.engine.ask(move |results| {
                if !run() {
                    results.push(Event::Windows(failure));
                }
            })
        {
            self.say(words().launch_failed, None, true);
        }
    }
}
