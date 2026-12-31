//! The relay can publish new pictures while UI Automation waits for Explorer.
//! Only the UIA worker ever touches the underlying automation elements.

use super::wire::{self, Address, Update};
use super::{REMOVAL, TrayIcon, TrayState, TrayWish, snapshots};
use crate::pump::{WM_OWN, lock};
use crate::windows::{Process, process_of};
use crate::{Event, Picture, Rect, Sink, WindowId};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

pub(super) const CHANGED: u32 = WM_OWN + 3;
pub(super) const RAISE: u32 = WM_OWN + 4;
pub(super) const REREAD: u32 = WM_OWN + 5;

#[derive(Clone, Default)]
pub(crate) struct Link(Arc<Mutex<Book>>);

#[derive(Default)]
struct Book {
    listener: WindowId,
    host: WindowId,
    sink: Option<Sink>,
    fallback: TrayState,
    told: Option<TrayState>,
    queued: bool,
    structure: bool,
    reading: bool,
    /// Explorer was in front of our window, so programs may have told only Explorer about their icons.
    missed: bool,
    next: u64,
    clients: Vec<Client>,
    /// Where Windows shows the icons, until Explorer tells it itself.
    pins: snapshots::Pins,
    places: Vec<(String, Rect)>,
    viewing: bool,
}

impl Book {
    fn changed(&mut self, structure: bool) {
        if self.listener.0 == 0 {
            return;
        }
        let post = |window: WindowId, message| {
            unsafe { PostMessageW(Some(window.handle()), message, WPARAM(0), LPARAM(0)) }.is_ok()
        };
        if structure && !self.structure {
            self.structure = post(self.listener, REREAD);
        }
        if !self.queued {
            let window = if self.host.0 == 0 {
                self.listener
            } else {
                self.host
            };
            self.queued = post(window, CHANGED);
        }
    }

    fn state(&mut self) -> TrayState {
        self.clients.retain(|c| c.recipient.exists());
        let mut state = self.fallback.clone();
        state.attention = self
            .clients
            .iter()
            .any(|c| c.activity.marked && !of_the_bar(&c.key));
        merge(&mut state.icons, &self.clients, &self.pins);
        state.icons.retain(|icon| !of_the_bar(&icon.key));
        for icon in &mut state.icons {
            // It is only there while a drive is plugged in, so it is shown at once.
            icon.promoted |= icon.key.as_deref() == Some(REMOVAL);
        }
        state
    }
}

/// Explorer registers its own signs like those of programs. The bar has a button for each of these.
const OF_THE_BAR: [&str; 5] = [
    // Sound, network, battery, notifications and Bluetooth.
    "guid:7820AE73-23E3-4229-82C1-E41CB67D5B9C",
    "guid:7820AE74-23E3-4229-82C1-E41CB67D5B9C",
    "guid:7820AE75-23E3-4229-82C1-E41CB67D5B9C",
    "guid:7820AE76-23E3-4229-82C1-E41CB67D5B9C",
    "guid:6DA68F06-00F1-4E6E-8158-7F1FFD4F9DB9",
];

fn of_the_bar(key: &Option<String>) -> bool {
    // Trellis is the file manager of the bar and has its button there.
    key.as_deref()
        .is_some_and(|key| OF_THE_BAR.contains(&key) || key.ends_with(r"\tsuta-trellis.exe"))
}

#[derive(Clone)]
struct Client {
    id: String,
    key: Option<String>,
    application: Option<Arc<str>>,
    recipient: Recipient,
    // An explicit registration may be display-only. A stray MODIFY with
    // neither a registration nor a callback is not a new notification icon.
    registered: bool,
    hidden: bool,
    tip: String,
    picture: Option<Picture>,
    plain: bool,
    activity: Activity,
}

/// Count different pictures, never the first registration or a repeated MODIFY.
#[derive(Clone, Default)]
struct Activity {
    last: [Option<Instant>; 3],
    marked: bool,
}

impl Activity {
    fn picture(&mut self, now: Instant, behind_arrow: bool) {
        let animating =
            self.last[0].is_some_and(|t| now.duration_since(t) <= Duration::from_secs(10));
        self.last.rotate_left(1);
        self.last[2] = Some(now);
        self.marked = behind_arrow && !animating;
    }
}

#[derive(Clone, Copy)]
struct Recipient {
    address: Address,
    process: u32,
    message: u32,
    version: u32,
}

impl Recipient {
    fn exists(self) -> bool {
        self.process != 0 && process_of(self.address.window.handle()) == self.process
    }

    fn ready(self) -> bool {
        (WM_USER..=0xffff).contains(&self.message)
    }

    fn send(self, wish: &TrayWish) -> bool {
        if !self.ready() || !self.exists() {
            return false;
        }
        let mut point = POINT::default();
        let _ = unsafe { GetCursorPos(&mut point) };
        let events = events(wish, self.version);
        if matches!(
            wish,
            TrayWish::Press(_) | TrayWish::Double(_) | TrayWish::Menu(_)
        ) {
            let _ = unsafe { AllowSetForegroundWindow(self.process) };
        }
        for &event in events {
            let (w, l) = wire::callback(self.address.uid, self.version, event, point.x, point.y);
            if unsafe {
                PostMessageW(
                    Some(self.address.window.handle()),
                    self.message,
                    WPARAM(w),
                    LPARAM(l),
                )
            }
            .is_err()
            {
                return false;
            }
        }
        true
    }
}

fn events(wish: &TrayWish, version: u32) -> &'static [u32] {
    let modern = version >= NOTIFYICON_VERSION_4;
    match wish {
        TrayWish::Press(_) if modern => &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT],
        TrayWish::Press(_) => &[WM_LBUTTONDOWN, WM_LBUTTONUP],
        TrayWish::Double(_) => &[WM_LBUTTONDBLCLK, WM_LBUTTONUP],
        TrayWish::Menu(_) if modern => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
        TrayWish::Menu(_) => &[WM_RBUTTONDOWN, WM_RBUTTONUP],
        TrayWish::Hover(_) if modern => &[WM_MOUSEMOVE, NIN_POPUPOPEN],
        TrayWish::Hover(_) => &[WM_MOUSEMOVE],
        TrayWish::Leave(_) if modern => &[NIN_POPUPCLOSE],
        _ => &[],
    }
}

impl Link {
    pub(super) fn registered_processes(&self) -> HashSet<u32> {
        lock(&self.0)
            .clients
            .iter()
            .filter(|c| (c.registered || c.recipient.ready()) && c.recipient.exists())
            .map(|c| c.recipient.process)
            .collect()
    }

    pub(super) fn listen(&self, window: HWND, sink: Option<Sink>) {
        let mut book = lock(&self.0);
        book.listener = window.into();
        book.sink = sink;
        book.told = None;
        book.queued = false;
        book.structure = false;
        if !book.clients.is_empty() {
            book.changed(false);
        }
    }

    pub(super) fn host(&self, window: HWND) {
        let mut book = lock(&self.0);
        book.host = window.into();
        if window.is_invalid() {
            book.clients.clear();
            book.queued = false;
            book.changed(true);
        }
    }

    pub(super) fn pins(&self, pins: snapshots::Pins) {
        let mut book = lock(&self.0);
        book.pins = pins;
        if !book.clients.is_empty() || !book.fallback.icons.is_empty() {
            book.changed(false);
        }
    }

    pub(crate) fn check_order(&self) {
        let host = lock(&self.0).host;
        if host.0 != 0
            && unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok() != Some(host.handle())
        {
            self.refresh();
        }
    }

    pub(crate) fn refresh(&self) {
        let host = lock(&self.0).host;
        if host.0 != 0 {
            let _ = unsafe { PostMessageW(Some(host.handle()), RAISE, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Position requests made by the UIA worker must still see Explorer's buttons.
    pub(super) fn during_read<T>(&self, read: impl FnOnce() -> T) -> T {
        lock(&self.0).reading = true;
        let result = read();
        lock(&self.0).reading = false;
        result
    }

    pub(super) fn was_behind(&self) {
        let mut book = lock(&self.0);
        book.missed = true;
        book.changed(true);
    }

    /// The keys of the icons we know from their programs. Only once after others may have been missed.
    pub(super) fn heard(&self) -> Option<HashSet<String>> {
        let mut book = lock(&self.0);
        std::mem::take(&mut book.missed)
            .then(|| book.clients.iter().filter_map(|c| c.key.clone()).collect())
    }

    pub(super) fn position(&self, bytes: &[u8]) -> Option<isize> {
        let (address, side) = Address::corner(bytes)?;
        let book = lock(&self.0);
        if book.reading {
            return None;
        }
        let client = book
            .clients
            .iter()
            .find(|c| !c.hidden && c.recipient.address.same(&address))?;
        let (_, area) = book.places.iter().find(|(id, _)| *id == client.id)?;
        wire::position(*area, side)
    }

    pub(super) fn act(&self, wish: &TrayWish) -> bool {
        let id = match wish {
            TrayWish::Press(id)
            | TrayWish::Double(id)
            | TrayWish::Menu(id)
            | TrayWish::Hover(id)
            | TrayWish::Leave(id) => id,
            TrayWish::Places(_) | TrayWish::Viewing(_) => {
                let mut book = lock(&self.0);
                if let TrayWish::Places(areas) = wish {
                    book.places.clone_from(areas);
                } else if let TrayWish::Viewing(open) = wish {
                    book.viewing = *open;
                }
                let Book {
                    clients,
                    places,
                    viewing,
                    ..
                } = &mut *book;
                let mut changed = false;
                for client in clients {
                    if client.activity.marked
                        && (*viewing || places.iter().any(|(id, _)| *id == client.id))
                    {
                        client.activity.marked = false;
                        changed = true;
                    }
                }
                if changed {
                    book.changed(false);
                }
                return true;
            }
            _ => return false,
        };
        let recipient = lock(&self.0)
            .clients
            .iter()
            .find(|c| c.id == *id && !c.hidden)
            .map(|c| c.recipient);
        if let Some(recipient) = recipient {
            recipient.send(wish);
            return true;
        }
        matches!(wish, TrayWish::Hover(_) | TrayWish::Leave(_))
    }

    /// The program has told enough for the icon to be pressed.
    pub(super) fn knows(&self, address: &Address) -> bool {
        let book = lock(&self.0);
        let same = |c: &&Client| c.recipient.address.same(address);
        book.clients
            .iter()
            .find(same)
            .is_some_and(|c| c.recipient.ready())
    }

    /// Somebody can see this icon now.
    pub(super) fn shows(&self, address: &Address) -> bool {
        let book = lock(&self.0);
        book.viewing
            || book.clients.iter().any(|c| {
                c.recipient.address.same(address) && book.places.iter().any(|(id, _)| *id == c.id)
            })
    }

    /// Registration and the optional click callback are independent.
    pub(super) fn update(&self, update: Update, picture: Option<Picture>) -> bool {
        let address = update.address;
        let mut book = lock(&self.0);
        let index = book
            .clients
            .iter()
            .position(|c| c.recipient.address.same(&address));
        if update.message == NIM_DELETE {
            if let Some(index) = index {
                let gone = book.clients.remove(index);
                if let Some(key) = gone.key {
                    book.fallback.icons.retain(|i| i.key.as_ref() != Some(&key));
                }
                book.changed(true);
            }
            return index.is_some();
        }
        let mut structure = index.is_none();
        let behind_arrow = !book.viewing
            && index.is_some_and(|i| !book.places.iter().any(|(id, _)| *id == book.clients[i].id));
        let client = if let Some(index) = index {
            &mut book.clients[index]
        } else {
            let process = process_of(address.window.handle());
            if process == 0 || update.message == NIM_SETVERSION {
                return false;
            }
            let (key, application) = identify(address, process);
            book.next += 1;
            let id = format!("live-{}", book.next);
            book.clients.push(Client {
                id,
                key,
                application,
                recipient: Recipient {
                    address,
                    process,
                    message: 0,
                    version: 0,
                },
                registered: false,
                hidden: false,
                tip: String::new(),
                picture: None,
                plain: false,
                activity: Activity::default(),
            });
            book.clients.last_mut().unwrap()
        };
        if update.message == NIM_ADD {
            let process = process_of(address.window.handle());
            if process == 0 {
                return false;
            }
            client.registered = true;
            client.recipient.address = address;
            client.recipient.message = 0;
            if process != client.recipient.process {
                (client.key, client.application) = identify(address, process);
                client.recipient.process = process;
                client.tip.clear();
                client.picture = None;
                client.plain = false;
            }
            client.recipient.version = 0;
            client.hidden = false;
            client.activity = Activity::default();
            structure = true;
        }
        if let Some(version) = update.version {
            if version <= NOTIFYICON_VERSION_4 {
                client.recipient.version = version;
            }
            return true;
        }
        if update.modern && structure && update.message == NIM_MODIFY {
            client.recipient.version = NOTIFYICON_VERSION_4;
        }
        // Many programs repeat what is known already.
        let mut fresh = false;
        if let Some(message) = update.callback {
            fresh |= client.recipient.message != message;
            client.recipient.message = message;
        }
        if let Some(hidden) = update.hidden {
            structure |= hidden != client.hidden;
            client.hidden = hidden;
            if hidden {
                client.activity.marked = false;
            }
        }
        if let Some(tip) = update.tip {
            fresh |= client.tip != tip;
            client.tip = tip;
        }
        if let Some(picture) = picture
            && client.picture.as_ref() != Some(&picture)
            && let Some(plain) = snapshots::plain(&picture)
        {
            if update.message == NIM_MODIFY && client.picture.is_some() {
                client
                    .activity
                    .picture(Instant::now(), !client.hidden && behind_arrow);
            }
            client.plain = plain;
            client.picture = Some(picture);
            fresh = true;
        }
        let accepted = client.registered || client.recipient.ready();
        if fresh || structure {
            book.changed(structure);
        }
        accepted
    }

    pub(super) fn rereading(&self) {
        lock(&self.0).structure = false;
    }

    pub(super) fn fallback(&self, icons: Vec<TrayIcon>, hidden: bool) -> TrayState {
        let mut book = lock(&self.0);
        book.fallback = TrayState {
            icons,
            hidden,
            attention: false,
        };
        book.changed(false);
        book.state()
    }

    pub(super) fn publish(&self) {
        let mut book = lock(&self.0);
        book.queued = false;
        let state = book.state();
        if book.told.as_ref() != Some(&state)
            && let Some(sink) = book.sink.clone()
        {
            book.told = Some(state.clone());
            drop(book);
            sink(Event::Tray(state));
        }
    }

    #[cfg(test)]
    pub(super) fn merge(&self, icons: &mut Vec<TrayIcon>) -> bool {
        let state = lock(&self.0).state();
        *icons = state.icons;
        state.attention
    }
}

// Resolve once on registration, never while painting or processing a new badge.
fn identify(address: Address, process: u32) -> (Option<String>, Option<Arc<str>>) {
    let file = Process::open(process).and_then(|p| p.path());
    let key = match address.guid {
        Some(guid) => Some(format!("guid:{guid:?}")),
        None => file
            .as_ref()
            .and_then(|p| p.to_str())
            .map(|p| format!("{}:{}", address.uid, p.to_lowercase())),
    };
    (key, file.as_deref().and_then(super::application))
}

fn merge(icons: &mut Vec<TrayIcon>, clients: &[Client], pins: &snapshots::Pins) {
    let mut additional = Vec::with_capacity(clients.len().saturating_sub(icons.len()));
    let place = |key: &Option<String>| key.as_ref().and_then(|key| pins.order.get(key)).copied();
    for client in clients {
        let found = icons
            .iter()
            .position(|i| client.key.is_some() && i.key == client.key)
            .or_else(|| {
                let mut by_name = icons.iter().enumerate().filter(|(_, i)| {
                    !client.tip.is_empty()
                        && (client.key.is_none() || i.key.is_none())
                        && client.tip == i.name
                });
                let (index, _) = by_name.next()?;
                by_name.next().is_none().then_some(index)
            });
        if client.hidden {
            if let Some(index) = found {
                icons.remove(index);
            }
            continue;
        }
        let icon = if let Some(index) = found {
            &mut icons[index]
        } else {
            if !(client.registered || client.recipient.ready())
                || client.picture.is_none() && client.tip.trim().is_empty()
            {
                continue;
            }
            additional.push(TrayIcon {
                id: String::new(),
                key: None,
                name: String::new(),
                application: None,
                promoted: place(&client.key).is_some(),
                picture: None,
                plain: false,
                process: None,
            });
            additional.last_mut().unwrap()
        };
        icon.process = Some(client.recipient.process);
        if client.application.is_some() {
            icon.application.clone_from(&client.application);
        }
        if found.is_none() || client.recipient.ready() {
            icon.id.clone_from(&client.id);
        }
        if icon.key.is_none() {
            icon.key.clone_from(&client.key);
        }
        if !client.tip.trim().is_empty() {
            icon.name.clone_from(&client.tip);
        }
        if client.picture.is_some() {
            icon.picture.clone_from(&client.picture);
            icon.plain = client.plain;
        }
    }
    // In shell mode our device button is not an Explorer snapshot. Sort it
    // with the live programs, not ahead of them. Leave Explorer's order alone.
    if icons.len() == 1 && icons[0].id == REMOVAL {
        let mut device = icons.pop().unwrap();
        if device.picture.is_none()
            && let Some((picture, plain)) = &pins.removal
        {
            device.picture = Some(picture.clone());
            device.plain = *plain;
        }
        additional.push(device);
    }
    additional.sort_by_key(|icon| place(&icon.key).unwrap_or(usize::MAX));
    icons.extend(additional);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_status_icons_do_not_need_a_click_message() {
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .unwrap();
        let address = Address {
            window: window.into(),
            uid: 0,
            guid: None,
        };
        let link = Link::default();
        let mut icons = Vec::new();
        let change = |message, callback, hidden| Update {
            message,
            address,
            callback,
            hidden,
            ..Default::default()
        };
        let picture = Picture {
            width: 1,
            height: 1,
            pixels: Arc::from([15, 70, 140, 255]),
        };
        assert!(!link.update(change(NIM_MODIFY, None, None), Some(picture.clone())));
        link.merge(&mut icons);
        assert!(icons.is_empty());
        assert!(link.registered_processes().is_empty());
        assert!(link.update(change(NIM_ADD, None, None), Some(picture.clone())));
        assert!(!link.knows(&address));
        assert!(link.registered_processes().contains(&std::process::id()));
        link.merge(&mut icons);
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].picture, Some(picture));
        let id = icons[0].id.clone();
        assert!(link.update(change(NIM_MODIFY, None, Some(true)), None));
        link.merge(&mut icons);
        assert!(icons.is_empty());
        assert!(link.update(change(NIM_MODIFY, Some(WM_APP + 4), Some(false)), None));
        assert!(link.knows(&address));
        link.merge(&mut icons);
        assert_eq!(icons[0].id, id);
        // A new registration cannot inherit an old click callback.
        assert!(link.update(change(NIM_ADD, None, None), None));
        assert!(!link.knows(&address));
        link.merge(&mut icons);
        assert_eq!(icons.len(), 1);
        assert!(link.update(change(NIM_DELETE, None, None), None));
        link.merge(&mut icons);
        assert!(icons.is_empty());
        assert!(link.registered_processes().is_empty());
        assert!(link.update(change(NIM_ADD, None, None), None));
        assert!(link.update(
            Update {
                tip: Some("Status".into()),
                ..change(NIM_MODIFY, None, None)
            },
            None
        ));
        link.merge(&mut icons);
        assert_eq!(icons[0].name, "Status");
        unsafe { DestroyWindow(window) }.unwrap();
        link.merge(&mut icons);
        assert!(icons.is_empty());
    }

    #[test]
    fn the_snapshot_keeps_its_pin_but_yields_to_a_live_picture_and_new_changes() {
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
        }
        .unwrap();
        let address = Address {
            window: window.into(),
            uid: 7,
            guid: Some(windows::core::GUID::from_u128(7)),
        };
        let link = Link::default();
        let (key, application) = identify(address, std::process::id());
        let picture = |red| Picture {
            width: 1,
            height: 1,
            pixels: Arc::from([0, 0, red, 255]),
        };
        let saved = TrayIcon {
            id: "fallback".into(),
            key: key.clone(),
            promoted: true,
            name: "Test".into(),
            application: None,
            picture: Some(picture(10)),
            plain: false,
            process: None,
        };
        link.fallback(vec![saved], false);
        let mut icons = Vec::new();
        let tell = |message, red| {
            link.update(
                Update {
                    message,
                    address,
                    callback: Some(WM_APP + 10),
                    ..Default::default()
                },
                Some(picture(red)),
            )
        };
        tell(NIM_ADD, 20);
        assert!(!link.merge(&mut icons));
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].picture, Some(picture(20)));
        assert!(icons[0].promoted);
        assert_eq!(icons[0].key, key);
        let id = icons[0].id.clone();
        // Before Explorer has answered, the settings of Windows tell where an icon belongs.
        let early = Link::default();
        early.pins(snapshots::Pins {
            order: key.clone().into_iter().map(|key| (key, 0)).collect(),
            removal: None,
        });
        early.update(
            Update {
                message: NIM_ADD,
                address,
                callback: Some(WM_APP + 10),
                ..Default::default()
            },
            Some(picture(20)),
        );
        let mut first = Vec::new();
        early.merge(&mut first);
        assert!(first[0].promoted);
        assert!(first[0].name.is_empty());
        assert_eq!(first[0].application, application);
        assert_eq!(
            first[0].application,
            super::super::application(&std::env::current_exe().unwrap())
        );
        assert_eq!(icons[0].name, "Test");
        link.act(&TrayWish::Places(vec![(
            id.clone(),
            Rect::new(5, 5, 32, 32),
        )]));
        tell(NIM_MODIFY, 30);
        assert!(!link.merge(&mut icons));
        assert_eq!(icons[0].picture, Some(picture(30)));
        link.act(&TrayWish::Places(Vec::new()));
        tell(NIM_MODIFY, 30);
        assert!(!link.merge(&mut icons));
        tell(NIM_MODIFY, 40);
        assert!(link.merge(&mut icons));
        link.act(&TrayWish::Viewing(true));
        assert!(!link.merge(&mut icons));
        tell(NIM_MODIFY, 50);
        assert!(!link.merge(&mut icons));
        link.act(&TrayWish::Viewing(false));
        tell(NIM_DELETE, 0);
        assert!(!link.merge(&mut icons));
        assert!(icons.is_empty());
        unsafe { DestroyWindow(window) }.unwrap();
    }

    #[test]
    fn the_shell_device_uses_its_saved_picture_and_place_only_while_connected() {
        let device = || TrayIcon {
            id: REMOVAL.into(),
            key: Some(REMOVAL.into()),
            name: String::new(),
            application: None,
            promoted: true,
            picture: None,
            plain: false,
            process: None,
        };
        let client = |id: &str| Client {
            id: id.into(),
            registered: true,
            key: Some(id.into()),
            application: None,
            tip: id.into(),
            recipient: Recipient {
                address: Address::default(),
                process: 0,
                message: WM_APP,
                version: 0,
            },
            picture: None,
            hidden: false,
            plain: false,
            activity: Activity::default(),
        };
        let clients = vec![client("chat"), client("calendar")];
        let picture = Picture {
            width: 1,
            height: 1,
            pixels: [255; 4].into(),
        };
        let mut pins = snapshots::Pins {
            order: [
                ("calendar".into(), 4),
                ("chat".into(), 73),
                (REMOVAL.into(), 77),
            ]
            .into(),
            removal: Some((picture.clone(), true)),
        };
        for (position, expected) in [(77, 2), (12, 1), (1, 0)] {
            pins.order.insert(REMOVAL.into(), position);
            let mut icons = vec![device()];
            merge(&mut icons, &clients, &pins);
            let usb = icons.remove(expected);
            assert_eq!(usb.id, REMOVAL);
            assert!(usb.plain && usb.promoted);
            assert_eq!(usb.picture.as_ref(), Some(&picture));
            let mut unplugged = Vec::new();
            merge(&mut unplugged, &clients, &pins);
            assert_eq!(icons, unplugged);
            assert_eq!(icons[0].id, "calendar");
            assert_eq!(icons[1].id, "chat");
        }
        pins.order.remove(REMOVAL);
        pins.removal = None;
        let mut icons = vec![device()];
        merge(&mut icons, &clients, &pins);
        assert_eq!(icons[2].id, REMOVAL);
        assert!(icons[2].picture.is_none());
    }

    #[test]
    fn signs_the_bar_has_itself_stay_out_of_the_list() {
        let icon = |data1: u32, name: &str| TrayIcon {
            id: name.into(),
            key: Some(format!(
                "guid:{:?}",
                windows::core::GUID::from_values(
                    data1,
                    0x23e3,
                    0x4229,
                    [0x82, 0xc1, 0xe4, 0x1c, 0xb6, 0x7d, 0x5b, 0x9c],
                )
            )),
            promoted: false,
            name: name.into(),
            application: None,
            picture: None,
            plain: true,
            process: None,
        };
        let link = Link::default();
        link.fallback(
            vec![icon(0x7820ae73, "Sound"), icon(0x7820ae78, "Drive")],
            false,
        );
        let mut icons = Vec::new();
        link.merge(&mut icons);
        assert_eq!(icons.len(), 1);
        assert!(icons[0].name == "Drive" && icons[0].promoted);
    }

    #[test]
    fn changes_behind_the_arrow_are_marked_until_they_turn_into_animation() {
        let start = Instant::now();
        let mut activity = Activity::default();
        assert!(!activity.marked);
        for second in 1..=3 {
            activity.picture(start + Duration::from_secs(second), true);
            assert!(activity.marked);
        }
        for second in 4..=8 {
            activity.picture(start + Duration::from_secs(second), true);
            assert!(!activity.marked);
        }
        activity.picture(start + Duration::from_secs(20), true);
        assert!(activity.marked);
        activity.picture(start + Duration::from_secs(21), false);
        assert!(!activity.marked);
    }
}
