//! The table of all panels. A new screen gets a line in [Screen], one in [Screen::panel] and a file here.

pub mod alerts;
mod banner;
mod calendars;
pub(crate) mod desktop;
pub mod drawer;
mod edge;
pub mod find;
mod links;
pub mod load;
pub mod moments;
pub mod resume;
mod select;
pub mod settings;
pub mod sheet;
pub(crate) mod snap;
pub mod sound;
pub(crate) mod switcher;
mod takeover;
pub mod tidy;
mod tray;
pub mod walls;
mod welcome;

use crate::panel::Panel;
use crate::{menu, notice, preview, volume};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Screen {
    /// 가득 펼침.
    Sheet,
    /// 풍경 소리.
    Sound,
    /// 창 정리.
    Tidy,
    /// The frames in which windows would land, over the whole screen.
    Landing,
    /// 두고 간 책상 and 오늘의 덩굴.
    Resume,
    Drawer,
    Alerts,
    Connections,
    Load,
    Calendars,
    Switcher,
    Snap,
    SnapPlate,
    SnapPicker,
    Moments,
    Handle,
    Select,
    /// The card of the first start.
    Welcome,
    Takeover,
    Settings,
    /// Small panels that belong to the bar.
    Preview,
    Peek,
    Menu,
    Desktop,
    Volume,
    Tray,
    /// The background of the desktop.
    Walls,
    /// A short message at the lower edge.
    Notice,
    /// An interactive notification at the top of the work area.
    Banner,
}

impl Screen {
    pub const ALL: [Screen; 29] = [
        Screen::Sheet,
        Screen::Sound,
        Screen::Tidy,
        Screen::Landing,
        Screen::Resume,
        Screen::Drawer,
        Screen::Alerts,
        Screen::Connections,
        Screen::Load,
        Screen::Calendars,
        Screen::Switcher,
        Screen::Snap,
        Screen::SnapPlate,
        Screen::SnapPicker,
        Screen::Moments,
        Screen::Handle,
        Screen::Select,
        Screen::Welcome,
        Screen::Takeover,
        Screen::Settings,
        Screen::Preview,
        Screen::Peek,
        Screen::Menu,
        Screen::Desktop,
        Screen::Volume,
        Screen::Tray,
        Screen::Walls,
        Screen::Notice,
        Screen::Banner,
    ];

    pub fn panel(self) -> Box<dyn Panel> {
        match self {
            Screen::Sheet => Box::new(sheet::Sheet::default()),
            Screen::Sound => Box::new(sound::Sound::default()),
            Screen::Tidy => Box::new(tidy::Tidy::default()),
            Screen::Landing => Box::new(tidy::Landing::default()),
            Screen::Drawer => Box::new(drawer::Drawer::default()),
            Screen::Alerts => Box::new(alerts::Alerts::default()),
            Screen::Connections => Box::new(links::Connections::default()),
            Screen::Load => Box::new(load::Pane::default()),
            Screen::Calendars => Box::new(calendars::Pane::default()),
            Screen::Switcher => Box::new(switcher::Switcher::default()),
            Screen::Snap => Box::new(snap::Pane::default()),
            Screen::SnapPlate => Box::new(tidy::Landing::snap()),
            Screen::SnapPicker => Box::new(snap::Picker::default()),
            Screen::Moments => Box::new(moments::Moments::default()),
            Screen::Handle => Box::new(edge::Handle),
            Screen::Select => Box::new(select::Select::default()),
            Screen::Welcome => Box::new(welcome::Welcome::default()),
            Screen::Takeover => Box::new(takeover::Pane::default()),
            Screen::Settings => Box::new(settings::Pane::default()),
            Screen::Resume => Box::new(resume::Resume::default()),
            Screen::Preview => Box::new(preview::Preview::default()),
            Screen::Peek => Box::new(preview::Peek::default()),
            Screen::Menu => Box::new(menu::Popup::default()),
            Screen::Desktop => Box::new(desktop::Pane::default()),
            Screen::Volume => Box::new(volume::Display::default()),
            Screen::Tray => Box::new(tray::Tray::default()),
            Screen::Walls => Box::new(walls::Walls::default()),
            Screen::Notice => Box::new(notice::Notice::default()),
            Screen::Banner => Box::new(banner::Pane::default()),
        }
    }

    /// The name for switches and examples.
    pub fn name(self) -> &'static str {
        match self {
            Screen::Sheet => "sheet",
            Screen::Sound => "sound",
            Screen::Tidy => "tidy",
            Screen::Landing => "landing",
            Screen::Resume => "resume",
            Screen::Drawer => "drawer",
            Screen::Alerts => "alerts",
            Screen::Connections => "connections",
            Screen::Load => "load",
            Screen::Calendars => "calendars",
            Screen::Switcher => "switcher",
            Screen::Snap => "snap",
            Screen::SnapPlate => "plate",
            Screen::SnapPicker => "picker",
            Screen::Moments => "moments",
            Screen::Handle => "handle",
            Screen::Select => "select",
            Screen::Welcome => "welcome",
            Screen::Takeover => "takeover",
            Screen::Settings => "settings",
            Screen::Preview => "preview",
            Screen::Peek => "peek",
            Screen::Menu => "menu",
            Screen::Desktop => "desktop",
            Screen::Volume => "volume",
            Screen::Tray => "tray",
            Screen::Walls => "walls",
            Screen::Notice => "notice",
            Screen::Banner => "banner",
        }
    }

    pub(crate) fn splitting(self) -> bool {
        matches!(self, Screen::Snap | Screen::SnapPlate | Screen::SnapPicker)
    }

    pub fn from_name(name: &str) -> Option<Screen> {
        if name == "find" {
            return Some(Screen::Sheet);
        }
        Screen::ALL.into_iter().find(|screen| screen.name() == name)
    }
}
