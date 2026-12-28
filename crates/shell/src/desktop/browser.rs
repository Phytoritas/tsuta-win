//! Host the desktop namespace in our own apartment. The menu worker asks
//! the global interface table for a proxy, never an STA pointer.
use crate::WindowId;
use crate::explorer::{Place, Trellis};
use crate::text::{taken, wide};
use crate::windows::trellis_path;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::UI::Controls::TBBUTTON;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

static COOKIE: AtomicU32 = AtomicU32::new(0);
thread_local! {
    static LOCAL: RefCell<Option<IShellView>> = const { RefCell::new(None) };
    // IncludeObject is called for each item. Reuse the folder only in the
    // apartment that created the desktop. Other callers obtain their own.
    static NAMESPACE: RefCell<Option<IShellFolder>> = const { RefCell::new(None) };
}

fn table() -> Result<IGlobalInterfaceTable> {
    const STANDARD: GUID = GUID::from_u128(0x00000323_0000_0000_c000_000000000046);
    unsafe { CoCreateInstance(&STANDARD, None, CLSCTX_INPROC_SERVER) }
}

pub(crate) fn current() -> Result<IShellView> {
    if let Some(view) = LOCAL.with_borrow(Clone::clone) {
        return Ok(view);
    }
    let cookie = COOKIE.load(Ordering::Acquire);
    if cookie == 0 {
        return Err(ERROR_NOT_READY.to_hresult().into());
    }
    let mut view = std::ptr::null_mut();
    unsafe {
        table()?.GetInterfaceFromGlobal(cookie, &IShellView::IID, &mut view)?;
        if view.is_null() {
            return Err(E_POINTER.into());
        }
        Ok(IShellView::from_raw(view))
    }
}

pub(super) struct Shared(Option<IGlobalInterfaceTable>);

impl Shared {
    pub fn register(view: &IShellView, folder: IShellFolder) -> Self {
        NAMESPACE.replace(Some(folder));
        LOCAL.replace(Some(view.clone()));
        // A build without a proxy for IShellView can still use the native
        // desktop and its own menu on this STA.
        let table = table().ok().and_then(|table| {
            let cookie = unsafe { table.RegisterInterfaceInGlobal(view, &IShellView::IID) }.ok()?;
            COOKIE.store(cookie, Ordering::Release);
            Some(table)
        });
        Self(table)
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        LOCAL.take();
        NAMESPACE.take();
        let cookie = COOKIE.swap(0, Ordering::AcqRel);
        if let Some(table) = &self.0 {
            let _ = unsafe { table.RevokeInterfaceFromGlobal(cookie) };
        }
    }
}

#[implement(IShellBrowser, ICommDlgBrowser)]
pub(super) struct Browser {
    pub window: WindowId,
    pub state: PathBuf,
}

impl IOleWindow_Impl for Browser_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.window.handle())
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

fn visit(path: PathBuf) -> bool {
    path.is_dir()
        && trellis_path().is_some_and(|program| {
            Trellis::new(program, None).open(&Place::Folder {
                path,
                selected: Vec::new(),
            })
        })
}

impl ICommDlgBrowser_Impl for Browser_Impl {
    fn IncludeObject(&self, _: Ref<IShellView>, item: *const Common::ITEMIDLIST) -> Result<()> {
        let folder = NAMESPACE
            .with_borrow(Clone::clone)
            .or_else(|| unsafe { SHGetDesktopFolder().ok() });
        if super::visibility::include(folder.as_ref(), item) {
            Ok(())
        } else {
            Err(Error::from_hresult(S_FALSE))
        }
    }

    fn OnStateChange(&self, _: Ref<IShellView>, _: u32) -> Result<()> {
        Ok(())
    }

    fn OnDefaultCommand(&self, view: Ref<IShellView>) -> Result<()> {
        let selected = unsafe { view.ok()?.cast::<IFolderView2>()?.GetSelection(false)? };
        if unsafe { selected.GetCount()? } == 1 {
            let item = unsafe { selected.GetItemAt(0)? };
            if let Some(path) = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }
                .ok()
                .and_then(taken)
            {
                let path = PathBuf::from(path);
                if tsuta_takeover::redirect_command(path.as_os_str(), "", None, false)?
                    || visit(path)
                {
                    return Ok(());
                }
            } else if let Some(name) = unsafe { item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) }
                .ok()
                .and_then(taken)
                && name.starts_with("::{")
                && super::offer_settings(&name)
            {
                return Ok(());
            }
        }
        // S_FALSE lets the view invoke the usual verb for all other selections.
        Err(Error::from_hresult(S_FALSE))
    }
}

impl IShellBrowser_Impl for Browser_Impl {
    fn QueryActiveShellView(&self) -> Result<IShellView> {
        current()
    }

    fn GetViewStateStream(&self, mode: u32) -> Result<IStream> {
        let mode =
            if mode & STGM_WRITE.0 != 0 || mode & STGM_READWRITE.0 != 0 && !self.state.exists() {
                mode | STGM_CREATE.0
            } else {
                mode
            };
        unsafe { SHCreateStreamOnFileW(PCWSTR(wide(&self.state).as_ptr()), mode) }
    }

    fn BrowseObject(&self, id: *const Common::ITEMIDLIST, flags: u32) -> Result<()> {
        if id.is_null() || flags & SBSP_PARENT != 0 {
            return Err(E_INVALIDARG.into());
        }
        if let Some(path) = unsafe { SHGetNameFromIDList(id, SIGDN_FILESYSPATH) }
            .ok()
            .and_then(taken)
        {
            if visit(path.into()) {
                return Ok(());
            }
        } else if let Some(name) = unsafe { SHGetNameFromIDList(id, SIGDN_DESKTOPABSOLUTEPARSING) }
            .ok()
            .and_then(taken)
            && name.starts_with("::{")
            && super::offer_settings(&name)
        {
            return Ok(());
        }
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_IDLIST | SEE_MASK_NOASYNC,
            hwnd: self.window.handle(),
            lpIDList: id.cast_mut().cast(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe { ShellExecuteExW(&mut info) }
    }

    fn InsertMenusSB(&self, _: HMENU, _: *mut OLEMENUGROUPWIDTHS) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetMenuSB(&self, _: HMENU, _: isize, _: HWND) -> Result<()> {
        Ok(())
    }
    fn RemoveMenusSB(&self, _: HMENU) -> Result<()> {
        Ok(())
    }
    fn SetStatusTextSB(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn EnableModelessSB(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn TranslateAcceleratorSB(&self, _: *const MSG, _: u16) -> Result<()> {
        Err(Error::from_hresult(S_FALSE))
    }
    fn GetControlWindow(&self, _: u32) -> Result<HWND> {
        Err(E_NOTIMPL.into())
    }
    fn SendControlMsg(&self, _: u32, _: u32, _: WPARAM, _: LPARAM, _: *mut LRESULT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn OnViewWindowActive(&self, _: Ref<IShellView>) -> Result<()> {
        Ok(())
    }
    fn SetToolbarItems(&self, _: *const TBBUTTON, _: u32, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}
