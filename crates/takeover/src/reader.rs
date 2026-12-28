//! One Task Scheduler entry per account. Never replace an existing task merely because its name matches.

use super::windows::components;
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Com::*;
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, Interface};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn description(owner: &str, exe: &Path) -> String {
    let command = exe.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Author>Tsuta Win</Author><Description>Tsuta Win file index</Description></RegistrationInfo>
  <Triggers><LogonTrigger><UserId>{owner}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Reader"><UserId>S-1-5-18</UserId></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
  </Settings>
  <Actions Context="Reader"><Exec><Command>{command}</Command><Arguments>--read-tables {owner}</Arguments></Exec></Actions>
</Task>"#
    )
}

fn executable(task: &IRegisteredTask, owner: &str) -> io::Result<Option<PathBuf>> {
    unsafe {
        let actions = task.Definition()?.Actions()?;
        let mut count = 0;
        actions.Count(&mut count)?;
        if count != 1 {
            return Ok(None);
        }
        let Ok(action) = actions.get_Item(1)?.cast::<IExecAction>() else { return Ok(None) };
        let (mut path, mut args) = (BSTR::new(), BSTR::new());
        action.Path(&mut path)?;
        action.Arguments(&mut args)?;
        let file = PathBuf::from(OsString::from_wide(&path));
        let ours = file.file_name().is_some_and(|name| name == "tsuta-win.exe")
            && file.parent().and_then(Path::parent) == Some(components()?.join(owner).as_path())
            && args == format!("--read-tables {owner}").as_str();
        Ok(ours.then_some(file))
    }
}

pub(crate) struct Reader {
    root: ITaskFolder,
    name: BSTR,
    existing: Option<IRegisteredTask>,
    _com: Apartment,
}

fn lookup(owner: &str) -> io::Result<Reader> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let com = Apartment;
        let scheduler: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let empty = VARIANT::default();
        scheduler.Connect(&empty, &empty, &empty, &empty)?;
        let root = scheduler.GetFolder(&BSTR::from("\\"))?;
        let name = BSTR::from(format!("Tsuta Win - File tables - {owner}"));
        let existing = match root.GetTask(&name) {
            Ok(task) => Some(task),
            Err(error) if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].iter().any(|e| error.code() == e.to_hresult()) => None,
            Err(error) => return Err(error.into()),
        };
        Ok(Reader { root, name, existing, _com: com })
    }
}

pub(crate) fn applied(owner: &str, expected: &Path) -> io::Result<bool> {
    let reader = lookup(owner)?;
    let Some(task) = &reader.existing else { return Ok(false) };
    Ok(executable(task, owner)?.as_deref() == Some(expected)
        && unsafe { task.Enabled()?.as_bool() && matches!(task.State()?, TASK_STATE_RUNNING | TASK_STATE_QUEUED) })
}

/// Check the name before saving any intent to take ownership. A foreign replacement
/// must not block uninstalling Tsuta or be stopped, overwritten or deleted by us.
pub(crate) fn prepare(owner: &str, wanted: Option<&Path>, known: bool) -> io::Result<Option<Reader>> {
    if wanted.is_none() && !known {
        return Ok(None);
    }
    let reader = lookup(owner)?;
    unsafe {
        if let Some(task) = &reader.existing {
            let Some(current) = executable(task, owner)?.filter(|_| known) else {
                return if wanted.is_some() {
                    Err(io::Error::new(io::ErrorKind::AlreadyExists, "Another task owns this name"))
                } else {
                    Ok(None)
                };
            };
            // Changing a tool should not interrupt a scan or break open pipes.
            if wanted == Some(current.as_path()) && task.Enabled()?.as_bool() && task.State()? == TASK_STATE_RUNNING {
                return Ok(None);
            }
        }
        Ok(Some(reader))
    }
}

// A queued task may not have an instance yet. A disabled task can still have
// an old instance. Do not use the state of the reader pipe to decide either.
fn active(task: &IRegisteredTask) -> io::Result<bool> {
    unsafe { Ok(matches!(task.State()?, TASK_STATE_QUEUED | TASK_STATE_RUNNING) || task.GetInstances(0)?.Count()? != 0) }
}

fn stop(task: &IRegisteredTask) -> io::Result<()> {
    // An instance that failed while we were removing it may already be gone.
    // Stop also covers a task whose trigger fired just before it was disabled.
    let stopped = unsafe { task.Stop(0) };
    let start = Instant::now();
    while active(task)? {
        if let Err(error) = stopped {
            return Err(error.into());
        }
        if start.elapsed() >= Duration::from_secs(30) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "The file reader did not stop"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

impl Reader {
    // Run only acknowledges the scheduling request. During a live upgrade the
    // replacement can exit before the previous reader's resources are released.
    // Confirm a sustained start here, never on the taskbar or at normal login.
    fn start(&self, owner: &str, exe: &Path) -> io::Result<()> {
        let mut last_result = 0;
        for attempt in 0..3 {
            let task = unsafe { self.root.GetTask(&self.name)? };
            if executable(&task, owner)?.as_deref() != Some(exe) || !unsafe { task.Enabled()?.as_bool() } {
                return Err(io::Error::other("The file reader registration changed"));
            }
            if !active(&task)? {
                unsafe { task.Run(&VARIANT::default())? };
            }
            let started = Instant::now();
            let mut running = None;
            loop {
                let state = unsafe { task.State()? };
                if state == TASK_STATE_RUNNING {
                    let since = running.get_or_insert_with(Instant::now);
                    if since.elapsed() >= Duration::from_millis(750) {
                        return Ok(());
                    }
                } else {
                    running = None;
                    if state == TASK_STATE_READY && started.elapsed() >= Duration::from_secs(1) && !active(&task)? {
                        last_result = unsafe { task.LastTaskResult()? };
                        break;
                    }
                }
                if started.elapsed() >= Duration::from_secs(12) {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "The file reader did not start"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if attempt < 2 {
                std::thread::sleep(Duration::from_millis(250 << attempt));
            }
        }
        Err(io::Error::other(format!("The file reader exited during startup ({last_result})")))
    }

    pub(crate) fn set(&self, owner: &str, wanted: Option<&Path>) -> io::Result<()> {
        unsafe {
            let flags = if let Some(task) = &self.existing {
                if task.Enabled()?.as_bool() {
                    task.SetEnabled(false.into())?;
                }
                stop(task)?;
                if wanted.is_none() {
                    self.root.DeleteTask(&self.name, 0)?;
                    return Ok(());
                }
                TASK_UPDATE
            } else {
                TASK_CREATE
            };
            if let Some(exe) = wanted {
                let definition = BSTR::from(description(owner, exe));
                let system = VARIANT::from("S-1-5-18");
                // Let the pane inspect the task without granting the account start, stop or write access.
                let rights = VARIANT::from(format!("D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;{owner})").as_str());
                let empty = VARIANT::default();
                self.root.RegisterTask(&self.name, &definition, flags.0, &system, &empty, TASK_LOGON_SERVICE_ACCOUNT, &rights)?;
                self.start(owner, exe)?;
            }
            Ok(())
        }
    }
}

#[test]
fn reader_has_one_fixed_argument_and_no_user_interpolation_in_xml() {
    let xml = description("S-1-5-21-42", Path::new(r"C:\A & B\tsuta-win.exe"));
    assert!(xml.contains(r"<Command>C:\A &amp; B\tsuta-win.exe</Command>"));
    assert!(xml.contains("<Arguments>--read-tables S-1-5-21-42</Arguments>"));
    assert!(xml.contains("<LogonTrigger><UserId>S-1-5-21-42</UserId>"));
}
