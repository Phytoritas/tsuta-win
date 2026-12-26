//! WIC decodes and scales before materializing pixels. Shell provides document/video
//! thumbnails and per-file icons via the handlers installed on this machine.
use crate::{api::*, scan};
use std::{path::Path, ptr};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Gdi::{DeleteObject, HBITMAP},
            Imaging::*,
        },
        Storage::{EnhancedStorage::*, FileSystem::*},
        System::{
            Com::{StructuredStorage::*, *},
            Time::*,
        },
        UI::Shell::*,
    },
    core::{Interface, PCWSTR, Result, w},
};

pub(crate) struct Apartment;
impl Apartment {
    pub fn enter() -> Option<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .ok()
            .map(|_| Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub(crate) fn type_name(path: &Path, attributes: u32) -> String {
    let mut info = SHFILEINFOW::default();
    let name = scan::wide(path.file_name().unwrap_or(path.as_os_str()));
    // USEFILEATTRIBUTES prevents a type lookup from opening the file.
    unsafe {
        SHGetFileInfoW(
            PCWSTR(name.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(attributes),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
        );
    }
    String::from_utf16_lossy(scan::terminated(&info.szTypeName))
}

fn shell_path(path: &Path) -> Vec<u16> {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let raw = scan::wide(path.as_os_str());
    if raw.len() >= 260 {
        return scan::path_buf(&path);
    }
    if raw.starts_with(&[92, 92, 63, 92]) && raw.get(5) == Some(&58) {
        return raw[4..].to_vec();
    }
    raw
}
fn local(t: FILETIME) -> Option<LocalTime> {
    let mut utc = SYSTEMTIME::default();
    let mut wall = SYSTEMTIME::default();
    if t.dwHighDateTime == 0 && t.dwLowDateTime == 0 {
        return None;
    }
    unsafe {
        FileTimeToSystemTime(&t, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut wall).ok()?;
    }
    Some(LocalTime {
        year: wall.wYear,
        month: wall.wMonth as u8,
        day: wall.wDay as u8,
        hour: wall.wHour as u8,
        minute: wall.wMinute as u8,
        second: wall.wSecond as u8,
    })
}
pub(crate) fn properties(path: &Path, facts: &mut Facts) {
    let path = shell_path(path);
    unsafe {
        let Ok(item): Result<IShellItem2> =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)
        else {
            return;
        };
        let positive = |key: &PROPERTYKEY| item.GetUInt32(key).ok().filter(|v| *v > 0);
        facts.pixels = positive(&PKEY_Image_HorizontalSize)
            .zip(positive(&PKEY_Image_VerticalSize))
            .or_else(|| positive(&PKEY_Video_FrameWidth).zip(positive(&PKEY_Video_FrameHeight)));
        facts.taken = item.GetFileTime(&PKEY_Photo_DateTaken).ok().and_then(local);
        if let Ok(s) = item.GetString(&PKEY_Photo_CameraModel)
            && !s.is_null()
        {
            facts.camera = s.to_string().ok().filter(|s| !s.is_empty());
            CoTaskMemFree(Some(s.as_ptr().cast()));
        }
        facts.duration = item
            .GetUInt64(&PKEY_Media_Duration)
            .ok()
            .filter(|v| *v > 0)
            .map(|t| std::time::Duration::new(t / 10_000_000, (t % 10_000_000) as u32 * 100));
        facts.pages = positive(&PKEY_Document_PageCount);
    }
}

fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn orientation(frame: &IWICBitmapFrameDecode) -> u32 {
    let Ok(reader) = (unsafe { frame.GetMetadataQueryReader() }) else {
        return 1;
    };
    for query in [
        w!("/app1/ifd/{ushort=274}"),
        w!("/ifd/{ushort=274}"),
        w!("/eXIf/ifd/{ushort=274}"),
    ] {
        let mut val = PROPVARIANT::default();
        let orientation = unsafe {
            let result = reader
                .GetMetadataByName(query, &mut val)
                .and_then(|_| PropVariantToUInt32(&val));
            let _ = PropVariantClear(&mut val);
            result
        };
        if let Ok(n @ 1..=8) = orientation {
            return n;
        }
    }
    1
}

pub(crate) struct Photo {
    source: IWICBitmapSource,
    factory: IWICImagingFactory,
    orientation: u32,
}
// A thumbnail worker can open many files in the same COM apartment.
#[derive(Default)]
pub(crate) struct Decoder(Option<IWICImagingFactory>);

impl Decoder {
    pub fn open(
        &mut self,
        path: &Path,
        facts: Option<&mut Facts>,
        lease: &crate::gate::Lease,
    ) -> Option<Photo> {
        let stream = crate::stream::open(path, lease)?;
        if self.0.is_none() {
            self.0 = factory().ok();
        }
        let factory = self.0.as_ref()?;
        unsafe {
            let decoder = factory
                .CreateDecoderFromStream(&stream, ptr::null(), WICDecodeMetadataCacheOnDemand)
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let orientation = orientation(&frame);
            if let Some(facts) = facts {
                let (mut x, mut y) = (0, 0);
                frame.GetSize(&mut x, &mut y).ok()?;
                facts.pixels = Some(if orientation >= 5 { (y, x) } else { (x, y) });
                if let Ok(count) = decoder.GetFrameCount()
                    && count > 1
                {
                    facts.pages = Some(count);
                }
            }
            Some(Photo {
                factory: factory.clone(),
                source: frame.cast().ok()?,
                orientation,
            })
        }
    }
}
impl Photo {
    pub fn render(&self, edge: u32) -> Option<Picture> {
        let edge = edge.clamp(1, 4096);
        let mut source = self.source.clone();
        let (mut x, mut y) = (0, 0);
        unsafe {
            source.GetSize(&mut x, &mut y).ok()?;
            if x == 0 || y == 0 {
                return None;
            }
            let longest = x.max(y);
            if longest > edge {
                let fit = |v: u32| {
                    ((v as u64 * edge as u64 + longest as u64 / 2) / longest as u64).max(1) as u32
                };
                (x, y) = (fit(x), fit(y));
                let scaler = self.factory.CreateBitmapScaler().ok()?;
                scaler
                    .Initialize(&source, x, y, WICBitmapInterpolationModeFant)
                    .ok()?;
                source = scaler.cast().ok()?;
            }
            source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &source).ok()?;
            if self.orientation > 1 {
                // Rotate first, then mirror for the diagonal EXIF transformations.
                let rotation = match self.orientation {
                    3 => WICBitmapTransformRotate180,
                    5..=7 => WICBitmapTransformRotate90,
                    8 => WICBitmapTransformRotate270,
                    _ => WICBitmapTransformRotate0,
                };
                let mirror = match self.orientation {
                    2 | 5 => WICBitmapTransformFlipHorizontal,
                    4 | 7 => WICBitmapTransformFlipVertical,
                    _ => WICBitmapTransformRotate0,
                };
                for transform in [rotation, mirror] {
                    if transform == WICBitmapTransformRotate0 {
                        continue;
                    }
                    let rotate = self.factory.CreateBitmapFlipRotator().ok()?;
                    rotate.Initialize(&source, transform).ok()?;
                    source = rotate.cast().ok()?;
                }
                source.GetSize(&mut x, &mut y).ok()?;
            }
            if x.max(y) > edge {
                return None;
            }
            let mut pixels = vec![0; (x * y * 4) as usize];
            source.CopyPixels(ptr::null(), x * 4, &mut pixels).ok()?;
            Some(Picture {
                width: x,
                height: y,
                pixels,
            })
        }
    }
}

struct Bitmap(HBITMAP);
impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}
pub(crate) fn shell(path: &Path, edge: u32, icon: bool, cached: bool) -> Option<Picture> {
    // Even creating the shell item for a cache lookup can open a placeholder.
    if cached || scan::is_wsl(path) {
        return None;
    }
    crate::host::shell_apart(path, edge, icon, cached)
        .unwrap_or_else(|| shell_here(path, edge, icon, cached))
}
pub(crate) fn shell_here(path: &Path, edge: u32, icon: bool, cached: bool) -> Option<Picture> {
    let path = shell_path(path);
    let side = edge.clamp(1, 4096) as i32;
    let mut flags = if icon {
        SIIGBF_ICONONLY
    } else {
        SIIGBF_THUMBNAILONLY
    };
    if cached {
        flags |= SIIGBF_INCACHEONLY;
    }
    unsafe {
        let item: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).ok()?;
        let bitmap = Bitmap(item.GetImage(SIZE { cx: side, cy: side }, flags).ok()?);
        let factory = factory().ok()?;
        let image = factory
            .CreateBitmapFromHBITMAP(bitmap.0, Default::default(), WICBitmapUsePremultipliedAlpha)
            .ok()?;
        let mut result = Photo {
            source: image.cast().ok()?,
            factory,
            orientation: 1,
        }
        .render(edge)?;
        normalize_shell_alpha(&mut result.pixels);
        Some(result)
    }
}

// Shell providers can return BGRX, straight alpha, or premultiplied alpha.
// RGB in fully transparent pixels may be garbage even on premultiplied icons.
fn normalize_shell_alpha(bytes: &mut [u8]) {
    let pixels = bytes.as_chunks_mut::<4>().0;
    if pixels.iter().all(|p| p[3] == 0) {
        for p in pixels {
            p[3] = 255;
        }
        return;
    }
    let straight = pixels
        .iter()
        .any(|p| p[3] != 0 && p[0].max(p[1]).max(p[2]) > p[3]);
    for p in pixels {
        let alpha = u16::from(p[3]);
        if alpha == 0 {
            p.fill(0);
        } else if straight && alpha != 255 {
            for channel in &mut p[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
}

#[test]
fn provider_alpha_formats() {
    let mut straight = [255, 100, 0, 128, 17, 99, 32, 0];
    normalize_shell_alpha(&mut straight);
    assert_eq!(straight, [128, 50, 0, 128, 0, 0, 0, 0]);
    normalize_shell_alpha(&mut straight);
    assert_eq!(straight, [128, 50, 0, 128, 0, 0, 0, 0]);
    let mut bgrx = [1, 2, 3, 0];
    normalize_shell_alpha(&mut bgrx);
    assert_eq!(bgrx, [1, 2, 3, 255]);
}
