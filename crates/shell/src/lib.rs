//! Windows, taskbar and system information for Tsuta Win.
//!
//! Nothing here draws. Every service waits on a thread of its own and tells what happened as an Event.

pub mod bars;
mod browser;
pub mod capture;
pub mod counts;
mod courier;
pub mod desk_menu;
pub mod desktop;
pub mod desktops;
mod errands;
mod explorer;
mod file_window;
mod geometry;
mod keys;
mod mailbox;
mod monitors;
mod picture;
mod pump;
pub mod run;
mod services;
pub mod session;
pub mod snap;
pub mod startup;
mod store;
pub mod system;
mod text;
pub mod tidy;
pub mod windows;
pub mod workspace;

pub use geometry::{Rect, WindowId, pixels};
pub use keys::{Shortcut, Switch, SwitchAction, SwitchKeys, WinKey};
pub use mailbox::Mailbox;
pub use monitors::{Monitor, leave_out, monitors, same_monitor};
pub use picture::Picture;
pub use services::{Options, Service, Shell};

use std::sync::Arc;

/// Gets every event, on the thread of the service that noticed it.
pub type Sink = Arc<dyn Fn(Event) + Send + Sync>;

/// Gets the reason when Windows refuses a service at its start.
pub(crate) type Trouble = Box<dyn FnOnce(::windows::core::Error) + Send>;

#[derive(Clone, Debug)]
pub enum Event {
    /// A lone press of either Windows key.
    Start,
    Notifications,
    QuickSettings,
    TaskView,
    SystemMenu,
    Shortcut(Shortcut),
    /// The desktop number on the key, from one through nine.
    Desktop(u8),
    Switch(Switch),
    Bars(bars::BarChange),
    Windows(windows::WindowChange),
    Tidy(tidy::TidyChange),
    Snap(snap::SnapChange),
    DeskMenu(desk_menu::Menu),
    Media(system::media::MediaChange),
    Sound(system::sound::SoundState),
    Network(system::network::NetworkState),
    Links(Box<system::links::Links>),
    Power(system::power::PowerState),
    Input(system::input::InputState),
    Load(system::load::LoadState),
    /// The whole history, newest first.
    Clipboard(Arc<[system::clipboard::Clip]>),
    Alerts(system::alerts::Change),
    Quiet(system::quiet::Quiet),
    Tray(system::tray::TrayState),
    /// A file arrived completely in the folder for downloads.
    Received(workspace::downloads::Received),
    /// A piece of the day was recorded.
    Day(workspace::day::Span),
    Desk(workspace::desks::DeskChange),
    Trellis(workspace::link::TrellisChange),
    /// Windows did not let this service start, or ended it.
    Refused {
        service: Service,
        error: ::windows::core::Error,
    },
}
