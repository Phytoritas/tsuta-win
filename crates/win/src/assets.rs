//! Pictures and the font that come inside the program.

use crate::scenery::Scene;
use std::sync::Arc;
use trellis_files::api::Picture;
use tsuta_ui::canvas::Canvas;
use tsuta_ui::fonts::FontFile;
use tsuta_ui::graphics::Device;
use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::Result;

/// Song Myung, cut down to the letters of the titles in 풍경 소리. SIL Open Font License 1.1, see
/// assets/song-myung-OFL.txt.
pub const TITLE_FONT: &[u8] = include_bytes!("../assets/song-myung.ttf");

/// Pretendard with all syllables in the weights from 400 to 700, for a PC without it. Its licence keeps the name for
/// the untouched files, so this one has another. SIL Open Font License 1.1, see assets/tsuta-sans-kr-OFL.txt. It is
/// left unpacked, because Windows then reads it from the program file and it takes no memory of its own.
const TEXT_FONT: &[u8] = include_bytes!("../assets/tsuta-sans-kr.ttf");

/// A canvas with the fonts of the design. Without them everything is still written, only in the usual ones.
pub fn canvas(device: Device) -> Result<Canvas> {
    let mut canvas = Canvas::new(device)?;
    let _ = canvas.use_title_font(TITLE_FONT);
    if !canvas.has_korean_font() {
        let _ = canvas.use_korean_font(&[FontFile::Plain(TEXT_FONT)]);
    }
    Ok(canvas)
}

fn file(scene: Scene, small: bool) -> &'static [u8] {
    match (scene, small) {
        (Scene::Hill, false) => include_bytes!("../assets/hill.jpg"),
        (Scene::Hill, true) => include_bytes!("../assets/hill-small.jpg"),
        (Scene::Greenhouse, false) => include_bytes!("../assets/greenhouse.jpg"),
        (Scene::Greenhouse, true) => include_bytes!("../assets/greenhouse-small.jpg"),
        (Scene::Crossing, false) => include_bytes!("../assets/crossing.jpg"),
        (Scene::Crossing, true) => include_bytes!("../assets/crossing-small.jpg"),
        (Scene::Rooftop, false) => include_bytes!("../assets/rooftop.jpg"),
        (Scene::Rooftop, true) => include_bytes!("../assets/rooftop-small.jpg"),
        (Scene::Alley, false) => include_bytes!("../assets/alley.jpg"),
        (Scene::Alley, true) => include_bytes!("../assets/alley-small.jpg"),
    }
}

/// The wallpaper in exactly this many pixels, cut at the sides that are too long. Takes a while, so it belongs on a
/// worker.
pub fn wallpaper(scene: Scene, width: u32, height: u32) -> Result<Arc<Picture>> {
    decoded(file(scene, false), Some((width, height)))
}

/// The file itself for a monitor that has exactly its size. Nothing has to be painted then.
pub fn exact(scene: Scene, width: u32, height: u32) -> Option<&'static [u8]> {
    ((width, height) == DRAWN).then(|| file(scene, false))
}

/// The shell can use the embedded full-size JPEG without exporting a file.
pub(crate) fn original(scene: Scene) -> &'static [u8] {
    file(scene, false)
}

/// The size of the pictures.
const DRAWN: (u32, u32) = (3840, 2160);

/// 480 by 270 pixels, ready in about a millisecond. For the choice of scenes, and for the first moment of a sheet.
pub fn small(scene: Scene) -> Result<Arc<Picture>> {
    decoded(file(scene, true), None)
}

/// Reads any picture format Windows knows. With a size, the picture fills it and is cut at the longer sides.
pub fn decoded(bytes: &[u8], size: Option<(u32, u32)>) -> Result<Arc<Picture>> {
    unsafe {
        // Refused on a thread that already uses COM in another way, which serves as well.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = SHCreateMemStream(Some(bytes)).ok_or(E_OUTOFMEMORY)?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let mut source: IWICBitmapSource = decoder.GetFrame(0)?.into();
        let (mut width, mut height) = (0, 0);
        source.GetSize(&mut width, &mut height)?;
        if let Some(wanted) = size {
            let wanted = (wanted.0.max(1), wanted.1.max(1));
            let grow = (f64::from(wanted.0) / f64::from(width)).max(f64::from(wanted.1) / f64::from(height));
            let across = ((f64::from(width) * grow).round() as u32).max(wanted.0);
            let down = ((f64::from(height) * grow).round() as u32).max(wanted.1);
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&source, across, down, WICBitmapInterpolationModeHighQualityCubic)?;
            let clipper = factory.CreateBitmapClipper()?;
            let part = WICRect {
                X: ((across - wanted.0) / 2) as i32,
                Y: ((down - wanted.1) / 2) as i32,
                Width: wanted.0 as i32,
                Height: wanted.1 as i32,
            };
            clipper.Initialize(&scaler, &part)?;
            source = clipper.into();
            (width, height) = wanted;
        }
        let converter = factory.CreateFormatConverter()?;
        let format = &GUID_WICPixelFormat32bppPBGRA;
        converter.Initialize(&source, format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let line = width.checked_mul(4).ok_or(E_INVALIDARG)?;
        let mut pixels = vec![0; line as usize * height as usize];
        converter.CopyPixels(std::ptr::null(), line, &mut pixels)?;
        Ok(Arc::new(Picture { width, height, pixels }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tsuta_ui::canvas::{Style, Weight};
    use tsuta_ui::fonts::Fonts;

    #[test]
    fn every_wallpaper_fills_the_screen() {
        for scene in Scene::ALL {
            let picture = wallpaper(scene, 640, 400).unwrap();
            assert_eq!((picture.width, picture.height, picture.pixels.len()), (640, 400, 640 * 400 * 4));
            assert_eq!(small(scene).unwrap().width, 480);
            let whole = decoded(exact(scene, DRAWN.0, DRAWN.1).unwrap(), None).unwrap();
            assert_eq!((whole.width, whole.height), DRAWN);
        }
        assert!(exact(Scene::Hill, 2560, 1440).is_none());
        assert!(decoded(b"no picture", None).is_err());
    }

    #[test]
    fn the_title_font_has_every_letter_of_the_titles() {
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        canvas.use_title_font(TITLE_FONT).unwrap();
        let titles = [
            ("초여름 담쟁이 언덕", "Ivy hill in early summer"),
            ("비 오는 담쟁이 온실", "Ivy greenhouse in the rain"),
            ("비 갠 뒤 건널목", "Crossing after the rain"),
            ("한낮의 옥상", "Rooftop at noon"),
            ("해 질 녘 북문 골목", "North gate alley toward dusk"),
        ];
        assert_eq!(titles.len(), Scene::ALL.len());
        for letter in titles.iter().flat_map(|(korean, english)| korean.chars().chain(english.chars())) {
            assert!(canvas.title_font_has(letter), "{letter}");
        }
        assert!(!canvas.title_font_has('뷁'));
        let (own, usual) = (Style::new(40.0, Weight::Regular).titled(), Style::new(40.0, Weight::Regular));
        assert!((canvas.width("건널목", own) - canvas.width("건널목", usual)).abs() > 0.5);
    }

    #[test]
    fn the_text_font_has_every_syllable_and_borrows_the_rest() {
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let fonts = Fonts::new(&canvas.device.dwrite, &[FontFile::Plain(TEXT_FONT)]).unwrap();
        assert!(('가'..='힣').chain('ㄱ'..='ㅣ').chain(' '..='~').all(|letter| fonts.has(letter)));
        assert!(!fonts.has('漢'));
        let _turn = crate::words::speak(trellis_words::Language::Korean);
        canvas.use_korean_font(&[FontFile::Plain(TEXT_FONT)]).unwrap();
        let width = |canvas: &mut Canvas, weight| canvas.width("Greenhouse 漢字", Style::new(40.0, weight));
        assert!(width(&mut canvas, Weight::Bold) > width(&mut canvas, Weight::Regular));
    }
}
