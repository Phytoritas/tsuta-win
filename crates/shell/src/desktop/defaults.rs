//! Without Explorer a browser can activate Windows Settings through sihost
//! without ever going through our Settings receiver. The failure event has
//! no URI. Offer a choice, never change an association or switch desktops here.
use crate::windows::{Process, process_of};
use std::ffi::c_void;
use windows::Win32::System::EventLog::*;
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetShellWindow};
use windows::core::{PCWSTR, w};

const CHANNEL: PCWSTR = w!("Microsoft-Windows-TWinUI/Operational");
// Settings only, COM activation failure 0x80040900. Never replay past events at sign-in.
const QUERY: PCWSTR = w!(
    "*[System[Provider[@Name='Microsoft-Windows-Immersive-Shell'] and EventID=5961] and EventData[Data[@Name='AppId']='windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel' and Data[@Name='ErrorCode']=-2147219200]]"
);

pub fn whale_defaults() -> Option<&'static str> {
    crate::browser::whale_page(None)
}

pub(super) struct Watch(EVT_HANDLE);

impl Watch {
    pub fn start() -> Option<Self> {
        unsafe {
            EvtSubscribe(
                None,
                None,
                CHANNEL,
                QUERY,
                None,
                None,
                Some(failed),
                EvtSubscribeToFutureEvents.0,
            )
        }
        .ok()
        .map(Self)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = unsafe { EvtClose(self.0) };
    }
}

fn publisher(event: EVT_HANDLE) -> Option<u32> {
    let paths = [w!("Event/System/Execution/@ProcessID")];
    let context =
        Watch(unsafe { EvtCreateRenderContext(Some(&paths), EvtRenderContextValues.0) }.ok()?);
    let mut value = EVT_VARIANT::default();
    let (mut size, mut count) = (0, 0);
    unsafe {
        EvtRender(
            Some(context.0),
            event,
            EvtRenderEventValues.0,
            size_of_val(&value) as u32,
            Some((&raw mut value).cast()),
            &mut size,
            &mut count,
        )
        .ok()?;
        if count != 1 || value.Type != EvtVarTypeUInt32.0 as u32 {
            return None;
        }
        Some(value.Anonymous.UInt32Val)
    }
}

fn same_session(pid: u32) -> bool {
    let (mut ours, mut theirs) = (0, 0);
    unsafe {
        ProcessIdToSessionId(std::process::id(), &mut ours).is_ok()
            && ProcessIdToSessionId(pid, &mut theirs).is_ok()
            && ours == theirs
    }
}

unsafe extern "system" fn failed(
    action: EVT_SUBSCRIBE_NOTIFY_ACTION,
    _: *const c_void,
    event: EVT_HANDLE,
) -> u32 {
    if action != EvtSubscribeActionDeliver || !publisher(event).is_some_and(same_session) {
        return 0;
    }
    let front = unsafe { GetForegroundWindow() };
    if let Some(path) = Process::open(process_of(front)).and_then(|p| p.path())
        && let Some(page) = crate::browser::whale_page(Some(&path))
        && unsafe { GetForegroundWindow() } == front
        && super::active()
        && process_of(unsafe { GetShellWindow() }) == std::process::id()
        && let Ok(exe) = std::env::current_exe()
    {
        let _ = std::process::Command::new(exe)
            .arg("--windows-settings")
            .arg(format!("ms-settings:{page}"))
            .spawn();
    }
    0
}

#[test]
#[ignore = "requires the local Windows Settings failure and a registered Whale browser"]
fn read_a_settings_failure_without_opening_a_window() {
    let _subscription = Watch::start().unwrap();
    let flags = EvtQueryChannelPath.0 | EvtQueryReverseDirection.0;
    let events = Watch(unsafe { EvtQuery(None, CHANNEL, QUERY, flags) }.unwrap());
    let mut found = [0isize; 1];
    let mut count = 0;
    unsafe { EvtNext(events.0, &mut found, 500, 0, &mut count) }.unwrap();
    let event = Watch(EVT_HANDLE(found[0]));
    assert!(same_session(publisher(event.0).unwrap()));
    assert!(whale_defaults().is_some());
    if let Some(image) = std::env::var_os("TSUTA_TEST_WHALE_IMAGE") {
        assert_eq!(
            crate::browser::whale_page(Some(image.as_ref())),
            whale_defaults()
        );
    }
}
