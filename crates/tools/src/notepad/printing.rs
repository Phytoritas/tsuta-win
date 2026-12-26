use super::document::Document;
use std::ffi::OsStr;
use windows::Win32::Foundation::{E_FAIL, GlobalFree, HWND};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

pub fn print(hwnd: HWND, document: &Document) -> Result<()> {
    choose(hwnd, document, PD_NOPAGENUMS | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE)
}

pub fn send(document: &Document, printer: Option<&OsStr>) -> Result<()> {
    let Some(name) = printer else { return choose(HWND::default(), document, PD_RETURNDEFAULT) };
    named(document, name, PCWSTR::null())
}

fn named(document: &Document, name: &OsStr, output: PCWSTR) -> Result<()> {
    unsafe {
        let dc = CreateDCW(w!("WINSPOOL"), &HSTRING::from(name), PCWSTR::null(), None);
        if dc.is_invalid() {
            return Err(Error::from_thread());
        }
        let result = pages(dc, document, output);
        let _ = DeleteDC(dc);
        result
    }
}

fn choose(hwnd: HWND, document: &Document, options: PRINTDLGEX_FLAGS) -> Result<()> {
    let mut choose = PRINTDLGW {
        lStructSize: size_of::<PRINTDLGW>() as u32,
        hwndOwner: hwnd,
        Flags: PD_RETURNDC | options,
        nCopies: 1,
        ..Default::default()
    };
    unsafe {
        let approved = PrintDlgW(&mut choose).as_bool();
        let result = if approved {
            pages(choose.hDC, document, PCWSTR::null())
        } else if options == PD_RETURNDEFAULT || CommDlgExtendedError().0 != 0 {
            Err(Error::new(E_FAIL, crate::frame::tr("프린터를 열 수 없어요.", "Unable to open the printer.")))
        } else {
            Ok(())
        };
        if !choose.hDC.is_invalid() {
            let _ = DeleteDC(choose.hDC);
        }
        for handle in [choose.hDevMode, choose.hDevNames] {
            if !handle.is_invalid() {
                let _ = GlobalFree(Some(handle));
            }
        }
        result
    }
}

fn pages(dc: HDC, doc: &Document, output: PCWSTR) -> Result<()> {
    let title = HSTRING::from(doc.name());
    let job = DOCINFOW {
        cbSize: size_of::<DOCINFOW>() as i32,
        lpszDocName: PCWSTR(title.as_ptr()),
        lpszOutput: output,
        ..Default::default()
    };
    unsafe {
        if StartDocW(dc, &job) <= 0 {
            return Err(Error::from_thread());
        }
        let px = GetDeviceCaps(Some(dc), LOGPIXELSX).max(1);
        let py = GetDeviceCaps(Some(dc), LOGPIXELSY).max(1);
        let w = (GetDeviceCaps(Some(dc), HORZRES) - px).max(1);
        let h = (GetDeviceCaps(Some(dc), VERTRES) - py).max(1);
        let line = (py * 14 / 72).max(1);
        let font = CreateFontW(
            -py * 10 / 72,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            0,
            w!("Consolas"),
        );
        let draw = || -> Result<()> {
            let mut at = 0;
            loop {
                if StartPage(dc) <= 0 {
                    return Err(Error::from_thread());
                }
                let old = SelectObject(dc, HGDIOBJ(font.0));
                let mut y = 0;
                while (y == 0 || y + line <= h) && at < doc.len() {
                    let mut text = Vec::new();
                    let mut x = 0;
                    while at < doc.len() {
                        let next = doc.next(at);
                        let part = doc.text(at..next);
                        if part.starts_with(['\n', '\r']) {
                            at = next;
                            break;
                        }
                        let units = if part == "\t" { "    " } else { &part }.encode_utf16().collect::<Vec<_>>();
                        let mut size = windows::Win32::Foundation::SIZE::default();
                        GetTextExtentPoint32W(dc, &units, &mut size).ok()?;
                        if !text.is_empty() && x + size.cx > w {
                            break;
                        }
                        x += size.cx;
                        text.extend(units);
                        at = next;
                    }
                    if !text.is_empty() {
                        TextOutW(dc, px / 2, py / 2 + y, &text).ok()?;
                    }
                    y += line;
                }
                SelectObject(dc, old);
                if EndPage(dc) <= 0 {
                    return Err(Error::from_thread());
                }
                if at == doc.len() {
                    break;
                }
            }
            if EndDoc(dc) <= 0 {
                return Err(Error::from_thread());
            }
            Ok(())
        };
        let result = draw();
        if result.is_err() {
            let _ = AbortDoc(dc);
        }
        let _ = DeleteObject(HGDIOBJ(font.0));
        result
    }
}

#[test]
#[ignore = "only the local PDF driver on a disposable hosted Windows desktop"]
fn virtual_pdf() {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    let dir = std::path::PathBuf::from(std::env::var_os("TSUTA_TOOL_PREVIEWS").unwrap());
    let path = dir.join("print.pdf");
    assert!(!path.exists());
    let output = HSTRING::from(path.as_path());
    let mut doc = Document::default();
    doc.replace(0..0, &"줄기와 잎\tStem and leaf\r\n".repeat(150)).unwrap();
    named(&doc, OsStr::new("Microsoft Print to PDF"), PCWSTR(output.as_ptr())).unwrap();
    let wait = std::time::Instant::now();
    while wait.elapsed() < std::time::Duration::from_secs(15) {
        if let Ok(bytes) = std::fs::read(&path)
            && bytes.starts_with(b"%PDF-")
            && bytes.windows(5).any(|w| w == b"%%EOF")
        {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("The PDF printer did not finish the synthetic document");
}
