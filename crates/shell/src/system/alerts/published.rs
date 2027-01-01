//! Optional Windows 11 fallback for unpackaged processes. WNF is undocumented, so resolve it
//! at run time. If unavailable, opening the panel still reads the list through WinRT.
use super::{News, Teller};
use crate::pump::lock;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use windows::Win32::System::EventLog::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::core::{s, w};

const SHEL_TOAST_PUBLISHED: u64 = 0x0D83_063E_A3BD_0035;
type Ptr = *mut c_void;
type Query = unsafe extern "system" fn(*const u64, Ptr, Ptr, *mut u32, Ptr, *mut u32) -> i32;
type Callback = extern "system" fn(u64, u32, Ptr, Ptr, *const c_void, u32) -> i32;
type Subscribe = unsafe extern "system" fn(*mut Ptr, u64, u32, Callback, Ptr, Ptr, u32, u32) -> i32;
type Unsubscribe = unsafe extern "system" fn(Ptr) -> i32;

// Only an integer crosses the callback boundary. A late callback after shutdown has no recipient.
static NEXT: AtomicUsize = AtomicUsize::new(1);
static ROUTES: Mutex<Vec<(usize, Teller<News>)>> = Mutex::new(Vec::new());

// Without Explorer the platform still delivers toasts but the shell may
// never publish SHEL_TOAST_PUBLISHED. Only use this event as a wakeup.
// Read the notification itself through the consent-checked listener.
pub(super) struct Delivery(usize, EVT_HANDLE);

impl Delivery {
    pub(super) fn watch(teller: Teller<News>) -> Option<Self> {
        let mut session = 0;
        unsafe { ProcessIdToSessionId(std::process::id(), &mut session) }.ok()?;
        let query = windows::core::HSTRING::from(format!(
            "*[System[EventID=3153] and EventData[Data[@Name='SessionId']={session}]]"
        ));
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        lock(&ROUTES).push((id, teller));
        let handle = unsafe {
            EvtSubscribe(
                None,
                None,
                w!("Microsoft-Windows-PushNotification-Platform/Operational"),
                &query,
                None,
                Some(id as *const c_void),
                Some(delivered),
                EvtSubscribeToFutureEvents.0,
            )
        };
        match handle {
            Ok(handle) => Some(Self(id, handle)),
            Err(_) => {
                lock(&ROUTES).retain(|(key, _)| *key != id);
                None
            }
        }
    }
}

unsafe extern "system" fn delivered(
    action: EVT_SUBSCRIBE_NOTIFY_ACTION,
    context: *const c_void,
    _: EVT_HANDLE,
) -> u32 {
    if action == EvtSubscribeActionDeliver
        && let Some((_, teller)) = lock(&ROUTES).iter().find(|(id, _)| *id == context as usize)
    {
        teller.tell(News::Added);
    }
    0
}

impl Drop for Delivery {
    fn drop(&mut self) {
        lock(&ROUTES).retain(|(key, _)| *key != self.0);
        let _ = unsafe { EvtClose(self.1) };
    }
}

extern "system" fn arrived(_: u64, _: u32, _: Ptr, context: Ptr, _: *const c_void, _: u32) -> i32 {
    if let Some((_, teller)) = lock(&ROUTES).iter().find(|(id, _)| *id == context as usize) {
        teller.tell(News::Added);
    }
    0
}

pub(super) struct Signal {
    id: usize,
    handle: Ptr,
    unsubscribe: Unsubscribe,
}
impl Signal {
    pub(super) fn new(teller: Teller<News>) -> Option<Self> {
        // SAFETY: the module stays loaded for the life of the process. The three signatures
        // match the ntdll exports. Neither the callback nor the subscription borrows stack data.
        unsafe {
            let dll = GetModuleHandleW(w!("ntdll.dll")).ok()?;
            let query: Query = std::mem::transmute(GetProcAddress(dll, s!("NtQueryWnfStateData"))?);
            let subscribe: Subscribe = std::mem::transmute(GetProcAddress(
                dll,
                s!("RtlSubscribeWnfStateChangeNotification"),
            )?);
            let unsubscribe: Unsubscribe = std::mem::transmute(GetProcAddress(
                dll,
                s!("RtlUnsubscribeWnfStateChangeNotification"),
            )?);
            // Start at the current change stamp so the last publication is never replayed at sign-in.
            let mut stamp = 0;
            let mut scratch = [0u8; 4096];
            let mut size = scratch.len() as u32;
            if query(
                &SHEL_TOAST_PUBLISHED,
                null_mut(),
                null_mut(),
                &mut stamp,
                scratch.as_mut_ptr().cast(),
                &mut size,
            ) < 0
            {
                return None;
            }
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let mut signal = Self {
                id,
                handle: null_mut(),
                unsubscribe,
            };
            lock(&ROUTES).push((id, teller));
            let result = subscribe(
                &mut signal.handle,
                SHEL_TOAST_PUBLISHED,
                stamp,
                arrived,
                id as Ptr,
                null_mut(),
                0,
                0,
            );
            (result >= 0).then_some(signal)
        }
    }
}
impl Drop for Signal {
    fn drop(&mut self) {
        lock(&ROUTES).retain(|(id, _)| *id != self.id);
        if !self.handle.is_null() {
            unsafe {
                (self.unsubscribe)(self.handle);
            }
        }
    }
}
