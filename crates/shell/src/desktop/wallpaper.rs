//! The shell is responsible for erasing the transparent desktop list. No
//! decoder, COM call or disk access belongs in that synchronous paint path.
use crate::monitors::TruePixels;
use crate::text::{taken, until_end};
use crate::{Monitor, Rect, WindowId};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, PCWSTR, Result, w};

#[cfg(test)]
#[path = "wallpaper_tests.rs"]
mod tests;

pub(super) const LOADED: u32 = WM_APP + 105;
pub(super) const CHANGED: u32 = WM_APP + 107;

// Built-in images live in the executable. A change of scene is just a pointer
// swap. The desktop worker decodes it once for each distinct panel size.
#[derive(Clone, Copy)]
struct Scene(&'static [u8]);

impl PartialEq for Scene {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

static SCENE: Mutex<Option<Scene>> = Mutex::new(None);

/// Prime a sign-in desktop before it starts, or update the running one.
/// None follows the Windows background without changing any of its settings.
pub fn set_scene(jpeg: Option<&'static [u8]>) {
    let mut current = crate::pump::lock(&SCENE);
    let next = jpeg.map(Scene);
    if *current != next {
        *current = next;
        drop(current);
        super::wallpaper_changed();
    }
}

thread_local! {
    static CURRENT: RefCell<Frame> = RefCell::new(Frame::plain());
}

pub(super) struct Loader {
    latest: Arc<AtomicUsize>,
    send: mpsc::Sender<(usize, Rect, Vec<Monitor>)>,
    receive: mpsc::Receiver<(usize, Option<Scene>, Frame)>,
}

impl Loader {
    pub fn new(window: HWND) -> Self {
        let window = WindowId::from(window);
        let (send, work) = mpsc::channel::<(usize, Rect, Vec<Monitor>)>();
        let (complete, receive) = mpsc::channel();
        let latest = Arc::new(AtomicUsize::new(0));
        let wanted = latest.clone();
        let _ = std::thread::Builder::new()
            .name("desktop picture".into())
            .spawn(move || {
                let _pixels = TruePixels::new();
                let _com = crate::pump::Apartment::single();
                let mut previous = None;
                while let Ok(mut request) = work.recv() {
                    for latest in work.try_iter() {
                        request = latest;
                    }
                    let (number, area, screens) = request;
                    if number != wanted.load(Relaxed) {
                        continue;
                    }
                    let scene = *crate::pump::lock(&SCENE);
                    let source = Source::for_desktop(scene);
                    let next = source.draw(area, &screens, previous.as_ref());
                    if *crate::pump::lock(&SCENE) != scene {
                        continue;
                    }
                    if complete.send((number, scene, next.clone())).is_err() {
                        break;
                    }
                    previous = Some(next);
                    unsafe {
                        let _ = PostMessageW(Some(window.handle()), LOADED, WPARAM(0), LPARAM(0));
                    }
                }
            });
        Self {
            latest,
            send,
            receive,
        }
    }

    pub fn load(&self, area: Rect, screens: &[Monitor]) {
        let scene = *crate::pump::lock(&SCENE);
        self.request(scene, area, screens);
    }

    fn request(&self, scene: Option<Scene>, area: Rect, screens: &[Monitor]) {
        // Even a cache hit supersedes an in-flight render. A display can go
        // away and return before its temporary layout reaches the desktop.
        let number = self.latest.fetch_add(1, Relaxed).wrapping_add(1);
        if CURRENT.with_borrow(|frame| unchanged(scene, frame, area, screens)) {
            return;
        }
        let _ = self.send.send((number, area, screens.to_vec()));
    }

    pub fn update(&self) -> Option<u32> {
        let scene = *crate::pump::lock(&SCENE);
        self.apply(scene)
    }

    fn apply(&self, current: Option<Scene>) -> Option<u32> {
        let (number, scene, frame) = self.receive.try_iter().last()?;
        if number != self.latest.load(Relaxed) || scene != current {
            return None;
        }
        let slide = frame.slide;
        CURRENT.replace(frame);
        Some(slide)
    }
}

struct Source {
    scene: Option<Scene>,
    colour: COLORREF,
    position: DESKTOP_WALLPAPER_POSITION,
    paths: Vec<(Rect, String)>,
    fallback: Option<String>,
    slide: u32,
}

fn setting(name: PCWSTR) -> Option<String> {
    let mut data = vec![0u16; 32768];
    let mut size = size_of_val(data.as_slice()) as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Desktop"),
            name,
            RRF_RT_REG_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .ok()
        .ok()?;
    }
    Some(until_end(&data))
}

impl Source {
    fn for_desktop(scene: Option<Scene>) -> Self {
        if let Some(scene) = scene {
            return Self {
                scene: Some(scene),
                colour: COLORREF(unsafe { GetSysColor(COLOR_DESKTOP) }),
                position: DWPOS_FILL,
                paths: Vec::new(),
                fallback: None,
                slide: 0,
            };
        }
        Self::read()
    }

    fn read() -> Self {
        let mut source = Self {
            scene: None,
            colour: COLORREF(unsafe { GetSysColor(COLOR_DESKTOP) }),
            position: match setting(w!("WallpaperStyle")).as_deref() {
                Some("22") => DWPOS_SPAN,
                Some("10") => DWPOS_FILL,
                Some("6") => DWPOS_FIT,
                Some("2") => DWPOS_STRETCH,
                _ if setting(w!("TileWallpaper")).as_deref() == Some("1") => DWPOS_TILE,
                _ => DWPOS_CENTER,
            },
            fallback: setting(w!("WallPaper")),
            paths: vec![],
            slide: 0,
        };
        unsafe {
            let Ok(wall): Result<IDesktopWallpaper> =
                CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)
            else {
                return source;
            };
            if let Ok(colour) = wall.GetBackgroundColor() {
                source.colour = colour;
            }
            if let Ok(position) = wall.GetPosition() {
                source.position = position;
            }
            if wall
                .GetStatus()
                .is_ok_and(|status| status.0 & DSS_SLIDESHOW.0 != 0)
            {
                let _ = wall.GetSlideshowOptions(
                    &mut DESKTOP_SLIDESHOW_OPTIONS::default(),
                    &mut source.slide,
                );
            }
            for index in 0..wall.GetMonitorDevicePathCount().unwrap_or(0) {
                let Some(id) = wall.GetMonitorDevicePathAt(index).ok().and_then(taken) else {
                    continue;
                };
                let id = HSTRING::from(id);
                let Ok(area) = wall.GetMonitorRECT(&id) else {
                    continue;
                };
                if let Some(path) = wall.GetWallpaper(&id).ok().and_then(taken) {
                    source.paths.push((area.into(), path));
                }
            }
        }
        source
    }

    fn draw(&self, span: Rect, screens: &[Monitor], previous: Option<&Frame>) -> Frame {
        let mut frame = Frame {
            colour: self.colour,
            pictures: vec![],
            slide: self.slide,
        };
        let factory: Result<IWICImagingFactory> =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) };
        let Ok(factory) = factory else { return frame };
        let cache = std::env::var_os("APPDATA")
            .map(|path| PathBuf::from(path).join(r"Microsoft\Windows\Themes"));
        for (index, screen) in screens.iter().enumerate() {
            let path = self
                .paths
                .iter()
                .find(|(area, _)| *area == screen.area)
                .map(|(_, path)| path)
                .or(self.fallback.as_ref());
            if path.is_some_and(String::is_empty) {
                continue;
            }
            let panel = screen.area.moved(-span.left, -span.top);
            let canvas = if self.position == DWPOS_SPAN {
                span
            } else {
                screen.area
            };
            let target = canvas.moved(-screen.area.left, -screen.area.top);
            let files = path
                .map(PathBuf::from)
                .into_iter()
                .chain(
                    cache
                        .as_ref()
                        .map(|dir| dir.join(format!("Transcoded_{index:03}"))),
                )
                .chain(cache.as_ref().map(|dir| dir.join("TranscodedWallpaper")));
            let files = files.filter_map(|path| {
                let info = path.metadata().ok()?;
                Some(Input::File(path, info.modified().ok()))
            });
            for input in self.scene.map(Input::Scene).into_iter().chain(files) {
                let key = Key {
                    input,
                    target,
                    size: (panel.width(), panel.height()),
                    position: self.position,
                };
                let mut old = frame
                    .pictures
                    .iter()
                    .chain(previous.into_iter().flat_map(|old| &old.pictures));
                let image = if let Some((_, image)) = old.find(|(_, image)| image.key == key) {
                    Arc::clone(image)
                } else {
                    let Ok(image) = Image::open(&factory, key) else {
                        continue;
                    };
                    Arc::new(image)
                };
                frame
                    .pictures
                    .push((image.area.moved(panel.left, panel.top), image));
                break;
            }
        }
        frame
    }
}

#[derive(PartialEq)]
enum Input {
    File(PathBuf, Option<std::time::SystemTime>),
    Scene(Scene),
}

#[derive(PartialEq)]
struct Key {
    input: Input,
    target: Rect,
    size: (i32, i32),
    position: DESKTOP_WALLPAPER_POSITION,
}

fn fitted(target: Rect, width: i32, height: i32, position: DESKTOP_WALLPAPER_POSITION) -> Rect {
    if position == DWPOS_STRETCH {
        return target;
    }
    if position == DWPOS_TILE {
        return Rect::new(0, 0, width, height);
    }
    let x = f64::from(target.width()) / f64::from(width);
    let y = f64::from(target.height()) / f64::from(height);
    let scale = match position {
        DWPOS_CENTER => 1.0,
        DWPOS_FIT => x.min(y),
        _ => x.max(y),
    };
    let width = (f64::from(width) * scale).round().max(1.0) as i32;
    let height = (f64::from(height) * scale).round().max(1.0) as i32;
    Rect::new(
        target.left + (target.width() - width) / 2,
        target.top + (target.height() - height) / 2,
        width,
        height,
    )
}

struct Image {
    key: Key,
    area: Rect,
    pixels: Vec<u8>,
    stride: usize,
}

impl Image {
    fn open(factory: &IWICImagingFactory, key: Key) -> Result<Self> {
        unsafe {
            let decoder = match &key.input {
                Input::File(path, _) => factory.CreateDecoderFromFilename(
                    &HSTRING::from(Path::new(path)),
                    None,
                    GENERIC_READ,
                    WICDecodeMetadataCacheOnDemand,
                )?,
                Input::Scene(scene) => {
                    let stream = SHCreateMemStream(Some(scene.0)).ok_or(E_OUTOFMEMORY)?;
                    factory.CreateDecoderFromStream(
                        &stream,
                        std::ptr::null(),
                        WICDecodeMetadataCacheOnDemand,
                    )?
                }
            };
            let mut source: IWICBitmapSource = decoder.GetFrame(0)?.cast()?;
            let (mut width, mut height) = (0, 0);
            source.GetSize(&mut width, &mut height)?;
            if width as i32 <= 0 || height as i32 <= 0 {
                return Err(E_INVALIDARG.into());
            }
            let fit = fitted(key.target, width as i32, height as i32, key.position);
            let panel = Rect::new(0, 0, key.size.0, key.size.1);
            let cut = panel.shared(&fit);
            if cut.is_empty() {
                return Err(E_INVALIDARG.into());
            }
            if (fit.width(), fit.height()) != (width as i32, height as i32) {
                let scaler = factory.CreateBitmapScaler()?;
                scaler.Initialize(
                    &source,
                    fit.width() as u32,
                    fit.height() as u32,
                    WICBitmapInterpolationModeFant,
                )?;
                source = scaler.cast()?;
            }
            let converter = factory.CreateFormatConverter()?;
            converter.Initialize(
                &source,
                &GUID_WICPixelFormat24bppBGR,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let area = if key.position == DWPOS_TILE {
                panel
            } else {
                cut
            };
            let stride = (area.width() as usize * 3).next_multiple_of(4);
            let size = stride
                .checked_mul(area.height() as usize)
                .ok_or(E_OUTOFMEMORY)?;
            if size > u32::MAX as usize {
                return Err(E_OUTOFMEMORY.into());
            }
            let mut pixels = vec![0; size];
            let source = WICRect {
                X: cut.left - fit.left,
                Y: cut.top - fit.top,
                Width: cut.width(),
                Height: cut.height(),
            };
            converter.CopyPixels(&source, stride as u32, &mut pixels)?;
            if cut != area {
                for row in pixels.chunks_exact_mut(stride).take(cut.height() as usize) {
                    repeat(
                        &mut row[..area.width() as usize * 3],
                        cut.width() as usize * 3,
                    );
                }
                repeat(&mut pixels, cut.height() as usize * stride);
            }
            Ok(Self {
                key,
                area,
                pixels,
                stride,
            })
        }
    }

    fn paint(&self, dc: HDC, dest: Rect, clip: Rect) -> bool {
        let left = clip.left - dest.left;
        let start = (clip.top - dest.top) as usize * self.stride;
        let bitmap = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: dest.width(),
                biHeight: -clip.height(),
                biPlanes: 1,
                biBitCount: 24,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            StretchDIBits(
                dc,
                clip.left,
                clip.top,
                clip.width(),
                clip.height(),
                left,
                0,
                clip.width(),
                clip.height(),
                Some(self.pixels[start..].as_ptr().cast()),
                &bitmap,
                DIB_RGB_COLORS,
                SRCCOPY,
            ) > 0
        }
    }
}

fn repeat(data: &mut [u8], mut filled: usize) {
    while filled < data.len() {
        let count = filled.min(data.len() - filled);
        data.copy_within(..count, filled);
        filled += count;
    }
}

#[derive(Clone)]
struct Frame {
    colour: COLORREF,
    pictures: Vec<(Rect, Arc<Image>)>,
    slide: u32,
}

// A work-area change (for example reserving the top bar) doesn't change the
// pixels behind it. Only successful full-size scene renders are reusable.
fn unchanged(scene: Option<Scene>, frame: &Frame, span: Rect, screens: &[Monitor]) -> bool {
    let Some(scene) = scene else { return false };
    frame.pictures.len() == screens.len()
        && frame
            .pictures
            .iter()
            .zip(screens)
            .all(|((area, image), screen)| {
                image.key.input == Input::Scene(scene)
                    && *area == screen.area.moved(-span.left, -span.top)
            })
}

impl Frame {
    fn plain() -> Self {
        let colour = unsafe { GetSysColor(COLOR_DESKTOP) };
        Self {
            colour: COLORREF(if colour == 0 {
                unsafe { GetSysColor(COLOR_3DFACE) }
            } else {
                colour
            }),
            pictures: vec![],
            slide: 0,
        }
    }

    fn paint(&self, dc: HDC) -> bool {
        self.paint_at(dc, POINT::default())
    }

    fn paint_at(&self, dc: HDC, origin: POINT) -> bool {
        let saved = unsafe { SaveDC(dc) };
        if saved == 0 {
            return false;
        }
        let mut bounds = RECT::default();
        let result = ((origin.x == 0 && origin.y == 0)
            || unsafe { OffsetViewportOrgEx(dc, -origin.x, -origin.y, None) }.as_bool())
            && match unsafe { GetClipBox(dc, &mut bounds) } {
                NULLREGION => true,
                region if region.0 == 0 => false,
                _ => self.cover(dc, bounds),
            };
        unsafe {
            let _ = RestoreDC(dc, saved);
        }
        result
    }

    fn cover(&self, dc: HDC, bounds: RECT) -> bool {
        for (area, image) in &self.pictures {
            let clip = area.shared(&bounds.into());
            if clip.is_empty() || !image.paint(dc, *area, clip) {
                continue;
            }
            let rest = unsafe { ExcludeClipRect(dc, clip.left, clip.top, clip.right, clip.bottom) };
            if rest == NULLREGION {
                return true;
            }
            if rest.0 == 0 {
                return false;
            }
        }
        unsafe {
            let _ = SetDCBrushColor(dc, self.colour);
            FillRect(dc, &bounds, HBRUSH(GetStockObject(DC_BRUSH).0)) != 0
        }
    }
}

pub(super) fn paint(dc: HDC) -> bool {
    CURRENT.with_borrow(|frame| frame.paint(dc))
}

pub(super) unsafe extern "system" fn background(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    kind: usize,
    _: usize,
) -> LRESULT {
    if kind == 2 {
        super::trail::observe(window, message, l);
    }
    if message == WM_ERASEBKGND || (kind == 1 && message == WM_PRINTCLIENT) {
        let mut origin = [POINT::default()];
        unsafe {
            MapWindowPoints(
                Some(window),
                Some(GetAncestor(window, GA_ROOT)),
                &mut origin,
            );
        }
        return LRESULT(
            CURRENT.with_borrow(|frame| frame.paint_at(HDC(w.0 as _), origin[0])) as isize,
        );
    }
    unsafe { DefSubclassProc(window, message, w, l) }
}
