//! Only the initial shell goes through the logon lists. Enumeration finishes
//! before we start a program, since programs can edit their own registrations.
use super::*;
use crate::text::until_end;
use crate::workspace::link::Identity;
use std::os::windows::process::CommandExt;
use std::process::Command;
use windows::Win32::UI::WindowsAndMessaging::*;

pub(crate) fn start() {
    // Never run a user's startup applications with an administrator's token.
    if !Identity::own().is_ok_and(|id| id.trust == 0x2000) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("sign-in".into())
        .spawn(|| {
            let _apartment = crate::system::clipboard::drag::Apartment::enter();
            let safe = unsafe { GetSystemMetrics(SM_CLEANBOOT) != 0 };
            for once in [true, false] {
                for machine in [true, false] {
                    let root = if machine {
                        HKEY_LOCAL_MACHINE
                    } else {
                        HKEY_CURRENT_USER
                    };
                    if !blocked(machine, once) {
                        launch(root, Source::Run, once, safe);
                        if machine && cfg!(target_pointer_width = "64") {
                            launch(root, Source::Run32, once, safe);
                        }
                    }
                    if !once
                        && !safe
                        && let Some(path) = folder(machine)
                    {
                        let mut entries = Vec::new();
                        files(root, &path, &mut entries);
                        for item in entries.into_iter().filter(|item| item.on) {
                            if let Some(file) = &item.program.path {
                                open(file);
                            }
                        }
                    }
                }
            }
        });
}

fn blocked(machine: bool, once: bool) -> bool {
    let key = HSTRING::from(r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer");
    let scope = if machine {
        "LocalMachine"
    } else {
        "CurrentUser"
    };
    let suffix = if once { "RunOnce" } else { "Run" };
    let name = HSTRING::from(format!("Disable{scope}{suffix}"));
    [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
        .into_iter()
        .any(|root| {
            let mut data = 0u32;
            let mut n = 4;
            unsafe {
                RegGetValueW(
                    root,
                    &key,
                    &name,
                    RRF_RT_REG_DWORD,
                    None,
                    Some((&raw mut data).cast()),
                    Some(&mut n),
                )
            }
            .is_ok()
                && data != 0
        })
}

fn value(key: HKEY, name: &HSTRING) -> Option<String> {
    let mut data = vec![0u16; 32768];
    let mut n = size_of_val(&data[..]) as u32;
    unsafe {
        RegGetValueW(
            key,
            None,
            name,
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut n),
        )
        .ok()
        .ok()?;
    }
    Some(until_end(&data))
}

fn eligible(name: &str, once: bool, safe: bool) -> Option<bool> {
    if name.is_empty() {
        return None;
    }
    let prefix = &name[..name.len() - name.trim_start_matches(['!', '*']).len()];
    (!safe || once && prefix.contains('*')).then_some(once && prefix.contains('!'))
}

fn launch(root: HKEY, source: Source, once: bool, safe: bool) {
    let path = HSTRING::from(if once {
        format!("{RUN}Once")
    } else {
        RUN.to_string()
    });
    let mut access = KEY_QUERY_VALUE;
    if source == Source::Run32 {
        access |= KEY_WOW64_32KEY;
    }
    // Machine RunOnce belongs to elevated Windows setup. If the key cannot
    // be updated, leave it intact rather than launch it at every sign-in.
    if once {
        access |= KEY_SET_VALUE;
    }
    let Some(key) = Open::key(root, &path, access) else {
        return;
    };
    let mut entries = Vec::new();
    let mut letters = vec![0u16; 16384];
    for i in 0.. {
        let mut n = letters.len() as u32;
        if unsafe {
            RegEnumValueW(
                key.0,
                i,
                Some(PWSTR(letters.as_mut_ptr())),
                &mut n,
                None,
                None,
                None,
                None,
            )
        }
        .is_err()
        {
            break;
        }
        let name = String::from_utf16_lossy(&letters[..n as usize]);
        let Some(defer) = eligible(&name, once, safe) else {
            continue;
        };
        let value_name = HSTRING::from(&name);
        let id = Key {
            source,
            machine: root == HKEY_LOCAL_MACHINE,
            name,
        };
        if !once && !enabled(root, &id.approved(), &value_name).unwrap_or(false) {
            continue;
        }
        if let Some(command) = value(key.0, &value_name) {
            entries.push((value_name, command, defer));
        }
    }
    for (name, command, defer) in entries {
        if once && !defer && !erase(key.0, &name, &command) {
            continue;
        }
        let Some((path, arguments)) = split(&command) else {
            continue;
        };
        if std::env::current_exe()
            .is_ok_and(|own| own.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
        {
            continue;
        }
        let mut program = Command::new(path);
        if !arguments.is_empty() {
            program.raw_arg(arguments);
        }
        if let Ok(mut child) = program.spawn()
            && defer
        {
            // A long-lived one-shot program must not hold the rest of the
            // startup list hostage. Check again in case it re-registered.
            let machine = root == HKEY_LOCAL_MACHINE;
            let _ = std::thread::Builder::new()
                .name("RunOnce".into())
                .spawn(move || {
                    let root = if machine {
                        HKEY_LOCAL_MACHINE
                    } else {
                        HKEY_CURRENT_USER
                    };
                    if child.wait().is_ok()
                        && let Some(key) =
                            Open::key(root, &HSTRING::from(format!("{RUN}Once")), access)
                    {
                        erase(key.0, &name, &command);
                    }
                });
        }
    }
}

fn erase(key: HKEY, name: &HSTRING, command: &str) -> bool {
    value(key, name).as_deref() == Some(command) && unsafe { RegDeleteValueW(key, name) }.is_ok()
}

fn split(command: &str) -> Option<(PathBuf, &str)> {
    let path = executable(command)?;
    let command = command.trim_start();
    let length = path.to_str()?.len() + if command.starts_with('"') { 2 } else { 0 };
    Some((path, command.get(length..)?.trim_start()))
}

fn open(path: &Path) {
    let file = HSTRING::from(path.as_os_str());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let _ = unsafe { ShellExecuteExW(&mut info) };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_mode_and_deferred_removal_are_independent() {
        assert_eq!(eligible("*!install", true, true), Some(true));
        assert_eq!(eligible("!*install", true, true), Some(true));
        assert_eq!(eligible("!install", true, true), None);
        assert_eq!(eligible("!install", false, false), Some(false));
        assert_eq!(eligible("*install", false, true), None);
        assert_eq!(eligible("install", true, false), Some(false));
    }

    #[test]
    fn command_tail_is_kept_exactly_even_for_quoted_paths() {
        assert_eq!(
            split(r#" "C:\Two Words\하나.exe"   /p "x y" "#),
            Some((PathBuf::from(r"C:\Two Words\하나.exe"), r#"/p "x y" "#))
        );
        assert_eq!(
            split(r"C:\Two Words\program.exe -s"),
            Some((PathBuf::from(r"C:\Two Words\program.exe"), "-s"))
        );
        assert_eq!(
            split(r#"cmd /c "file.exe" --startup"#),
            Some((PathBuf::from("cmd"), r#"/c "file.exe" --startup"#))
        );
        assert_eq!(
            split(r"C:\dir.exe\data\file.exe /a"),
            Some((PathBuf::from(r"C:\dir.exe\data\file.exe"), "/a"))
        );
    }
}
