//! Changes in folders, drives that come and go, and the end of sleep, all at one completion port.

use crate::{
    disk::{self, Owned},
    index::Wide,
};
use std::{ffi::c_void, sync::Arc, time::Duration};
use windows::{
    Win32::{
        Devices::DeviceAndDriverInstallation::*,
        Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_TIMEOUT, WIN32_ERROR},
        Storage::FileSystem::*,
        System::{
            IO::{
                CancelIoEx, CreateIoCompletionPort, GetOverlappedResult, GetQueuedCompletionStatus,
                OVERLAPPED, PostQueuedCompletionStatus,
            },
            Ioctl::GUID_DEVINTERFACE_VOLUME,
            Power::{
                DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, HPOWERNOTIFY,
                PowerRegisterSuspendResumeNotification, PowerUnregisterSuspendResumeNotification,
            },
            Threading::{CreateEventW, INFINITE},
        },
        UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC},
    },
    core::PCWSTR,
};

/// What wakes the thread of a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    /// A watch has changes, or failed.
    Folder(usize, u32, bool),
    /// The desk closed or somebody wants lost folders to be tried again.
    Bell,
    /// Background work is done.
    Done,
    /// A drive came, or the PC woke up.
    Return,
    /// A drive is about to be taken out and must be let go.
    Release(usize),
    Nothing,
}

const BELL: usize = 1;
const DONE: usize = 2;
const RETURN: usize = 3;
const RELEASE: usize = 4;
/// Watches have keys from here on.
pub(crate) const FIRST_KEY: usize = 16;

#[derive(Clone)]
pub(crate) struct Port(Arc<Owned>);

impl Port {
    pub fn new() -> windows::core::Result<Port> {
        let port = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, None, 0, 1) }?;
        Ok(Port(Arc::new(Owned(port))))
    }

    fn post(&self, key: usize, value: u32) {
        unsafe {
            let _ = PostQueuedCompletionStatus(self.0.0, value, key, None);
        }
    }

    pub fn ring(&self) {
        self.post(BELL, 0);
    }

    pub fn done(&self) {
        self.post(DONE, 0);
    }

    pub fn wait(&self, longest: Option<Duration>) -> Wake {
        let mut bytes = 0;
        let mut key = 0;
        let mut overlapped = std::ptr::null_mut();
        let time = longest.map_or(INFINITE, |time| time.as_millis().min(1 << 30) as u32 + 1);
        let result = unsafe {
            GetQueuedCompletionStatus(self.0.0, &mut bytes, &mut key, &mut overlapped, time)
        };
        if let Err(error) = &result
            && overlapped.is_null()
        {
            debug_assert!(error.code() == WIN32_ERROR(WAIT_TIMEOUT.0).to_hresult());
            return Wake::Nothing;
        }
        match key {
            BELL => Wake::Bell,
            DONE => Wake::Done,
            RETURN => Wake::Return,
            RELEASE => Wake::Release(bytes as usize),
            FIRST_KEY.. => Wake::Folder(key, bytes, result.is_ok()),
            _ => Wake::Nothing,
        }
    }
}

/// Bytes for the changes of one folder while nobody looks. About a hundred names.
const ROOM: usize = 16 * 1024;
/// A whole drive has more of them. Too many for this cost a look at the journal.
const DRIVE_ROOM: usize = 64 * 1024;

/// How much of a folder a watch reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// Everything at any depth.
    Below,
    /// Program directories receive many unrelated writes. Watch arrivals,
    /// removals and renames without waking up for every log append.
    Programs,
    /// A complete drive also tracks changes of visibility and permissions.
    Drive,
    /// Only what lies in the folder itself.
    Here,
    /// Only the names of the folders in it.
    Folders,
}

impl Reach {
    pub fn recursive(self) -> bool {
        matches!(self, Self::Below | Self::Drive | Self::Programs)
    }
}

pub(crate) struct Watch {
    folder: Owned,
    /// Set when a request ends. The folder itself does not tell that to those who wait for it.
    ended: Owned,
    pub path: Wide,
    pub reach: Reach,
    room: Box<[u32]>,
    overlapped: Box<OVERLAPPED>,
    waiting: bool,
}

/// One change. The path is complete.
pub(crate) struct Change {
    pub action: FILE_ACTION,
    pub path: Wide,
}

impl Watch {
    /// Key must not have been used before, because old packets may still arrive.
    pub fn new(
        port: &Port,
        key: usize,
        path: &[u16],
        reach: Reach,
    ) -> windows::core::Result<Watch> {
        let folder = disk::open_folder(path, FILE_FLAG_OVERLAPPED)?;
        unsafe { CreateIoCompletionPort(folder.0, Some(port.0.0), key, 0) }?;
        let ended = Owned(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?);
        let room = if reach == Reach::Drive {
            DRIVE_ROOM
        } else {
            ROOM
        };
        let mut watch = Watch {
            folder,
            ended,
            path: path.to_vec(),
            reach,
            room: vec![0; room / 4].into_boxed_slice(),
            overlapped: Box::default(),
            waiting: false,
        };
        watch.listen()?;
        Ok(watch)
    }

    pub fn listen(&mut self) -> windows::core::Result<()> {
        if self.waiting {
            return Ok(());
        }
        let mut changes = match self.reach {
            Reach::Folders => FILE_NOTIFY_CHANGE_DIR_NAME,
            Reach::Programs => FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_FILE_NAME,
            _ => {
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE
            }
        };
        if self.reach == Reach::Drive {
            changes |= FILE_NOTIFY_CHANGE_ATTRIBUTES | FILE_NOTIFY_CHANGE_SECURITY;
        }
        *self.overlapped = OVERLAPPED {
            hEvent: self.ended.0,
            ..Default::default()
        };
        // Both boxes stay where they are until the drop below has seen the end of the request.
        unsafe {
            ReadDirectoryChangesW(
                self.folder.0,
                self.room.as_mut_ptr().cast(),
                size_of_val(&*self.room) as u32,
                self.reach.recursive(),
                changes,
                None,
                Some(&raw mut *self.overlapped),
                None,
            )
        }?;
        self.waiting = true;
        Ok(())
    }

    /// The changes that arrived. None when there were too many to remember.
    pub fn take(&mut self, bytes: u32) -> Option<Vec<Change>> {
        self.waiting = false;
        const NAME: usize = std::mem::offset_of!(FILE_NOTIFY_INFORMATION, FileName);
        let end = (bytes as usize).min(size_of_val(&*self.room));
        if end < NAME {
            return None;
        }
        let mut changes = Vec::new();
        let mut at = 0;
        while at + NAME <= end {
            let word = at / 4;
            let next = self.room[word] as usize;
            let action = FILE_ACTION(self.room[word + 1]);
            let length = (self.room[word + 2] as usize).min(end - at - NAME) / 2;
            let name = self.room[word + 3..]
                .iter()
                .flat_map(|&two| [two as u16, (two >> 16) as u16])
                .take(length)
                .collect::<Wide>();
            changes.push(Change {
                action,
                path: disk::join(&self.path, &name),
            });
            if next == 0 || !next.is_multiple_of(4) {
                break;
            }
            at += next;
        }
        Some(changes)
    }

    pub fn handle(&self) -> HANDLE {
        self.folder.0
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if self.waiting {
            // Windows writes into the buffer until the request has really ended.
            let mut bytes = 0;
            unsafe {
                let _ = CancelIoEx(self.folder.0, Some(&raw const *self.overlapped));
                let _ = GetOverlappedResult(
                    self.folder.0,
                    &raw const *self.overlapped,
                    &mut bytes,
                    true,
                );
            }
        }
    }
}

/// Wakes the port when the PC wakes up or a drive appears.
pub(crate) struct Returns {
    // Boxed because Windows keeps the address.
    port: Box<Port>,
    drives: Option<HCMNOTIFICATION>,
    sleep: Option<HPOWERNOTIFY>,
}

impl Returns {
    pub fn new(port: &Port) -> Returns {
        let port = Box::new(port.clone());
        let context: *const Port = &*port;
        let filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            u: CM_NOTIFY_FILTER_0 {
                DeviceInterface: CM_NOTIFY_FILTER_0_0 {
                    ClassGuid: GUID_DEVINTERFACE_VOLUME,
                },
            },
            ..Default::default()
        };
        let mut drives = HCMNOTIFICATION::default();
        let result = unsafe {
            CM_Register_Notification(&filter, Some(context.cast()), Some(drive_came), &mut drives)
        };
        let drives = (result == CR_SUCCESS).then_some(drives);
        let mut asked = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(woke_up),
            Context: context.cast_mut().cast(),
        };
        let mut sleep = std::ptr::null_mut();
        let result = unsafe {
            let asked = HANDLE((&raw mut asked).cast());
            PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK, asked, &mut sleep)
        };
        let sleep = (result.0 == 0).then_some(HPOWERNOTIFY(sleep as _));
        Returns {
            port,
            drives,
            sleep,
        }
    }
}

impl Drop for Returns {
    fn drop(&mut self) {
        // Both wait for a callback that is running, so the port outlives them.
        unsafe {
            if let Some(drives) = self.drives {
                CM_Unregister_Notification(drives);
            }
            if let Some(sleep) = self.sleep {
                let _ = PowerUnregisterSuspendResumeNotification(sleep);
            }
        }
        let _ = &self.port;
    }
}

unsafe extern "system" fn drive_came(
    _: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    if action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL {
        unsafe { &*context.cast::<Port>() }.post(RETURN, 0);
    }
    0
}

unsafe extern "system" fn woke_up(context: *const c_void, event: u32, _: *const c_void) -> u32 {
    if event == PBT_APMRESUMEAUTOMATIC {
        unsafe { &*context.cast::<Port>() }.post(RETURN, 0);
    }
    0
}

/// Asks to be told before the drive under a watch is taken out. Without this the open folder would
/// keep "Safely remove hardware" from working.
pub(crate) struct Leave {
    told: Box<Told>,
    notification: HCMNOTIFICATION,
}

struct Told {
    port: Port,
    root: usize,
    let_go: (std::sync::Mutex<bool>, std::sync::Condvar),
}

// The notification may be ended on any thread.
unsafe impl Send for Leave {}

impl Leave {
    pub fn new(port: &Port, root: usize, watch: &Watch) -> Option<Leave> {
        let told = Box::new(Told {
            port: port.clone(),
            root,
            let_go: Default::default(),
        });
        let filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
            u: CM_NOTIFY_FILTER_0 {
                DeviceHandle: CM_NOTIFY_FILTER_0_1 {
                    hTarget: watch.handle(),
                },
            },
            ..Default::default()
        };
        let mut notification = HCMNOTIFICATION::default();
        let context: *const Told = &*told;
        let result = unsafe {
            CM_Register_Notification(
                &filter,
                Some(context.cast()),
                Some(drive_leaves),
                &mut notification,
            )
        };
        (result == CR_SUCCESS).then_some(Leave { told, notification })
    }

    /// To be called when no handle on the drive is left.
    pub fn let_go(&self) {
        let (gone, bell) = &self.told.let_go;
        *gone
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        bell.notify_all();
    }
}

impl Drop for Leave {
    fn drop(&mut self) {
        // This waits for a running callback, and that one waits for the handles.
        self.let_go();
        unsafe { CM_Unregister_Notification(self.notification) };
    }
}

unsafe extern "system" fn drive_leaves(
    _: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    let told = unsafe { &*context.cast::<Told>() };
    match action {
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE => {
            told.port.post(RELEASE, told.root as u32);
            let (gone, bell) = &told.let_go;
            let gone = gone
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = bell.wait_timeout_while(gone, Duration::from_secs(2), |gone| !*gone);
        }
        CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE => told.port.post(RELEASE, told.root as u32),
        // Somebody else kept the drive, so it can be watched again.
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED => told.port.post(RETURN, 0),
        _ => {}
    }
    0
}

/// Whether a watch ended because the folder or its drive is no longer there.
pub(crate) fn is_missing(path: &[u16]) -> bool {
    // A sharing violation or a denied listing says nothing about existence.
    matches!(
        disk::look_at(path, |seen| seen.details.folder),
        Ok(None | Some(false))
    )
}
