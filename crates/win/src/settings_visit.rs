//! A Settings request can outlive the desktop which received it. This short
//! lived copy of Tsuta never owns the shell, its hooks or the bar's mutex.
use crate::host::Only;
use crate::settings;
use crate::words::either;
use std::cell::Cell;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use trellis_words::Language;
use tsuta_shell::desktop;
use tsuta_shell::windows::SettingsVisit;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, OpenEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HRESULT, HSTRING, Owned, PCWSTR, w};

const VISIT: i32 = 101;
const CLASSIC: i32 = 102;
const RESUME: i32 = 103;

// Only the single visit in this logon session owns this hint, from the end
// of the old desktop until Settings is dispatched. Not a sign-in marker.
const COLOURS: PCWSTR = w!("Local\\Tsuta-Win-SettingsVisit-Colours");

fn expect_colours(name: PCWSTR, enabled: bool) -> Option<Owned<HANDLE>> {
    if !enabled {
        return None;
    }
    let event = unsafe { Owned::new(CreateEventW(None, true, false, name).ok()?) };
    (unsafe { GetLastError() } != ERROR_ALREADY_EXISTS).then_some(event)
}

fn notifier(name: PCWSTR) -> Option<impl FnOnce() + Send + 'static> {
    // Open now, not after the queued work. A late callback must never wake a later visit.
    let event = unsafe { OwnedHandle::from_raw_handle(OpenEventW(EVENT_MODIFY_STATE, false, name).ok()?.0) };
    Some(move || {
        let _ = unsafe { SetEvent(HANDLE(event.as_raw_handle())) };
    })
}

pub(crate) fn colours_ready() -> Option<impl FnOnce() + Send + 'static> {
    notifier(COLOURS)
}

// Only fixed system applets, never a name, argument or path from the URI.
fn classic(page: &str) -> Option<(&'static str, &'static str)> {
    Some(match page {
        "sound" | "sound-devices" => ("mmsys.cpl", either("소리 제어판 열기", "Open the Sound control panel")),
        "mousetouchpad" => ("main.cpl", either("마우스 속성 열기", "Open Mouse Properties")),
        "keyboard" => ("keyboard", either("키보드 속성 열기", "Open Keyboard Properties")),
        "dateandtime" => ("timedate.cpl", either("날짜 및 시간 열기", "Open Date and Time")),
        "powersleep" => ("powercfg.cpl", either("전원 옵션 열기", "Open Power Options")),
        "regionlanguage" => ("intl.cpl", either("국가 또는 지역 열기", "Open Region")),
        "appsfeatures" => ("appwiz.cpl", either("프로그램 및 기능 열기", "Open Programs and Features")),
        "network" | "network-status" | "network-ethernet" => {
            ("ncpa.cpl", either("네트워크 연결 열기", "Open Network Connections"))
        }
        "network-proxy" => ("inetcpl.cpl", either("인터넷 속성 열기", "Open Internet Properties")),
        _ => return None,
    })
}

struct Visit<'a> {
    owner: HWND,
    whale: bool,
    returning: bool,
    bar: Option<&'a Child>,
    settings: Option<SettingsVisit>,
    gone_since: Cell<Option<Instant>>,
    automatic: Cell<bool>,
}

// A redraw or a change of frame can hide the window for a moment.
fn gone_for(since: &Cell<Option<Instant>>, gone: bool, now: Instant, grace: Duration) -> bool {
    if !gone {
        since.set(None);
        return false;
    }
    if let Some(start) = since.get() {
        return now.duration_since(start) >= grace;
    }
    since.set(Some(now));
    false
}

impl Visit<'_> {
    fn current(&self) -> bool {
        (unsafe { GetShellWindow() == self.owner })
            && self.bar.is_none_or(|bar| unsafe { WaitForSingleObject(HANDLE(bar.as_raw_handle()), 0) == WAIT_TIMEOUT })
    }

    fn can_return(&self) -> bool {
        self.current() && desktop::explorer_owns_desktop()
    }

    fn tick(&self, window: HWND) {
        if !self.current() {
            // A sign-out, explicit quit or update must not leave this dialog behind.
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            return;
        }
        let Some(settings) = &self.settings else { return };
        if !self.automatic.get()
            && gone_for(&self.gone_since, settings.disappeared(), Instant::now(), Duration::from_secs(1))
            && settings.clear()
        {
            let posted = unsafe { PostMessageW(Some(window), TDM_CLICK_BUTTON.0 as u32, WPARAM(RESUME as usize), LPARAM(0)) };
            self.automatic.set(posted.is_ok());
        }
    }

    fn finish(&self) -> bool {
        let Some(settings) = &self.settings else { return true };
        // Only the user's explicit Return may ask a window to close.
        if self.automatic.get() || !settings.tracked() {
            return settings.clear();
        }
        if !self.can_return() {
            return false;
        }
        if !settings.disappeared() && !settings.request_close() {
            return settings.clear();
        }
        self.gone_since.set(None);
        let started = Instant::now();
        while self.current() && started.elapsed() < Duration::from_secs(4) {
            if gone_for(&self.gone_since, settings.disappeared(), Instant::now(), Duration::from_millis(240)) {
                return settings.clear();
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        false
    }
}

unsafe extern "system" fn lifetime(window: HWND, message: u32, _: WPARAM, _: LPARAM, data: isize) -> HRESULT {
    // TaskDialogIndirect calls us synchronously while the borrowed Visit is live.
    let visit = unsafe { &*(data as *const Visit<'_>) };
    if message == TDN_CREATED.0 as u32 {
        if visit.whale && !visit.returning {
            // An out-of-process visitor cannot count on Windows giving it the
            // foreground. Make the choice visible over the browser, not behind it.
            let flags = SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = unsafe { SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
        }
        if std::env::var_os("TSUTA_SHELL_PROBE").is_some() {
            let stage = if visit.returning { RESUME } else { VISIT };
            let _ = unsafe { SetPropW(window, w!("Tsuta.Win.SettingsStage"), Some(HANDLE(stage as usize as _))) };
        }
    }
    if message == TDN_TIMER.0 as u32 {
        visit.tick(window);
    }
    S_OK
}

fn choose(visit: &Visit, title: &str, text: &str, choices: &[(i32, &str)]) -> io::Result<i32> {
    let title = HSTRING::from(title);
    let text = HSTRING::from(text);
    let labels: Vec<_> = choices.iter().map(|&(_, label)| HSTRING::from(label)).collect();
    let buttons: Vec<_> = choices
        .iter()
        .zip(&labels)
        .map(|(&(id, _), label)| TASKDIALOG_BUTTON { nButtonID: id, pszButtonText: PCWSTR(label.as_ptr()) })
        .collect();
    let mut flags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_USE_COMMAND_LINKS | TDF_CALLBACK_TIMER | TDF_CAN_BE_MINIMIZED;
    if visit.returning {
        flags |= TDF_NO_SET_FOREGROUND;
    }
    let dialog = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: flags,
        dwCommonButtons: if visit.returning { TDCBF_CLOSE_BUTTON } else { TDCBF_CANCEL_BUTTON },
        pszWindowTitle: w!("Tsuta Win"),
        pszMainInstruction: PCWSTR(title.as_ptr()),
        pszContent: PCWSTR(text.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: choices[0].0,
        pfCallback: Some(lifetime),
        lpCallbackData: std::ptr::from_ref(visit) as isize,
        ..Default::default()
    };
    let mut answer = 0;
    unsafe { TaskDialogIndirect(&dialog, Some(&mut answer), None, None)? };
    Ok(if visit.current() { answer } else { 0 })
}

fn visit(uri: &str) -> io::Result<()> {
    let home = settings::home();
    let saved = std::fs::read(home.join(settings::SETTINGS))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<settings::Settings>(&bytes).ok());
    if let Some(language) = saved.as_ref().and_then(|s| s.language.as_deref()).and_then(Language::from_code) {
        language.select();
    }
    let page = uri["ms-settings:".len()..].split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    let whale = page == "defaultapps" && desktop::whale_defaults() == Some(&uri["ms-settings:".len()..]);
    let title = if whale {
        either("네이버 웨일 기본 브라우저 설정", "Naver Whale default browser settings")
    } else {
        crate::deeds::windows::settings_name(&page).unwrap_or(either("Windows 설정", "Windows Settings"))
    };
    let mut choices = vec![(VISIT, either("탐색기로 전환하고 설정 열기", "Switch to Explorer and open Settings"))];
    if let Some((_, name)) = classic(&page) {
        choices.insert(0, (CLASSIC, name));
    }
    let notice = either(
        "Windows 설정을 쓰는 동안 탐색기 바탕 화면으로 바꿔요. 새로 열린 설정 창을 닫으면 Tsuta Win으로 돌아와요.",
        "Windows Settings needs the Explorer desktop. Close the new Settings window to return to Tsuta Win.",
    );
    let desktop_now = Visit {
        owner: unsafe { GetShellWindow() },
        whale,
        returning: false,
        bar: None,
        settings: None,
        gone_since: Cell::default(),
        automatic: Cell::default(),
    };
    match choose(&desktop_now, title, notice, &choices)? {
        CLASSIC => {
            let control = crate::session::tool_path("control.exe").ok_or(io::ErrorKind::NotFound)?;
            let (argument, _) = classic(&page).ok_or(io::ErrorKind::InvalidInput)?;
            let path = if argument == "keyboard" {
                std::path::PathBuf::from(argument)
            } else {
                crate::session::tool_path(argument).ok_or(io::ErrorKind::NotFound)?
            };
            Command::new(control).arg(path).spawn()?;
            return Ok(());
        }
        VISIT if desktop::running() => {}
        _ => return Ok(()),
    }
    let _returning = Only::returning(&home)?;
    desktop::return_to_explorer(|| Only::end_the_other(&home))?;
    if !desktop::explorer_owns_desktop() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    // Use the same path as --leave-shell, without changing the sign-in choice.
    // Even if the companion bar couldn't start, keep the return button.
    let ready = expect_colours(COLOURS, saved.is_some_and(|s| s.windows_colours));
    let bar = desktop::start_bar().ok();
    let mut explorer = Visit { owner: unsafe { GetShellWindow() }, returning: true, bar: bar.as_ref(), ..desktop_now };
    if let (Some(ready), Some(child)) = (ready, &bar)
        && explorer.current()
    {
        // The helper has no UI open. Never hold up the bar or require it to succeed.
        let _ = unsafe { WaitForMultipleObjects(&[*ready, HANDLE(child.as_raw_handle())], false, 250) };
    }
    if !explorer.can_return() {
        return Ok(());
    }
    explorer.settings = SettingsVisit::open(uri, || explorer.current()).ok();
    let mut text = match &explorer.settings {
        Some(settings) if settings.tracked() => either(
            "Windows 설정을 닫으면 Tsuta Win으로 돌아가요. 이 안내 창만 닫으면 이번 로그인 동안 탐색기를 계속 써요.",
            "Closing Settings returns you to Tsuta Win. Close just this dialog to keep Explorer for this session.",
        ),
        Some(_) => either(
            "이미 열려 있거나 새 창인지 확인할 수 없는 설정은 직접 닫고 돌아오세요. 이 안내 창만 닫으면 탐색기를 계속 써요.",
            "Settings may already have been open. Close it yourself before returning. Close this dialog to keep Explorer.",
        ),
        None => either(
            "설정을 열지 못했어요. 이 창을 닫으면 탐색기를 계속 써요.",
            "Settings didn’t open. Close this dialog to keep Explorer.",
        ),
    };
    let label = if explorer.settings.as_ref().is_some_and(SettingsVisit::tracked) {
        either("설정을 닫고 Tsuta Win으로 돌아가기", "Close Settings and return to Tsuta Win")
    } else {
        either("Tsuta Win 바탕 화면으로 돌아가기", "Return to the Tsuta Win desktop")
    };
    while explorer.can_return() && choose(&explorer, title, text, &[(RESUME, label)])? == RESUME {
        if explorer.finish() {
            if explorer.can_return() {
                Command::new(std::env::current_exe()?).arg("--shell-live").spawn()?;
            }
            break;
        }
        explorer.automatic.set(false);
        text = either(
            "Windows 설정이 아직 열려 있어요. 설정을 마치고 창을 닫은 뒤 다시 시도해 주세요. 이 안내 창만 닫으면 탐색기를 계속 써요.",
            "Settings is still open. Finish your changes, close Settings and try again. Close this dialog to keep Explorer.",
        );
    }
    Ok(())
}

/// Open a known page in the existing non-elevated bar. This entry point
/// never falls through to an arbitrary URL, applet, or command line.
pub fn route(request: &str) -> bool {
    let Some(uri) = routed_uri(request) else { return false };
    tsuta_takeover::redirect(uri.as_ref(), &[]).unwrap_or(false)
}

fn routed_uri(request: &str) -> Option<String> {
    use crate::deeds::windows::{settings_command, shared_page};
    let crate::session::Action::Page(key) = shared_page(settings_command(request)?) else { return None };
    Some(format!("ms-settings:{key}"))
}

/// Only a deliberate "Open Windows…" action bypasses the in-process
/// route. The visitor keeps its own lifetime across a desktop transition.
pub(crate) fn explicit(page: &'static str) -> bool {
    let uri = format!("ms-settings:{page}");
    if desktop::active() {
        return std::env::current_exe().and_then(|exe| Command::new(exe).args(["--windows-settings", &uri]).spawn()).is_ok();
    }
    tsuta_takeover::settings::launch(&uri).is_ok()
}

pub fn open(uri: &str) -> bool {
    let Some(uri) = tsuta_takeover::settings::page(uri) else { return false };
    if !desktop::running() {
        return false;
    }
    let Ok(lock) = (unsafe { CreateMutexW(None, false, w!("Local\\Tsuta-Win-SettingsVisit")) }) else { return false };
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let _lock = unsafe { Owned::new(lock) };
    if existing {
        return true;
    }
    if visit(uri).is_ok() {
        return true;
    }
    let text = either(
        "설정을 열지 못했어요. 바탕 화면을 확인한 뒤 다시 시도해 주세요.",
        "Could not open Settings. Check the desktop and try again.",
    );
    let _ = unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Tsuta Win"), MB_OK | MB_ICONERROR) };
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_themed_visit_can_wait_for_its_own_colour_work() {
        let storage = HSTRING::from(format!(r"Local\Tsuta-Win-Test-Colours-{}", std::process::id()));
        let name = PCWSTR(storage.as_ptr());
        assert!(notifier(name).is_none());
        assert!(expect_colours(name, false).is_none());
        assert!(notifier(name).is_none());
        let event = expect_colours(name, true).unwrap();
        assert!(expect_colours(name, true).is_none());
        let done = notifier(name).unwrap();
        assert_eq!(unsafe { WaitForSingleObject(*event, 0) }, WAIT_TIMEOUT);
        done();
        assert_eq!(unsafe { WaitForSingleObject(*event, 0) }, WAIT_OBJECT_0);
        let late = notifier(name).unwrap();
        drop(event);
        // A timed-out callback keeps its own event, not a second visit's.
        assert!(expect_colours(name, true).is_none());
        late();
        assert!(notifier(name).is_none());
    }

    #[test]
    fn a_briefly_hidden_window_does_not_return_the_desktop() {
        let since = Cell::default();
        let start = Instant::now();
        let check = |ms, gone| gone_for(&since, gone, start + Duration::from_millis(ms), Duration::from_secs(1));
        assert!(!check(0, true));
        assert!(!check(800, false));
        assert!(!check(1200, true));
        assert!(!check(2100, true));
        assert!(check(2200, true));
    }

    #[test]
    fn a_return_is_local_to_one_home_and_ends_with_its_last_caller() {
        let root = std::env::temp_dir().join(format!("Tsuta-handoff-test-{}", std::process::id()));
        assert!(!Only::returning_now(&root));
        let one = Only::returning(&root).unwrap();
        let two = Only::returning(&root).unwrap();
        assert!(Only::returning_now(&root));
        assert!(!Only::returning_now(&root.join("other")));
        drop(one);
        assert!(Only::returning_now(&root));
        drop(two);
        assert!(!Only::returning_now(&root));
    }

    #[test]
    fn only_fixed_applet_names_are_offered() {
        assert_eq!(classic("sound").unwrap().0, "mmsys.cpl");
        assert_eq!(classic("mousetouchpad").unwrap().0, "main.cpl");
        assert_eq!(classic("sound extra"), None);
        assert_eq!(classic("display"), None);
        assert_eq!(classic(""), None);
    }

    #[test]
    fn relay_normalizes_programs_and_features_to_one_registered_uri_only() {
        for query in [
            "MS-Settings:APPSFEATURES",
            "appwiz.cpl",
            "control /name Microsoft.ProgramsAndFeatures",
            "shell:::{7b81be6a-ce2b-4676-a29e-eb907a5126c5}",
        ] {
            assert_eq!(routed_uri(query).as_deref(), Some("ms-settings:appsfeatures"));
        }
        for invalid in ["control.exe", "UAC", "ms-settings:appsfeatures?x", "appwiz.cpl /quiet", "unknown.cpl"] {
            assert_eq!(routed_uri(invalid), None);
        }
    }
}
