//! Resolve browser registrations on the worker. Never run a registry command or search PATH.
use std::path::Path;

use windows::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::{
    ASSOCF_IS_PROTOCOL, ASSOCF_NOTRUNCATE, ASSOCSTR_COMMAND, AssocQueryStringW,
};
use windows::core::{HSTRING, Owned, PWSTR, w};

const CLIENTS: &str = r"Software\Clients\StartMenuInternet";
const APPLICATIONS: &str = r"Software\RegisteredApplications";
const OPEN: &str = r"shell\open\command";

// The registered launcher starts a versioned copy in a child directory.
// Match the complete path, not just the name of the foreground executable.
fn whale_image(path: &Path, registered: &Image) -> bool {
    let Some(file) = path
        .file_name()
        .filter(|name| name.eq_ignore_ascii_case("whale.exe"))
    else {
        return false;
    };
    let matches = |path: &Path| path.to_str().and_then(Image::new).as_ref() == Some(registered);
    if matches(path) {
        return true;
    }
    let Some(folder) = path.parent() else {
        return false;
    };
    let Some(version) = folder.file_name().and_then(|v| v.to_str()) else {
        return false;
    };
    version.split('.').count() == 4
        && version
            .split('.')
            .all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        && folder
            .parent()
            .is_some_and(|parent| matches(&parent.join(file)))
}

pub(crate) fn whale_page(foreground: Option<&Path>) -> Option<&'static str> {
    let mut buffer = vec![0u16; 32768];
    let mut registry = Registry {
        view: KEY_WOW64_64KEY,
        buffer: &mut buffer,
    };
    for (root, page) in [
        (
            HKEY_CURRENT_USER,
            "defaultapps?registeredAppUser=Naver%20Whale",
        ),
        (
            HKEY_LOCAL_MACHINE,
            "defaultapps?registeredAppMachine=Naver%20Whale",
        ),
    ] {
        let Some(key) = registry.open(root, APPLICATIONS) else {
            continue;
        };
        let Some(path) = registry.value(*key, "Naver Whale") else {
            continue;
        };
        if !path
            .eq_ignore_ascii_case(r"Software\Clients\StartMenuInternet\Naver Whale\Capabilities")
        {
            continue;
        }
        if let Some(image) = registry.capabilities(root, &path)
            && foreground.is_none_or(|path| whale_image(path, &image))
        {
            return Some(page);
        }
    }
    None
}

#[derive(Default)]
pub(super) struct Browsers(Vec<Image>);

impl Browsers {
    pub(super) fn read() -> Self {
        let mut browsers = Self::default();
        let mut buffer = vec![0u16; 32768];

        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let mut registry = Registry {
                view,
                buffer: &mut buffer,
            };
            for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
                registry.clients(root, &mut browsers);
                registry.applications(root, &mut browsers);
            }
        }
        // The effective defaults need not have a RegisteredApplications entry.
        browsers.add(web_pair(|protocol| default_command(protocol, &mut buffer)));
        browsers
    }

    pub(super) fn contains(&self, program: &Path) -> bool {
        program
            .to_str()
            .and_then(Image::new)
            .is_some_and(|image| self.0.contains(&image))
    }

    fn add(&mut self, image: Option<Image>) {
        if let Some(image) = image
            && !self.0.contains(&image)
        {
            self.0.push(image);
        }
    }
}

struct Image(Vec<u16>);

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && unsafe { CompareStringOrdinal(&self.0, &other.0, true) } == CSTR_EQUAL
    }
}

impl Image {
    // Keep comparisons in memory. A registry value must never cause disk or network access.
    fn new(path: &str) -> Option<Self> {
        let path = path.strip_prefix(r"\\?\").unwrap_or(path);
        let [drive, b':', b'\\' | b'/', ..] = path.as_bytes() else {
            return None;
        };
        let rest = &path[3..];
        if !drive.is_ascii_alphabetic()
            || rest.contains([':', '"', '<', '>', '|', '*', '?', '%'])
            || rest.chars().any(char::is_control)
            || rest
                .split(['\\', '/'])
                .any(|part| part.is_empty() || part.ends_with([' ', '.']))
            || !Path::new(rest).extension()?.eq_ignore_ascii_case("exe")
        {
            return None;
        }
        Some(Self(path.replace('/', r"\").encode_utf16().collect()))
    }

    fn command(command: &str) -> Option<Self> {
        let command = command.trim_start_matches([' ', '\t']);
        let image = if let Some(quoted) = command.strip_prefix('"') {
            let (image, tail) = quoted.split_once('"')?;
            if !tail.is_empty() && !tail.starts_with([' ', '\t']) {
                return None;
            }
            image
        } else {
            // Never guess where an unquoted executable with spaces ends.
            command.split([' ', '\t']).next()?
        };
        // A shared interpreter or desktop host is not the browser it launches.
        let name = Path::new(image).file_name()?.to_str()?.to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "explorer.exe"
                | "rundll32.exe"
                | "cmd.exe"
                | "powershell.exe"
                | "pwsh.exe"
                | "wscript.exe"
                | "cscript.exe"
                | "openwith.exe"
                | "applicationframehost.exe"
        ) {
            return None;
        }
        Self::new(image)
    }
}

// Distinct ProgIDs are fine. A single URL association, or two different handlers, is not.
fn web_pair(mut command: impl FnMut(&str) -> Option<String>) -> Option<Image> {
    let http = Image::command(&command("http")?)?;
    let https = Image::command(&command("https")?)?;
    (http == https).then_some(http)
}

fn default_command(protocol: &str, buffer: &mut [u16]) -> Option<String> {
    let mut length = buffer.len() as u32;
    unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL | ASSOCF_NOTRUNCATE,
            ASSOCSTR_COMMAND,
            &HSTRING::from(protocol),
            w!("open"),
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut length,
        )
    }
    .ok()
    .ok()?;
    terminated(buffer.get(..length as usize)?)
}

fn terminated(value: &[u16]) -> Option<String> {
    let value = value.strip_suffix(&[0])?;
    if value.is_empty() || value.contains(&0) {
        return None;
    }
    String::from_utf16(value).ok()
}

struct Registry<'a> {
    view: REG_SAM_FLAGS,
    buffer: &'a mut [u16],
}

impl Registry<'_> {
    fn open(&self, root: HKEY, path: &str) -> Option<Owned<HKEY>> {
        let mut key = Owned::default();
        unsafe {
            RegOpenKeyExW(
                root,
                &HSTRING::from(path),
                None,
                KEY_READ | self.view,
                &mut *key,
            )
        }
        .ok()
        .ok()?;
        Some(key)
    }

    fn value(&mut self, key: HKEY, name: &str) -> Option<String> {
        let mut bytes = size_of_val(self.buffer) as u32;
        unsafe {
            RegGetValueW(
                key,
                None,
                &HSTRING::from(name),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                None,
                Some(self.buffer.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        }
        .ok()
        .ok()?;
        if !bytes.is_multiple_of(2) {
            return None;
        }
        terminated(self.buffer.get(..bytes as usize / 2)?)
    }

    fn command(&mut self, root: HKEY, id: &str) -> Option<String> {
        let key = self.open(root, &format!(r"{id}\{OPEN}"))?;
        self.value(*key, "")
    }

    fn capabilities(&mut self, root: HKEY, path: &str) -> Option<Image> {
        let urls = self.open(root, &format!(r"{path}\URLAssociations"))?;
        web_pair(|protocol| {
            let id = self.value(*urls, protocol)?;
            if id.contains(['\\', '/', ':']) {
                return None;
            }
            self.command(HKEY_CLASSES_ROOT, &id)
        })
    }

    fn clients(&mut self, root: HKEY, browsers: &mut Browsers) {
        let Some(key) = self.open(root, CLIENTS) else {
            return;
        };
        let mut name = [0u16; 256];
        for index in 0.. {
            if unsafe { RegEnumKeyW(*key, index, Some(&mut name)) }.is_err() {
                break;
            }
            let Some(end) = name.iter().position(|c| *c == 0) else {
                continue;
            };
            let Ok(client) = String::from_utf16(&name[..end]) else {
                continue;
            };
            // StartMenuInternet itself is an explicit browser registration, even for older clients.
            let path = format!(r"{CLIENTS}\{client}");
            browsers.add(
                self.command(root, &path)
                    .as_deref()
                    .and_then(Image::command),
            );
            browsers.add(self.capabilities(root, &format!(r"{path}\Capabilities")));
        }
    }

    fn applications(&mut self, root: HKEY, browsers: &mut Browsers) {
        let Some(key) = self.open(root, APPLICATIONS) else {
            return;
        };
        let mut name = vec![0u16; 16384];
        for index in 0.. {
            let mut length = name.len() as u32;
            let result = unsafe {
                RegEnumValueW(
                    *key,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if result.is_err() {
                break;
            }
            let Ok(app) = String::from_utf16(&name[..length as usize]) else {
                continue;
            };
            let Some(path) = self.value(*key, &app) else {
                continue;
            };
            if path
                .split_once('\\')
                .is_some_and(|(root, _)| root.eq_ignore_ascii_case("Software"))
            {
                browsers.add(self.capabilities(root, &path));
            }
        }
    }
}

#[cfg(test)]
mod tests;
