//! The Windows virtual desktop service owns the views and their order.
//! Explorer normally registers these shortcuts. Claim only unassigned ones.
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::IServiceProvider;
use windows::Win32::System::SystemInformation::{GetVersionExW, OSVERSIONINFOW};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::*;

const SERVICE: GUID = GUID::from_u128(0xc5e0cdca_7b6e_41b2_9fc4_d93975cc467b);
const LEFT: u32 = 3;
const RIGHT: u32 = 4;
const KEYS: [VIRTUAL_KEY; 4] = [VK_LEFT, VK_RIGHT, VK_D, VK_F4];

// The 24H2 manager has an additional switch-and-move slot before Create.
// Older and later builds can use the same IID with a different order.
#[interface("53f5ca0b-158f-4124-900c-057158060b27")]
unsafe trait IDesktopManager: IUnknown {
    fn count(&self, result: *mut u32) -> HRESULT;
    fn unused_move_view(&self) -> HRESULT;
    fn unused_can_move(&self) -> HRESULT;
    fn current(&self, result: *mut Option<IUnknown>) -> HRESULT;
    fn unused_all(&self) -> HRESULT;
    fn adjacent(
        &self,
        from: *mut std::ffi::c_void,
        direction: u32,
        result: *mut Option<IUnknown>,
    ) -> HRESULT;
    fn switch(&self, to: *mut std::ffi::c_void) -> HRESULT;
    fn unused_switch_and_move(&self) -> HRESULT;
    fn create(&self, result: *mut Option<IUnknown>) -> HRESULT;
    fn unused_move_desktop(&self) -> HRESULT;
    fn remove(&self, old: *mut std::ffi::c_void, fallback: *mut std::ffi::c_void) -> HRESULT;
}

pub(super) struct VirtualKeys {
    window: HWND,
    registered: Vec<VIRTUAL_KEY>,
    manager: IDesktopManager,
}

impl VirtualKeys {
    pub fn register(window: HWND, provider: &IServiceProvider) -> Result<Self> {
        let mut version = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        unsafe { GetVersionExW(&mut version)? };
        if !(26100..26300).contains(&version.dwBuildNumber) {
            return Err(E_NOTIMPL.into());
        }
        let manager: IDesktopManager = unsafe { provider.QueryService(&SERVICE)? };
        let mut count = 0;
        unsafe { manager.count(&mut count).ok()? };
        super::trace(w!("Tsuta.Win.DesktopCount"), count);
        let mut registered = Vec::new();
        let mut mask = 0;
        for (bit, key) in KEYS.into_iter().enumerate() {
            let flags = MOD_CONTROL | MOD_WIN | MOD_NOREPEAT;
            if unsafe { RegisterHotKey(Some(window), key.0.into(), flags, key.0.into()) }.is_ok() {
                registered.push(key);
                mask |= 1 << bit;
            }
        }
        super::trace(w!("Tsuta.Win.DesktopKeys"), mask);
        Ok(Self {
            window,
            registered,
            manager,
        })
    }

    pub fn press(&self, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        let key = VIRTUAL_KEY((l.0 >> 16) as u16);
        if w.0 != usize::from(key.0) || !self.registered.contains(&key) {
            return None;
        }
        super::trace(w!("Tsuta.Win.DesktopKey"), key.0.into());
        let _ = super::immersive::record(w!("Tsuta.Win.DesktopAction"), self.act(key));
        Some(LRESULT(0))
    }

    fn act(&self, key: VIRTUAL_KEY) -> Result<()> {
        let manager = &self.manager;
        let read = |get: &dyn Fn(*mut Option<IUnknown>) -> HRESULT| -> Result<IUnknown> {
            let mut value = None;
            get(&mut value).ok()?;
            value.ok_or_else(|| E_POINTER.into())
        };
        unsafe {
            let current = read(&|out| manager.current(out))?;
            let adjacent =
                |direction| read(&|out| manager.adjacent(current.as_raw(), direction, out));
            match key {
                VK_D => {
                    let next = read(&|out| manager.create(out))?;
                    manager.switch(next.as_raw()).ok()
                }
                VK_LEFT | VK_RIGHT => {
                    let next = adjacent(if key == VK_LEFT { LEFT } else { RIGHT })?;
                    manager.switch(next.as_raw()).ok()
                }
                VK_F4 => {
                    // With just one desktop there is no fallback and no removal.
                    let next = adjacent(LEFT).or_else(|_| adjacent(RIGHT))?;
                    manager.remove(current.as_raw(), next.as_raw()).ok()
                }
                _ => Err(E_INVALIDARG.into()),
            }
        }
    }
}

impl Drop for VirtualKeys {
    fn drop(&mut self) {
        for key in &self.registered {
            let _ = unsafe { UnregisterHotKey(Some(self.window), key.0.into()) };
        }
    }
}
