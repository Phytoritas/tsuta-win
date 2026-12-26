//! These tests never ask Windows or an installed extension for a menu.
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering::Relaxed},
};

#[derive(Default)]
struct Calls {
    populated: AtomicU32,
    chosen: AtomicU32,
}

#[implement(IContextMenu3)]
struct Mock(Arc<Calls>);

impl IContextMenu_Impl for Mock_Impl {
    fn QueryContextMenu(&self, menu: HMENU, _: u32, first: u32, _: u32, _: u32) -> HRESULT {
        let fill = || unsafe {
            AppendMenuW(menu, MF_CHECKED, first as usize, w!("&Open\tEnter"))?;
            AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
            AppendMenuW(menu, MF_GRAYED, first as usize + 1, w!("도구(&T)"))?;
            let sub = CreatePopupMenu()?;
            AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("&New"))?;
            let row = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_ID,
                wID: first + 2,
                ..Default::default()
            };
            SetMenuItemInfoW(menu, 3, true, &row)
        };
        match fill() {
            Ok(()) => HRESULT(4),
            Err(e) => e.code(),
        }
    }

    fn InvokeCommand(&self, info: *const CMINVOKECOMMANDINFO) -> Result<()> {
        if unsafe { (*info).cbSize } != size_of::<CMINVOKECOMMANDINFOEX>() as u32 {
            return Err(E_INVALIDARG.into());
        }
        let info = unsafe { &*info.cast::<CMINVOKECOMMANDINFOEX>() };
        if !std::ptr::eq(info.lpVerb.0, info.lpVerbW.0.cast())
            || info.ptInvoke.x != -25
            || info.ptInvoke.y != 141
        {
            return Err(E_INVALIDARG.into());
        }
        self.0.chosen.store(1 + info.lpVerb.0 as u32, Relaxed);
        Ok(())
    }

    fn GetCommandString(
        &self,
        id: usize,
        kind: u32,
        _: *const u32,
        name: PSTR,
        n: u32,
    ) -> Result<()> {
        let verb = match id {
            0 => "OpEn",
            1 => "erase",
            2 => "NEw",
            3 => "report",
            _ => return Err(E_INVALIDARG.into()),
        };
        if kind != GCS_VERBW || n as usize <= verb.len() {
            return Err(E_INVALIDARG.into());
        }
        for (i, c) in verb.encode_utf16().chain([0]).enumerate() {
            unsafe {
                *name.0.cast::<u16>().add(i) = c;
            }
        }
        Ok(())
    }
}

impl IContextMenu2_Impl for Mock_Impl {
    fn HandleMenuMsg(&self, msg: u32, sub: WPARAM, pos: LPARAM) -> Result<()> {
        if msg != WM_INITMENUPOPUP || pos.0 != 3 {
            return Err(E_INVALIDARG.into());
        }
        self.0.populated.fetch_add(1, Relaxed);
        unsafe { AppendMenuW(HMENU(sub.0 as _), MF_STRING, 4, w!("Paper && ink(&P)")) }
    }
}
impl IContextMenu3_Impl for Mock_Impl {
    fn HandleMenuMsg2(&self, msg: u32, sub: WPARAM, pos: LPARAM, _: *mut LRESULT) -> Result<()> {
        self.HandleMenuMsg(msg, sub, pos)
    }
}

fn menu() -> (IContextMenu, Request, Arc<Calls>) {
    let calls = Arc::new(Calls::default());
    let menu: IContextMenu3 = Mock(calls.clone()).into();
    let request = Request {
        x: -25,
        y: 141,
        folder: r"C:\Example".into(),
        ..Request::default()
    };
    (menu.cast().unwrap(), request, calls)
}

#[test]
fn dynamic_submenu_returns_only_plain_data_and_one_command() {
    let _apartment = Apartment::enter().unwrap();
    let (menu, request, calls) = menu();
    present(&menu, &request, None, |items| {
        assert_eq!(calls.chosen.load(Relaxed), 0);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].text, "Open");
        assert_eq!(items[0].standard(), Some("open"));
        assert!(items[0].checked);
        assert!(items[1].line_before);
        assert!(!items[1].enabled);
        assert_eq!(items[1].text, "도구");
        assert_eq!(items[2].standard(), Some("new"));
        assert_eq!(items[2].id, 0);
        let sub = &items[2].children[0];
        assert_eq!(sub.text, "Paper & ink");
        assert_eq!(
            wire::parse_menu(&wire::menu(items).unwrap()).unwrap(),
            items
        );
        Some(sub.id)
    })
    .unwrap();
    assert_eq!(calls.populated.load(Relaxed), 1);
    assert_eq!(calls.chosen.load(Relaxed), 4);
}

#[test]
fn a_standard_command_does_not_expand_the_menu_and_disabled_rows_cannot_run() {
    let _apartment = Apartment::enter().unwrap();
    let (menu, request, calls) = menu();
    present(&menu, &request, Some("open"), |items| Some(items[0].id)).unwrap();
    assert_eq!(calls.populated.load(Relaxed), 0);
    assert_eq!(calls.chosen.load(Relaxed), 1);
    for id in [0, 2, 3, 9999] {
        assert!(present(&menu, &request, None, |_| Some(id)).is_err());
    }
    present(&menu, &request, None, |_| None).unwrap();
    assert_eq!(calls.chosen.load(Relaxed), 1);
}

#[test]
fn icons_are_copied_without_taking_the_bitmap() {
    let pixels = [0xff33_2211u32, 0xff77_6655];
    let image = unsafe { CreateBitmap(2, 1, 1, 32, Some(pixels.as_ptr().cast())) };
    let icon = bitmap(image);
    assert!(unsafe { DeleteObject(image.into()) }.as_bool());
    let icon = icon.expect("a 32-bit menu bitmap");
    assert_eq!((icon.width, icon.height), (2, 1));
    assert_eq!(
        icon.pixels,
        [0x11, 0x22, 0x33, 0xff, 0x55, 0x66, 0x77, 0xff]
    );
    assert!(bitmap(HBMMENU_CALLBACK).is_none());
}

#[test]
fn creating_a_folder_twice_keeps_every_existing_name() {
    let tmp = crate::tests::Temp::new();
    let name = trellis_words::words().new_folder;
    let make = || crate::desktop::new_folder(&tmp.0).unwrap();
    let other = tmp.0.join(name);
    std::fs::write(&other, "keep").unwrap();
    let first = make();
    let next = make();
    assert_ne!(first, next);
    assert!(first.is_dir() && next.is_dir());
    assert_eq!(std::fs::read_to_string(other).unwrap(), "keep");
}
