//! Pictures as plain pixels, read and written by Windows itself.

use std::sync::Arc;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{DeleteObject, HBITMAP, HPALETTE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateMemStream, SIIGBF_ICONONLY};
use windows::Win32::UI::WindowsAndMessaging::HICON;
use windows::core::{Interface, Result};

/// Blue, green, red and alpha of every pixel, from the upper left. The colours are already multiplied by alpha.
#[derive(Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<[u8]>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(to, "Picture({} x {})", self.width, self.height)
    }
}

/// The largest side Explorer has icons in, and the largest one it never puts into a frame.
const LARGE: u32 = 256;
const SMALL: u32 = 48;

impl Picture {
    pub(crate) fn from_icon(icon: HICON) -> Result<Picture> {
        let factory = factory()?;
        let bitmap = unsafe { factory.CreateBitmapFromHICON(icon) }?;
        read(&factory, &bitmap.cast()?, None)
    }

    pub(crate) fn from_bitmap(bitmap: HBITMAP) -> Result<Picture> {
        let factory = factory()?;
        let known = WICBitmapUsePremultipliedAlpha;
        let bitmap =
            unsafe { factory.CreateBitmapFromHBITMAP(bitmap, HPALETTE::default(), known) }?;
        read(&factory, &bitmap.cast()?, None)
    }

    /// The icon of a file or a program, with no side above the limit. Explorer scales icons roughly, so this takes
    /// the largest one and makes it smaller once.
    pub(crate) fn icon_of(item: &IShellItemImageFactory, limit: u32) -> Result<Picture> {
        let ask = |side: u32| unsafe {
            let size = SIZE {
                cx: side as i32,
                cy: side as i32,
            };
            let bitmap = item.GetImage(size, SIIGBF_ICONONLY)?;
            let picture = Picture::from_bitmap(bitmap);
            let _ = DeleteObject(bitmap.into());
            picture.map(Picture::multiplied)
        };
        let large = ask(LARGE)?;
        let best = if large.is_framed() {
            ask(SMALL)?
        } else {
            large
        };
        best.shrunk(limit)
    }

    /// Icons come with colours that are not multiplied by alpha yet, which leaves bright cracks around their edges.
    /// No colour of a finished picture is brighter than its alpha.
    fn multiplied(mut self) -> Picture {
        let all = Arc::make_mut(&mut self.pixels).as_chunks_mut::<4>().0;
        if all.iter().all(|pixel| pixel[3] == 0) {
            // Old icons say nothing about what is see-through.
            all.iter_mut().for_each(|pixel| pixel[3] = 255);
        } else {
            let is_open = |pixel: &[u8; 4]| {
                let [blue, green, red, alpha] = *pixel;
                alpha != 0 && blue.max(green).max(red) > alpha
            };
            let open = all.iter().any(is_open);
            for pixel in all {
                let alpha = u16::from(pixel[3]);
                if alpha == 0 {
                    pixel.fill(0);
                } else if open {
                    for colour in &mut pixel[..3] {
                        *colour = ((u16::from(*colour) * alpha + 127) / 255) as u8;
                    }
                }
            }
        }
        self
    }

    /// Explorer sets an icon that has no large size into the middle of an empty frame.
    fn is_framed(&self) -> bool {
        let (width, height) = (self.width as usize, self.height as usize);
        let is_free = |x: usize, y: usize| {
            let from_edge = x.min(width - 1 - x).min(y).min(height - 1 - y);
            from_edge * 16 >= width && from_edge * 4 <= width
        };
        width == height
            && (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .filter(|(x, y)| is_free(*x, *y))
                .all(|(x, y)| self.pixels[(y * width + x) * 4 + 3] == 0)
    }

    /// Reads any format Windows knows. A larger picture is made smaller until no side exceeds the limit.
    pub fn decode(file: &[u8], limit: u32) -> Result<Picture> {
        let factory = factory()?;
        unsafe {
            let stream =
                SHCreateMemStream(Some(file)).ok_or(windows::Win32::Foundation::E_OUTOFMEMORY)?;
            let decoder = factory.CreateDecoderFromStream(
                &stream,
                std::ptr::null(),
                WICDecodeMetadataCacheOnDemand,
            )?;
            read(&factory, &decoder.GetFrame(0)?.cast()?, Some(limit))
        }
    }

    /// The same picture with no side above the limit.
    pub fn shrunk(&self, limit: u32) -> Result<Picture> {
        if self.width.max(self.height) <= limit {
            return Ok(self.clone());
        }
        let factory = factory()?;
        read(&factory, &self.bitmap(&factory)?.cast()?, Some(limit))
    }

    pub fn to_png(&self) -> Result<Vec<u8>> {
        let factory = factory()?;
        unsafe {
            let stream = CreateStreamOnHGlobal(Default::default(), true)?;
            let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.ok_or(windows::Win32::Foundation::E_POINTER)?;
            frame.Initialize(None)?;
            frame.WriteSource(&self.bitmap(&factory)?, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
            bytes_of(&stream)
        }
    }

    /// Several times as large, for the reader of small letters.
    pub(crate) fn enlarged(&self, times: u32) -> Result<Picture> {
        let factory = factory()?;
        unsafe {
            let scaler = factory.CreateBitmapScaler()?;
            let bitmap = self.bitmap(&factory)?;
            scaler.Initialize(
                &bitmap,
                self.width * times,
                self.height * times,
                WICBitmapInterpolationModeCubic,
            )?;
            read(&factory, &scaler.cast()?, None)
        }
    }

    fn bitmap(&self, factory: &IWICImagingFactory) -> Result<IWICBitmap> {
        let format = &GUID_WICPixelFormat32bppPBGRA;
        unsafe {
            factory.CreateBitmapFromMemory(
                self.width,
                self.height,
                format,
                self.width * 4,
                &self.pixels,
            )
        }
    }

    /// A part of the picture. None when nothing of it lies inside.
    pub fn cut(&self, area: crate::Rect) -> Option<Picture> {
        let whole = crate::Rect::new(0, 0, self.width as i32, self.height as i32);
        let area = area.shared(&whole);
        if area.is_empty() {
            return None;
        }
        let stride = self.width as usize * 4;
        // The screen reader normally receives exactly the selected rectangle.
        if area == whole && stride.checked_mul(self.height as usize) == Some(self.pixels.len()) {
            return Some(self.clone());
        }
        let (left, right) = (area.left as usize * 4, area.right as usize * 4);
        let rows = self
            .pixels
            .chunks_exact(stride)
            .skip(area.top as usize)
            .take(area.height() as usize);
        let width = right - left;
        let mut pixels = blank(rows.len() * width);
        for (to, row) in Arc::make_mut(&mut pixels).chunks_exact_mut(width).zip(rows) {
            to.copy_from_slice(&row[left..right]);
        }
        Some(Picture {
            width: area.width() as u32,
            height: area.height() as u32,
            pixels,
        })
    }
}

// Fill the shared storage directly rather than copying a full frame out of a Vec.
fn blank(bytes: usize) -> Arc<[u8]> {
    std::iter::repeat_n(0, bytes).collect()
}

fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn read(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    limit: Option<u32>,
) -> Result<Picture> {
    unsafe {
        let (mut width, mut height) = (0, 0);
        source.GetSize(&mut width, &mut height)?;
        let mut source = source.clone();
        if let Some(limit) = limit.filter(|limit| width.max(height) > *limit) {
            let scale = f64::from(limit) / f64::from(width.max(height));
            let scaled = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
            (width, height) = (scaled(width), scaled(height));
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&source, width, height, WICBitmapInterpolationModeFant)?;
            source = scaler.cast()?;
        }
        let converter = factory.CreateFormatConverter()?;
        let format = &GUID_WICPixelFormat32bppPBGRA;
        let palette = WICBitmapPaletteTypeCustom;
        converter.Initialize(&source, format, WICBitmapDitherTypeNone, None, 0.0, palette)?;
        let mut pixels = blank(width as usize * height as usize * 4);
        converter.CopyPixels(std::ptr::null(), width * 4, Arc::make_mut(&mut pixels))?;
        Ok(Picture {
            width,
            height,
            pixels,
        })
    }
}

/// Everything in a stream from its beginning.
pub(crate) fn bytes_of(stream: &IStream) -> Result<Vec<u8>> {
    unsafe {
        let mut about = STATSTG::default();
        stream.Stat(&mut about, STATFLAG_NONAME)?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut bytes = vec![0u8; about.cbSize as usize];
        let mut read = 0;
        stream
            .Read(
                bytes.as_mut_ptr().cast(),
                bytes.len() as u32,
                Some(&mut read),
            )
            .ok()?;
        bytes.truncate(read as usize);
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rect;
    use crate::pump::Apartment;

    fn squares() -> Picture {
        let pixels: Vec<u8> = (0..16u8)
            .flat_map(|index| [index * 10, 0, 0, 255])
            .collect();
        Picture {
            width: 4,
            height: 4,
            pixels: pixels.into(),
        }
    }

    #[test]
    fn a_part_is_cut_out() {
        let image = squares();
        let whole = image.cut(Rect::new(-1, -1, 6, 6)).unwrap();
        assert!(Arc::ptr_eq(&whole.pixels, &image.pixels));
        let part = squares().cut(Rect::new(2, 1, 9, 2)).unwrap();
        assert_eq!((part.width, part.height), (2, 2));
        let blue: Vec<u8> = part.pixels.chunks(4).map(|pixel| pixel[0]).collect();
        assert_eq!(blue, [60, 70, 100, 110]);
        assert!(squares().cut(Rect::new(9, 9, 2, 2)).is_none());
    }

    #[test]
    fn a_picture_survives_the_way_through_a_file() {
        let _com = Apartment::many();
        let file = squares().to_png().unwrap();
        assert_eq!(Picture::decode(&file, 100).unwrap(), squares());
        assert_eq!(Picture::decode(&file, 2).unwrap().width, 2);
        assert_eq!(squares().shrunk(2).unwrap().height, 2);
        assert!(Picture::decode(b"no picture", 100).is_err());
    }

    #[test]
    fn colours_are_multiplied_by_alpha_once() {
        let of = |pixels: &[u8]| Picture {
            width: pixels.len() as u32 / 4,
            height: 1,
            pixels: pixels.into(),
        };
        let ready = of(&[128, 50, 0, 128, 0, 0, 0, 0]);
        let open = of(&[255, 100, 0, 128, 17, 99, 32, 0]);
        assert!(open.multiplied() == ready);
        assert!(ready.clone().multiplied() == ready);
        assert!(of(&[1, 2, 3, 0]).multiplied() == of(&[1, 2, 3, 255]));
    }

    #[test]
    fn a_small_icon_is_not_taken_out_of_its_frame() {
        let with = |from: usize, to: usize| {
            let mut pixels = vec![0u8; 256 * 256 * 4];
            for y in 0..256 {
                for x in 0..256 {
                    let at_edge = x.min(y).min(255 - x).min(255 - y) < 2;
                    let inside = (from..to).contains(&x) && (from..to).contains(&y);
                    pixels[(y * 256 + x) * 4 + 3] = if at_edge || inside { 255 } else { 0 };
                }
            }
            Picture {
                width: 256,
                height: 256,
                pixels: pixels.into(),
            }
        };
        assert!(with(104, 152).is_framed());
        assert!(!with(40, 216).is_framed());
    }
}
