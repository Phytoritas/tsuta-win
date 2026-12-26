//! Explicit program launches. No PATH lookup in a folder selected by the user.
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{E_FAIL, ERROR_CANCELLED};
use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, Result, w};

pub fn editor(program: PathBuf, paths: Vec<PathBuf>) -> bool {
    if super::trial() || paths.is_empty() {
        return false;
    }
    let arguments: Vec<_> = paths.into_iter().map(PathBuf::into_os_string).collect();
    match tsuta_takeover::redirect(program.as_os_str(), &arguments) {
        Ok(false) => std::process::Command::new(program).args(arguments).spawn().is_ok(),
        Ok(true) => true,
        Err(_) => false,
    }
}

pub fn administrator(path: &Path) -> bool {
    if super::trial() || !super::places::disk(path) {
        return false;
    }
    super::apartment(|| {
        // The letter may have been reassigned while the menu was open.
        let drive = path.ancestors().last().ok_or(E_FAIL)?;
        if !matches!(unsafe { GetDriveTypeW(&HSTRING::from(drive)) }, 2 | 3) {
            return Err(E_FAIL.into());
        }
        let folder = path.to_str().ok_or(E_FAIL)?;
        // Windows Terminal treats semicolons as separators between commands.
        let terminal = std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join(r"Microsoft\WindowsApps\wt.exe"))
            .filter(|p| !folder.contains(';') && trellis_files::named(p).is_some_and(|e| !e.folder));
        if let Some(wt) = terminal
            && run_as(&wt, &terminal_args(folder)).is_ok()
        {
            return Ok(());
        }
        let mut buffer = [0; 32768];
        let len = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
        if len == 0 || len >= buffer.len() {
            return Err(E_FAIL.into());
        }
        let system = PathBuf::from(String::from_utf16_lossy(&buffer[..len]));
        run_as(&system.join(r"WindowsPowerShell\v1.0\powershell.exe"), &powershell_args(folder))
    })
    .is_ok()
}

fn run_as(program: &Path, args: &str) -> Result<()> {
    let (program, args) = (HSTRING::from(program), HSTRING::from(args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
        result => result,
    }
}

fn terminal_args(folder: &str) -> String {
    // CommandLineToArgvW pairs the backslashes before a quote, including the closing quote.
    let mut text = String::from("-d \"");
    let mut slashes = 0;
    for c in folder.chars() {
        if c == '\\' {
            slashes += 1;
        } else {
            let count = if c == '"' { slashes * 2 + 1 } else { slashes };
            text.extend(std::iter::repeat_n('\\', count));
            text.push(c);
            slashes = 0;
        }
    }
    text.extend(std::iter::repeat_n('\\', slashes * 2));
    text.push('"');
    text
}

fn powershell_args(folder: &str) -> String {
    // No part of a file name becomes PowerShell syntax, even with smart quotes, $, [ or ;.
    let units: Vec<_> = folder.encode_utf16().map(|u| u.to_string()).collect();
    format!(r#"-NoProfile -NoExit -Command "Set-Location -LiteralPath (-join [char[]]({}))""#, units.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};

    #[test]
    fn terminals_keep_the_whole_folder() {
        for path in [r"C:\", r"D:\내 문서\끝\", r#"C:\double\\"quote""#, r"Z:\a'b`$[1] ‘name’\📁"] {
            let line = HSTRING::from(format!("wt.exe {}", terminal_args(path)));
            let mut count = 0;
            unsafe {
                let args = CommandLineToArgvW(&line, &mut count);
                assert!(!args.is_null());
                assert_eq!(count, 3);
                assert_eq!((*args.add(1)).to_string().unwrap(), "-d");
                assert_eq!((*args.add(2)).to_string().unwrap(), path);
                let _ = LocalFree(Some(HLOCAL(args.cast())));
            }
            let powershell = powershell_args(path);
            let units = powershell.split("[char[]](").nth(1).unwrap().split(')').next().unwrap();
            let data: Vec<_> = units.split(',').map(|n| n.parse::<u16>().unwrap()).collect();
            assert_eq!(String::from_utf16(&data).unwrap(), path);
        }
    }
}
