//! The Windows commands shared by the line, the sheet and the bar.
use crate::deeds;
use crate::menu::{Item, Menu};
use crate::state::{Command, State};
use crate::words::{self, either};
use std::path::PathBuf;
use tsuta_index::CommandId;
use tsuta_shell::desktops::{Action as Change, Desktops};
use tsuta_shell::session::Power;
use tsuta_shell::windows::Entry;
use tsuta_ui::emblems::{Badge, Emblem, Location};
use tsuta_ui::icons::Icon;

#[derive(Default)]
pub struct Session {
    pub(crate) real: bool,
    pub(crate) sample_bin: Option<tsuta_shell::session::Bin>,
    pub(crate) sample_counts: Vec<usize>,
    pub desktops: Desktops,
    /// Includes the other desktops. The bar itself only lists windows on this one.
    pub windows: Vec<Entry>,
    pub sleep: bool,
    pub hibernate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Page(&'static str),
    /// An explicit Windows link. Never turn it back into a Tsuta page.
    NativePage(&'static str),
    /// A fixed Control Panel item, not text from the search field.
    Applet(&'static str),
    /// An explicitly labelled escape from a Tsuta panel, not a search result.
    NativeApplet(&'static str),
    Tool(&'static str),
    ReadPower,
    Power(Power),
    Desktop(Change),
    /// The line reads the size and asks before issuing Command::EmptyBin.
    EmptyBin,
}

impl Action {
    pub fn available(self, state: &State) -> bool {
        match self {
            Self::Power(Power::Sleep) => state.session.sleep,
            Self::Power(Power::Hibernate) => state.session.hibernate,
            _ => true,
        }
    }

    pub fn question(self, state: &State) -> Option<String> {
        match self {
            Self::Power(power) if power.asks() => {
                let count = open_windows(state);
                Some(if words::is_korean() {
                    format!("창 {count}개가 열려 있어요")
                } else if count == 1 {
                    "1 window is open".into()
                } else {
                    format!("{count} windows are open")
                })
            }
            Self::Desktop(Change::Close(_)) => Some(either("창은 열어 둬요", "Keep windows open").into()),
            _ => None,
        }
    }
}

pub(crate) fn tool_picture(command: &Command, state: &State) -> Option<Emblem> {
    use tsuta_takeover::{Part, Tool};
    let Command::System(Action::Tool(program)) = command else { return None };
    if *program == "control.exe" {
        return Some(Emblem::Location(Location::Controls, state.settings.folder_icons?));
    }
    let installed = state.takeover?;
    let tool = Tool::for_program(std::ffi::OsStr::new(program))?;
    if installed.needs_repair() || !installed.enabled(Part::Tool(tool)) {
        return None;
    }
    let picture = match tool {
        Tool::Notepad => Badge::Notepad,
        Tool::Registry => Badge::Registry,
        Tool::Tasks => Badge::Tasks,
        Tool::Calculator => Badge::Calculator,
        Tool::Events => Badge::Events,
        Tool::Devices => Badge::Devices,
        Tool::Disks => Badge::Disks,
        Tool::Player => Badge::Player,
    };
    Some(Emblem::Badge(picture, picture.tone()))
}

fn open_windows(state: &State) -> usize {
    if state.session.windows.is_empty() {
        state.apps.iter().map(|app| app.windows.len()).sum()
    } else {
        state.session.windows.len()
    }
}

pub fn available(id: CommandId, state: &State) -> bool {
    if let Some(deeds::Deed { command: Command::System(action), .. }) = deeds::windows::deed(id) {
        return action.available(state);
    }
    true
}

pub fn power(state: &State) -> Menu {
    let mut items = Vec::new();
    for deed in deeds::windows::power() {
        let Command::System(action) = deed.command else { continue };
        if action.available(state) {
            let mut item = Item::new(deed.name(), Some(deed.icon), deed.command);
            item.apart = action == Action::Power(Power::SignOut);
            items.push(item);
        }
    }
    Menu { items }
}

/// Win+X uses the same names, icons and launch path as search.
pub(crate) fn system_menu(state: &State) -> Menu {
    use crate::screens::Screen;
    use crate::state::Part;
    use Action::{Page, Tool};
    let actions = [
        Page("appsfeatures"),
        Page("powersleep"),
        Tool("eventvwr.msc"),
        Page("about"),
        Tool("devmgmt.msc"),
        Page("network-status"),
        Tool("diskmgmt.msc"),
        Tool("compmgmt.msc"),
        Tool("wt.exe"),
        Tool("Taskmgr.exe"),
        Page(""),
        Tool("control.exe"),
    ];
    let mut items = Vec::new();
    for action in actions {
        if let Tool(tool) = action
            && tool_path(tool).is_none()
        {
            continue;
        }
        if let Some(deed) = deeds::windows::for_action(action) {
            let mut item = Item::new(deed.name(), Some(deed.icon), deed.command);
            item.apart = action == Tool("Taskmgr.exe");
            items.push(item);
        }
    }
    if state.trellis.is_some() {
        items.push(Item::new(words::open_trellis(), Some(Icon::FolderLine), Command::OpenTrellis));
    }
    items.push(Item::new(either("검색", "Search"), Some(Icon::Search), Command::Open(Screen::Sheet, Part::Search)));
    items.push(Item::new(either("실행", "Run"), Some(Icon::Play), Command::Open(Screen::Sheet, Part::Run)));
    items.push(
        Item::new(either("종료 또는 로그아웃", "Shut down or sign out"), Some(Icon::Power), Command::Menu(power(state))).apart(),
    );
    Menu { items }
}

pub fn name(desktops: &Desktops, index: usize) -> String {
    if let Some(desktop) = desktops.order.get(index).filter(|one| !one.name.is_empty()) {
        return desktop.name.clone();
    }
    format!("{} {}", either("데스크톱", "Desktop"), index + 1)
}

pub fn desktop_menu(desktops: &Desktops) -> Menu {
    let mut items = Vec::new();
    for (i, desktop) in desktops.order.iter().enumerate() {
        let command = Command::System(Action::Desktop(Change::Go(desktop.id)));
        let name = name(desktops, i);
        let text = if desktop.name.is_empty() { name } else { format!("{}   {name}", i + 1) };
        items.push(Item::new(text, None, command).ticked(Some(i) == desktops.current));
    }
    let add = Command::System(Action::Desktop(Change::Add));
    items.push(Item::new(either("새 데스크톱", "New desktop"), Some(Icon::Plus), add).apart());
    if let Some(id) = desktops.active().filter(|_| desktops.order.len() > 1) {
        let close = Command::System(Action::Desktop(Change::Close(id)));
        items.push(Item::new(either("현재 데스크톱 닫기", "Close this desktop"), Some(Icon::Close), close));
    }
    Menu { items }
}

/// An app hit can be a genuine system path rather than an AppsFolder id.
/// Use the same fixed action as the command palette, never just a matching basename.
pub(crate) fn known_tool(path: &std::path::Path) -> Option<Action> {
    let leaf = path.file_name()?;
    if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("cpl")) {
        let file = leaf.to_str()?;
        let entry = deeds::windows::applet(file)?;
        return tool_location(file)?.as_os_str().eq_ignore_ascii_case(path.as_os_str()).then_some(entry.action);
    }
    if leaf.eq_ignore_ascii_case("optionalfeatures.exe")
        && tool_location("optionalfeatures.exe")?.as_os_str().eq_ignore_ascii_case(path.as_os_str())
    {
        return Some(Action::Page("optionalfeatures"));
    }
    ["Taskmgr.exe", "control.exe", "UserAccountControlSettings.exe"].into_iter().find_map(|name| {
        (leaf.eq_ignore_ascii_case(name) && tool_location(name)?.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
            .then_some(Action::Tool(name))
    })
}

/// Resolve the fixed tool names without looking in the working directory.
pub(crate) fn tool_path(name: &str) -> Option<PathBuf> {
    tool_location(name).filter(|path| path.is_file())
}

/// Search needs a comparison key, not a disk or network probe for every keystroke.
pub(crate) fn tool_location(name: &str) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW};
    let mut buf = [0; 512];
    let folder = match name {
        "wt.exe" => PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Microsoft\WindowsApps"),
        _ => {
            let length = unsafe {
                if name == "regedit.exe" { GetWindowsDirectoryW(Some(&mut buf)) } else { GetSystemDirectoryW(Some(&mut buf)) }
            } as usize;
            if length == 0 || length >= buf.len() {
                return None;
            }
            PathBuf::from(std::ffi::OsString::from_wide(&buf[..length]))
        }
    };
    Some(folder.join(name))
}
