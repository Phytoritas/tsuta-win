//! Whale asks Windows directly, outside the desktop's settings receiver.
//! A failed activation is logged about 45 seconds *after* the click. Observe
//! the new Settings process instead, only while Whale has the foreground.
use crate::WindowId;
use crate::system::programs::Id;
use crate::windows::{Entry, Process, SettingsVisit, process_of, title};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;
use windows::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows::Win32::System::RemoteDesktop::{WTSEnumerateProcessesW, WTSFreeMemory};
use windows::Win32::System::SystemInformation::{GetSystemTimeAsFileTime, GetTickCount};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetShellWindow};

pub fn whale_defaults() -> Option<&'static str> {
    crate::browser::whale_page(None)
}

const SAMPLE: Duration = Duration::from_millis(350);
const GRACE: Duration = Duration::from_millis(650);

#[derive(Default)]
pub(crate) struct Watch(Option<(WindowId, u32, Sender<()>)>);

impl Watch {
    // Reuse the taskbar's foreground event. No registry or process scans
    // on the input thread and no idle worker when another app has focus.
    pub fn focus(&mut self, entry: Option<&Entry>) {
        let Some(entry) = entry.filter(|e| {
            e.program
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .is_some_and(|name| name.eq_ignore_ascii_case("whale.exe"))
        }) else {
            self.0 = None;
            return;
        };
        let (front, pid) = (entry.window, entry.process);
        if self
            .0
            .as_ref()
            .is_some_and(|&(w, p, _)| w == front && p == pid)
        {
            return;
        }
        let (stop, stopped) = channel();
        let since = ticks();
        self.0 = std::thread::Builder::new()
            .name("Whale defaults".into())
            .spawn(move || watch(front, pid, since, stopped))
            .ok()
            .map(|_| (front, pid, stop));
    }
}

fn ticks() -> u64 {
    let time = unsafe { GetSystemTimeAsFileTime() };
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

fn settings_tab(caption: &str) -> bool {
    matches!(
        caption,
        "설정 - Whale" | "Settings - Whale" | "설정 - 네이버 웨일" | "Settings - Naver Whale"
    )
}

fn recent_input() -> bool {
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetLastInputInfo(&mut last).as_bool() && GetTickCount().wrapping_sub(last.dwTime) < 2500
    }
}

// WTS supplies the executable names. Never inspect other programs' command
// lines. SettingsVisit verifies the full path, session, user and creation time.
fn processes_named(name: &str) -> Vec<u32> {
    let target: Vec<u16> = name.encode_utf16().collect();
    let mut rows = std::ptr::null_mut();
    let mut count = 0;
    let mut found = Vec::new();
    unsafe {
        if WTSEnumerateProcessesW(None, 0, 1, &mut rows, &mut count).is_ok() && !rows.is_null() {
            for row in std::slice::from_raw_parts(rows, count as usize) {
                if !row.pProcessName.is_null()
                    && row.pProcessName.as_wide().len() == target.len()
                    && CompareStringOrdinal(row.pProcessName.as_wide(), &target, true) == CSTR_EQUAL
                {
                    found.push(row.ProcessId);
                }
            }
            WTSFreeMemory(rows.cast());
        }
    }
    found
}

struct Activation {
    since: u64,
    waiting: Option<Id>,
}

impl Activation {
    fn delay(&self) -> Duration {
        if self.waiting.is_some() {
            GRACE
        } else {
            SAMPLE
        }
    }

    fn check(
        &mut self,
        now: u64,
        armed: bool,
        pending: impl FnOnce(Option<u32>, u64) -> Option<Id>,
    ) -> bool {
        if !armed {
            self.since = now;
            self.waiting = None;
            return false;
        }
        if let Some(app) = self.waiting.take() {
            // After the grace period, check the same process, not just the
            // same PID. No retry when the frame was shown or the app exited.
            return pending(Some(app.pid), app.started) == Some(app);
        }
        self.since = self.since.max(now.saturating_sub(15_000_000));
        if let Some(app) = pending(None, self.since) {
            self.since = app.started + 1;
            self.waiting = Some(app);
        }
        false
    }
}

fn watch(front: WindowId, pid: u32, since: u64, stopped: Receiver<()>) {
    let Some(path) = Process::open(pid).and_then(|p| p.path()) else {
        return;
    };
    let Some(page) = crate::browser::whale_page(Some(&path)) else {
        return;
    };
    let current = || {
        super::active()
            && process_of(unsafe { GetShellWindow() }) == std::process::id()
            && unsafe { GetForegroundWindow() } == front.handle()
            && process_of(front.handle()) == pid
    };
    let mut launch = Activation {
        since,
        waiting: None,
    };
    while stopped.recv_timeout(launch.delay()) == Err(RecvTimeoutError::Timeout) {
        let armed = current()
            && (launch.waiting.is_some() || recent_input())
            && settings_tab(&title(front.handle()));
        let offer = launch.check(ticks(), armed, |previous, since| match previous {
            Some(pid) => SettingsVisit::pending(pid, since),
            None => processes_named("SystemSettings.exe")
                .into_iter()
                .find_map(|pid| SettingsVisit::pending(pid, since)),
        });
        if offer
            && current()
            && let Ok(exe) = std::env::current_exe()
        {
            let _ = std::process::Command::new(exe)
                .arg("--windows-settings")
                .arg(format!("ms-settings:{page}"))
                .spawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offer_once_for_a_new_stalled_server_before_the_windows_timeout() {
        let mut launch = Activation {
            since: 100,
            waiting: None,
        };
        let app = Id {
            pid: 42,
            started: 150,
        };
        let stalled = |_: Option<u32>, since: u64| (app.started >= since).then_some(app);
        let first = launch.delay();
        assert!(!launch.check(200, true, stalled));
        assert!(first + launch.delay() <= Duration::from_secs(1));
        assert!(launch.check(200 + 6_500_000, true, stalled));
        assert!(!launch.check(200 + 10_000_000, true, stalled));
        assert!(launch.waiting.is_none());
        // A queued Windows retry 45 seconds later with no fresh input.
        assert!(!launch.check(450_000_200, false, |_, _| unreachable!()));
        assert!(!launch.check(451_000_200, true, stalled));
        assert!(launch.waiting.is_none());
    }

    #[test]
    fn leave_a_shown_frame_a_tab_change_or_a_reused_pid_alone() {
        let app = Id {
            pid: 50,
            started: 10,
        };
        for (armed, later) in [
            (true, None),
            (false, Some(app)),
            (true, Some(Id { started: 11, ..app })),
        ] {
            let mut launch = Activation {
                since: 0,
                waiting: None,
            };
            assert!(!launch.check(20, true, |_, _| Some(app)));
            assert!(!launch.check(6_500_020, armed, |pid, _| {
                assert_eq!(pid, Some(app.pid));
                later
            }));
            assert!(launch.waiting.is_none());
        }
    }

    #[test]
    fn only_whales_settings_tab_arms_the_fallback() {
        assert!(settings_tab("설정 - Whale"));
        assert!(settings_tab("Settings - Whale"));
        assert!(!settings_tab("설정 - Chrome"));
        assert!(!settings_tab("News - Whale"));
        assert!(!settings_tab("Not Settings - Whale"));
    }

    #[test]
    #[ignore = "requires a local Windows user session and a registered Whale browser"]
    fn discover_the_running_whale_and_our_process_without_opening_a_window() {
        let image = std::env::current_exe().unwrap();
        let name = image.file_name().unwrap().to_str().unwrap();
        assert!(processes_named(name).contains(&std::process::id()));
        assert!(SettingsVisit::pending(std::process::id(), 0).is_none());
        let paths: Vec<_> = processes_named("whale.exe")
            .into_iter()
            .filter_map(|pid| Process::open(pid)?.path())
            .collect();
        assert!(
            paths
                .iter()
                .any(|p| crate::browser::whale_page(Some(p)).is_some())
        );
    }
}
