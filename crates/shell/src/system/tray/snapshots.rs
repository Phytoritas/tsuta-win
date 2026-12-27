//! Windows keeps both the identities and the pictures it shows in Settings.
//! The cache outlives programs, so check each entry with the running shell.

use super::{REMOVAL, TrayIcon};
use crate::text::{taken, until_end};
use crate::windows::{Process, process_of, top_windows};
use crate::{Picture, Rect};
use std::collections::{HashMap, HashSet};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{
    KF_FLAG_DONT_VERIFY, NOTIFYICONIDENTIFIER, SHGetKnownFolderPath, Shell_NotifyIconGetRect,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, HWND_MESSAGE};
use windows::core::{GUID, HSTRING, Owned, PCWSTR, w};

type Owners = HashMap<String, Vec<HWND>>;
/// With their places in the order of Explorer.
type Listed = Vec<(Option<usize>, Entry)>;

/// What Settings lists. The key has to outlive the entries.
fn listed() -> Option<(Owned<HKEY>, Listed)> {
    let mut key = Owned::<HKEY>::default();
    let path = w!("Control Panel\\NotifyIconSettings");
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path, None, KEY_READ, &mut *key) }
        .ok()
        .ok()?;
    let order = Entry(*key, HSTRING::new())
        .bytes(w!("UIOrderList"), RRF_RT_REG_BINARY)
        .unwrap_or_default();
    let indices: HashMap<_, _> = order
        .as_chunks::<8>()
        .0
        .iter()
        .enumerate()
        .map(|(index, bytes)| (u64::from_le_bytes(*bytes).to_string(), index))
        .collect();
    let mut entries = Vec::new();
    let mut name = [0; 256];
    for index in 0.. {
        if unsafe { RegEnumKeyW(*key, index, Some(&mut name)) }.is_err() {
            break;
        }
        let name = until_end(&name);
        entries.push((indices.get(&name).copied(), Entry(*key, name.into())));
    }
    Some((key, entries))
}

#[derive(Default)]
pub(super) struct Pins {
    pub order: HashMap<String, usize>,
    pub removal: Option<(Picture, bool)>,
}

impl Pins {
    fn remember(
        &mut self,
        key: String,
        index: Option<usize>,
        picture: impl FnOnce() -> Option<(Picture, bool)>,
    ) {
        // The same GUID can survive an update under more than one subkey.
        // Prefer the earliest listed entry, retaining the image if the newer
        // entry has no snapshot yet.
        let place = index.unwrap_or(usize::MAX);
        let device = key == REMOVAL;
        let saved = self.order.entry(key).or_insert(usize::MAX);
        if device
            && (self.removal.is_none() || place < *saved)
            && let Some(icon) = picture()
        {
            self.removal = Some(icon);
        }
        *saved = (*saved).min(place);
    }
}

/// Read once when the host starts. Windows can record a position and picture
/// for Safely Remove Hardware without ever writing IsPromoted for it.
pub(super) fn promoted() -> Pins {
    let mut pins = Pins::default();
    let Some((_key, entries)) = listed() else {
        return pins;
    };
    for (index, entry) in entries {
        let promoted = entry.number(w!("IsPromoted")) == Some(1);
        let Some(key) = entry.identity(promoted) else {
            continue;
        };
        if promoted || key == REMOVAL {
            pins.remember(key, index, || entry.picture());
        }
    }
    pins
}

pub(super) fn read(mut buttons: Vec<(&mut TrayIcon, Rect)>, arrow: Option<Rect>) {
    let Some((_key, listed)) = listed() else {
        return;
    };
    let mut entries = Vec::new();
    let mut owners = None;
    for (index, entry) in listed {
        let tip = entry.text(w!("InitialTooltip")).unwrap_or_default();
        let exact = !tip.is_empty() && buttons.iter().any(|(icon, _)| icon.name == tip);
        if let Some((key, area)) = entry.locate(&mut owners, exact) {
            let promoted = if let Some(arrow) = arrow.filter(|area| !area.is_empty()) {
                !beside(area, arrow)
            } else {
                entry.number(w!("IsPromoted")) == Some(1)
            };
            entries.push(Saved {
                entry,
                index,
                key,
                tip,
                area,
                promoted,
            });
        }
    }
    match_buttons(&mut buttons, entries);
}

/// The programs of icons that Explorer has and we have not heard of.
pub(super) fn unheard(heard: &HashSet<String>) -> HashSet<(String, u32)> {
    let mut owners = None;
    let mut missing = HashSet::new();
    for (_, entry) in listed().iter().flat_map(|(_key, entries)| entries) {
        if let Some(key) = entry.identity(true)
            && !heard.contains(&key)
            && let Some(path) = entry.text(w!("ExecutablePath"))
            && let Some(windows) = owners
                .get_or_insert_with(by_program)
                .get(&executable(&path).unwrap_or_default())
                .cloned()
            && entry.locate(&mut owners, false).is_some()
        {
            let processes = windows.into_iter().map(process_of);
            missing.extend(processes.map(|process| (key.clone(), process)));
        }
    }
    missing
}

struct Entry(HKEY, HSTRING);

struct Saved {
    entry: Entry,
    index: Option<usize>,
    key: String,
    area: Rect,
    tip: String,
    promoted: bool,
}

impl Saved {
    fn give(self, icon: &mut TrayIcon) {
        // The executable belongs to a matched live button, not just a stale registry row.
        icon.application = self
            .entry
            .text(w!("ExecutablePath"))
            .as_deref()
            .and_then(|path| super::application(std::path::Path::new(path)));
        icon.key = Some(self.key);
        if icon.picture.is_none()
            && let Some((picture, plain)) = self.entry.picture()
        {
            icon.picture = Some(picture);
            icon.plain = plain;
        }
    }
}

/// The shell and UI Automation round the same button apart by a pixel.
fn beside(one: Rect, other: Rect) -> bool {
    let far = [
        one.left - other.left,
        one.top - other.top,
        one.right - other.right,
        one.bottom - other.bottom,
    ];
    far.iter().all(|far| far.abs() * 8 <= other.width())
}

fn match_buttons(buttons: &mut [(&mut TrayIcon, Rect)], mut entries: Vec<Saved>) {
    // A shell rectangle identifies a single button whenever the panel is open.
    // When it is folded, all hidden entries report the same arrow rectangle.
    for (icon, area) in &mut *buttons {
        if let Some(found) = entries.iter().position(|s| match &icon.key {
            Some(key) => s.key == *key,
            None => !area.is_empty() && beside(s.area, *area),
        }) {
            entries.remove(found).give(icon);
        }
    }
    // Explorer can put a returning program in a different place. Pick out the
    // unique names first. Status text may have been appended to the tooltip.
    // The whole name counts before a beginning, or "App" would take the button of "App Beta".
    for whole in [true, false] {
        for i in (0..entries.len()).rev() {
            let fits = |saved: &Saved, icon: &TrayIcon| {
                icon.key.is_none()
                    && icon.promoted == saved.promoted
                    && !saved.tip.is_empty()
                    && if whole {
                        icon.name == saved.tip
                    } else {
                        icon.name.starts_with(&saved.tip)
                    }
            };
            let mut matching = (0..buttons.len()).filter(|at| fits(&entries[i], buttons[*at].0));
            if let Some(at) = matching.next()
                && matching.next().is_none()
                && entries.iter().filter(|s| fits(s, buttons[at].0)).count() == 1
            {
                entries.remove(i).give(buttons[at].0);
            }
        }
    }
    // The folded island and UIOrderList use the same order. A partial
    // provider or a stale list must not shift everyone by one place.
    entries.sort_by_key(|s| s.index);
    for promoted in [true, false] {
        let missing = buttons
            .iter_mut()
            .filter(|(icon, _)| icon.key.is_none() && icon.promoted == promoted)
            .collect::<Vec<_>>();
        let (group, rest): (Vec<_>, Vec<_>) =
            entries.into_iter().partition(|s| s.promoted == promoted);
        entries = rest;
        if group.len() == missing.len()
            && (group.len() <= 1 || group.iter().all(|s| s.index.is_some()))
        {
            for (saved, (icon, _)) in group.into_iter().zip(missing) {
                saved.give(icon);
            }
        }
    }
}

impl Entry {
    fn bytes(&self, name: PCWSTR, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
        let mut size = 0;
        unsafe {
            RegGetValueW(self.0, &self.1, name, kind, None, None, Some(&mut size))
                .ok()
                .ok()?;
            if size == 0 || size > 256 * 1024 {
                return None;
            }
            let mut bytes = vec![0u8; size as usize];
            let place = Some(bytes.as_mut_ptr().cast());
            RegGetValueW(self.0, &self.1, name, kind, None, place, Some(&mut size))
                .ok()
                .ok()?;
            bytes.truncate(size as usize);
            Some(bytes)
        }
    }

    fn number(&self, name: PCWSTR) -> Option<u32> {
        Some(u32::from_le_bytes(
            self.bytes(name, RRF_RT_REG_DWORD)?.try_into().ok()?,
        ))
    }

    fn text(&self, name: PCWSTR) -> Option<String> {
        let bytes = self.bytes(name, RRF_RT_REG_SZ)?;
        let letters = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>();
        Some(until_end(&letters))
    }

    fn picture(&self) -> Option<(Picture, bool)> {
        let bytes = self.bytes(w!("IconSnapshot"), RRF_RT_REG_BINARY)?;
        let picture = Picture::decode(&bytes, 64).ok()?;
        let plain = plain(&picture)?;
        Some((picture, plain))
    }

    fn identity(&self, include_programs: bool) -> Option<String> {
        if let Some(guid) = self.text(w!("IconGuid")) {
            let guid = GUID::try_from(guid.trim_matches(['{', '}'])).ok()?;
            return Some(format!("guid:{guid:?}"));
        }
        if !include_programs {
            return None;
        }
        let path = executable(&self.text(w!("ExecutablePath"))?)?;
        Some(format!("{}:{path}", self.number(w!("UID"))?))
    }

    fn locate(&self, owners: &mut Option<Owners>, exact: bool) -> Option<(String, Rect)> {
        let mut id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            ..Default::default()
        };
        let locate =
            |id: &NOTIFYICONIDENTIFIER| unsafe { Shell_NotifyIconGetRect(id) }.ok().map(Rect::from);
        if let Some(guid) = self.text(w!("IconGuid")) {
            id.guidItem = GUID::try_from(guid.trim_matches(['{', '}'])).ok()?;
            return Some((format!("guid:{:?}", id.guidItem), locate(&id)?));
        }
        id.uID = self.number(w!("UID"))?;
        let path = executable(&self.text(w!("ExecutablePath"))?)?;
        let owners = owners.get_or_insert_with(by_program);
        // Some processes refuse even a path query. Only check their windows
        // if this exact initial tooltip is still on a live button.
        let windows = owners
            .get(&path)
            .or_else(|| if exact { owners.get("") } else { None })?;
        let area = windows.iter().find_map(|&window| {
            id.hWnd = window;
            locate(&id)
        })?;
        Some((format!("{}:{path}", id.uID), area))
    }
}

fn executable(stored: &str) -> Option<String> {
    if let Some((folder, rest)) = stored
        .strip_prefix('{')
        .and_then(|path| path.split_once('}'))
    {
        let folder = GUID::try_from(folder).ok()?;
        let base = unsafe { SHGetKnownFolderPath(&folder, KF_FLAG_DONT_VERIFY, None) }.ok()?;
        Some(format!("{}{rest}", taken(base)?).to_lowercase())
    } else {
        Some(stored.to_lowercase())
    }
}

/// An icon may belong to a message-only window. Look up each program just once.
fn by_program() -> Owners {
    let mut paths = HashMap::new();
    let mut windows = Owners::new();
    let next = |after| unsafe { FindWindowExW(Some(HWND_MESSAGE), after, None, None) }.ok();
    let messages = std::iter::successors(next(None), |&window| next(Some(window)));
    for window in top_windows().into_iter().chain(messages) {
        let process = process_of(window);
        let path = paths.entry(process).or_insert_with(|| {
            let file = Process::open(process)?.path()?;
            Some(file.to_str()?.to_lowercase())
        });
        windows
            .entry(path.clone().unwrap_or_default())
            .or_default()
            .push(window);
    }
    windows
}

/// A single dark or light glyph needs the bar's ink on a different background.
pub(super) fn plain(picture: &Picture) -> Option<bool> {
    let mut visible = picture
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[3] >= 48)
        .peekable();
    visible.peek()?;
    let dark = visible
        .clone()
        .all(|pixel| pixel[..3].iter().all(|&part| part <= 36));
    let light = visible.all(|pixel| {
        pixel[..3]
            .iter()
            .all(|&part| pixel[3].saturating_sub(part) <= 36)
    });
    Some(dark || light)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_entries_do_not_displace_the_hardware_button() {
        let mut pins = Pins::default();
        let image = |shade| {
            Some((
                Picture {
                    width: 1,
                    height: 1,
                    pixels: vec![shade, 0, 0, 255].into(),
                },
                false,
            ))
        };
        pins.remember(REMOVAL.into(), None, || image(10));
        pins.remember(REMOVAL.into(), Some(77), || image(50));
        pins.remember(REMOVAL.into(), None, || None);
        pins.remember(REMOVAL.into(), Some(78), || image(60));
        pins.remember(REMOVAL.into(), Some(69), || None);
        assert_eq!(pins.order[REMOVAL], 69);
        assert_eq!(pins.removal.unwrap().0.pixels[0], 50);
    }

    fn button(name: &str) -> TrayIcon {
        TrayIcon {
            id: name.into(),
            name: name.into(),
            application: None,
            promoted: false,
            key: None,
            picture: Some(Picture {
                width: 1,
                height: 1,
                pixels: [0, 0, 0, 255].into(),
            }),
            plain: true,
            process: None,
        }
    }

    fn folded(index: usize, tip: &str) -> Saved {
        Saved {
            entry: Entry(HKEY::default(), HSTRING::new()),
            index: Some(index),
            key: index.to_string(),
            tip: tip.into(),
            area: Rect::new(460, 0, 40, 40),
            promoted: false,
        }
    }

    #[test]
    fn folded_buttons_share_a_rectangle_and_one_program_returned_out_of_order() {
        let mut icons = [button("A"), button("B"), button("Back again")];
        let mut buttons: Vec<_> = icons
            .iter_mut()
            .map(|icon| (icon, Rect::default()))
            .collect();
        match_buttons(
            &mut buttons,
            vec![folded(4, ""), folded(1, "Back"), folded(3, "")],
        );
        assert_eq!(icons.map(|icon| icon.key.unwrap()), ["3", "4", "1"]);
    }

    #[test]
    fn a_partial_provider_does_not_shift_the_remaining_pins() {
        let place = |left| Rect::new(left, 0, 56, 64);
        let mut icons = [button("A"), button("B"), button("C")];
        for icon in &mut icons {
            icon.promoted = true;
        }
        let mut buttons: Vec<_> = icons.iter_mut().zip([100, 156, 212].map(place)).collect();
        let entries = [(9, 99), (3, 211), (5, 155)].map(|(index, left)| Saved {
            area: place(left),
            promoted: true,
            ..folded(index, "")
        });
        match_buttons(&mut buttons, entries.into());
        assert_eq!(icons.map(|icon| icon.key.unwrap()), ["9", "5", "3"]);

        let mut beta = [button("App Beta")];
        let mut one: Vec<_> = beta
            .iter_mut()
            .map(|icon| (icon, Rect::default()))
            .collect();
        match_buttons(&mut one, vec![folded(1, "App Beta"), folded(2, "App")]);
        assert_eq!(beta[0].key.as_deref(), Some("1"));

        let mut icons = [button("A"), button("B")];
        let mut buttons: Vec<_> = icons
            .iter_mut()
            .map(|icon| (icon, Rect::default()))
            .collect();
        match_buttons(
            &mut buttons,
            vec![folded(3, ""), folded(7, ""), folded(2, "B")],
        );
        assert_eq!(icons.map(|icon| icon.key), [None, Some("2".into())]);
    }
}
