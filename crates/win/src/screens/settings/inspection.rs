//! Slow, read-only information belongs to a specific visit. Never enumerate
//! devices, contact the spooler or read permission choices on Win+I itself.
use super::*;
use windows::{
    Devices::Enumeration::{DeviceClass, DeviceInformation},
    Win32::{
        Globalization::GetUserDefaultLocaleName,
        Graphics::Printing::GetDefaultPrinterW,
        System::{
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW},
            Time::{DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation, TIME_ZONE_ID_INVALID},
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
        UI::WindowsAndMessaging::{GetSystemMetrics, NID_EXTERNAL_PEN, NID_INTEGRATED_PEN, SM_DIGITIZER, SM_MAXIMUMTOUCHES},
    },
    core::{HSTRING, PWSTR, w},
};

#[derive(Default)]
pub(super) struct Inspection {
    page: Option<Page>,
    serial: u64,
    pending: bool,
    rows: Vec<(String, String)>,
}

pub(super) struct Report {
    serial: u64,
    rows: Vec<(String, String)>,
}

enum Query {
    Clock,
    Printers,
    Devices(DeviceClass),
    Input,
    Permission(&'static str),
}

impl Query {
    fn for_page(page: Page) -> Option<Self> {
        use Page::*;
        Some(match page {
            Detail(
                "dateandtime" | "regionlanguage" | "regionformatting" | "windowsupdate-activehours" | "quietmomentsscheduled",
            )
            | Panel("Microsoft.DateAndTime" | "Microsoft.RegionAndLanguage") => Self::Clock,
            Detail("printers") | Panel("Microsoft.DevicesAndPrinters") => Self::Printers,
            Detail("sound-defaultinputproperties" | "sound-devices") => Self::Devices(DeviceClass::AudioCapture),
            Detail("camera") => Self::Devices(DeviceClass::VideoCapture),
            Detail("usb") => Self::Devices(DeviceClass::PortableStorageDevice),
            Detail("pen" | "devices-touch" | "easeofaccess-mousepointer") => Self::Input,
            Detail(name) => Self::Permission(capability(name)?),
            _ => return None,
        })
    }

    fn read(self, korean: bool) -> Vec<(String, String)> {
        let mut rows = Vec::new();
        let word = |ko, en| if korean { ko } else { en };
        let mut add = |ko: &str, en: &str, value: String| {
            if !value.trim().is_empty() {
                rows.push(((if korean { ko } else { en }).to_string(), value));
            }
        };
        match self {
            Self::Clock => {
                let mut zone = DYNAMIC_TIME_ZONE_INFORMATION::default();
                let result = unsafe { GetDynamicTimeZoneInformation(&mut zone) };
                if result != TIME_ZONE_ID_INVALID {
                    let name = if result == 2 { &zone.DaylightName } else { &zone.StandardName };
                    add("표준 시간대", "Time zone", text(name));
                }
                let mut locale = [0u16; 85];
                if unsafe { GetUserDefaultLocaleName(&mut locale) } > 0 {
                    add("지역 형식", "Regional format", text(&locale));
                }
            }
            Self::Input => {
                let touch = unsafe { GetSystemMetrics(SM_MAXIMUMTOUCHES) };
                let digitizer = unsafe { GetSystemMetrics(SM_DIGITIZER) } as u32;
                let pen = digitizer & (NID_INTEGRATED_PEN | NID_EXTERNAL_PEN) != 0;
                add("최대 터치 지점", "Maximum touch points", touch.to_string());
                let status = if pen { word("감지됨", "Detected") } else { word("감지되지 않음", "Not detected") };
                add("펜 입력", "Pen input", status.to_string());
            }
            Self::Permission(name) => {
                // A saved per-user choice is not an effective access check.
                // Policy, device settings and app-specific choices may differ.
                let value = match choice(name).as_deref() {
                    Some("Allow") => word("허용", "Allow"),
                    Some("Deny") => word("거부", "Deny"),
                    Some("Prompt") => word("확인 후 허용", "Ask first"),
                    _ => word("확인할 수 없음", "Unavailable"),
                };
                add("이 계정에 저장된 기본 선택", "Saved account preference", value.to_string());
            }
            Self::Printers | Self::Devices(_) => {
                let class = match self {
                    Self::Devices(class) => class,
                    _ => {
                        let mut buffer = [0u16; 1024];
                        let mut n = buffer.len() as u32;
                        if unsafe { GetDefaultPrinterW(Some(PWSTR(buffer.as_mut_ptr())), &mut n) }.as_bool() {
                            add("기본 프린터", "Default printer", text(&buffer));
                        }
                        DeviceClass::ImageScanner
                    }
                };
                if let Some(devices) = devices(class) {
                    let (ko, en) = match class {
                        DeviceClass::AudioCapture => ("입력 장치", "Input device"),
                        DeviceClass::VideoCapture => ("카메라", "Camera"),
                        DeviceClass::ImageScanner => ("스캐너", "Scanner"),
                        _ => ("이동식 저장 장치", "Portable storage device"),
                    };
                    for (name, default) in devices {
                        if default {
                            add(ko, en, format!("{} · {name}", word("기본", "Default")));
                        } else {
                            add(ko, en, name);
                        }
                    }
                }
            }
        }
        rows
    }
}

impl Inspection {
    pub(super) fn reset(&mut self) {
        self.serial = self.serial.wrapping_add(1);
        self.pending = false;
        self.page = None;
        self.rows.clear();
    }

    pub(super) fn visit(&mut self, page: Page, cx: &mut Cx) {
        if self.page == Some(page) {
            return;
        }
        self.reset();
        self.page = Some(page);
        if cx.window.0 == 0 || !cx.state.session.real {
            return;
        }
        let Some(query) = Query::for_page(page) else { return };
        let serial = self.serial;
        let korean = words::is_korean();
        self.pending = true;
        cx.orders.work(move || Report { serial, rows: query.read(korean) });
    }

    pub(super) fn accept(&mut self, result: Report) -> bool {
        if result.serial != self.serial || !self.pending {
            return false;
        }
        self.rows = result.rows;
        self.pending = false;
        true
    }

    pub(super) fn append(&self, rows: &mut Vec<Row>) {
        let Some(page) = self.page else { return };
        if self.pending {
            rows.push(Row::caption(either("정보를 확인하고 있어요", "Checking details…")));
        }
        for (label, value) in &self.rows {
            rows.push(Row::new(page.info().0, label, Act::None).note(value));
        }
    }
}

fn text(buffer: &[u16]) -> String {
    let n = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..n])
}

fn devices(class: DeviceClass) -> Option<Vec<(String, bool)>> {
    // Panel jobs run on a fresh thread. Balance initialization even when a
    // device disappears or enumeration fails during this visit.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
    let read = || {
        let list = DeviceInformation::FindAllAsyncDeviceClass(class).ok()?.join().ok()?;
        let item = |i| {
            let device = list.GetAt(i).ok()?;
            let name = device.Name().ok()?.to_string_lossy();
            (!name.is_empty()).then(|| (name, device.IsDefault().unwrap_or(false)))
        };
        Some((0..list.Size().ok()?).filter_map(item).collect())
    };
    let result = read();
    unsafe { RoUninitialize() };
    result
}

// Only inspect the account-wide Value for a known capability. Never enumerate
// people's apps, access times or identifiers and never write this store.
fn choice(name: &str) -> Option<String> {
    let path = HSTRING::from(format!(r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{name}"));
    let mut buffer = [0u16; 16];
    let mut size = size_of_val(&buffer) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &path,
            w!("Value"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    Some(text(&buffer))
}

fn capability(name: &str) -> Option<&'static str> {
    Some(match name {
        "privacy-webcam" => "webcam",
        "privacy-microphone" => "microphone",
        "privacy-location" => "location",
        "privacy-contacts" => "contacts",
        "privacy-calendar" => "appointments",
        "privacy-email" => "email",
        "privacy-tasks" => "userDataTasks",
        "privacy-accountinfo" => "userAccountInformation",
        "privacy-notifications" => "userNotificationListener",
        "privacy-messaging" => "chat",
        "privacy-radios" => "radios",
        "privacy-phonecalls" => "phoneCall",
        "privacy-callhistory" => "phoneCallHistory",
        "privacy-appdiagnostics" => "appDiagnostics",
        "privacy-broadfilesystemaccess" => "broadFileSystemAccess",
        "privacy-documents" => "documentsLibrary",
        "privacy-downloadsfolder" => "downloadsFolder",
        "privacy-musiclibrary" => "musicLibrary",
        "privacy-pictures" => "picturesLibrary",
        "privacy-videos" => "videosLibrary",
        "privacy-graphicscaptureprogrammatic" => "graphicsCaptureProgrammatic",
        "privacy-graphicscapturewithoutborder" => "graphicsCaptureWithoutBorder",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Action;

    #[test]
    fn only_registered_pages_request_data_and_late_readings_are_discarded() {
        assert!(Query::for_page(Page::Home).is_none());
        assert!(Query::for_page(Page::Detail("privacy-unknown")).is_none());
        for entry in crate::deeds::windows::ENTRIES {
            if let Action::Page(name) = entry.action
                && capability(name).is_some()
            {
                assert!(matches!(Query::for_page(Page::Detail(name)), Some(Query::Permission(_))));
            }
        }
        let mut inspection = Inspection { page: Some(Page::Detail("printers")), pending: true, ..Inspection::default() };
        let stale = Report { serial: inspection.serial, rows: vec![("Printer".into(), "Old".into())] };
        inspection.reset();
        inspection.page = Some(Page::Detail("camera"));
        inspection.pending = true;
        assert!(!inspection.accept(stale));
        assert!(inspection.rows.is_empty() && inspection.pending);
        let report = Report { serial: inspection.serial, rows: vec![("Camera".into(), "New".into())] };
        assert!(inspection.accept(report));
        assert!(!inspection.pending && inspection.rows[0].1 == "New");
    }
}
