//! The window shell32 looks up while our bar replaces Explorer's. It must
//! answer even while UI Automation or an appbar is waiting for Explorer.

use super::live::{CHANGED, Link, RAISE};
use super::wire::{Address, Update};
use super::{snapshots, trace};
use crate::Picture;
use crate::explorer::taskbar;
use crate::pump::{Ear, Listener, Pump};
use crate::windows::{process_of, top_windows};
use std::cell::Cell;
use std::sync::OnceLock;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{NIM_ADD, NIM_MODIFY};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Owned, PCWSTR, Result, w};

const CLASS: PCWSTR = w!("Shell_TrayWnd");
const BAND: PCWSTR = w!("TaskbandHWND");
const NOTIFICATION_STATE: u32 = WM_USER + 0xef;

mod appbar;
mod edges;
mod late;
pub(crate) use appbar::appbar;
pub(crate) use edges::recover_work;

const BAR_TIMEOUT: u32 = 5_000;
const ICON_TIMEOUT: u32 = 750;

pub(crate) struct Host {
    _pump: Pump<Window>,
}

impl Host {
    pub(crate) fn start(link: Link) -> std::io::Result<Self> {
        let make = move |_| {
            let window = Window::new(link)?;
            if !cfg!(test) && std::env::var_os("TSUTA_HOME").is_none() {
                window.relay.link.pins(snapshots::promoted());
                window.relay.announcement.set(Announcement::Start);
                window.relay.announce(window.handle);
            }
            Ok(window)
        };
        let refused =
            |error: windows::core::Error| trace(format_args!("tray host {:?}", error.code()));
        Pump::start("tray host", Ear::Messages, make, refused).map(|pump| Self { _pump: pump })
    }
}

struct Window {
    handle: HWND,
    relay: Box<Relay>,
}

impl Window {
    fn new(link: Link) -> Result<Self> {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        let instance = unsafe { GetModuleHandleW(None)? }.into();
        if !REGISTERED.get_or_init(|| {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: CLASS,
                ..Default::default()
            };
            unsafe { RegisterClassExW(&class) != 0 }
        }) {
            return Err(windows::core::Error::from_thread());
        }
        let relay = Box::new(Relay {
            link,
            ..Default::default()
        });
        let style = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT;
        let handle = unsafe {
            let handle = CreateWindowExW(
                style,
                CLASS,
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?;
            SetWindowLongPtrW(handle, GWLP_USERDATA, (&raw const *relay) as isize);
            let _ = ChangeWindowMessageFilterEx(handle, WM_COPYDATA, MSGFLT_ALLOW, None);
            handle
        };
        relay.link.host(handle);
        raise(handle);
        crate::desktop::tray_opened();
        Ok(Self { handle, relay })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Announcement {
    // A test or an isolated desktop never notifies real clients.
    #[default]
    Disabled,
    Start,
    Sent,
    Recover,
}

impl Announcement {
    fn behind(self) -> Self {
        match self {
            Self::Sent => Self::Recover,
            other => other,
        }
    }

    fn take(pending: &Cell<Self>, first: bool) -> Option<Self> {
        if first && matches!(pending.get(), Self::Start | Self::Recover) {
            Some(pending.replace(Self::Sent))
        } else {
            None
        }
    }
}

impl Relay {
    fn announce(&self, host: HWND) {
        let message = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        if message == 0 {
            return;
        }
        let first = unsafe { FindWindowW(CLASS, None) }.ok() == Some(host);
        let Some(pending) = Announcement::take(&self.announcement, first) else {
            return;
        };
        // If Explorer briefly received registrations in desktop mode, ask
        // only apps that have not already restored their icons. Never poll.
        let heard = (pending == Announcement::Recover).then(|| self.link.registered_processes());
        // Keep the restart handlers of our strips and keyboard out of this.
        let explorer = self.explorer();
        for window in top_windows() {
            let process = process_of(window);
            if process != std::process::id()
                && Some(window) != explorer
                && !heard.as_ref().is_some_and(|known| known.contains(&process))
            {
                let _ = unsafe { PostMessageW(Some(window), message, WPARAM(0), LPARAM(0)) };
            }
        }
    }
}

impl Listener for Window {
    fn message(&mut self, _: HWND, _: u32, _: WPARAM, _: LPARAM) -> Option<LRESULT> {
        None
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.relay.deliver_all();
        unsafe {
            SetWindowLongPtrW(self.handle, GWLP_USERDATA, 0);
            let _ = RemovePropW(self.handle, BAND);
            let _ = DestroyWindow(self.handle);
        }
        self.relay.link.host(HWND::default());
    }
}

fn raise(window: HWND) {
    let real = (!crate::desktop::active()).then(taskbar).flatten();
    // Taskbar button progress and overlays still belong to Explorer's task band.
    // Without Explorer we are the band. ITaskbarList fails for every program when
    // none is named, and some end over it. We need not answer its messages.
    let band = real.and_then(|bar| {
        let other = unsafe { GetPropW(bar, BAND) };
        (!other.is_invalid() && process_of(HWND(other.0)) == process_of(bar)).then_some(other)
    });
    let band = band.or_else(|| crate::desktop::active().then_some(HANDLE(window.0)));
    unsafe {
        if let Some(band) = band {
            let _ = SetPropW(window, BAND, Some(band));
        } else {
            let _ = RemovePropW(window, BAND);
        }
    }
    // Clients also use GetWindowRect on the first tray window.
    let area = real
        .and_then(|real| super::bounds(real.0 as isize))
        .or_else(|| crate::desktop::active().then(edges::primary).flatten())
        .unwrap_or_default();
    let flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_HIDEWINDOW;
    let _ = unsafe {
        SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            area.left,
            area.top,
            area.width(),
            area.height(),
            flags,
        )
    };
}

#[derive(Default)]
struct Relay {
    link: Link,
    announcement: Cell<Announcement>,
    explorer: Cell<Option<(HWND, u32)>>,
    late: late::Lates,
}

impl Relay {
    fn explorer(&self) -> Option<HWND> {
        if crate::desktop::active() {
            return None;
        }
        if let Some((window, process)) = self.explorer.get()
            && process_of(window) == process
        {
            return Some(window);
        }
        let window = taskbar()?;
        self.explorer.set(Some((window, process_of(window))));
        Some(window)
    }

    fn send(&self, w: WPARAM, l: LPARAM, timeout: u32) -> Option<LRESULT> {
        let window = self.explorer()?;
        let mut answer = 0;
        let mut flags = SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT;
        if timeout == ICON_TIMEOUT {
            // Keep rapid icon changes in the order in which they arrived.
            flags |= SMTO_BLOCK;
        }
        let sent = unsafe {
            SendMessageTimeoutW(window, WM_COPYDATA, w, l, flags, timeout, Some(&mut answer))
        };
        if sent.0 == 0 {
            trace(format_args!(
                "tray relay failed, limit={timeout}ms error={:?}",
                unsafe { GetLastError() }
            ));
            self.explorer.set(None);
            return None;
        }
        Some(LRESULT(answer as isize))
    }

    fn forward(&self, w: WPARAM, l: LPARAM) -> LRESULT {
        self.send(w, l, ICON_TIMEOUT).unwrap_or_default()
    }

    /// Shell32 asks the taskbar in private messages, for one whether a notification may appear now.
    /// Without an answer programs keep their notifications to themselves.
    fn pass(&self, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SHQueryUserNotificationState asks Shell_TrayWnd this way.
        if message == NOTIFICATION_STATE && w.0 == 0 && l.0 == 0 && crate::desktop::active() {
            return LRESULT(crate::system::quiet::notification_state().0 as isize);
        }
        let Some(window) = self.explorer() else {
            return LRESULT(0);
        };
        let mut answer = 0;
        unsafe {
            if InSendMessage().as_bool() {
                let flags = SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT;
                let place = Some(&raw mut answer);
                SendMessageTimeoutW(window, message, w, l, flags, ICON_TIMEOUT, place);
            } else {
                let _ = PostMessageW(Some(window), message, w, l);
            }
        }
        LRESULT(answer as isize)
    }

    fn register(&self, w: WPARAM, l: LPARAM, bytes: &[u8]) -> Option<LRESULT> {
        match self.send(w, l, ICON_TIMEOUT) {
            // TaskbarCreated also reaches clients already registered with Explorer.
            // Refresh their old entry so the client can proceed to SETVERSION.
            Some(LRESULT(0)) => {
                let mut update = bytes.to_vec();
                update[4..8].copy_from_slice(&NIM_MODIFY.0.to_le_bytes());
                let data = COPYDATASTRUCT {
                    dwData: 1,
                    cbData: update.len() as u32,
                    lpData: update.as_mut_ptr().cast(),
                };
                self.send(w, LPARAM((&raw const data) as isize), ICON_TIMEOUT)
            }
            reply => reply,
        }
    }

    unsafe fn receive(&self, window: HWND, w: WPARAM, l: LPARAM) -> LRESULT {
        // The system owns these two buffers only for this synchronous call.
        let Some(copy) = (unsafe { (l.0 as *const COPYDATASTRUCT).as_ref() }) else {
            return LRESULT(0);
        };
        if copy.dwData == 0 {
            if copy.cbData as usize == size_of::<appbar::Packet>() && !copy.lpData.is_null() {
                let packet = unsafe { copy.lpData.cast::<appbar::Packet>().read_unaligned() };
                if let Some(reply) = packet.reply(self, w) {
                    return reply;
                }
            }
            return self.send(w, l, BAR_TIMEOUT).unwrap_or_default();
        }
        if !matches!(copy.dwData, 1 | 3) || copy.lpData.is_null() || copy.cbData > 4096 {
            return self.forward(w, l);
        }
        let bytes =
            unsafe { std::slice::from_raw_parts(copy.lpData.cast::<u8>(), copy.cbData as usize) };
        if copy.dwData == 3 {
            // An app may synchronously ask for both corners as it opens.
            // The icon on our bar is authoritative. Ask Explorer only for
            // addresses that it still owns or while reading its layout.
            return self
                .link
                .position(bytes)
                .map(LRESULT)
                .unwrap_or_else(|| self.forward(w, l));
        }
        let Some(change) = Update::read(bytes) else {
            return self.forward(w, l);
        };
        if self.put_off(w, &change, bytes) {
            return LRESULT(1);
        }
        let copy = change
            .picture
            .and_then(|icon| unsafe { CopyIcon(icon).ok().map(|icon| Owned::new(icon)) });
        let message = change.message;
        let reply = if is_local(&change.address) {
            Some(LRESULT(1))
        } else if change.message == NIM_ADD {
            self.register(w, l, bytes)
        } else {
            self.send(w, l, ICON_TIMEOUT)
        };
        if copy.is_some() {
            self.begin_round(window);
        }
        let picture = copy.and_then(|icon| Picture::from_icon(*icon).ok());
        let known = self.link.update(change, picture);
        trace(format_args!(
            "client message={} reply={:?} known={known}",
            message.0,
            reply.map(|reply| reply.0)
        ));
        // Explorer can be busy for seconds. A program that takes this for a refusal
        // never tells which version of the messages it understands.
        reply.unwrap_or(LRESULT(known.into()))
    }
}

/// A local test registration must never enter Explorer's persistent history.
fn is_local(address: &Address) -> bool {
    cfg!(test) && process_of(address.window.handle()) == std::process::id()
}

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_COPYDATA | CHANGED | WM_TIMER | WM_COMMAND | WM_USER..WM_APP => {
                let relay = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Relay;
                if let Some(relay) = relay.as_ref() {
                    return match message {
                        CHANGED => {
                            relay.link.publish();
                            LRESULT(0)
                        }
                        WM_TIMER => {
                            relay.next_round(window);
                            LRESULT(0)
                        }
                        WM_COPYDATA => relay.receive(window, w, l),
                        _ => relay.pass(message, w, l),
                    };
                }
            }
            RAISE | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
                let relay = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Relay;
                if let Some(relay) = relay.as_ref() {
                    if FindWindowW(CLASS, None).ok() != Some(window) {
                        if crate::desktop::active() {
                            relay.announcement.set(relay.announcement.get().behind());
                        } else {
                            relay.link.was_behind();
                        }
                    }
                    raise(window);
                    if matches!(
                        relay.announcement.get(),
                        Announcement::Start | Announcement::Recover
                    ) {
                        relay.announce(window);
                    }
                }
                return LRESULT(0);
            }
            WM_CLOSE => return LRESULT(0),
            _ => {}
        }
        DefWindowProcW(window, message, w, l)
    }
}

#[cfg(test)]
mod tests {
    use super::super::TrayWish;
    use super::*;
    use crate::Rect;
    use crate::pump::Apartment;
    use windows::Win32::UI::Shell::*;

    #[test]
    fn one_announcement_after_the_tray_is_first_again() {
        use Announcement::*;
        let state = Cell::new(Disabled);
        state.set(state.get().behind());
        assert_eq!(Announcement::take(&state, true), None);
        state.set(Start);
        assert_eq!(Announcement::take(&state, false), None);
        state.set(state.get().behind());
        assert_eq!(Announcement::take(&state, true), Some(Start));
        assert_eq!(Announcement::take(&state, true), None);
        state.set(state.get().behind());
        state.set(state.get().behind());
        assert_eq!(Announcement::take(&state, false), None);
        assert_eq!(Announcement::take(&state, true), Some(Recover));
        assert_eq!(Announcement::take(&state, true), None);
    }

    #[test]
    #[ignore = "briefly places a second Shell_TrayWnd ahead of Explorer, without a broadcast"]
    fn local_client_sends_pictures_and_receives_its_own_callbacks() {
        let _apartment = Apartment::single();
        let _pixels = crate::monitors::TruePixels::new();
        let link = Link::default();
        let before = taskbar().unwrap();
        assert_eq!(unsafe { FindWindowW(CLASS, None) }.ok(), Some(before));
        let client = unsafe {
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
        let callback = WM_APP + 47;
        let mut icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: client,
            uID: 0x2a5c,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: callback,
            hIcon: unsafe { LoadIconW(None, IDI_INFORMATION) }.unwrap(),
            ..Default::default()
        };
        icon.szTip[..5].copy_from_slice(&[80, 114, 111, 98, 101]);
        let next = unsafe { LoadIconW(None, IDI_WARNING) }.unwrap();
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        let original = unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut data) };
        let area_before = data.rc;
        let started = std::time::Instant::now();
        // Use the same separate listener as real clients. A same-thread
        // SendMessage looks posted to InSendMessage and cannot test a reply.
        let host = Host::start(link.clone()).unwrap();
        let on_host = |work: fn(&Window)| {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            host._pump.run(move |window| {
                work(window);
                let _ = tx.send(window.handle.0 as isize);
            });
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
        };
        let handle = on_host(|_| {});
        let ours = unsafe { FindWindowW(CLASS, None) }.is_ok_and(|w| w.0 as isize == handle);
        if !ours {
            drop(host);
            panic!("the temporary host did not take first place");
        }
        assert_eq!(taskbar(), Some(before));
        data.rc = RECT::default();
        let through = appbar(ABM_GETTASKBARPOS, &mut data);
        let through_area = data.rc;
        let state = unsafe { SHQueryUserNotificationState() }.unwrap();
        assert_ne!(state.0, 0);
        assert_eq!(super::super::bounds(handle), Some(area_before.into()));
        let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) };
        let call =
            |message, item: &NOTIFYICONDATAW| unsafe { Shell_NotifyIconW(message, item) }.as_bool();
        assert!(
            call(NIM_ADD, &icon),
            "the local registration was not received"
        );
        let mut buttons = Vec::new();
        link.merge(&mut buttons);
        let button = buttons
            .iter()
            .find(|button| button.name == "Probe")
            .unwrap();
        let id = button.id.clone();
        let first = button.picture.clone().unwrap();
        icon.uFlags = NIF_ICON;
        icon.hIcon = next;
        assert!(call(NIM_MODIFY, &icon));
        // The picture comes with the timer, at the latest after these rounds.
        on_host(|window| {
            for _ in 0..late::ROUNDS_BEHIND_ARROW {
                window.relay.next_round(window.handle);
            }
        });
        buttons.clear();
        link.merge(&mut buttons);
        let changed = buttons.iter().find(|button| button.id == id).unwrap();
        assert_ne!(&first, changed.picture.as_ref().unwrap());
        let area = Rect::new(4100, 10, 32, 32);
        link.act(&TrayWish::Places(vec![(id.clone(), area)]));
        let identifier = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: client,
            uID: icon.uID,
            ..Default::default()
        };
        let position = unsafe { Shell_NotifyIconGetRect(&identifier) }.map(Rect::from);
        let events = || {
            let mut messages = Vec::new();
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, Some(client), callback, callback, PM_REMOVE) }
                .as_bool()
            {
                messages.push((msg.wParam.0, msg.lParam.0 as u32));
            }
            messages
        };
        link.act(&TrayWish::Press(id.clone()));
        assert_eq!(
            events(),
            [
                (icon.uID as usize, WM_LBUTTONDOWN),
                (icon.uID as usize, WM_LBUTTONUP)
            ]
        );
        icon.uFlags = Default::default();
        icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        assert!(call(NIM_SETVERSION, &icon));
        for wish in [
            TrayWish::Hover(id.clone()),
            TrayWish::Press(id.clone()),
            TrayWish::Double(id.clone()),
            TrayWish::Menu(id.clone()),
            TrayWish::Leave(id.clone()),
        ] {
            assert!(link.act(&wish));
        }
        let got = events();
        assert!(got.iter().all(|(_, l)| l >> 16 == icon.uID));
        assert_eq!(
            got.iter().map(|(_, l)| l & 0xffff).collect::<Vec<_>>(),
            [
                WM_MOUSEMOVE,
                NIN_POPUPOPEN,
                WM_LBUTTONDOWN,
                WM_LBUTTONUP,
                NIN_SELECT,
                WM_LBUTTONDBLCLK,
                WM_LBUTTONUP,
                WM_RBUTTONDOWN,
                WM_RBUTTONUP,
                WM_CONTEXTMENU,
                NIN_POPUPCLOSE
            ]
        );
        icon.uFlags = NIF_STATE;
        icon.dwState = NIS_HIDDEN;
        icon.dwStateMask = NIS_HIDDEN;
        assert!(call(NIM_MODIFY, &icon));
        buttons.clear();
        link.merge(&mut buttons);
        assert!(buttons.iter().all(|entry| entry.id != id));
        icon.dwState = Default::default();
        assert!(call(NIM_MODIFY, &icon));
        assert!(call(NIM_DELETE, &icon));
        assert!(!link.act(&TrayWish::Press(id)));
        drop(host);
        eprintln!("host lifetime {:?}", started.elapsed());
        let _ = unsafe { DestroyWindow(client) };
        assert_eq!(state, unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) });
        assert_eq!((through, through_area), (original, area_before));
        assert_eq!(position, Ok(area));
        assert_eq!(unsafe { FindWindowW(CLASS, None) }.ok(), Some(before));
    }
}
