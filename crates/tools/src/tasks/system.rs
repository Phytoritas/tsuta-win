//! Enumerate sessions and services only while the corresponding page is open.
use crate::frame::tr;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::ERROR_MORE_DATA;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::Services::*;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::core::{HSTRING, Owned, PCWSTR, PWSTR};

pub(super) struct Session {
    pub id: u32,
    pub name: String,
    pub state: WTS_CONNECTSTATE_CLASS,
}

impl Session {
    pub fn status(&self) -> &'static str {
        if self.state == WTSActive {
            tr("사용 중", "Active")
        } else if self.state == WTSDisconnected {
            tr("연결 끊김", "Disconnected")
        } else if self.state == WTSConnected {
            tr("연결됨", "Connected")
        } else if self.state == WTSIdle {
            tr("유휴", "Idle")
        } else {
            tr("대기 중", "Waiting")
        }
    }
}

fn session_text(id: u32, field: WTS_INFO_CLASS) -> String {
    let mut value = PWSTR::null();
    let mut bytes = 0;
    unsafe {
        if WTSQuerySessionInformationW(None, id, field, &mut value, &mut bytes).is_err() || value.is_null() {
            return String::new();
        }
        let text = std::slice::from_raw_parts(value.0, bytes as usize / 2);
        let result = String::from_utf16_lossy(text.strip_suffix(&[0]).unwrap_or(text));
        WTSFreeMemory(value.0.cast());
        result
    }
}

pub(super) fn sessions() -> Result<Vec<Session>, String> {
    let mut list = std::ptr::null_mut();
    let mut size = 0;
    unsafe { WTSEnumerateSessionsW(None, 0, 1, &mut list, &mut size) }.map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    if !list.is_null() {
        for item in unsafe { std::slice::from_raw_parts(list, size as usize) } {
            let id = item.SessionId;
            if id == 0 || item.State == WTSListen {
                continue;
            }
            let user = session_text(id, WTSUserName);
            let domain = session_text(id, WTSDomainName);
            let name = if user.is_empty() {
                format!("{} {id}", tr("세션", "Session"))
            } else if domain.is_empty() {
                user
            } else {
                format!(r"{domain}\{user}")
            };
            result.push(Session { id, name, state: item.State });
        }
        unsafe { WTSFreeMemory(list.cast()) };
    }
    Ok(result)
}

#[derive(Clone)]
pub(super) struct Service {
    pub name: String,
    pub display: String,
    pub pid: u32,
    pub observed: u64,
    pub state: SERVICE_STATUS_CURRENT_STATE,
    pub can_stop: bool,
}

impl Service {
    pub fn status(&self) -> &'static str {
        match self.state {
            SERVICE_RUNNING => tr("실행 중", "Running"),
            SERVICE_STOPPED => tr("중지됨", "Stopped"),
            SERVICE_PAUSED => tr("일시 중지됨", "Paused"),
            SERVICE_START_PENDING => tr("시작 중", "Starting"),
            SERVICE_STOP_PENDING => tr("중지 중", "Stopping"),
            SERVICE_CONTINUE_PENDING => tr("다시 시작 중", "Resuming"),
            SERVICE_PAUSE_PENDING => tr("일시 중지 중", "Pausing"),
            _ => tr("알 수 없음", "Unknown"),
        }
    }

    pub fn stopped(&self) -> bool {
        self.state == SERVICE_STOPPED
    }
    pub fn stoppable(&self) -> bool {
        self.can_stop && matches!(self.state, SERVICE_RUNNING | SERVICE_PAUSED)
    }

    pub fn change(&self, restart: bool) -> Result<(), String> {
        let access = SERVICE_QUERY_STATUS
            | if self.stopped() || restart { SERVICE_START } else { 0 }
            | if !self.stopped() { SERVICE_STOP } else { 0 };
        let scm = manager(SC_MANAGER_CONNECT)?;
        let service = unsafe { Owned::new(OpenServiceW(*scm, &HSTRING::from(&self.name), access).map_err(|e| e.to_string())?) };
        let current = status(*service)?;
        if current.dwCurrentState != self.state || current.dwProcessId != self.pid {
            return Err(tr("서비스 상태가 바뀌었어요. 다시 선택해 주세요.", "The service has changed. Select it again.").into());
        }
        if !self.stopped() {
            unsafe { ControlService(*service, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default()) }
                .map_err(|e| e.to_string())?;
            wait(*service, SERVICE_STOPPED)?;
        }
        if self.stopped() || restart {
            unsafe { StartServiceW(*service, None) }.map_err(|e| e.to_string())?;
            wait(*service, SERVICE_RUNNING)?;
        }
        Ok(())
    }
}

fn manager(access: u32) -> Result<Owned<SC_HANDLE>, String> {
    unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access).map(|h| Owned::new(h)) }.map_err(|e| e.to_string())
}

fn status(service: SC_HANDLE) -> Result<SERVICE_STATUS_PROCESS, String> {
    let mut status = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0;
    unsafe {
        let bytes = std::slice::from_raw_parts_mut((&raw mut status).cast::<u8>(), size_of_val(&status));
        QueryServiceStatusEx(service, SC_STATUS_PROCESS_INFO, Some(bytes), &mut needed)
    }
    .map_err(|e| e.to_string())?;
    Ok(status)
}

// Do not start again until the previous instance has actually stopped.
fn wait(service: SC_HANDLE, target: SERVICE_STATUS_CURRENT_STATE) -> Result<(), String> {
    let mut progress = None;
    let mut changed = Instant::now();
    loop {
        let now = status(service)?;
        if now.dwCurrentState == target {
            return Ok(());
        }
        if now.dwCurrentState == SERVICE_STOPPED {
            return Err(format!("{} ({})", tr("서비스가 중지되었어요.", "The service stopped."), now.dwWin32ExitCode));
        }
        let stamp = (now.dwCurrentState, now.dwCheckPoint);
        if progress != Some(stamp) {
            progress = Some(stamp);
            changed = Instant::now();
        }
        if changed.elapsed() > Duration::from_millis(u64::from(now.dwWaitHint.max(30000))) {
            return Err(tr("서비스가 제때 응답하지 않았어요.", "The service did not respond in time.").into());
        }
        std::thread::sleep(Duration::from_millis(u64::from((now.dwWaitHint / 10).clamp(100, 1000))));
    }
}

pub(super) fn services() -> Result<Vec<Service>, String> {
    let scm = manager(SC_MANAGER_ENUMERATE_SERVICE)?;
    let observed = super::sample::filetime(unsafe { GetSystemTimeAsFileTime() });
    let mut list = Vec::new();
    // The service manager caps one page at 256 KiB. The resume token covers
    // later pages without truncating large installations.
    let mut page = vec![0u64; 256 * 1024 / 8];
    let mut cursor = 0;
    loop {
        let (mut needed, mut count) = (0, 0);
        let before = cursor;
        let result = unsafe {
            let bytes = std::slice::from_raw_parts_mut(page.as_mut_ptr().cast::<u8>(), size_of_val(&page[..]));
            EnumServicesStatusExW(
                *scm,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                Some(bytes),
                &mut needed,
                &mut count,
                Some(&mut cursor),
                PCWSTR::null(),
            )
        };
        if let Err(error) = &result
            && (error.code() != ERROR_MORE_DATA.to_hresult() || cursor == before)
        {
            return Err(error.to_string());
        }
        let rows = unsafe { std::slice::from_raw_parts(page.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize) };
        for row in rows {
            let data = row.ServiceStatusProcess;
            let name = unsafe { row.lpServiceName.to_string() }.map_err(|e| e.to_string())?;
            let display = unsafe { row.lpDisplayName.to_string() }.unwrap_or_default();
            list.push(Service {
                name,
                display,
                pid: data.dwProcessId,
                observed,
                state: data.dwCurrentState,
                can_stop: data.dwControlsAccepted & SERVICE_ACCEPT_STOP != 0,
            });
        }
        if result.is_ok() {
            return Ok(list);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Read-only live session and service inventories"]
    fn inventories() {
        let sessions = sessions().unwrap();
        let services = services().unwrap();
        assert!(sessions.iter().all(|row| row.id != 0 && !row.name.is_empty()));
        assert!(!services.is_empty() && services.iter().all(|row| !row.name.is_empty()));
        assert!(services.iter().any(|row| row.state == SERVICE_RUNNING && row.pid != 0));
        println!("sessions={} services={}", sessions.len(), services.len());
    }
}
