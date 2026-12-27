//! A Settings request can outlive the desktop which received it. This short
//! lived copy of Tsuta never owns the shell, its hooks or the bar's mutex.
use crate::host::Only;
use crate::settings;
use crate::words::either;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command};
use trellis_words::Language;
use tsuta_shell::desktop;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HRESULT, HSTRING, Owned, PCWSTR, w};

const VISIT: i32 = 101;
const CLASSIC: i32 = 102;
const RESUME: i32 = 103;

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
    returning: bool,
    bar: Option<&'a Child>,
}

impl Visit<'_> {
    fn current(&self) -> bool {
        (unsafe { GetShellWindow() == self.owner })
            && self.bar.is_none_or(|bar| unsafe { WaitForSingleObject(HANDLE(bar.as_raw_handle()), 0) == WAIT_TIMEOUT })
    }
}

unsafe extern "system" fn lifetime(window: HWND, message: u32, _: WPARAM, _: LPARAM, data: isize) -> HRESULT {
    // TaskDialogIndirect calls us synchronously while the borrowed Visit is live.
    let visit = unsafe { &*(data as *const Visit<'_>) };
    if message == TDN_CREATED.0 as u32 && std::env::var_os("TSUTA_SHELL_PROBE").is_some() {
        let stage = if visit.returning { RESUME } else { VISIT };
        let _ = unsafe { SetPropW(window, w!("Tsuta.Win.SettingsStage"), Some(HANDLE(stage as usize as _))) };
    }
    if message == TDN_TIMER.0 as u32 && !visit.current() {
        // A sign-out, explicit quit or update must not leave this dialog behind.
        let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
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
    if let Ok(bytes) = std::fs::read(home.join(settings::SETTINGS))
        && let Ok(saved) = serde_json::from_slice::<settings::Settings>(&bytes)
        && let Some(language) = saved.language.as_deref().and_then(Language::from_code)
    {
        language.select();
    }
    let page = uri["ms-settings:".len()..].split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    let title = crate::deeds::windows::settings_name(&page).unwrap_or(either("Windows 설정", "Windows Settings"));
    let mut choices = vec![(VISIT, either("탐색기로 전환하고 설정 열기", "Switch to Explorer and open Settings"))];
    if let Some((_, name)) = classic(&page) {
        choices.insert(0, (CLASSIC, name));
    }
    let notice = either(
        "Windows 설정을 쓰려면 탐색기 바탕 화면으로 바꿔야 해요. 설정을 마치면 이 창에서 Tsuta Win으로 돌아올 수 있어요.",
        "Windows Settings needs the Explorer desktop. When you’re done, use this window to return to Tsuta Win.",
    );
    let desktop_now = Visit { owner: unsafe { GetShellWindow() }, returning: false, bar: None };
    match choose(&desktop_now, title, notice, &choices)? {
        CLASSIC => {
            let control = crate::session::tool_path("control.exe").ok_or(io::ErrorKind::NotFound)?;
            let (argument, _) = classic(&page).ok_or(io::ErrorKind::InvalidInput)?;
            Command::new(control).arg(argument).spawn()?;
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
    let bar = desktop::start_bar().ok();
    let explorer = Visit { owner: unsafe { GetShellWindow() }, returning: true, bar: bar.as_ref() };
    let opened = tsuta_takeover::settings::launch(uri).is_ok();
    let text = if opened {
        either(
            "설정을 마친 뒤 돌아오세요. 이 창만 닫으면 이번 로그인 동안 탐색기를 계속 써요.",
            "Return when you’re done with Settings. Close this window to keep using Explorer for this session.",
        )
    } else {
        either(
            "설정을 열지 못했어요. 탐색기에서 Win+I로 다시 시도할 수 있어요.",
            "Settings didn’t open. You can try Win+I on the Explorer desktop.",
        )
    };
    let resume = [(RESUME, either("Tsuta Win 바탕 화면으로 돌아가기", "Return to the Tsuta Win desktop"))];
    if choose(&explorer, title, text, &resume)? == RESUME && desktop::explorer_owns_desktop() {
        Command::new(std::env::current_exe()?).arg("--shell-live").spawn()?;
    }
    Ok(())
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
}
