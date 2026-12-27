//! Hides the taskbar of Windows while ours takes its place, and brings it back whatever happens. Explorer
//! keeps running all the time.

use super::Mode;
use crate::explorer::{taskbar, taskbars};
use crate::tidy::whole_window;
use crate::windows::Process;
use crate::{Rect, WindowId, store};
use serde::{Deserialize, Serialize};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetCurrentProcess, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE,
    SetProcessWorkingSetSize, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_ALWAYSONTOP, ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindowVisible, SW_HIDE, SW_SHOWNA, ShowWindowAsync,
};
use windows::core::w;

const WATCH: &str = "--watch-taskbar";

/// What has to be undone, and for which process. It lies on the disk while the taskbar is hidden.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Note {
    process: u32,
    started: u64,
    /// The taskbar already hid itself before.
    was_hiding: bool,
}

fn note_file(home: &Path) -> PathBuf {
    home.join("taskbar.json")
}

pub(crate) fn watching(home: &Path, process: u32, started: u64) -> bool {
    store::load::<Note>(&note_file(home))
        .is_some_and(|note| (note.process, note.started) == (process, started))
}

pub(super) fn windows_of_taskbar() -> Vec<HWND> {
    taskbar()
        .into_iter()
        .chain(taskbars(w!("Shell_SecondaryTrayWnd")))
        .collect()
}

pub(super) fn show(windows: &[HWND], on: bool) {
    for window in windows
        .iter()
        .filter(|window| unsafe { IsWindowVisible(**window) }.as_bool() != on)
    {
        let _ = unsafe { ShowWindowAsync(*window, if on { SW_SHOWNA } else { SW_HIDE }) };
    }
}

/// Explorer shows the taskbars of the other monitors once more after the work area changed. A change of the
/// colours would keep it too busy to hide them again, so this waits until they have been gone for a moment.
pub(super) fn stay_hidden(active: impl Fn() -> bool) {
    const STEP: Duration = Duration::from_millis(40);
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut gone_since = Instant::now();
    while active() && Instant::now() < deadline && gone_since.elapsed() < STEP * 10 {
        let windows = windows_of_taskbar();
        if windows
            .iter()
            .any(|window| unsafe { IsWindowVisible(*window) }.as_bool())
        {
            show(&windows, false);
            gone_since = Instant::now();
        }
        std::thread::sleep(STEP);
    }
}

fn state() -> u32 {
    let mut about = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    crate::system::tray::appbar(ABM_GETSTATE, &mut about) as u32
}

/// The places of a taskbar that does not hide itself. They stay reserved even when its windows are hidden.
pub(super) fn kept_places() -> Vec<Rect> {
    if state() & ABS_AUTOHIDE != 0 {
        return Vec::new();
    }
    windows_of_taskbar()
        .into_iter()
        .filter_map(|window| whole_window(WindowId::from(window)))
        .collect()
}

/// A taskbar that hides itself gives its part of the desktop free.
fn set_state(state: u32) {
    let mut about = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: taskbar().unwrap_or_default(),
        lParam: LPARAM(state as isize),
        ..Default::default()
    };
    crate::system::tray::appbar(ABM_SETSTATE, &mut about);
}

// A previous watcher can still be waiting for Explorer when a new run takes over.
// Do not let it restore the taskbar or erase the note during that handover.
pub(crate) fn handover(home: &Path) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(home.join("taskbar.lock"))
}

static OUR_WATCHER: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);

pub(crate) fn watcher_alive() -> bool {
    crate::pump::lock(&OUR_WATCHER)
        .as_mut()
        .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
}

pub(crate) fn watch(home: &Path, process: u32, started: u64) -> io::Result<()> {
    // Folders and snap may need recovery even when the bar is beside
    // Explorer. All three borrow the same watcher for this process.
    let mut current = crate::pump::lock(&OUR_WATCHER);
    if process == std::process::id()
        && let Some(child) = current.as_mut()
        && child.try_wait()?.is_none()
    {
        return Ok(());
    }
    let mut watcher = std::process::Command::new(std::env::current_exe()?);
    watcher
        .args([WATCH, &process.to_string(), &started.to_string()])
        .arg(home);
    let child = watcher.creation_flags(CREATE_NO_WINDOW.0).spawn()?;
    if process == std::process::id() {
        *current = Some(child);
    }
    Ok(())
}

/// Writes the note, starts the watcher and only then hides the taskbar.
pub(super) fn hide(home: &Path, active: impl Fn() -> bool) -> io::Result<()> {
    std::fs::create_dir_all(home)?;
    let _handover = handover(home)?;
    let own = std::process::id();
    let started = Process::open(own)
        .and_then(|process| process.started())
        .unwrap_or_default();
    // A note of a process that died tells how it was before.
    let earlier = store::load::<Note>(&note_file(home));
    let was_hiding = earlier.map_or_else(|| state() & ABS_AUTOHIDE != 0, |note| note.was_hiding);
    store::save(
        &note_file(home),
        &Note {
            process: own,
            started,
            was_hiding,
        },
    )?;
    watch(home, own, started)?;
    bring_back_after_panic(home);
    replace(Mode::Instead, active);
    Ok(())
}

/// A new Explorer has its own work area. Keep the original recovery note and watcher.
pub(super) fn replace(mode: Mode, active: impl Fn() -> bool) {
    if active() {
        prepare(mode, set_state, || {
            if active() {
                show(&windows_of_taskbar(), false);
            }
        });
    }
}

fn prepare(mode: Mode, apply: impl FnOnce(u32), hide: impl Fn()) {
    if mode == Mode::Instead {
        // Queue the hide before Explorer gets busy. Changing state can show it again.
        hide();
        apply(ABS_AUTOHIDE | ABS_ALWAYSONTOP);
        hide();
    }
}

/// Zero is a valid state. Only accept it from an Explorer that is still there.
fn show_and_read(was_hiding: bool) -> Option<bool> {
    let window = taskbar()?;
    let windows = windows_of_taskbar();
    show(&windows, true);
    set_state(if was_hiding {
        ABS_AUTOHIDE | ABS_ALWAYSONTOP
    } else {
        ABS_ALWAYSONTOP
    });
    let hiding = state() & ABS_AUTOHIDE != 0;
    (taskbar() == Some(window) && unsafe { IsWindowVisible(window) }.as_bool()).then_some(hiding)
}

/// False means Explorer is not ready yet. A different owner ends this watch.
fn finish(home: &Path, owner: (u32, u64), apply: impl FnOnce(bool) -> Option<bool>) -> bool {
    let file = note_file(home);
    if !file.exists() {
        return true;
    }
    let Ok(_handover) = handover(home) else {
        return false;
    };
    let Some(note) = store::load::<Note>(&file) else {
        return false;
    };
    if (note.process, note.started) != owner {
        return true;
    }
    apply(note.was_hiding) == Some(note.was_hiding) && std::fs::remove_file(file).is_ok()
}

pub(crate) fn restore(home: &Path) {
    if let Some(note) = store::load::<Note>(&note_file(home))
        && note.process == std::process::id()
    {
        finish(home, (note.process, note.started), show_and_read);
    }
}

/// Restore a previous run's taskbar, even when this run needs no reserved bar.
pub fn recover(home: &Path) {
    crate::snap::recover(home, None);
    let Some(note) = store::load::<Note>(&note_file(home)) else {
        return;
    };
    let started = Process::open(note.process).and_then(|process| process.started());
    if started != Some(note.started) && !finish(home, (note.process, note.started), show_and_read) {
        let _ = watch(home, note.process, note.started);
    }
}

/// The same before the program is removed. Nobody could do it afterwards, so this waits and tells whether it is done.
pub fn give_back(home: &Path) -> bool {
    let file = note_file(home);
    let deadline = Instant::now() + Duration::from_secs(10);
    while file.exists() {
        let Some(note) = store::load::<Note>(&file) else {
            return false;
        };
        let started = Process::open(note.process).and_then(|process| process.started());
        if started != Some(note.started)
            && finish(home, (note.process, note.started), show_and_read)
        {
            continue;
        }
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    crate::snap::recover(home, None)
}

fn bring_back_after_panic(home: &Path) {
    static HOOKED: Once = Once::new();
    let home = home.to_owned();
    HOOKED.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |about| {
            restore(&home);
            before(about);
        }));
    });
}

/// The program calls this first. When it was started as the watcher of the taskbar, this waits for the end of
/// the other process, brings the taskbar back and returns true. Then the program should end.
pub fn watch_taskbar_if_asked() -> bool {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let Some((process, started, home)) = asked(&arguments) else {
        return false;
    };
    let mut exited = false;
    unsafe {
        // Another process with the same number would have started at another time.
        let is_alive = Process::open(process).and_then(|known| known.started()) == Some(started);
        if is_alive && let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
            exited =
                WaitForSingleObject(handle, INFINITE) == windows::Win32::Foundation::WAIT_OBJECT_0;
            let _ = CloseHandle(handle);
        }
    }
    if exited || Process::open(process).and_then(|p| p.started()) != Some(started) {
        crate::file_window::recover(process, started);
    }
    // Explorer can be between processes or still starting its taskbar.
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        let snap = crate::snap::recover(&home, Some((process, started)));
        if finish(&home, (process, started), show_and_read) && snap {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    true
}

fn asked(arguments: &[std::ffi::OsString]) -> Option<(u32, u64, PathBuf)> {
    let [mode, process, started, home] = arguments else {
        return None;
    };
    let number = |text: &std::ffi::OsString| text.to_str()?.parse::<u64>().ok();
    let process = u32::try_from(number(process)?).ok()?;
    (mode == WATCH).then_some((process, number(started)?, home.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::TestFolder;
    use crate::windows::tests::TestWindow;

    #[test]
    fn a_fresh_explorer_is_hidden_before_and_after_asking_for_the_work_area() {
        use std::cell::RefCell;
        let steps = RefCell::new(Vec::new());
        let apply = |mode| {
            prepare(
                mode,
                |flags| steps.borrow_mut().push(Some(flags)),
                || steps.borrow_mut().push(None),
            )
        };
        apply(Mode::Beside);
        assert!(steps.borrow().is_empty());
        apply(Mode::Instead);
        assert_eq!(
            &*steps.borrow(),
            &[None, Some(ABS_AUTOHIDE | ABS_ALWAYSONTOP), None]
        );
    }

    #[test]
    fn the_watcher_understands_its_task() {
        let given = |text: &[&str]| asked(&text.iter().map(Into::into).collect::<Vec<_>>());
        assert_eq!(
            given(&[WATCH, "12", "99", r"C:\a b"]),
            Some((12, 99, r"C:\a b".into()))
        );
        assert_eq!(given(&[WATCH, "x", "99", "C:"]), None);
        assert_eq!(given(&["--tray"]), None);
    }

    #[test]
    fn without_a_note_nothing_is_touched() {
        let folder = TestFolder::new("taskbar");
        restore(&folder.0);
        recover(&folder.0);
        assert!(!note_file(&folder.0).exists());
    }

    #[test]
    fn a_note_of_a_living_process_stays() {
        let folder = TestFolder::new("taskbar-alive");
        let process = std::process::id();
        let started = Process::open(process).unwrap().started().unwrap();
        store::save(
            &note_file(&folder.0),
            &Note {
                process,
                started,
                was_hiding: false,
            },
        )
        .unwrap();
        recover(&folder.0);
        assert!(note_file(&folder.0).exists());
    }

    #[test]
    fn recovery_waits_for_a_read_back_and_stops_if_another_run_takes_over() {
        let folder = TestFolder::new("taskbar-recovery");
        let file = note_file(&folder.0);
        let owner = (1, 42);
        for was_hiding in [false, true] {
            let note = Note {
                process: owner.0,
                started: owner.1,
                was_hiding,
            };
            store::save(&file, &note).unwrap();
            let other = folder.0.join("trial");
            assert!(finish(&other, owner, |_| panic!("another home")));
            assert!(!other.exists());
            assert!(!finish(&folder.0, owner, |_| None));
            assert!(!finish(&folder.0, owner, |asked| Some(!asked)));
            assert_eq!(store::load::<Note>(&file), Some(note.clone()));
            let handover = handover(&folder.0).unwrap();
            assert!(!finish(&folder.0, owner, |_| panic!(
                "new run is taking over"
            )));
            drop(handover);
            assert!(finish(&folder.0, (1, 41), |_| panic!("old watcher")));
            assert_eq!(store::load::<Note>(&file), Some(note));
            assert!(finish(&folder.0, owner, |asked| {
                assert_eq!(asked, was_hiding);
                Some(asked)
            }));
            assert!(!file.exists());
        }
    }

    #[test]
    fn a_window_is_hidden_and_shown_without_waiting() {
        let window = TestWindow::tool("Tsuta taskbar stand-in");
        let handle = window.id.handle();
        for on in [false, true] {
            assert_ne!(unsafe { IsWindowVisible(handle) }.as_bool(), on);
            show(&[handle], on);
            // ShowWindowAsync posts to the fixture's thread. Observe the
            // transition rather than assuming that thread ran in 80 ms.
            let deadline = Instant::now() + Duration::from_secs(1);
            while unsafe { IsWindowVisible(handle) }.as_bool() != on {
                assert!(Instant::now() < deadline, "visibility did not reach {on}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    #[ignore = "hides the Windows taskbar for two seconds and changes whether it hides itself"]
    fn the_taskbar_goes_and_comes_back() {
        let folder = TestFolder::new("taskbar-real");
        let before = state();
        let own = std::process::id();
        store::save(
            &note_file(&folder.0),
            &Note {
                process: own,
                started: 0,
                was_hiding: before & ABS_AUTOHIDE != 0,
            },
        )
        .unwrap();
        set_state(ABS_AUTOHIDE | ABS_ALWAYSONTOP);
        show(&windows_of_taskbar(), false);
        std::thread::sleep(Duration::from_secs(2));
        restore(&folder.0);
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(state() & ABS_AUTOHIDE, before & ABS_AUTOHIDE);
        assert!(
            windows_of_taskbar()
                .iter()
                .all(|window| unsafe { IsWindowVisible(*window) }.as_bool())
        );
    }
}
