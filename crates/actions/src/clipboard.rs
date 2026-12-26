use crate::{api::ClipboardFiles, data, shell::Apartment};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{CLIPBRD_E_CANT_OPEN, HGLOBAL, HWND, S_OK},
        System::{Com::IDataObject, DataExchange::*, Ole::*},
        UI::{
            Shell::CFSTR_SHELLIDLIST,
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GetWindowThreadProcessId, HWND_MESSAGE,
            },
        },
    },
    core::*,
};

struct Open(HWND);
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
            if !self.0.is_invalid() {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

impl Open {
    fn acquire() -> Result<Self> {
        Self::open_for(Duration::from_millis(300))
    }

    fn open_for(wait: Duration) -> Result<Self> {
        // Two OpenClipboard(NULL) callers can be mistaken for the same opener.
        let owner = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                None,
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )?
        };
        let deadline = Instant::now() + wait;
        loop {
            match unsafe { OpenClipboard(Some(owner)) } {
                Ok(()) => return Ok(Self(owner)),
                Err(_) if Instant::now() >= deadline => {
                    let _ = unsafe { DestroyWindow(owner) };
                    return Err(CLIPBRD_E_CANT_OPEN.into());
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }
    fn read<T>(&self, id: u16, decode: impl FnOnce(HGLOBAL) -> Result<T>) -> Result<Option<T>> {
        let format = u32::from(id);
        if unsafe { IsClipboardFormatAvailable(format) }.is_err() {
            return Ok(None);
        }
        let handle = unsafe { GetClipboardData(format)? };
        decode(HGLOBAL(handle.0)).map(Some)
    }
}

thread_local! {
    static LAST: Cell<Option<IDataObject>> = const { Cell::new(None) };
}

pub(crate) fn set(object: IDataObject) -> Result<()> {
    unsafe { OleSetClipboard(&object)? };
    LAST.set(Some(object));
    Ok(())
}

pub(crate) fn keep() {
    // The generated wrapper maps both S_OK and S_FALSE to Ok(()).
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn OleIsCurrentClipboard(object: *mut std::ffi::c_void) -> HRESULT;
    }
    let Some(object) = LAST.take() else { return };
    let Ok(_open) = Open::open_for(Duration::from_secs(1)) else {
        return;
    };
    let Ok(owner) = (unsafe { GetClipboardOwner() }) else {
        return;
    };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(owner, Some(&mut pid)) };
    if pid != std::process::id() || unsafe { OleIsCurrentClipboard(object.as_raw()) } != S_OK {
        return;
    }
    let Ok(preferred) = data::preferred() else {
        return;
    };
    let Some(paths) = data::ClipboardBlock::copy(&object, CF_HDROP.0) else {
        return;
    };
    let Some(effect) = data::ClipboardBlock::copy(&object, preferred.cfFormat) else {
        return;
    };
    let ids = unsafe { RegisterClipboardFormatW(CFSTR_SHELLIDLIST) };
    let ids = (ids != 0)
        .then(|| data::ClipboardBlock::copy(&object, ids as u16))
        .flatten();
    let _ = publish(&_open, effect, paths, ids);
}

fn publish(
    _open: &Open,
    effect: data::ClipboardBlock,
    paths: data::ClipboardBlock,
    ids: Option<data::ClipboardBlock>,
) -> Result<()> {
    unsafe { EmptyClipboard()? };
    // Publish the effect first so a failed cut never becomes a copy.
    if let Err(error) = effect.publish().and_then(|()| paths.publish()) {
        let _ = unsafe { EmptyClipboard() };
        return Err(error);
    }
    if let Some(ids) = ids {
        let _ = ids.publish();
    }
    Ok(())
}

/// The bar's worker has no OLE message loop. Give both blocks to Windows now.
pub(crate) fn copy_now(paths: &[std::path::PathBuf], cut: bool) -> Result<()> {
    use data::ClipboardBlock;
    if paths.is_empty()
        || paths
            .iter()
            .any(|p| !p.is_absolute() || crate::native::safe_path(p).is_err())
    {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    let (bytes, effect) = data::file_bytes(paths, cut);
    let paths = ClipboardBlock::new(CF_HDROP.0, &bytes)?;
    let effect = ClipboardBlock::new(data::preferred()?.cfFormat, &effect)?;
    publish(&Open::acquire()?, effect, paths, None)
}

pub(crate) fn finish_cut(sequence: u32) {
    if let Ok(_open) = Open::acquire()
        && sequence != 0
        && unsafe { GetClipboardSequenceNumber() } == sequence
    {
        let _ = unsafe { EmptyClipboard() };
    }
}

pub(crate) fn files() -> Result<Option<ClipboardFiles>> {
    Ok(files_with_sequence()?.map(|(files, _)| files))
}

pub(crate) fn files_with_sequence() -> Result<Option<(ClipboardFiles, u32)>> {
    let _apt = Apartment::enter()?;
    let clipboard = Open::acquire()?;
    let Some(paths) = clipboard.read(CF_HDROP.0, data::paths)? else {
        return Ok(None);
    };
    let cut = clipboard
        .read(data::preferred()?.cfFormat, data::cut)?
        .unwrap_or(false);
    Ok(Some((ClipboardFiles { paths, cut }, unsafe {
        GetClipboardSequenceNumber()
    })))
}

fn decode_text(bytes: &[u8]) -> String {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_ne_bytes(*b))
        .take_while(|u| *u != 0);
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

pub(crate) fn text() -> Result<Option<String>> {
    let _apt = Apartment::enter()?;
    Open::acquire()?.read(CF_UNICODETEXT.0, |mem| {
        data::read_memory(mem, |bytes| Ok(decode_text(bytes)))
    })
}

#[test]
fn bounded_text() {
    assert_eq!(decode_text(&[65, 0, 66, 0, 255]), "AB");
    assert_eq!(decode_text(&[65, 0, 0, 0, 67, 0]), "A");
    assert_eq!(decode_text(&[65, 0, 66, 0]), "AB");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::Item, window};
    use std::{path::PathBuf, thread};
    use windows::Win32::{
        Foundation::HANDLE,
        System::{
            Com::{CoCreateGuid, IDataObject},
            StationsAndDesktops::*,
        },
        UI::{Shell::SHCreateDataObject, WindowsAndMessaging::*},
    };

    fn pump<T>(worker: thread::JoinHandle<T>) -> T {
        let start = Instant::now();
        while !worker.is_finished() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "clipboard read blocked"
            );
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
        worker.join().unwrap()
    }

    static DESKTOP: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    fn worker<T: Send + 'static>(
        read: impl FnOnce() -> T + Send + 'static,
    ) -> thread::JoinHandle<T> {
        thread::spawn(move || {
            unsafe { SetThreadDesktop(HDESK(*DESKTOP.get().unwrap() as _)) }.unwrap();
            read()
        })
    }

    fn exercise() {
        trellis_words::Language::Korean.select();
        if let Ok(case) = std::env::var(EXIT_CASE) {
            return exiting_owner(case);
        }
        let _apt = Apartment::enter().unwrap();
        unsafe { OleSetClipboard(None) }.unwrap();
        assert!(pump(worker(window::clipboard_files)).unwrap().is_none());
        assert!(pump(worker(window::clipboard_text)).unwrap().is_none());
        let items = [
            (PathBuf::from(r"C:\한글\파일.txt"), false),
            (PathBuf::from(r"C:\"), true),
            (PathBuf::from(r"Z:\한글"), true),
            (PathBuf::from(r"\\10.255.255.1\none\x.txt"), false),
            (
                PathBuf::from(r"C:\")
                    .join("a".repeat(200))
                    .join("b".repeat(90)),
                false,
            ),
        ]
        .map(|(path, folder)| Item { path, folder });
        let paths = items.iter().map(|i| i.path.clone()).collect::<Vec<_>>();
        for cut in [false, true] {
            window::copy_to_clipboard(&items, cut).unwrap();
            let result = pump(worker(window::clipboard_files)).unwrap().unwrap();
            assert_eq!(result.paths, paths);
            assert_eq!(result.cut, cut);
            assert!(pump(worker(window::clipboard_text)).unwrap().is_none());
            let selection = paths.clone();
            pump(worker(move || copy_now(&selection, cut))).unwrap();
            let (result, sequence) = files_with_sequence().unwrap().unwrap();
            assert_eq!(result.paths, paths);
            assert_eq!(result.cut, cut);
            copy_now(&paths[..1], false).unwrap();
            finish_cut(sequence);
            assert_eq!(files().unwrap().unwrap().paths, paths[..1]);
        }
        let obj: IDataObject = unsafe { SHCreateDataObject(None, None, None) }.unwrap();
        let bytes = "한글\0extra"
            .encode_utf16()
            .flat_map(u16::to_ne_bytes)
            .collect::<Vec<_>>();
        data::set_block(&obj, CF_UNICODETEXT.0, &bytes).unwrap();
        unsafe { OleSetClipboard(&obj) }.unwrap();
        let sequence = unsafe { GetClipboardSequenceNumber() };
        window::keep_clipboard();
        assert_eq!(sequence, unsafe { GetClipboardSequenceNumber() });
        assert!(pump(worker(window::clipboard_files)).unwrap().is_none());
        assert_eq!(
            pump(worker(window::clipboard_text)).unwrap().as_deref(),
            Some("한글")
        );
        {
            unsafe { OpenClipboard(Some(GetClipboardOwner().unwrap())) }.unwrap();
            let held = Open(HWND::default());
            let read = worker(window::clipboard_text);
            thread::sleep(Duration::from_millis(90));
            assert!(!read.is_finished());
            drop(held);
            assert_eq!(pump(read).unwrap().as_deref(), Some("한글"));
        }
        {
            unsafe { OpenClipboard(None) }.unwrap();
            let _held = Open(HWND::default());
            let start = Instant::now();
            let failure = pump(worker(window::clipboard_files)).unwrap_err();
            assert_eq!(failure.code, CLIPBRD_E_CANT_OPEN.0 as u32);
            assert!(failure.message.contains("클립보드"));
            eprintln!("busy clipboard {:?}", start.elapsed());
            assert!(start.elapsed() >= Duration::from_millis(290));
        }
        window::copy_to_clipboard(&items, true).unwrap();
        window::keep_clipboard();
        check_formats();
        assert_eq!(
            pump(worker(window::clipboard_files)).unwrap().unwrap(),
            ClipboardFiles { paths, cut: true }
        );
        unsafe { OleSetClipboard(None) }.unwrap();
        survival();
    }

    fn check_formats() {
        let _open = Open::acquire().unwrap();
        let mut formats = vec![];
        let mut id = 0;
        loop {
            id = unsafe { EnumClipboardFormats(id) };
            if id == 0 {
                break;
            }
            formats.push(id);
        }
        let mut expected = vec![
            u32::from(CF_HDROP.0),
            u32::from(data::preferred().unwrap().cfFormat),
            unsafe { RegisterClipboardFormatW(CFSTR_SHELLIDLIST) },
        ];
        expected.sort();
        formats.sort();
        assert_eq!(formats, expected);
    }

    const EXIT_CASE: &str = "TRELLIS_CLIPBOARD_EXIT_CASE";
    const CHILD: &str = "TRELLIS_TEST_PRIVATE_CLIPBOARD";

    fn hidden_process() -> std::process::Command {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "clipboard::tests::private_station",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .creation_flags(0x08000000);
        cmd
    }

    fn items_for(root: &std::path::Path, count: usize) -> Vec<Item> {
        (0..count)
            .map(|n| Item {
                path: root.join(format!("한글-{n:04}.txt")),
                folder: false,
            })
            .collect()
    }

    fn exiting_owner(case: String) {
        let _apt = Apartment::enter().unwrap();
        let (count, cut) = case.split_once(',').unwrap();
        let items = items_for(
            &PathBuf::from(std::env::var_os("TRELLIS_CLIPBOARD_ROOT").unwrap()),
            count.parse().unwrap(),
        );
        window::copy_to_clipboard(&items, cut == "true").unwrap();
        let start = Instant::now();
        window::keep_clipboard();
        eprintln!("keep {count} cut={cut}: {:?}", start.elapsed());
    }

    fn paste_one(root: &std::path::Path, cut: bool) {
        use windows::Win32::{System::Com::*, UI::Shell::*};
        let dest = root.join(if cut { "paste-cut" } else { "paste-copy" });
        std::fs::create_dir(&dest).unwrap();
        unsafe {
            let data = OleGetClipboard().unwrap();
            let array: IShellItemArray = SHCreateShellItemArrayFromDataObject(&data).unwrap();
            assert_eq!(array.GetCount().unwrap(), 1);
            let folder: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(crate::shell::wide(&dest).as_ptr()), None)
                    .unwrap();
            let op: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER).unwrap();
            op.SetOperationFlags(FOF_NO_UI | FOF_NO_CONNECTED_ELEMENTS | FOFX_EARLYFAILURE)
                .unwrap();
            if cut {
                op.MoveItems(&data, &folder).unwrap();
            } else {
                op.CopyItems(&data, &folder).unwrap();
            }
            op.PerformOperations().unwrap();
            assert!(!op.GetAnyOperationsAborted().unwrap().as_bool());
        }
        let leaf = "한글-0000.txt";
        assert_eq!(std::fs::read(dest.join(leaf)).unwrap(), b"test");
        if cut {
            std::fs::rename(dest.join(leaf), root.join(leaf)).unwrap();
        }
    }

    fn survival() {
        let temp = crate::tests::Temp::new();
        for item in items_for(&temp.0, 5000) {
            std::fs::write(item.path, b"test").unwrap();
        }
        let dead = PathBuf::from(r"\\10.255.255.1\none");
        for (root, count) in [(&temp.0, 1), (&temp.0, 10), (&temp.0, 5000), (&dead, 8)] {
            for cut in [false, true] {
                // The previous owner must leave the new clipboard untouched.
                window::copy_to_clipboard(&items_for(&temp.0, 1), !cut).unwrap();
                let mut cmd = hidden_process();
                cmd.env(EXIT_CASE, format!("{count},{cut}"))
                    .env("TRELLIS_CLIPBOARD_ROOT", root);
                let status = pump(worker(move || cmd.status().unwrap()));
                assert!(status.success());
                let sequence = unsafe { GetClipboardSequenceNumber() };
                window::keep_clipboard();
                assert_eq!(sequence, unsafe { GetClipboardSequenceNumber() });
                check_formats();
                let got = pump(worker(window::clipboard_files)).unwrap().unwrap();
                let expected = items_for(root, count)
                    .into_iter()
                    .map(|i| i.path)
                    .collect::<Vec<_>>();
                assert_eq!(got.paths.len(), count);
                assert!(got.paths == expected);
                assert_eq!(got.cut, cut);
                if count == 1 {
                    paste_one(root, cut);
                }
            }
        }
        window::copy_to_clipboard(&items_for(&temp.0, 1), false).unwrap();
        let held = Open::acquire().unwrap();
        let start = Instant::now();
        window::keep_clipboard();
        eprintln!("busy exit {:?}", start.elapsed());
        assert!((Duration::from_secs(1)..Duration::from_millis(1300)).contains(&start.elapsed()));
        let start = Instant::now();
        window::keep_clipboard();
        assert!(start.elapsed() < Duration::from_millis(100));
        drop(held);
        unsafe { OleSetClipboard(None) }.unwrap();
    }

    #[test]
    #[ignore = "Needs exclusive use of the hidden TRELLIS_TEST_STATION"]
    fn private_station() {
        if std::env::var_os(CHILD).is_none() {
            let status = hidden_process().status().unwrap();
            assert!(status.success());
            return;
        }
        unsafe {
            let original = GetProcessWindowStation().unwrap();
            let name = std::env::var("TRELLIS_TEST_STATION").unwrap();
            assert!(name.starts_with("Service-"));
            let wide = crate::shell::wide(std::path::Path::new(&name));
            let station = CreateWindowStationW(None, 0, 0xF037F, None).unwrap();
            assert_ne!(station, original);
            SetProcessWindowStation(station).unwrap();
            assert_eq!(GetProcessWindowStation().unwrap(), station);
            let desktop_name = format!("Trellis-{:?}", CoCreateGuid().unwrap());
            let desktop_name = crate::shell::wide(std::path::Path::new(&desktop_name));
            let desktop = CreateDesktopW(
                PCWSTR(desktop_name.as_ptr()),
                None,
                None,
                DESKTOP_CONTROL_FLAGS(0),
                0xF01FF,
                None,
            )
            .unwrap();
            let mut actual = [0u16; 128];
            GetUserObjectInformationW(
                HANDLE(station.0),
                UOI_NAME,
                Some(actual.as_mut_ptr().cast()),
                size_of_val(&actual) as u32,
                None,
            )
            .unwrap();
            assert_eq!(&actual[..wide.len()], wide);
            let mut flags = USEROBJECTFLAGS::default();
            GetUserObjectInformationW(
                HANDLE(station.0),
                UOI_FLAGS,
                Some((&mut flags as *mut USEROBJECTFLAGS).cast()),
                size_of_val(&flags) as u32,
                None,
            )
            .unwrap();
            assert_eq!(flags.dwFlags & 1, 0);
            DESKTOP.set(desktop.0 as usize).unwrap();
            let outcome = worker(exercise).join();
            SetProcessWindowStation(original).unwrap();
            CloseDesktop(desktop).unwrap();
            CloseWindowStation(station).unwrap();
            outcome.unwrap();
        }
    }
}
