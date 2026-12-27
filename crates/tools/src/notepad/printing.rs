use super::document::Document;
use std::ffi::OsStr;
use windows::Win32::Foundation::{E_FAIL, GlobalFree, HWND};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::core::{Error, HSTRING, PCWSTR, Result, w};

pub fn print(hwnd: HWND, document: &Document, rendered: bool) -> Result<()> {
    choose(hwnd, document, PD_NOPAGENUMS | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE, rendered)
}

pub fn send(document: &Document, printer: Option<&OsStr>) -> Result<()> {
    let Some(name) = printer else { return choose(HWND::default(), document, PD_RETURNDEFAULT, document.is_markdown()) };
    named(document, name, PCWSTR::null())
}

fn named(document: &Document, name: &OsStr, output: PCWSTR) -> Result<()> {
    unsafe {
        let dc = CreateDCW(w!("WINSPOOL"), &HSTRING::from(name), PCWSTR::null(), None);
        if dc.is_invalid() {
            return Err(Error::from_thread());
        }
        let result = pages(dc, document, output, document.is_markdown());
        let _ = DeleteDC(dc);
        result
    }
}

fn choose(hwnd: HWND, document: &Document, options: PRINTDLGEX_FLAGS, rendered: bool) -> Result<()> {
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
            pages(choose.hDC, document, PCWSTR::null(), rendered)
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

fn pages(dc: HDC, doc: &Document, output: PCWSTR, rendered: bool) -> Result<()> {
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
        if rendered {
            let result = markdown(dc, doc, px, py, w, h);
            if result.is_err() {
                let _ = AbortDoc(dc);
            }
            return result;
        }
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

fn markdown(dc: HDC, doc: &Document, px: i32, py: i32, w: i32, h: i32) -> Result<()> {
    use trellis_documents::{api::Ink, markup::Markdown};
    let failed =
        || Error::new(E_FAIL, crate::frame::tr("인쇄할 페이지를 만들 수 없어요.", "Could not render a page for printing."));
    let width = (w * 72 / px).clamp(80, 1500) as u16;
    let height = (h as f32 * 72. / py as f32).clamp(80., 2400.);
    let ink = Ink { width, ..Default::default() };
    let path = doc.path().ok_or_else(failed)?;
    let mut start = 0;
    loop {
        let end = if doc.len() - start > 96 << 10 { doc.nearby_start(start + (96 << 10), 8192) } else { doc.len() };
        let mut book = Markdown::open(&doc.text(start..end), path, ink, height).map_err(|_| failed())?;
        let mut index = 0;
        while let Some((_, (_, points))) = book.page(index) {
            let mut image = book.draw(index, (u32::from(width) * 3).min(w as u32)).ok_or_else(failed)?;
            // Direct2D returns premultiplied pixels on glass. A printer needs opaque paper.
            for rgba in image.pixels.as_chunks_mut::<4>().0 {
                let white = 255 - rgba[3];
                for c in &mut rgba[..3] {
                    *c = c.saturating_add(white);
                }
                rgba[3] = 255;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: image.width as i32,
                    biHeight: -(image.height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            unsafe {
                if StartPage(dc) <= 0 {
                    return Err(Error::from_thread());
                }
                SetStretchBltMode(dc, HALFTONE);
                let rows = StretchDIBits(
                    dc,
                    px / 2,
                    py / 2,
                    w,
                    (h as f32 * points / height).round() as i32,
                    0,
                    0,
                    image.width as i32,
                    image.height as i32,
                    Some(image.pixels.as_ptr().cast()),
                    &info,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
                if rows == 0 || rows == GDI_ERROR || EndPage(dc) <= 0 {
                    return Err(failed());
                }
            }
            index += 1;
        }
        if end == doc.len() {
            break;
        }
        start = end;
    }
    if unsafe { EndDoc(dc) } <= 0 {
        return Err(Error::from_thread());
    }
    Ok(())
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
