//! The one place where the services start and stop. Each stands alone, and one that Windows refuses does not
//! hold up the others.

use crate::bars::{BarOptions, Bars, Mode};
use crate::keys::Keys;
use crate::pump::lock;
use crate::system::alerts::Alerts;
use crate::system::clipboard::Clipboard;
use crate::system::input::Input;
use crate::system::load::Load;
use crate::system::media::Media;
use crate::system::network::Network;
use crate::system::power::Power;
use crate::system::quiet::QuietHours;
use crate::system::reading::Reading;
use crate::system::sound::Sound;
use crate::system::tray::{Link, Tray};
use crate::tidy::Tidy;
use crate::windows::Windows;
use crate::workspace::day::{Day, DayOptions};
use crate::workspace::desks::Desks;
use crate::workspace::downloads::{Downloads, usual_folder};
use crate::workspace::link::{TrellisLink, usual_name};
use crate::{Event, Sink, Trouble};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::ERROR_PATH_NOT_FOUND;
use windows::core::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    Keys,
    Snap,
    DeskMenu,
    /// Keeps room for our bar on every monitor.
    Bars,
    Windows,
    Media,
    Sound,
    Network,
    Power,
    Input,
    Clipboard,
    Alerts,
    Quiet,
    /// The icons of programs without a window.
    Tray,
    Downloads,
    /// The record of the day. The program starts it only after the user switched it on.
    Day,
    Trellis,
}

impl Service {
    /// Everything that listens without changing or recording anything.
    pub const LISTENING: [Service; 12] = [
        Service::Windows,
        Service::Media,
        Service::Sound,
        Service::Network,
        Service::Power,
        Service::Input,
        Service::Clipboard,
        Service::Alerts,
        Service::Quiet,
        Service::Tray,
        Service::Downloads,
        Service::Trellis,
    ];
}

#[derive(Clone, Debug)]
pub struct Options {
    pub bars: BarOptions,
    pub day: DayOptions,
    /// None for the folder the user chose in Windows.
    pub downloads: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            bars: BarOptions {
                height: 46,
                mode: Mode::Beside,
            },
            day: DayOptions::default(),
            downloads: None,
        }
    }
}

/// Belongs to the thread that draws. Nothing here waits for Windows or another program, only the end of a
/// service may take a moment.
pub struct Shell {
    /// A test names its own pipe. Such a run leaves the clipboard and the downloads of the user alone.
    trial: Option<String>,
    home: PathBuf,
    sink: Sink,
    options: Options,
    // The native switch is returned before the keyboard hook or the taskbar.
    snap: Option<crate::snap::Snap>,
    desk_menu: Option<crate::desk_menu::DeskMenu>,
    keys: Option<Keys>,
    notification_shortcuts: bool,
    switches: Option<crate::SwitchKeys>,
    bars: Option<Bars>,
    windows: Option<Windows>,
    media: Option<Media>,
    sound: Option<Sound>,
    network: Option<Network>,
    power: Option<Power>,
    input: Option<Input>,
    clipboard: Option<Clipboard>,
    alerts: Option<Alerts>,
    quiet: Option<QuietHours>,
    tray: Option<Tray>,
    tray_link: Link,
    downloads: Option<Downloads>,
    day: Option<Day>,
    trellis: Option<Arc<Mutex<TrellisLink>>>,
    load: Load,
    tidy: Tidy,
    reading: Reading,
    desks: Desks,
}

impl Shell {
    /// The folder holds pins, pinned clips, desks and the record of the day. Nothing runs yet.
    pub fn new(home: &Path, options: Options, sink: Sink) -> Shell {
        let own_home = std::env::var_os("TSUTA_HOME").is_some();
        let pipe = std::env::var("TRELLIS_TEST_PIPE").ok().filter(|_| own_home);
        Shell {
            trial: pipe.filter(|name| name.starts_with("Trellis test ")),
            home: home.to_owned(),
            options,
            snap: None,
            desk_menu: None,
            keys: None,
            notification_shortcuts: false,
            switches: None,
            bars: None,
            windows: None,
            media: None,
            sound: None,
            network: None,
            power: None,
            input: None,
            clipboard: None,
            alerts: None,
            quiet: None,
            tray: None,
            tray_link: Link::default(),
            downloads: None,
            day: None,
            trellis: None,
            load: Load::new(sink.clone()),
            tidy: Tidy::new(sink.clone()),
            reading: Reading::new(),
            desks: Desks::new(home, sink.clone()),
            sink,
        }
    }

    /// Starts a service that is not running yet. A refusal comes as Event::Refused.
    pub fn start(&mut self, service: Service) {
        if !self.is_running(service)
            && let Err(error) = self.start_now(service)
        {
            (self.sink)(Event::Refused { service, error });
        }
    }

    fn start_now(&mut self, service: Service) -> Result<()> {
        let (sink, told) = (self.sink.clone(), self.sink.clone());
        let trouble: Trouble = Box::new(move |error| told(Event::Refused { service, error }));
        match service {
            Service::DeskMenu => {
                if self.keys.is_some()
                    && self.options.bars.mode == Mode::Instead
                    && crate::snap::allowed()
                {
                    self.desk_menu = Some(crate::desk_menu::DeskMenu::start(sink, trouble)?);
                }
            }
            Service::Snap => {
                if self.keys.is_some()
                    && self.options.bars.mode == Mode::Instead
                    && crate::snap::allowed()
                {
                    self.snap = Some(crate::snap::Snap::start(
                        self.home.clone(),
                        self.bars.is_none(),
                        self.tidy.history(),
                        sink,
                        trouble,
                    )?);
                }
            }
            Service::Keys => {
                if !cfg!(test) && std::env::var_os("TSUTA_HOME").is_none() {
                    self.keys = Some(Keys::start(
                        self.home.clone(),
                        self.options.bars.mode,
                        self.notification_shortcuts,
                        self.switches.clone(),
                        self.trellis.clone(),
                        sink,
                        trouble,
                    )?);
                }
            }
            Service::Bars => {
                self.bars = Some(Bars::start(
                    self.options.bars.clone(),
                    &self.home,
                    self.tray_link.clone(),
                    sink,
                    trouble,
                )?)
            }
            Service::Windows => self.windows = Some(Windows::start(sink, trouble)?),
            Service::Media => self.media = Some(Media::start(sink, trouble)?),
            Service::Sound => self.sound = Some(Sound::start(sink, trouble)?),
            Service::Network => self.network = Some(Network::start(sink, trouble, &self.home)?),
            Service::Power => self.power = Some(Power::start(sink, trouble)?),
            Service::Input => self.input = Some(Input::start(sink, trouble)?),
            Service::Clipboard if self.trial.is_some() => {}
            Service::Clipboard => {
                self.clipboard = Some(Clipboard::start(&self.home, sink, trouble)?)
            }
            Service::Alerts if self.trial.is_some() => {}
            Service::Alerts => self.alerts = Some(Alerts::start(sink, trouble)?),
            Service::Quiet => self.quiet = Some(QuietHours::start(sink, trouble)?),
            Service::Tray => self.tray = Some(Tray::start(self.tray_link.clone(), sink, trouble)?),
            Service::Downloads => {
                let own = self.trial.as_ref().map(|_| self.home.join("Downloads"));
                let folder = own
                    .or_else(|| self.options.downloads.clone())
                    .or_else(usual_folder);
                let folder =
                    folder.ok_or_else(|| Error::from_hresult(ERROR_PATH_NOT_FOUND.to_hresult()))?;
                self.downloads = Some(Downloads::start(folder, sink, trouble)?);
            }
            Service::Day => {
                self.day = Some(Day::start(
                    self.options.day.clone(),
                    &self.home,
                    sink,
                    trouble,
                )?)
            }
            Service::Trellis => {
                let name = self.trial.clone().map_or_else(usual_name, Ok)?;
                let link = TrellisLink::start(name, true, sink, trouble)?;
                self.trellis = Some(Arc::new(Mutex::new(link)));
                self.desks.use_link(self.trellis.clone());
            }
        }
        if matches!(service, Service::Keys | Service::Windows)
            && let (Some(keys), Some(windows)) = (&self.keys, &self.windows)
        {
            keys.follow(windows);
        }
        Ok(())
    }

    /// Ends the service and everything that belongs to it.
    pub fn stop(&mut self, service: Service) {
        if matches!(service, Service::Keys | Service::Bars) {
            self.desk_menu = None;
            self.snap = None;
        }
        match service {
            Service::Snap => self.snap = None,
            Service::DeskMenu => self.desk_menu = None,
            Service::Keys => self.keys = None,
            Service::Bars => self.bars = None,
            Service::Windows => self.windows = None,
            Service::Media => self.media = None,
            Service::Sound => self.sound = None,
            Service::Network => self.network = None,
            Service::Power => self.power = None,
            Service::Input => self.input = None,
            Service::Clipboard => self.clipboard = None,
            Service::Alerts => self.alerts = None,
            Service::Quiet => self.quiet = None,
            Service::Tray => self.tray = None,
            Service::Downloads => self.downloads = None,
            Service::Day => self.day = None,
            Service::Trellis => {
                self.desks.use_link(None);
                self.trellis = None;
            }
        }
    }

    pub fn is_running(&self, service: Service) -> bool {
        match service {
            Service::Snap => self.snap().is_some(),
            Service::DeskMenu => self.desk_menu.is_some(),
            Service::Keys => self.keys.is_some(),
            Service::Bars => self.bars.is_some(),
            Service::Windows => self.windows.is_some(),
            Service::Media => self.media.is_some(),
            Service::Sound => self.sound.is_some(),
            Service::Network => self.network.is_some(),
            Service::Power => self.power.is_some(),
            Service::Input => self.input.is_some(),
            Service::Clipboard => self.clipboard.is_some(),
            Service::Alerts => self.alerts.is_some(),
            Service::Quiet => self.quiet.is_some(),
            Service::Tray => self.tray.is_some(),
            Service::Downloads => self.downloads.is_some(),
            Service::Day => self.day.is_some(),
            Service::Trellis => self.trellis.is_some(),
        }
    }

    pub fn bars(&self) -> Option<&Bars> {
        self.bars.as_ref()
    }

    /// Turn on only while our bar replaces the taskbar, outside a trial.
    pub fn use_snap(&mut self, on: bool) {
        if on {
            self.start(Service::Snap);
        } else {
            self.stop(Service::Snap);
        }
    }

    pub fn snap(&self) -> Option<&crate::snap::Snap> {
        self.snap.as_ref()
    }

    /// Turn on only while our bar replaces the taskbar, outside a trial.
    pub fn use_desk_menu(&mut self, on: bool) {
        if on {
            self.start(Service::DeskMenu);
        } else {
            self.stop(Service::DeskMenu);
        }
    }

    pub fn desk_menu(&self) -> Option<&crate::desk_menu::DeskMenu> {
        self.desk_menu.as_ref()
    }

    /// Restore the desktop before the program waits for colours and other settings.
    pub fn finish_bars(&mut self) {
        self.desk_menu = None;
        self.snap = None;
        self.bars = None;
        if let Some(tray) = self.tray.take() {
            tray.finish_in_background();
        }
    }

    pub fn use_start(&mut self, mode: Mode) {
        if mode != Mode::Instead {
            self.desk_menu = None;
            self.snap = None;
        }
        self.options.bars.mode = mode;
        if let Some(keys) = &self.keys {
            keys.set_mode(mode);
        }
    }

    /// Hand the keys a nonblocking route to the panel before starting the hook.
    pub fn switch_keys(&mut self, keys: crate::SwitchKeys) {
        self.switches = Some(keys);
    }

    pub fn use_notification_shortcuts(&mut self, on: bool) {
        self.notification_shortcuts = on;
        if let Some(keys) = &self.keys {
            keys.set_panels(on);
        }
    }

    pub fn windows(&self) -> Option<&Windows> {
        self.windows.as_ref()
    }

    pub fn media(&self) -> Option<&Media> {
        self.media.as_ref()
    }

    pub fn alerts(&self) -> Option<&Alerts> {
        self.alerts.as_ref()
    }

    pub fn tray(&self) -> Option<&Tray> {
        self.tray.as_ref()
    }

    pub fn link(&self, wish: crate::system::links::Wish) {
        if let Some(network) = &self.network {
            network.links.send(wish);
        }
    }

    pub fn sound(&self) -> Option<&Sound> {
        self.sound.as_ref()
    }

    pub fn clipboard(&self) -> Option<&Clipboard> {
        self.clipboard.as_ref()
    }

    pub fn day(&self) -> Option<&Day> {
        self.day.as_ref()
    }

    /// Lets the caller say something to Trellis, when the link runs.
    pub fn trellis<T>(&self, talk: impl FnOnce(&TrellisLink) -> T) -> Option<T> {
        self.trellis.as_ref().map(|link| talk(&lock(link)))
    }

    /// Measures only while somebody holds a watch.
    pub fn load(&self) -> &Load {
        &self.load
    }

    pub fn tidy(&mut self) -> &mut Tidy {
        &mut self.tidy
    }

    pub fn reading(&self) -> &Reading {
        &self.reading
    }

    pub fn desks(&self) -> &Desks {
        &self.desks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::TestFolder;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    #[test]
    fn services_start_and_stop_one_by_one() {
        let home = TestFolder::new("services");
        let (tell, told) = channel();
        let sink: Sink = Arc::new(move |event| {
            let _ = tell.send(event);
        });
        let options = Options {
            downloads: Some(home.0.clone()),
            ..Default::default()
        };
        let mut shell = Shell::new(&home.0, options, sink);
        // The link has a fixed name for each user, and another Tsuta Win may be running here.
        let services = Service::LISTENING
            .into_iter()
            .filter(|service| *service != Service::Trellis);
        for service in services.clone() {
            shell.start(service);
            assert!(shell.is_running(service));
        }
        let end = Instant::now() + Duration::from_secs(3);
        while let Ok(event) = told.recv_timeout(end.saturating_duration_since(Instant::now())) {
            assert!(!matches!(event, Event::Refused { .. }), "{event:?}");
        }
        for service in services {
            let before = Instant::now();
            shell.stop(service);
            assert!(!shell.is_running(service));
            assert!(
                before.elapsed() < Duration::from_millis(1_500),
                "{service:?} {:?}",
                before.elapsed()
            );
        }
    }
}
