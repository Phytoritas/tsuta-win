//! One frozen image. Neither the veil nor the selection frame is ever in the copy.

use crate::Rect;
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::CF_DIB;
use windows::core::{Owned, Result};

struct Screen(HDC);

impl Drop for Screen {
    fn drop(&mut self) {
        unsafe { ReleaseDC(None, self.0) };
    }
}

struct Canvas(HDC);

impl Drop for Canvas {
    fn drop(&mut self) {
        let _ = unsafe { DeleteDC(self.0) };
    }
}

pub(super) struct Frame {
    canvas: Canvas,
    _bitmap: Owned<HBITMAP>,
    before: HGDIOBJ,
    bits: *const u32,
    size: Rect,
}

impl Frame {
    pub fn freeze(area: Rect) -> Result<Self> {
        unsafe {
            let dc = GetDC(None);
            if dc.is_invalid() {
                return Err(E_FAIL.into());
            }
            let screen = Screen(dc);
            let frame = Self::blank(Some(screen.0), area.width(), area.height())?;
            BitBlt(
                frame.dc(),
                0,
                0,
                area.width(),
                area.height(),
                Some(screen.0),
                area.left,
                area.top,
                SRCCOPY | CAPTUREBLT,
            )?;
            GdiFlush().ok()?;
            Ok(frame)
        }
    }

    pub(super) fn blank(screen: Option<HDC>, width: i32, height: i32) -> Result<Self> {
        // Also keep the largest possible clipboard block addressable on 32-bit systems.
        let count = i64::from(width) * i64::from(height);
        if width <= 0 || height <= 0 || count > i64::from(i32::MAX - HEAD as i32) / 4 {
            return Err(E_INVALIDARG.into());
        }
        let info = BITMAPINFO {
            bmiHeader: header(width, -height),
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(screen);
            if dc.is_invalid() {
                return Err(E_FAIL.into());
            }
            let canvas = Canvas(dc);
            let mut bits = std::ptr::null_mut();
            let bitmap = Owned::new(CreateDIBSection(
                Some(dc),
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                None,
                0,
            )?);
            if bits.is_null() {
                return Err(E_FAIL.into());
            }
            // A staggered arrangement can leave holes between the monitors.
            // No byte in those gaps may come from an earlier GDI allocation.
            bits.cast::<u32>().write_bytes(0, count as usize);
            let before = SelectObject(dc, (*bitmap).into());
            if before.is_invalid() {
                return Err(E_FAIL.into());
            }
            Ok(Self {
                canvas,
                _bitmap: bitmap,
                before,
                bits: bits.cast(),
                size: Rect::new(0, 0, width, height),
            })
        }
    }

    pub fn dc(&self) -> HDC {
        self.canvas.0
    }

    fn cut(&self, area: Rect) -> Result<Owned<HGLOBAL>> {
        let area = area.shared(&self.size);
        if area.is_empty() {
            return Err(E_INVALIDARG.into());
        }
        let width = area.width() as usize;
        let bytes = HEAD + width * area.height() as usize * 4;
        unsafe {
            GdiFlush().ok()?;
            let memory = Owned::new(GlobalAlloc(GMEM_MOVEABLE, bytes)?);
            let start = GlobalLock(*memory);
            if start.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            // Clipboard DIBs have the header followed immediately by bottom-up
            // BGRX rows. A 32-bit row needs no extra alignment bytes.
            start
                .cast::<BITMAPINFOHEADER>()
                .write(header(area.width(), area.height()));
            let dest = start.byte_add(HEAD).cast::<u32>();
            let stride = self.size.width() as usize;
            for (row, y) in (area.top..area.bottom).rev().enumerate() {
                let source = self.bits.add(y as usize * stride + area.left as usize);
                let target = dest.add(row * width);
                std::ptr::copy_nonoverlapping(source, target, width);
                // The fourth byte is unspecified on screen. Some paste targets
                // treat it as alpha even on a BI_RGB bitmap.
                for pixel in std::slice::from_raw_parts_mut(target, width) {
                    *pixel |= 0xff00_0000;
                }
            }
            let _ = GlobalUnlock(*memory);
            Ok(memory)
        }
    }

    pub fn copy(&self, window: HWND, area: Rect) -> Result<()> {
        // Prepare all bytes before opening, let alone emptying, the clipboard.
        let bitmap = self.cut(area)?;
        let _open = Clipboard::open(window)?;
        unsafe {
            EmptyClipboard()?;
            SetClipboardData(u32::from(CF_DIB.0), Some(HANDLE(bitmap.0)))?;
            // Only a successful SetClipboardData transfers ownership to Windows.
            let _ = Owned::into_raw(bitmap);
        }
        Ok(())
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { SelectObject(self.dc(), self.before) };
    }
}

const HEAD: usize = size_of::<BITMAPINFOHEADER>();

fn header(width: i32, height: i32) -> BITMAPINFOHEADER {
    BITMAPINFOHEADER {
        biSize: HEAD as u32,
        biWidth: width,
        biHeight: height,
        biPlanes: 1,
        biBitCount: 32,
        ..Default::default()
    }
}

struct Clipboard;

impl Clipboard {
    fn open(window: HWND) -> Result<Self> {
        for _ in 0..8 {
            if unsafe { OpenClipboard(Some(window)) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        unsafe { OpenClipboard(Some(window)) }?;
        Ok(Self)
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversed_drag_copies_only_the_clipped_rows_in_paste_order() {
        // No desktop DC, clipboard or file. Each synthetic pixel carries its index
        // in blue, distinct red and green, and a deliberately arbitrary high byte.
        let frame = Frame::blank(None, 6, 4).unwrap();
        let sample = std::array::from_fn::<_, 24, _>(|i| 0x7820_3100u32 + i as u32);
        unsafe {
            std::ptr::copy_nonoverlapping(sample.as_ptr(), frame.bits.cast_mut(), sample.len())
        };
        let area = super::super::selection(
            Rect::new(-4, -3, 6, 4),
            POINT { x: 0, y: 3 },
            POINT { x: -3, y: -2 },
        )
        .unwrap();
        let bitmap = frame.cut(area).unwrap();
        let mut pixels = [0u32; 9];
        let info = unsafe {
            let block = GlobalLock(*bitmap);
            assert!(!block.is_null());
            let info = block.cast::<BITMAPINFOHEADER>().read();
            assert!(GlobalSize(*bitmap) >= HEAD + size_of_val(&pixels));
            std::ptr::copy_nonoverlapping(
                block.byte_add(HEAD).cast::<u32>(),
                pixels.as_mut_ptr(),
                pixels.len(),
            );
            let _ = GlobalUnlock(*bitmap);
            info
        };
        assert_eq!((info.biSize, info.biPlanes, info.biBitCount), (40, 1, 32));
        assert_eq!((info.biWidth, info.biHeight, info.biCompression), (3, 3, 0));
        assert_eq!(
            pixels,
            [19, 20, 21, 13, 14, 15, 7, 8, 9].map(|i| 0xff20_3100 + i)
        );
        assert!(frame.cut(Rect::new(6, 0, 1, 1)).is_err());
    }

    #[test]
    fn invalid_or_unaddressable_frames_are_refused_before_allocation() {
        for (width, height) in [(1, 0), (-1, 5), (i32::MAX, i32::MAX)] {
            assert!(Frame::blank(None, width, height).is_err());
        }
    }
}
