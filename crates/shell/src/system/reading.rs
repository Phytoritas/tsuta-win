//! Reads the letters in a picture, in Korean and English, with the reader that Windows brings along.

use crate::errands::Errands;
use crate::{Picture, Rect, WindowId};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::{OcrEngine, OcrResult};
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Gdi::*;
use windows::core::{HSTRING, Result};

/// Letters of a usual text on the screen are too small for the reader until the picture is enlarged.
const ENLARGED: u32 = 2;
const LARGE_ENOUGH: u32 = 2_400;

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    /// In pixels of the picture.
    pub area: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub words: Vec<Word>,
}

pub struct Reading(Errands);

impl Reading {
    pub(crate) fn new() -> Reading {
        Reading(Errands::new("reading"))
    }

    /// Reads the part of the picture, or all of it. The answer comes on a worker.
    pub fn read(
        &self,
        picture: Picture,
        area: Option<Rect>,
        answer: impl FnOnce(Result<Vec<Line>>) + Send + 'static,
    ) {
        self.0.run(move || answer(read_now(&picture, area)));
    }

    /// Reads what the screen shows here now.
    pub fn read_screen(&self, area: Rect, answer: impl FnOnce(Result<Vec<Line>>) + Send + 'static) {
        self.0.run(move || {
            // Let the compositor retire the selection overlay before taking the picture.
            let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
            answer(picture_of_screen(area).and_then(|picture| read_now(&picture, None)))
        });
    }
}

/// The languages Windows can read here, like ko or en-US. More can be added in the settings of Windows.
pub fn languages() -> Vec<String> {
    let known = OcrEngine::AvailableRecognizerLanguages();
    let tag = |language: Language| language.LanguageTag().map(|tag| tag.to_string_lossy()).ok();
    known
        .map(|known| known.into_iter().filter_map(tag).collect())
        .unwrap_or_default()
}

pub(crate) fn read_now(picture: &Picture, area: Option<Rect>) -> Result<Vec<Line>> {
    let whole = Rect::new(0, 0, picture.width as i32, picture.height as i32);
    let area = area.unwrap_or(whole).shared(&whole);
    let part = picture.cut(area).ok_or(E_INVALIDARG)?;
    let limit = OcrEngine::MaxImageDimension()?.min(LARGE_ENOUGH);
    let times = if part.width.max(part.height) * ENLARGED <= limit {
        ENLARGED
    } else {
        1
    };
    let part = if times > 1 {
        part.enlarged(times)?
    } else {
        part.shrunk(OcrEngine::MaxImageDimension()?)?
    };
    let scale = f64::from(part.width) / f64::from(area.width());
    let bitmap = bitmap(&part)?;
    let mut best = Vec::new();
    // The Korean reader knows Latin letters too, but the English one is better at them.
    for language in ["ko", "en-US"] {
        let engine =
            OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&HSTRING::from(language))?);
        let Ok(engine) = engine else { continue };
        let lines = lines(&engine.RecognizeAsync(&bitmap)?.join()?, scale, area)?;
        let hangul = lines.iter().any(|line| line.text.chars().any(is_hangul));
        if hangul || !lines.is_empty() {
            best = lines;
        }
        if hangul {
            break;
        }
    }
    Ok(best)
}

fn is_hangul(letter: char) -> bool {
    matches!(letter, '가'..='힣' | 'ㄱ'..='ㆎ')
}

fn bitmap(picture: &Picture) -> Result<SoftwareBitmap> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(&picture.pixels)?;
    let (width, height) = (picture.width as i32, picture.height as i32);
    SoftwareBitmap::CreateCopyFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        width,
        height,
    )
}

fn lines(result: &OcrResult, scale: f64, area: Rect) -> Result<Vec<Line>> {
    let mut lines = Vec::new();
    for line in result.Lines()? {
        let mut words = Vec::new();
        for word in line.Words()? {
            let place = word.BoundingRect()?;
            let back = |value: f32| (f64::from(value) / scale).round() as i32;
            let place = Rect::new(
                back(place.X),
                back(place.Y),
                back(place.Width),
                back(place.Height),
            );
            words.push(Word {
                text: word.Text()?.to_string_lossy(),
                area: place.moved(area.left, area.top),
            });
        }
        lines.push(Line {
            text: line.Text()?.to_string_lossy(),
            words,
        });
    }
    Ok(lines)
}

/// A picture of what the screen shows here. Windows hidden from recordings are not in it.
pub fn picture_of_screen(area: Rect) -> Result<Picture> {
    if area.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    let desktop = WindowId(0).handle();
    unsafe {
        let screen = GetDC(Some(desktop));
        let canvas = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, area.width(), area.height());
        let before = SelectObject(canvas, bitmap.into());
        let (width, height) = (area.width(), area.height());
        let copied = BitBlt(
            canvas,
            0,
            0,
            width,
            height,
            Some(screen),
            area.left,
            area.top,
            SRCCOPY,
        );
        SelectObject(canvas, before);
        let picture = copied.and_then(|()| Picture::from_bitmap(bitmap));
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(canvas);
        ReleaseDC(Some(desktop), screen);
        // The screen has no alpha, which would read as fully transparent.
        picture.map(|mut picture| {
            for pixel in std::sync::Arc::make_mut(&mut picture.pixels)
                .as_chunks_mut::<4>()
                .0
            {
                pixel[3] = 255;
            }
            picture
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pump::Apartment;
    use windows::Win32::Foundation::RECT;
    use windows::core::w;

    /// Draws lines of black letters on white, without any window.
    fn drawn(lines: &[&str]) -> Picture {
        let (width, height) = (520, 60 * lines.len() as i32);
        unsafe {
            let canvas = CreateCompatibleDC(None);
            let about = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = std::ptr::null_mut();
            let bitmap =
                CreateDIBSection(Some(canvas), &about, DIB_RGB_COLORS, &mut pixels, None, 0)
                    .unwrap();
            SelectObject(canvas, bitmap.into());
            let whole = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            FillRect(canvas, &whole, HBRUSH(GetStockObject(WHITE_BRUSH).0));
            let font = CreateFontW(
                -26,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                HANGUL_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Malgun Gothic"),
            );
            SelectObject(canvas, font.into());
            for (index, line) in lines.iter().enumerate() {
                let letters: Vec<u16> = line.encode_utf16().collect();
                let _ = TextOutW(canvas, 16, 12 + 60 * index as i32, &letters);
            }
            let _ = GdiFlush();
            let bytes =
                std::slice::from_raw_parts(pixels.cast::<u8>(), (width * height * 4) as usize);
            let opaque = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
                .collect();
            let _ = DeleteDC(canvas);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteObject(font.into());
            Picture {
                width: width as u32,
                height: height as u32,
                pixels: opaque,
            }
        }
    }

    #[test]
    fn letters_of_both_languages_are_read() {
        let _com = Apartment::many();
        let known = languages();
        let plain = |lines: &[Line]| {
            let text: String = lines.iter().map(|line| line.text.as_str()).collect();
            text.replace(' ', "")
        };
        if known.iter().any(|tag| tag.starts_with("ko")) {
            let picture = drawn(&["방울토마토", "씨 뿌린 날 11월 28일"]);
            let lines = read_now(&picture, None).unwrap();
            assert!(plain(&lines).contains("방울토마토"), "{lines:?}");
            assert_eq!(lines.len(), 2);
            let lower = read_now(&picture, Some(Rect::new(0, 60, 520, 60))).unwrap();
            assert!(plain(&lower).contains("11월28일"), "{lower:?}");
            assert!(lower[0].words[0].area.top >= 60);
        }
        if known.iter().any(|tag| tag.starts_with("en")) {
            let lines = read_now(&drawn(&["Winter light in the greenhouse"]), None).unwrap();
            assert!(
                plain(&lines).to_lowercase().contains("greenhouse"),
                "{lines:?}"
            );
        }
        assert!(!known.is_empty(), "Windows has no reader here");
    }

    #[test]
    fn an_empty_place_has_no_letters() {
        let _com = Apartment::many();
        assert_eq!(read_now(&drawn(&[""]), None).unwrap(), []);
        assert!(read_now(&drawn(&[""]), Some(Rect::new(900, 900, 5, 5))).is_err());
    }
}
