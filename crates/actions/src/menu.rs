use crate::{
    shell::{Pidl, wide},
    window::MenuOutcome,
};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::Mutex,
    thread::{self, ThreadId},
};
use windows::{
    Win32::{
        Foundation::*,
        System::Com::{IAgileObject, IAgileObject_Impl},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::*,
};

thread_local! {static MENUS: RefCell<Vec<(HWND,IContextMenu)>>=const { RefCell::new(Vec::new()) };}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if matches!(
        msg,
        WM_DRAWITEM | WM_MEASUREITEM | WM_INITMENUPOPUP | WM_MENUCHAR
    ) && (!matches!(msg, WM_DRAWITEM | WM_MEASUREITEM) || w.0 == 0)
        && let Some(menu) = MENUS.with_borrow(|stack| {
            stack
                .iter()
                .rev()
                .find(|(h, _)| *h == hwnd)
                .map(|(_, m)| m.clone())
        })
    {
        unsafe {
            if let Ok(extended) = menu.cast::<IContextMenu3>() {
                let mut answer = LRESULT(0);
                if extended
                    .HandleMenuMsg2(msg, w, l, Some(&mut answer))
                    .is_ok()
                {
                    return answer;
                }
            } else if let Ok(extended) = menu.cast::<IContextMenu2>()
                && extended.HandleMenuMsg(msg, w, l).is_ok()
            {
                return LRESULT(matches!(msg, WM_DRAWITEM | WM_MEASUREITEM) as isize);
            }
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

pub(crate) struct Popup(pub HMENU);
impl Drop for Popup {
    fn drop(&mut self) {
        let _ = unsafe { DestroyMenu(self.0) };
    }
}
struct Hook(HWND);
impl Drop for Hook {
    fn drop(&mut self) {
        let removed = MENUS.with_borrow_mut(|stack| stack.pop());
        let active = MENUS.with_borrow(|stack| stack.iter().any(|(hwnd, _)| *hwnd == self.0));
        if !active {
            let _ = unsafe {
                RemoveWindowSubclass(self.0, Some(subclass), subclass as *const () as usize)
            };
        }
        drop(removed);
    }
}

// A command can take a process reference and release it on another thread.
#[implement(IAgileObject)]
struct ProcessReference {
    _guard: crate::recycle::External,
}
impl IAgileObject_Impl for ProcessReference_Impl {}

// The Explorer reference is process-wide, not per apartment. Serialize only
// getting, publishing and withdrawing it, never the menu command itself.
// Each concurrent host owns a reference. The pointer is compared, never used
// to reconstruct one, and only the last host withdraws our registration.
static HOSTS: Mutex<Vec<(ThreadId, usize)>> = Mutex::new(Vec::new());

pub(crate) struct Host {
    reference: IUnknown,
    thread: ThreadId,
}
impl Host {
    pub(crate) fn install() -> Option<Self> {
        let mut hosts = HOSTS.lock().unwrap_or_else(|e| e.into_inner());
        let thread = thread::current().id();
        if hosts.iter().any(|&(id, _)| id == thread) {
            return None;
        }
        let reference = match (hosts.first(), unsafe { SHGetInstanceExplorer() }) {
            (None, Err(_)) => {
                let reference: IUnknown = ProcessReference {
                    _guard: crate::recycle::External::begin()?,
                }
                .into();
                unsafe { SHSetInstanceExplorer(&reference) };
                reference
            }
            (Some(&(_, ours)), Ok(current)) if current.as_raw() as usize == ours => current,
            _ => return None,
        };
        hosts.push((thread, reference.as_raw() as usize));
        Some(Self { reference, thread })
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let mut hosts = HOSTS.lock().unwrap_or_else(|e| e.into_inner());
        hosts.retain(|&(thread, _)| thread != self.thread);
        if hosts.is_empty()
            && unsafe { SHGetInstanceExplorer() }
                .is_ok_and(|r| r.as_raw() == self.reference.as_raw())
        {
            unsafe { SHSetInstanceExplorer(None) };
        }
    }
}

pub(crate) fn show(
    hwnd: HWND,
    folder: &Path,
    paths: &[PathBuf],
    x: i32,
    y: i32,
) -> Result<MenuOutcome> {
    let name = wide(folder);
    let item: IShellItem = unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None)? };
    let parent: IShellFolder = unsafe { item.BindToHandler(None, &BHID_SFObject)? };
    let menu: IContextMenu = if paths.is_empty() {
        unsafe { parent.CreateViewObject(hwnd)? }
    } else {
        let ids = paths
            .iter()
            .map(|p| Pidl::parse(p))
            .collect::<Result<Vec<_>>>()?;
        let children = ids
            .iter()
            .map(|p| unsafe { ILFindLastID(p.0) }.cast_const())
            .collect::<Vec<_>>();
        unsafe { parent.GetUIObjectOf(hwnd, &children, None)? }
    };
    let popup = Popup(unsafe { CreatePopupMenu()? });
    let flags = if paths.is_empty() {
        CMF_NORMAL
    } else {
        CMF_CANRENAME
    };
    unsafe { menu.QueryContextMenu(popup.0, 0, 1, 0x7fff, flags).ok()? };
    unsafe { SetWindowSubclass(hwnd, Some(subclass), subclass as *const () as usize, 0).ok()? }
    let hook = Hook(hwnd);
    let copy = menu.clone();
    MENUS.with_borrow_mut(|stack| stack.push((hwnd, copy)));
    let id = unsafe {
        TrackPopupMenuEx(
            popup.0,
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            x,
            y,
            hwnd,
            None,
        )
    }
    .0;
    drop(hook);
    if id <= 0 {
        return Ok(MenuOutcome::Closed);
    }
    let offset = (id - 1) as usize;
    let mut verb = [0u16; 128];
    if unsafe {
        menu.GetCommandString(
            offset,
            GCS_VERBW,
            None,
            PSTR(verb.as_mut_ptr().cast()),
            verb.len() as u32,
        )
    }
    .is_ok()
    {
        let verb = String::from_utf16_lossy(
            &verb[..verb.iter().position(|v| *v == 0).unwrap_or(verb.len())],
        );
        if verb.eq_ignore_ascii_case("rename") {
            return Ok(MenuOutcome::Rename);
        }
        if verb.eq_ignore_ascii_case("properties") {
            return Ok(MenuOutcome::Properties);
        }
    }
    let info = CMINVOKECOMMANDINFO {
        cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
        hwnd,
        lpVerb: PCSTR(offset as *const u8),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let _host = Host::install();
    unsafe { menu.InvokeCommand(&info)? }
    Ok(MenuOutcome::Invoked)
}

#[test]
fn a_command_can_hold_the_process_after_the_menu_is_gone() {
    use std::{process::Command, sync::mpsc, thread, time::Duration};
    const CHILD: &str = "TRELLIS_TEST_MENU_REFERENCE";
    if std::env::var_os(CHILD).is_none() {
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "menu::a_command_can_hold_the_process_after_the_menu_is_gone"
                ])
                .env(CHILD, "child")
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let _apt = crate::shell::Apartment::enter().unwrap();
    let host = Host::install().unwrap();
    assert!(Host::install().is_none());
    // A different apartment can enter before the first menu returns, then
    // finish last. The process reference must survive that first return.
    let (entered, active) = mpsc::channel();
    let (proceed, resume) = mpsc::channel();
    let second = thread::spawn(move || {
        let _apt = crate::shell::Apartment::enter().unwrap();
        let other = Host::install().unwrap();
        entered.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(unsafe { SHGetInstanceExplorer() }.is_ok());
        drop(other);
    });
    active.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(host);
    assert!(unsafe { SHGetInstanceExplorer() }.is_ok());
    proceed.send(()).unwrap();
    second.join().unwrap();
    assert!(unsafe { SHGetInstanceExplorer() }.is_err());
    let host = Host::install().unwrap();
    let (ready, rx) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    let worker = thread::spawn(move || {
        let _apt = crate::shell::Apartment::enter().unwrap();
        let reference = unsafe { SHGetInstanceExplorer() }.unwrap();
        assert!(reference.cast::<IAgileObject>().is_ok());
        ready.send(()).unwrap();
        thread::sleep(Duration::from_millis(100));
        finished.send(()).unwrap();
        drop(reference);
    });
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(host);
    assert!(unsafe { SHGetInstanceExplorer() }.is_err());
    crate::wait_for_shell();
    done.try_recv().unwrap();
    worker.join().unwrap();
}
