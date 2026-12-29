//! Keep the request on the desktop's side. In particular, opening Settings
//! from an elevated tool must never start a second, elevated shell.
use std::io;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_PROGID, AssocQueryStringW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PWSTR, w};

const TAG: usize = u32::from_le_bytes(*b"TsWS") as usize;
const SETTINGS: &str = "ms-settings:";
const PACKAGE: &str = "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";

pub const NOTEPAD_NAME: &str = "Tsuta Notepad";
pub const NOTEPAD_PAGE: &str = "defaultapps?registeredAppUser=Tsuta%20Notepad";
pub const NOTEPAD_EXTENSIONS: [&str; 4] = [".txt", ".md", ".markdown", ".log"];

pub fn notepad_registered() -> bool {
    super::registry::read(HKEY_CURRENT_USER, r"Software\RegisteredApplications", NOTEPAD_NAME)
        .is_ok_and(|value| value == Some(super::registry::Value::text(r"Software\Tsuta Win\notepad\Capabilities")))
}

/// Query the effective association, not the list of programs offering to open a file.
pub fn notepad_defaults() -> [Option<bool>; 4] {
    NOTEPAD_EXTENSIONS.map(|ext| {
        let mut buffer = [0u16; 512];
        let mut size = buffer.len() as u32;
        let result = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_PROGID,
                &HSTRING::from(ext),
                None,
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut size,
            )
        };
        if result.0 != 0 {
            return None;
        }
        let end = buffer.iter().position(|&ch| ch == 0)?;
        Some(String::from_utf16_lossy(&buffer[..end]).eq_ignore_ascii_case("Tsuta.Win.notepad"))
    })
}

pub(super) fn needs_choice(defaults: [Option<bool>; 4]) -> bool {
    defaults.iter().any(|selected| *selected != Some(true))
}

pub fn choose_notepad() -> io::Result<()> {
    let page = if notepad_registered() { NOTEPAD_PAGE } else { "defaultapps" };
    let uri = format!("{SETTINGS}{page}");
    if ask(&uri)? { Ok(()) } else { launch(&uri) }
}

pub fn page(text: &str) -> Option<&str> {
    if text.get(..SETTINGS.len()).is_some_and(|scheme| scheme.eq_ignore_ascii_case(SETTINGS)) {
        return (!text.chars().any(char::is_control)).then_some(text);
    }
    if text.eq_ignore_ascii_case(PACKAGE)
        || text
            .split_once('\\')
            .is_some_and(|(folder, id)| folder.eq_ignore_ascii_case("shell:AppsFolder") && id.eq_ignore_ascii_case(PACKAGE))
    {
        return Some(SETTINGS);
    }
    None
}

/// For the Settings visit, after Explorer takes the desktop. Do not expand
/// environment variables inside a URI or parse it as a command line.
pub fn launch(uri: &str) -> io::Result<()> {
    let uri = page(uri).ok_or(io::ErrorKind::InvalidInput)?;
    super::windows::open(uri.as_ref(), "".as_ref(), None, false, false)
}

/// The companion bar can own settings navigation even while Windows
/// owns the desktop. Only contact its listener for a bare, unparameterized
/// page. Leave app-specific protocol arguments with the original handler.
fn companion(uri: &str) -> Option<windows::Win32::Foundation::HWND> {
    use windows::Win32::Foundation::HWND;
    let id = uri.get(SETTINGS.len()..)?;
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    let mut after = None;
    while let Ok(window) = unsafe { FindWindowExW(None, after, w!("Tsuta Shell Listener"), None) } {
        if unsafe { GetPropW(window, w!("Tsuta.Win.SettingsReceiver")) }.0 as usize == 1 {
            return Some(window);
        }
        if after == Some(window) || window == HWND::default() {
            break;
        }
        after = Some(window);
    }
    None
}

/// The desktop window while Tsuta stands in for Explorer.
pub(super) fn desktop() -> Option<windows::Win32::Foundation::HWND> {
    let desktop = unsafe { GetShellWindow() };
    (!desktop.is_invalid() && unsafe { GetPropW(desktop, w!("Tsuta.Win.Shell")) }.0 as usize == 1).then_some(desktop)
}

pub(super) fn ask(uri: &str) -> io::Result<bool> {
    let desktop = desktop();
    let ours = desktop.is_some();
    let Some(receiver) = desktop.or_else(|| companion(uri)) else { return Ok(false) };
    let data = COPYDATASTRUCT {
        dwData: TAG,
        cbData: uri.len().try_into().map_err(|_| io::ErrorKind::InvalidInput)?,
        lpData: uri.as_ptr().cast_mut().cast(),
    };
    let mut response = 0;
    let delivered = unsafe {
        SendMessageTimeoutW(
            receiver,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&raw const data as isize),
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT | SMTO_BLOCK,
            5000,
            Some(&mut response),
        )
    };
    if delivered.0 != 0 && response == 0 && !ours {
        // A definite refusal by the bar permits native dispatch. A timeout
        // is ambiguous and must not launch a second copy.
        return Ok(false);
    }
    if delivered.0 == 0 || response != 1 {
        return Err(io::Error::other("The desktop did not accept the Settings request"));
    }
    Ok(true)
}

/// # Safety
/// The argument must come from a WM_COPYDATA received by this window and
/// remain valid until the request has been copied.
pub unsafe fn request(message: LPARAM) -> Option<String> {
    let data = unsafe { (message.0 as *const COPYDATASTRUCT).as_ref()? };
    // No command line can exceed 32,767 UTF-16 code units.
    if data.dwData != TAG || data.lpData.is_null() || data.cbData > 3 * 32767 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data.lpData.cast(), data.cbData as usize) };
    page(std::str::from_utf8(bytes).ok()?).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_setup_offer_only_if_all_four_defaults_are_tsuta() {
        let selected = [Some(true); 4];
        assert!(!needs_choice(selected));
        for index in 0..NOTEPAD_EXTENSIONS.len() {
            for other in [Some(false), None] {
                let mut defaults = selected;
                defaults[index] = other;
                assert!(needs_choice(defaults));
            }
        }
    }

    #[test]
    fn settings_relay_never_accepts_a_program_or_another_scheme() {
        assert_eq!(NOTEPAD_PAGE, format!("defaultapps?registeredAppUser={}", NOTEPAD_NAME.replace(' ', "%20")));
        for wrong in ["", "ms-settings", "file:ms-settings:test", "app.exe", "ms-settings:\0", "ms-settings:\n--quit"] {
            assert_eq!(page(wrong), None);
        }
        for path in ["ms-settings:", "Ms-Settings:display", "ms-settings:defaultapps?registeredAppUser=test"] {
            assert_eq!(page(path), Some(path));
        }
        assert_eq!(page(&format!("shell:AppsFolder\\{PACKAGE}")), Some(SETTINGS));
        assert_eq!(page(PACKAGE), Some(SETTINGS));
    }

    #[test]
    fn a_request_must_be_tagged_and_contain_a_utf8_settings_link() {
        fn read(bytes: &[u8], tag: usize) -> Option<String> {
            let data = COPYDATASTRUCT { dwData: tag, cbData: bytes.len() as u32, lpData: bytes.as_ptr().cast_mut().cast() };
            unsafe { request(LPARAM(&raw const data as isize)) }
        }
        let page = "ms-settings:defaultapps?registeredAppUser=메모장%20글";
        assert_eq!(read(page.as_bytes(), TAG).as_deref(), Some(page));
        assert_eq!(read(page.as_bytes(), 0), None);
        assert_eq!(read(b"ms-settings:\xff", TAG), None);
        assert_eq!(read(b"file:example", TAG), None);
        assert_eq!(read(b"--quit", TAG), None);
    }
}
