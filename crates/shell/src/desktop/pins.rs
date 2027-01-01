//! What Explorer's taskbar tells other programs about pins.
//!
//! Windows.UI.Shell.TaskbarManager.GetDefault asks a class which only Explorer
//! registers while it runs. Phone Link and others end when it is missing. We
//! answer this one question, truthfully: nothing can be pinned and nothing is.
//! Neither interface is documented. Any other service or version is refused, as
//! if there were no taskbar, and nothing is written to the registry.

// The interface below keeps the names of Windows, also in what its macro generates.
#![allow(non_snake_case)]

use super::note;
use crate::pump::Apartment;
use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::*;

/// CLSID_ImmersiveShell.
const SHELL: GUID = GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
/// SID_PinManager.
const PINS: GUID = GUID::from_u128(0xa5c8d635_b4ed_452b_8109_9501781096d1);
/// Explorer can still be on its way out when the desktop is switched live.
const TRIES: usize = 40;
const PAUSE: u32 = 500;

/// The first three are those of every WinRT object. Names are strings of Windows, never read here.
#[interface("7e470a8a-3acd-5913-af64-4ab78355be5f")]
unsafe trait IPinManager: IUnknown {
    fn GetIids(&self, count: *mut u32, ids: *mut *mut GUID) -> HRESULT;
    fn GetRuntimeClassName(&self, name: *mut *mut c_void) -> HRESULT;
    fn GetTrustLevel(&self, level: *mut i32) -> HRESULT;
    fn CanPin(&self, app: *const c_void, answer: *mut u8) -> HRESULT;
    fn IsPinned(&self, app: *const c_void, tile: *const c_void, answer: *mut u8) -> HRESULT;
    fn RequestPin(
        &self,
        app: *const c_void,
        tile: *const c_void,
        item: *const c_void,
        operation: *mut *mut c_void,
    ) -> HRESULT;
}

#[implement(IPinManager)]
struct Pins;

unsafe fn put<T>(place: *mut T, value: T) -> HRESULT {
    if place.is_null() {
        return E_POINTER;
    }
    unsafe { place.write(value) };
    S_OK
}

impl IPinManager_Impl for Pins_Impl {
    unsafe fn GetIids(&self, count: *mut u32, ids: *mut *mut GUID) -> HRESULT {
        let counted = unsafe { put(count, 0) };
        if counted.is_ok() {
            unsafe { put(ids, std::ptr::null_mut()) }
        } else {
            counted
        }
    }

    unsafe fn GetRuntimeClassName(&self, name: *mut *mut c_void) -> HRESULT {
        unsafe { put(name, std::ptr::null_mut()) }
    }

    unsafe fn GetTrustLevel(&self, level: *mut i32) -> HRESULT {
        unsafe { put(level, 0) }
    }

    unsafe fn CanPin(&self, _: *const c_void, answer: *mut u8) -> HRESULT {
        unsafe { put(answer, 0) }
    }

    unsafe fn IsPinned(&self, _: *const c_void, _: *const c_void, answer: *mut u8) -> HRESULT {
        unsafe { put(answer, 0) }
    }

    unsafe fn RequestPin(
        &self,
        _: *const c_void,
        _: *const c_void,
        _: *const c_void,
        operation: *mut *mut c_void,
    ) -> HRESULT {
        let emptied = unsafe { put(operation, std::ptr::null_mut()) };
        if emptied.is_ok() { E_NOTIMPL } else { emptied }
    }
}

#[implement(IServiceProvider)]
struct Services;

impl IServiceProvider_Impl for Services_Impl {
    fn QueryService(
        &self,
        service: *const GUID,
        id: *const GUID,
        object: *mut *mut c_void,
    ) -> Result<()> {
        unsafe {
            put(object, std::ptr::null_mut()).ok()?;
            if service.is_null() || id.is_null() {
                return Err(E_POINTER.into());
            }
            if *service != PINS || *id != IPinManager::IID {
                return Err(E_NOINTERFACE.into());
            }
            IPinManager::from(Pins).query(id, object).ok()
        }
    }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        id: *const GUID,
        object: *mut *mut c_void,
    ) -> Result<()> {
        unsafe {
            put(object, std::ptr::null_mut()).ok()?;
            if id.is_null() {
                return Err(E_POINTER.into());
            }
            if !outer.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            IServiceProvider::from(Services).query(id, object).ok()
        }
    }

    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// Registered until stop is set. Windows forgets the class as well if this process ends.
pub(super) fn start(stop: Arc<OwnedHandle>) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("taskbar pins".into())
        .spawn(move || {
            let _apartment = Apartment::many();
            let stopped = |wait| unsafe {
                WaitForSingleObject(HANDLE(stop.as_raw_handle()), wait) == WAIT_OBJECT_0
            };
            for _ in 0..TRIES {
                // A provider that works, such as Explorer's, always goes first.
                let other =
                    unsafe { CoGetClassObject::<IClassFactory>(&SHELL, CLSCTX_LOCAL_SERVER, None) };
                if other.is_err_and(|error| error.code() == REGDB_E_CLASSNOTREG) {
                    let factory = IClassFactory::from(Factory);
                    let registered = unsafe {
                        CoRegisterClassObject(
                            &SHELL,
                            &factory,
                            CLSCTX_LOCAL_SERVER,
                            REGCLS_MULTIPLEUSE,
                        )
                    };
                    match registered {
                        Ok(cookie) => {
                            note("taskbar pins ready");
                            stopped(u32::MAX);
                            let _ = unsafe { CoRevokeClassObject(cookie) };
                        }
                        Err(error) => {
                            note(format_args!("taskbar pins refused {:?}", error.code()));
                        }
                    }
                    return;
                }
                if stopped(PAUSE) {
                    return;
                }
            }
            note("taskbar pins belong to another program");
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_known_question_about_pins_has_an_answer() {
        let factory = IClassFactory::from(Factory);
        let services: IServiceProvider = unsafe { factory.CreateInstance(None) }.unwrap();
        let ask = |service: GUID, id: GUID| {
            let mut object = std::ptr::dangling_mut::<c_void>();
            let result = unsafe {
                (Interface::vtable(&services).QueryService)(
                    services.as_raw(),
                    &service,
                    &id,
                    &mut object,
                )
            };
            (result, object)
        };
        for (service, id) in [
            (SHELL, IPinManager::IID),
            (PINS, IUnknown::IID),
            (PINS, PINS),
            (GUID::zeroed(), IPinManager::IID),
        ] {
            assert_eq!(ask(service, id), (E_NOINTERFACE, std::ptr::null_mut()));
        }
        let (result, object) = ask(PINS, IPinManager::IID);
        assert_eq!(result, S_OK);
        let pins = unsafe { IPinManager::from_raw(object) };
        let none = std::ptr::null();
        unsafe {
            let mut answer = 7;
            assert_eq!(pins.CanPin(none, &mut answer), S_OK);
            assert_eq!(answer, 0);
            answer = 7;
            assert_eq!(pins.IsPinned(none, none, &mut answer), S_OK);
            assert_eq!(answer, 0);
            assert_eq!(pins.CanPin(none, std::ptr::null_mut()), E_POINTER);
            let mut operation = std::ptr::dangling_mut::<c_void>();
            assert_eq!(pins.RequestPin(none, none, none, &mut operation), E_NOTIMPL);
            assert!(operation.is_null());
        }
    }
}
