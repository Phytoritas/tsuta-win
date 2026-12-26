//! One snapshot of WSearch for the whole machine. The last account to release it restores that snapshot.

use super::registry::{Edit, Value, read};
use serde::{Deserialize, Serialize};
use std::io;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, LPARAM, WPARAM};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Services::*;
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE};
use windows::core::w;

#[derive(Serialize, Deserialize)]
pub(crate) struct Search {
    service: Option<Before>,
    policy: Edit,
}

#[derive(Serialize, Deserialize)]
struct Before {
    start: u32,
    running: bool,
    delayed: bool,
}

struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

impl Service {
    fn open() -> io::Result<Option<Self>> {
        unsafe {
            let manager = Self(OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?);
            let access = SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS | SERVICE_CHANGE_CONFIG | SERVICE_START | SERVICE_STOP;
            match OpenServiceW(manager.0, w!("WSearch"), access) {
                Ok(handle) => Ok(Some(Self(handle))),
                Err(error) if error.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
                Err(error) => Err(error.into()),
            }
        }
    }

    fn before(&self) -> io::Result<Before> {
        // QueryServiceConfig limits the returned configuration, including its strings, to 8 KiB.
        let mut storage = [0u64; 1024];
        let mut size = 0;
        let mut delayed = [0u8; size_of::<SERVICE_DELAYED_AUTO_START_INFO>()];
        let start = unsafe {
            let config = storage.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
            QueryServiceConfigW(self.0, Some(config), size_of_val(&storage) as u32, &mut size)?;
            if (*config).dwStartType == SERVICE_AUTO_START {
                QueryServiceConfig2W(self.0, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, Some(&mut delayed), &mut size)?;
            }
            (*config).dwStartType.0
        };
        Ok(Before { start, running: self.running()?, delayed: u32::from_ne_bytes(delayed) != 0 })
    }

    fn running(&self) -> io::Result<bool> {
        let mut status = SERVICE_STATUS::default();
        let start = Instant::now();
        loop {
            unsafe { QueryServiceStatus(self.0, &mut status)? };
            match status.dwCurrentState {
                SERVICE_RUNNING => return Ok(true),
                SERVICE_STOPPED => return Ok(false),
                SERVICE_STOP_PENDING | SERVICE_START_PENDING => {}
                _ => return Err(io::Error::other("Windows Search is paused")),
            }
            if start.elapsed() >= Duration::from_secs(30) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn configure(&self, start: SERVICE_START_TYPE, delayed: bool) -> io::Result<()> {
        unsafe {
            ChangeServiceConfigW(
                self.0,
                ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
                start,
                SERVICE_ERROR(SERVICE_NO_CHANGE),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )?;
            if start == SERVICE_AUTO_START && self.before()?.delayed != delayed {
                let info = SERVICE_DELAYED_AUTO_START_INFO { fDelayedAutostart: delayed.into() };
                ChangeServiceConfig2W(self.0, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, Some(std::ptr::from_ref(&info).cast()))?;
            }
        }
        Ok(())
    }

    fn set(&self, saved: &Before, disable: bool) -> io::Result<()> {
        let now = self.before()?;
        // An administrator may have chosen a new start type since the snapshot.
        if now.start != SERVICE_DISABLED.0 && now.start != saved.start {
            return if disable { Err(io::Error::other("Windows Search settings changed")) } else { Ok(()) };
        }
        let start = if disable { SERVICE_DISABLED } else { SERVICE_START_TYPE(saved.start) };
        if start.0 != now.start || (!disable && now.delayed != saved.delayed) {
            self.configure(start, saved.delayed)?;
        }
        if disable && now.running {
            unsafe { ControlService(self.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default())? };
        } else if !disable && saved.running && !now.running {
            unsafe { StartServiceW(self.0, None)? };
        }
        let running = self.running()?;
        if (disable && running) || (!disable && saved.running && !running) {
            return Err(io::Error::other("Windows Search did not reach the requested state"));
        }
        Ok(())
    }
}

impl Search {
    pub(crate) fn applied(&self) -> io::Result<bool> {
        let path = r"SYSTEM\CurrentControlSet\Services\WSearch";
        if let Some(start) = read(HKEY_LOCAL_MACHINE, path, "Start")?
            && (self.service.is_none() || start != Value::dword(SERVICE_DISABLED.0))
        {
            return Ok(false);
        }
        self.policy.applied(HKEY_LOCAL_MACHINE)
    }

    pub(crate) fn prepare() -> io::Result<Self> {
        let path = r"SOFTWARE\Policies\Microsoft\Windows\Windows Search";
        let policy = Edit::prepare(HKEY_LOCAL_MACHINE, path, "DisableSearch", Value::dword(1))?;
        Ok(Self { service: None, policy })
    }

    /// Windows Search can be installed after the policy was first applied.
    pub(crate) fn remember_service(&mut self) -> io::Result<()> {
        if self.service.is_none() {
            self.service = Service::open()?.map(|service| service.before()).transpose()?;
            if self.service.as_ref().is_some_and(|s| s.start == SERVICE_DISABLED.0 && s.running) {
                return Err(io::Error::other("Windows Search is already set to stop"));
            }
        }
        Ok(())
    }

    pub(crate) fn set(&self, disable: bool) -> io::Result<()> {
        if let Some(before) = &self.service
            && let Some(service) = Service::open()?
        {
            service.set(before, disable)?;
        }
        // DisableSearch is the supported Search UI policy. Windows owns the lifetime of SearchHost.
        if disable {
            self.policy.apply(HKEY_LOCAL_MACHINE)?
        } else {
            self.policy.restore(HKEY_LOCAL_MACHINE)?
        }
        unsafe {
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(w!("Policy").as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                1000,
                None,
            );
        }
        Ok(())
    }
}
