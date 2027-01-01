//! When replacing the taskbar, take pictures and callbacks directly from the programs.
//! Explorer still owns the tray. Its buttons fill in for programs that haven't registered again.
//!
//! Adding an icon or the arrow for hidden icons changes the size of the notification area.
//! Check its window before asking Explorer for the buttons. Their names and pictures can
//! change many times per second, so refresh those on attention and program changes.

mod host;
mod live;
mod overflow;
mod pictures;
mod snapshots;
mod trace;
mod wire;

pub(crate) use host::{Host, appbar, recover_work};
pub use live::Balloon;
pub(crate) use live::Link;
use trace::trace;

use crate::counts::{Woke, woke};
use crate::pump::{Ear, Listener, Pump, lock};
use crate::windows::{process_of, top_windows};
use crate::{Picture, Rect, Sink, Trouble};
use pictures::{Print, cut_out};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, SAFEARRAY};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, Result, w};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrayState {
    /// From the left of the taskbar, then those behind its arrow.
    pub icons: Vec<TrayIcon>,
    /// Windows hides others behind an arrow.
    pub hidden: bool,
    /// A live picture behind the arrow changed while the pane was closed.
    pub attention: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrayIcon {
    /// Stays the same as long as the icon is there.
    pub id: String,
    /// The shell's GUID or executable and UID. Only for preferences, never for pressing.
    pub key: Option<String>,
    /// Windows would show it beside the clock.
    pub promoted: bool,
    /// What the program says about itself.
    pub name: String,
    /// The executable stem, never a path. Also available on a GUID-only registration.
    pub application: Option<Arc<str>>,
    /// None when neither a live picture nor a saved one is available.
    pub picture: Option<Picture>,
    /// It is a sign in one grey tone, made for the ground of the taskbar. On another one it needs another colour.
    pub plain: bool,
    /// Known as soon as the program itself has told about the icon.
    pub process: Option<u32>,
}

/// Safely remove hardware. It is only there while such a device is plugged in.
pub const REMOVAL: &str = "guid:7820AE78-23E3-4229-82C1-E41CB67D5B9C";

fn application(path: &std::path::Path) -> Option<Arc<str>> {
    let stem = path.file_stem()?.to_str()?.trim();
    (!stem.is_empty()).then(|| Arc::from(stem))
}

/// What the user wants from them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayWish {
    /// What a click on the icon with this id does.
    Press(String),
    Double(String),
    Hover(String),
    Leave(String),
    /// The visible pictures on the bar in physical desktop pixels.
    Places(Vec<(String, Rect)>),
    /// Where the program was invoked in the open list, in physical desktop pixels.
    Row(String, Rect),
    /// Opening the list acknowledges changes behind the arrow.
    Viewing(bool),
    /// Its menu.
    Menu(String),
    /// The panel with the icons Windows hides.
    Hidden,
    /// The arrow on the bar that was clicked, in desktop pixels.
    HiddenAt {
        arrow: Rect,
        at_bottom: bool,
    },
    /// Reads them again, because somebody looks or a program came or went.
    Look,
    /// Read again if the notification area changed, or if Explorer was unavailable.
    Check,
}

/// The cheap check runs at the caller's usual interval. There is no posted job
/// and no UI Automation call when the tray stays as it was.
#[derive(Default)]
enum Next {
    #[default]
    Waiting,
    Retry(Instant),
    Moved(isize, Rect),
}

fn bounds(window: isize) -> Option<Rect> {
    // The tray pump and the caller can have different DPI awareness.
    let _pixels = crate::monitors::TruePixels::new();
    let mut area = RECT::default();
    unsafe { GetWindowRect(HWND(window as *mut _), &mut area) }.ok()?;
    let area = Rect::from(area);
    (!area.is_empty()).then_some(area)
}

impl Next {
    fn changed(&mut self, now: Instant, area: impl FnOnce(isize) -> Option<Rect>) -> bool {
        let changed = match *self {
            Next::Waiting => false,
            Next::Retry(due) => now >= due,
            Next::Moved(window, before) => area(window) != Some(before),
        };
        if changed {
            *self = Next::Waiting;
        }
        changed
    }
}

type Check = Arc<Mutex<Next>>;

pub struct Tray(Worker, Check, Link);

enum Worker {
    Explorer(Pump<Keeper>),
    Desktop(Pump<Devices>),
}

/// Without Explorer there are no UI Automation buttons to sample. Programs
/// speak directly to the tray host, the shell supplies only the eject menu.
struct Devices(Link);

impl Devices {
    fn refresh(&self) {
        let icons = if crate::system::drives::devices().is_empty() {
            Vec::new()
        } else {
            vec![TrayIcon {
                id: REMOVAL.into(),
                key: Some(REMOVAL.into()),
                promoted: true,
                name: String::new(),
                application: None,
                picture: None,
                plain: false,
                process: None,
            }]
        };
        self.0.fallback(icons, false);
    }
}

impl Listener for Devices {
    fn message(&mut self, window: HWND, message: u32, w: WPARAM, _: LPARAM) -> Option<LRESULT> {
        match message {
            live::CHANGED => self.0.publish(),
            live::REREAD => self.0.rereading(),
            WM_DEVICECHANGE if matches!(w.0, 7 | 0x8000 | 0x8004) => unsafe {
                SetTimer(Some(window), 1, 400, None);
            },
            WM_TIMER => {
                let _ = unsafe { KillTimer(Some(window), 1) };
                self.refresh();
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        self.0.listen(HWND::default(), None);
    }
}

impl Tray {
    pub(crate) fn finish_in_background(self) {
        match self.0 {
            Worker::Desktop(pump) => pump.finish_in_background(),
            Worker::Explorer(pump) => pump.finish_in_background(),
        }
    }

    pub(crate) fn start(link: Link, sink: Sink, trouble: Trouble) -> std::io::Result<Tray> {
        let check = Check::default();
        let shared = check.clone();
        let clients = link.clone();
        if crate::desktop::active() {
            let make = move |window| {
                clients.listen(window, Some(sink));
                let devices = Devices(clients);
                devices.refresh();
                Ok(devices)
            };
            return Pump::start("removable devices", Ear::Broadcasts, make, trouble)
                .map(|pump| Tray(Worker::Desktop(pump), check, link));
        }
        let make = move |window| {
            trace(format_args!("starting"));
            Keeper::new(window, sink, shared, clients)
                .inspect_err(|e| trace(format_args!("start failed {:?}", e.code())))
        };
        Pump::start("tray", Ear::Broadcasts, make, trouble)
            .map(|pump| Tray(Worker::Explorer(pump), check, link))
    }

    pub fn wish(&self, wish: TrayWish) {
        if self.2.act(&wish) {
            return;
        }
        if matches!(wish, TrayWish::Check | TrayWish::Look) {
            self.2.check_order();
        }
        if wish == TrayWish::Check && !lock(&self.1).changed(Instant::now(), bounds) {
            return;
        }
        match &self.0 {
            Worker::Explorer(pump) => pump.run(move |keeper| keeper.carry_out(&wish)),
            Worker::Desktop(_) => self.2.publish(),
        }
    }
}

/// Icons of programs, and those of Windows itself with the arrow among them.
const ICON: &str = "NotifyItemIcon";
const OWN: &str = "SystemTrayIcon";
const CHEVRON: &str = "SystemTray.ChevronIconView";
const NOTIFY: &str = "SystemTray.NotifyIconView";
const VIEW: &str = "SystemTray.IconView";

/// A program needs a moment to answer a press with another picture.
const ANSWER: Duration = Duration::from_millis(400);
/// The time between two checks grows while no picture changes.
const BETWEEN: (Duration, Duration) = (Duration::from_secs(55), Duration::from_secs(235));
/// Somebody looks at them, so they are read again when that is so long ago.
const OLD: Duration = Duration::from_secs(1);

struct Keeper {
    window: HWND,
    link: Link,
    explorer_started: u32,
    automation: IUIAutomation,
    request: IUIAutomationCacheRequest,
    either: IUIAutomationCondition,
    taskbar: HWND,
    check: Check,
    /// The part of the taskbar with the icons. Searching all of it takes eight times as long.
    home: Option<IUIAutomationElement>,
    known: Vec<Known>,
    arrow: Option<IUIAutomationElement>,
    read_at: Option<Instant>,
    between: Duration,
    retries: u8,
    pressed: bool,
    opening: Option<overflow::Opening>,
    pending_arrow: Option<TrayWish>,
    /// The programs that were asked for an icon we had missed.
    asked: HashSet<(String, u32)>,
}

struct Known {
    icon: TrayIcon,
    /// Of the pixels the picture was cut out of.
    print: Option<u64>,
    button: IUIAutomationElement,
}

impl Keeper {
    fn new(window: HWND, sink: Sink, check: Check, link: Link) -> Result<Keeper> {
        let (automation, request, either) = unsafe {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let request = automation.CreateCacheRequest()?;
            request.SetTreeFilter(&automation.RawViewCondition()?)?;
            for property in [
                UIA_NamePropertyId,
                UIA_ClassNamePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_BoundingRectanglePropertyId,
            ] {
                request.AddProperty(property)?;
            }
            let id = |id: &str| {
                automation.CreatePropertyCondition(UIA_AutomationIdPropertyId, &id.into())
            };
            let class = |name: &str| {
                automation.CreatePropertyCondition(UIA_ClassNamePropertyId, &name.into())
            };
            let either = automation.CreateOrConditionFromNativeArray(&[
                Some(id(ICON)?),
                Some(id(OWN)?),
                Some(class(CHEVRON)?),
                Some(class(NOTIFY)?),
                Some(class(VIEW)?),
            ])?;
            (automation, request, either)
        };
        link.listen(window, Some(sink));
        let mut keeper = Keeper {
            window,
            link,
            explorer_started: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            automation,
            request,
            either,
            taskbar: HWND::default(),
            check,
            home: None,
            known: Vec::new(),
            arrow: None,
            read_at: None,
            between: BETWEEN.0,
            retries: 0,
            pressed: false,
            opening: None,
            pending_arrow: None,
            asked: HashSet::new(),
        };
        keeper.begin();
        Ok(keeper)
    }

    fn begin(&mut self) {
        self.taskbar = crate::explorer::taskbar().unwrap_or_default();
        self.home = None;
        self.arrow = None;
        self.known.clear();
        self.opening = None;
        self.asked.clear();
        self.retries = 3;
        self.read_after(ANSWER);
    }

    fn read_after(&self, time: Duration) {
        unsafe { SetTimer(Some(self.window), 1, time.as_millis() as u32, None) };
    }

    fn read(&mut self) {
        woke(Woke::Tray);
        // Sample before the read so a concurrent change is noticed next time.
        let frame = unsafe { FindWindowExW(Some(self.taskbar), None, w!("TrayNotifyWnd"), None) }
            .ok()
            .and_then(|window| {
                let handle = window.0 as isize;
                bounds(handle).map(|area| Next::Moved(handle, area))
            });
        self.read_at = Some(Instant::now());
        let old: Vec<_> = self.known.iter().map(|known| known.print).collect();
        // While the Explorer starts there is nothing to read. It tells when it is done.
        let found = self
            .find()
            .inspect_err(|e| trace(format_args!("find failed {:?}", e.code())))
            .is_ok();
        if !found {
            (self.known, self.arrow) = (Vec::new(), None);
            self.home = None;
        }
        let same = self.known.iter().map(|known| known.print).eq(old);
        self.between = if same {
            (self.between * 2).min(BETWEEN.1)
        } else {
            BETWEEN.0
        };
        *lock(&self.check) = frame
            .filter(|_| found && self.home.is_some())
            .unwrap_or_else(|| Next::Retry(Instant::now() + self.between));
        let icons = self.known.iter().map(|known| known.icon.clone()).collect();
        let state = self.link.fallback(icons, self.arrow.is_some());
        trace(format_args!(
            "visible={} icons={} promoted={} keys={} pictures={} arrow={} retries={}",
            unsafe { IsWindowVisible(self.taskbar) }.as_bool(),
            state.icons.len(),
            state.icons.iter().filter(|i| i.promoted).count(),
            state.icons.iter().filter(|i| i.key.is_some()).count(),
            state.icons.iter().filter(|i| i.picture.is_some()).count(),
            state.hidden,
            self.retries
        ));
        if self.pressed || matches!(self.retries, 1 | 3) {
            self.pressed = false;
            trace::inventory(&self.automation, self.taskbar);
        }
        if found && let Some(heard) = self.link.heard() {
            self.ask_again(&heard);
        }
        // TaskbarCreated can precede the XAML island and the return of tray clients.
        if (self.known.is_empty() || self.pending_arrow.is_some())
            && !state.hidden
            && self.retries != 0
        {
            self.retries -= 1;
            self.home = None;
            self.taskbar = crate::explorer::taskbar().unwrap_or_default();
            self.read_after(Duration::from_millis(1200));
        } else {
            self.retries = 0;
        }
        if self.retries == 0
            && let Some(wish) = self.pending_arrow.take()
            && self.arrow.is_some()
        {
            // Only retry a stale arrow once, never a program's action.
            self.act(&wish, false);
        }
    }

    /// A program registers its icon once more when it hears of a new taskbar. Only those are told
    /// whose icons Explorer took while it was in front of us.
    fn ask_again(&mut self, heard: &HashSet<String>) {
        let missing = self.link.during_read(|| snapshots::unheard(heard));
        let ours = [std::process::id(), process_of(self.taskbar)];
        let programs: HashSet<u32> = missing
            .into_iter()
            .filter(|one| !ours.contains(&one.1) && self.asked.insert(one.clone()))
            .map(|(_, process)| process)
            .collect();
        trace(format_args!("asked {} programs again", programs.len()));
        if programs.is_empty() {
            return;
        }
        for window in top_windows() {
            if programs.contains(&process_of(window)) {
                let started = self.explorer_started;
                let _ = unsafe { PostMessageW(Some(window), started, WPARAM(0), LPARAM(0)) };
            }
        }
    }

    fn below(&self, part: &IUIAutomationElement) -> Result<Buttons<IUIAutomationElement>> {
        unsafe {
            let found =
                part.FindAllBuildCache(TreeScope_Descendants, &self.either, &self.request)?;
            let count = found.Length()?;
            let mut empty = 0;
            let controls = (0..count).filter_map(|index| {
                let button = found.GetElement(index).ok()?;
                let area = Rect::from(button.CachedBoundingRectangle().unwrap_or_default());
                empty += usize::from(area.is_empty());
                let id = String::from_utf16_lossy(&button.CachedAutomationId().unwrap_or_default());
                let class = String::from_utf16_lossy(&button.CachedClassName().unwrap_or_default());
                let name = String::from_utf16_lossy(&button.CachedName().unwrap_or_default());
                Some((role(&id, &class, &name), button, area))
            });
            let buttons = Buttons::from_controls(controls);
            trace(format_args!(
                "buttons={count} empty rectangles={empty} usable={}",
                buttons.is_some()
            ));
            buttons.ok_or_else(|| windows::core::Error::from(E_FAIL))
        }
    }

    fn search(&mut self) -> Result<Buttons<IUIAutomationElement>> {
        // An apparently healthy provider may have lost all but the clock and network.
        if let Some(home) = self.home.take()
            && let Ok(buttons) = self.below(&home)
        {
            self.home = Some(home);
            return Ok(buttons);
        }
        // A hidden native parent may omit its XAML children from the UIA tree.
        // Ask their own providers directly before concluding that the tray is empty.
        let mut last = windows::core::Error::from(E_FAIL);
        for root in std::iter::once(self.taskbar).chain(islands(self.taskbar)) {
            let part = unsafe { self.automation.ElementFromHandle(root) };
            let result = part
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|part| self.below(part));
            trace(format_args!(
                "parent={} result={:?}",
                root == self.taskbar,
                result.as_ref().err().map(|e| e.code())
            ));
            match result {
                Ok(buttons) => {
                    // The arrow and promoted icons can have different parents.
                    self.home = part.ok();
                    return Ok(buttons);
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn find(&mut self) -> Result<()> {
        let Buttons { mut icons, arrow } = self.search()?;
        self.arrow = arrow;
        let promoted = icons.len();
        let print = self.print(&icons);
        if let Some(popup) =
            overflow::Opening::find(crate::windows::process_of(self.taskbar), false)
        {
            for root in std::iter::once(popup).chain(islands(popup)) {
                if let Ok(part) = unsafe { self.automation.ElementFromHandle(root) }
                    && let Ok(hidden) = self.below(&part)
                    && !hidden.icons.is_empty()
                {
                    icons.extend(hidden.icons);
                    break;
                }
            }
        }
        let old = std::mem::take(&mut self.known);
        for (index, (button, area)) in icons.iter().enumerate() {
            let id = button_id(unsafe { id_of(button) });
            let name = said_once(&String::from_utf16_lossy(
                &unsafe { button.CachedName() }.unwrap_or_default(),
            ));
            // The buttons overlap a little.
            let next = icons[..promoted]
                .get(index + 1)
                .map_or(area.right, |(_, next)| next.left);
            let cut_area = Rect {
                right: area.right.min(next),
                ..*area
            };
            let before = old.iter().find(|known| known.icon.id == id);
            let print = print.as_ref().filter(|_| index < promoted);
            let mark = print.map(|print| print.mark(cut_area));
            let changed = mark != before.and_then(|known| known.print);
            // A hidden taskbar can report success and still print a single solid colour.
            // Keep the last picture for the same button, even when that happens.
            let cut = print
                .filter(|_| changed)
                .and_then(|print| cut_out(print, cut_area));
            let last =
                before.and_then(|known| Some((known.icon.picture.clone()?, known.icon.plain)));
            let (picture, plain) = cut
                .or(last)
                .map_or((None, false), |(image, plain)| (Some(image), plain));
            self.known.push(Known {
                icon: TrayIcon {
                    id,
                    key: before.and_then(|known| known.icon.key.clone()),
                    promoted: index < promoted,
                    name,
                    application: before.and_then(|known| known.icon.application.clone()),
                    picture,
                    plain,
                    process: None,
                },
                print: mark.or_else(|| before.and_then(|known| known.print)),
                button: button.clone(),
            });
        }
        // Registration can lag behind the button after Explorer restarts.
        // An unresolved identity gets another chance on the next look.
        if self.known.iter().any(|known| known.icon.key.is_none()) {
            let arrow = self
                .arrow
                .as_ref()
                .and_then(|button| unsafe { button.CachedBoundingRectangle() }.ok())
                .map(Rect::from);
            let icons = self
                .known
                .iter_mut()
                .zip(icons)
                .map(|(known, (_, area))| (&mut known.icon, area));
            self.link
                .during_read(|| snapshots::read(icons.collect(), arrow));
        }
        Ok(())
    }

    /// What the taskbar draws around the icons. None while the pointer is over them, because then one of them has a
    /// light behind it.
    fn print(&self, icons: &[(IUIAutomationElement, Rect)]) -> Option<Print> {
        if icons.iter().any(|(_, area)| area.is_empty()) {
            return None;
        }
        let (first, last) = (icons.first()?.1, icons.last()?.1);
        let whole = Rect {
            right: last.right,
            ..first
        };
        let mut pointer = POINT::default();
        let _ = unsafe { GetCursorPos(&mut pointer) };
        if whole
            .inset(-8)
            .contains(&Rect::new(pointer.x, pointer.y, 1, 1))
        {
            return None;
        }
        let dpi = unsafe { GetDpiForWindow(self.taskbar) };
        Print::of(self.taskbar, whole, crate::pixels(16, dpi)).ok()
    }

    fn carry_out(&mut self, wish: &TrayWish) {
        self.act(wish, true);
    }

    fn act(&mut self, wish: &TrayWish, may_retry: bool) {
        let button = |keeper: &Keeper, id: &str| {
            let known = keeper.known.iter().find(|known| known.icon.id == id);
            known.map(|known| known.button.clone())
        };
        let press = |button: &IUIAutomationElement| unsafe {
            if let Ok(pattern) = button.GetCurrentPattern(UIA_InvokePatternId)
                && let Ok(invoke) = pattern.cast::<IUIAutomationInvokePattern>()
            {
                return invoke.Invoke();
            }
            if let Ok(pattern) = button.GetCurrentPattern(UIA_ExpandCollapsePatternId)
                && let Ok(expand) = pattern.cast::<IUIAutomationExpandCollapsePattern>()
            {
                return if expand.CurrentExpandCollapseState()? == ExpandCollapseState_Expanded {
                    expand.Collapse()
                } else {
                    expand.Expand()
                };
            }
            button
                .GetCurrentPattern(UIA_LegacyIAccessiblePatternId)?
                .cast::<IUIAutomationLegacyIAccessiblePattern>()?
                .DoDefaultAction()
        };
        match wish {
            TrayWish::Check => {
                // The overflow arrow can appear alongside the previous group
                // of icons. Search the taskbar again after a layout change.
                self.home = None;
                self.read();
                return;
            }
            TrayWish::Look => {
                if self.read_at.is_none_or(|before| before.elapsed() > OLD) {
                    // Entering the bar often precedes a press. A full UIA
                    // inventory must not run ahead of that press on this STA.
                    if self.known.is_empty() {
                        self.read();
                    } else {
                        self.read_after(ANSWER);
                    }
                }
                return;
            }
            _ => {}
        }
        // Only a press gives another program the right to come to the front.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        let opening = match *wish {
            TrayWish::HiddenAt { arrow, at_bottom } => {
                overflow::Opening::before_press(self.taskbar, arrow, at_bottom)
            }
            _ => None,
        };
        let arrow = matches!(wish, TrayWish::Hidden | TrayWish::HiddenAt { .. });
        if arrow {
            self.pending_arrow = None;
            self.opening = None;
        }
        let done = match wish {
            TrayWish::Press(id) | TrayWish::Double(id) => button(self, id).as_ref().map(press),
            TrayWish::Menu(id) => button(self, id)
                .map(|button| unsafe { button.cast::<IUIAutomationElement3>()?.ShowContextMenu() }),
            TrayWish::Hidden | TrayWish::HiddenAt { .. } => self.arrow.as_ref().map(press),
            TrayWish::Look
            | TrayWish::Check
            | TrayWish::Hover(_)
            | TrayWish::Leave(_)
            | TrayWish::Viewing(_)
            | TrayWish::Row(..)
            | TrayWish::Places(_) => unreachable!(),
        };
        trace(format_args!(
            "arrow press={} menu={} result={:?}",
            arrow,
            matches!(wish, TrayWish::Menu(_)),
            done.as_ref().map(|r| r.as_ref().err().map(|e| e.code()))
        ));
        self.pressed = true;
        match done {
            Some(Ok(())) => {
                if let Some(opening) = opening {
                    self.opening = Some(opening);
                    // Give Explorer time to show and size the popup.
                    unsafe { SetTimer(Some(self.window), 2, 65, None) };
                }
                self.read_after(ANSWER);
            }
            failed => {
                if may_retry && arrow && stale(failed.as_ref()) {
                    self.pending_arrow = Some(wish.clone());
                }
                self.begin();
            }
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.link.listen(HWND::default(), None);
    }
}

impl Listener for Keeper {
    fn message(
        &mut self,
        window: HWND,
        message: u32,
        wparam: WPARAM,
        _: LPARAM,
    ) -> Option<LRESULT> {
        match message {
            live::CHANGED => self.link.publish(),
            live::REREAD => {
                self.link.rereading();
                self.read_after(ANSWER);
            }
            WM_TIMER => {
                let _ = unsafe { KillTimer(Some(window), wparam.0) };
                if let Some(opening) = self.opening.take() {
                    if let Some(popup) = opening.window() {
                        opening.place(popup);
                    } else if wparam.0 == 2 {
                        // One last look on the usual refresh if the window has not appeared.
                        self.opening = Some(opening);
                    }
                }
                if wparam.0 == 1 {
                    self.read();
                }
            }
            _ if message == self.explorer_started => self.begin(),
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

fn stale(result: Option<&Result<()>>) -> bool {
    match result {
        None => true,
        Some(Err(e)) => e.code().0 as u32 == UIA_E_ELEMENTNOTAVAILABLE,
        Some(Ok(())) => false,
    }
}

fn class_of(window: HWND) -> String {
    let mut letters = [0; 256];
    let len = unsafe { GetClassNameW(window, &mut letters) };
    String::from_utf16_lossy(&letters[..len as usize])
}

fn children(taskbar: HWND) -> Vec<HWND> {
    unsafe extern "system" fn collect(child: HWND, out: LPARAM) -> BOOL {
        unsafe { &mut *(out.0 as *mut Vec<HWND>) }.push(child);
        BOOL(1)
    }
    let mut roots = Vec::new();
    if !taskbar.is_invalid() {
        let _ = unsafe {
            EnumChildWindows(
                Some(taskbar),
                Some(collect),
                LPARAM((&raw mut roots) as isize),
            )
        };
    }
    roots
}

fn islands(taskbar: HWND) -> impl Iterator<Item = HWND> {
    children(taskbar).into_iter().filter(|child| {
        matches!(
            class_of(*child).as_str(),
            "TrayNotifyWnd"
                | "Windows.UI.Composition.DesktopWindowContentBridge"
                | "Windows.UI.Input.InputSite.WindowClass"
                | "Windows.UI.Core.CoreWindow"
        )
    })
}

#[derive(Debug, PartialEq)]
enum Role {
    Icon,
    Arrow,
    System,
}

struct Buttons<T> {
    icons: Vec<(T, Rect)>,
    arrow: Option<T>,
}

impl<T> Buttons<T> {
    fn from_controls(controls: impl Iterator<Item = (Role, T, Rect)>) -> Option<Self> {
        let mut icons = Vec::new();
        let mut own = Vec::new();
        let mut arrow = None;
        for (role, button, area) in controls {
            match role {
                Role::Icon => icons.push((button, area)),
                Role::Arrow => arrow = Some(button),
                Role::System if !area.is_empty() => own.push((button, area)),
                Role::System => {}
            }
        }
        if icons.is_empty() && arrow.is_none() {
            return None;
        }
        // Hidden buttons can still be invoked. With no coordinates keep provider order
        // and use a generic icon (or the last picture) until Explorer draws them.
        if icons.iter().all(|(_, area)| !area.is_empty()) {
            icons.sort_by_key(|(_, area)| (area.top, area.left));
        }
        let arrow = arrow.or_else(|| {
            let first = icons
                .iter()
                .filter(|(_, area)| !area.is_empty())
                .map(|(_, area)| area.left)
                .min()?;
            own.into_iter()
                .min_by_key(|(_, area)| area.left)
                .filter(|(_, area)| area.left < first)
                .map(|(button, _)| button)
        });
        Some(Self { icons, arrow })
    }
}

fn role(id: &str, class: &str, name: &str) -> Role {
    if class == CHEVRON {
        Role::Arrow
    } else if id == ICON || class == NOTIFY {
        Role::Icon
    } else if name.contains("숨겨진")
        || name.to_lowercase().contains("hidden icons")
        || name.to_lowercase().contains("overflow")
    {
        Role::Arrow
    } else if class == VIEW && id.is_empty() && !name.is_empty() {
        Role::Icon
    } else {
        Role::System
    }
}

/// Explorer puts the name of the program in front of what its icon says, which often begins with it.
fn said_once(name: &str) -> String {
    let name = name.trim();
    name.match_indices(' ')
        .map(|(space, _)| (&name[..space], &name[space + 1..]))
        .find(|(program, rest)| rest.starts_with(program))
        .map_or(name, |(_, rest)| rest)
        .into()
}

fn button_id(runtime: Result<String>) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // Runtime IDs contain only numbers, minus signs and dots. An older click must
    // never be routed to a different icon after the tray has been reordered.
    runtime
        .ok()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| format!("temporary-{}", NEXT.fetch_add(1, Ordering::Relaxed)))
}

unsafe fn id_of(button: &IUIAutomationElement) -> Result<String> {
    unsafe {
        let list: *mut SAFEARRAY = button.GetRuntimeId()?;
        let mut numbers = std::ptr::null_mut();
        let read = SafeArrayAccessData(list, &mut numbers).and_then(|()| {
            let count = SafeArrayGetUBound(list, 1)? + 1;
            let numbers = std::slice::from_raw_parts(numbers.cast::<i32>(), count.max(0) as usize);
            let words: Vec<String> = numbers.iter().map(i32::to_string).collect();
            SafeArrayUnaccessData(list)?;
            Ok(words.join("."))
        });
        let _ = SafeArrayDestroy(list);
        read
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vanished_provider_can_be_asked_again_but_a_completed_press_cannot() {
        assert!(stale(None));
        assert!(stale(Some(&Err(windows::core::HRESULT(
            UIA_E_ELEMENTNOTAVAILABLE as i32
        )
        .into()))));
        assert!(!stale(Some(&Err(E_ACCESSDENIED.into()))));
        assert!(!stale(Some(&Ok(()))));
    }

    #[test]
    fn a_program_is_named_once() {
        for (heard, said) in [
            ("Probe Tool Probe Tool: ready", "Probe Tool: ready"),
            (" Probe\n\nConnected", "Probe\n\nConnected"),
            ("Probe: ready", "Probe: ready"),
            ("프로브 도구", "프로브 도구"),
            ("", ""),
        ] {
            assert_eq!(said_once(heard), said);
        }
    }

    #[test]
    fn empty_and_system_only_providers_do_not_hide_the_tray_island() {
        let area = Rect::new(500, 0, 32, 32);
        let clock = (role(OWN, VIEW, "Clock"), 1, area);
        let network = (role(OWN, VIEW, "Network"), 2, area);
        let arrow = (role("", CHEVRON, ""), 3, Rect::default());
        let providers = [vec![], vec![clock, network], vec![arrow]];
        let buttons = providers
            .into_iter()
            .find_map(|part| Buttons::from_controls(part.into_iter()))
            .unwrap();
        assert_eq!(buttons.arrow, Some(3));
        assert!(buttons.icons.is_empty());
        let icon = (role(ICON, VIEW, "Probe"), 4, Rect::default());
        let buttons = Buttons::from_controls(std::iter::once(icon)).unwrap();
        assert_eq!(buttons.icons, vec![(4, Rect::default())]);
        assert!(buttons.arrow.is_none());
    }

    #[test]
    fn unknown_runtime_ids_never_route_a_press_to_another_icon() {
        let first = button_id(Err(E_FAIL.into()));
        let second = button_id(Err(E_FAIL.into()));
        let empty = button_id(Ok(String::new()));
        let icons = [first, second.clone(), empty];
        assert_eq!(icons.iter().position(|id| id == &second), Some(1));
        assert_ne!(icons[1], icons[2]);
        assert!(!icons.contains(&button_id(Err(E_FAIL.into()))));
        assert_eq!(button_id(Ok("42.1".into())), "42.1");
    }

    #[test]
    fn promoted_icons_and_the_arrow_are_known_without_screen_coordinates() {
        assert_eq!(role(ICON, VIEW, "hidden icons"), Role::Icon);
        assert_eq!(role("", NOTIFY, "Probe"), Role::Icon);
        assert_eq!(role("", VIEW, "Probe"), Role::Icon);
        assert_eq!(role("", CHEVRON, ""), Role::Arrow);
        assert_eq!(role(OWN, VIEW, "Show hidden icons"), Role::Arrow);
        assert_eq!(role(OWN, VIEW, "숨겨진 아이콘 표시"), Role::Arrow);
        assert_eq!(role(OWN, VIEW, "Network"), Role::System);
    }

    #[test]
    fn check_only_on_a_changed_tray_or_a_failed_read() {
        let now = Instant::now();
        let icons = Rect::new(500, 0, 100, 32);
        let with_arrow = Rect::new(468, 0, 132, 32);
        let mut check = Next::Moved(1, icons);
        assert!(!check.changed(now + BETWEEN.1, |_| Some(icons)));
        assert!(check.changed(now, |_| Some(with_arrow)));
        assert!(!check.changed(now, |_| Some(with_arrow)));
        check = Next::Moved(1, with_arrow);
        assert!(check.changed(now, |_| None));
        check = Next::Retry(now + BETWEEN.0);
        assert!(!check.changed(now, |_| None));
        assert!(check.changed(now + BETWEEN.0, |_| None));
        assert!(!check.changed(now + BETWEEN.1, |_| None));
    }
}
