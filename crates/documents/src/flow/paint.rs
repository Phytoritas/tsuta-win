use super::*;
use crate::api::{Picture, Trouble};
use std::ptr::null;
use windows::{
    Win32::{
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Imaging::*,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::{HSTRING, Result as WinResult, w},
};
use windows_numerics::{Matrix3x2, Vector2};
include!("metafile.rs");
include!("images.rs");

pub struct Renderer {
    dw: IDWriteFactory,
    d2: ID2D1Factory,
    wic: IWICImagingFactory,
    gd: std::cell::OnceCell<Option<GraphicsSession>>,
}
#[derive(Clone)]
pub struct Layout {
    pub(crate) obj: IDWriteTextLayout,
    pub(crate) bytes: usize,
    pub(crate) links: Vec<(DWRITE_TEXT_RANGE, std::sync::Arc<str>)>,
    colors: Vec<(DWRITE_TEXT_RANGE, u32, Option<u32>, i8)>,
    em: f32,
    pub height: f32,
    pub width: f32,
    pub lines: Vec<DWRITE_LINE_METRICS>,
}
fn color(v: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((v >> 16) & 255) as f32 / 255.,
        g: ((v >> 8) & 255) as f32 / 255.,
        b: (v & 255) as f32 / 255.,
        a: 1.,
    }
}
fn pt(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}
fn rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    }
}
fn style(f: &Font) -> DWRITE_FONT_STYLE {
    if f.italic {
        DWRITE_FONT_STYLE_ITALIC
    } else {
        DWRITE_FONT_STYLE_NORMAL
    }
}
fn weight(f: &Font) -> DWRITE_FONT_WEIGHT {
    if f.bold {
        DWRITE_FONT_WEIGHT_BOLD
    } else {
        DWRITE_FONT_WEIGHT_NORMAL
    }
}
fn size(f: &Font) -> f32 {
    (f.size * if f.script != 0 { 0.7 } else { 1. }).clamp(2., 512.)
}
impl Renderer {
    pub fn new() -> Result<Self, Trouble> {
        unsafe {
            Ok(Self {
                gd: std::cell::OnceCell::new(),
                dw: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                    .map_err(|_| Trouble::Unsupported)?,
                d2: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|_| Trouble::Unsupported)?,
                wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                    .map_err(|_| Trouble::Unsupported)?,
            })
        }
    }
    pub fn layout(&self, p: &Paragraph, width: f32) -> Option<Layout> {
        self.measure(p, width).ok()
    }
    fn measure(&self, p: &Paragraph, width: f32) -> WinResult<Layout> {
        let mut text = Vec::new();
        let mut spans = Vec::new();
        let base = &p.base;
        let mut max = size(base);
        for (s, f) in &p.runs {
            if text.len() >= 131072 {
                break;
            }
            let start = text.len();
            text.extend(s.encode_utf16().take(131072 - start));
            spans.push((start, text.len(), f));
            max = max.max(size(f));
        }
        if text.is_empty() {
            text.push(32)
        }
        let mut colors = Vec::new();
        let mut links = Vec::new();
        unsafe {
            let format = self.dw.CreateTextFormat(
                &HSTRING::from(&base.family),
                None,
                weight(base),
                style(base),
                DWRITE_FONT_STRETCH_NORMAL,
                size(base),
                w!("ko-KR"),
            )?;
            let obj =
                self.dw
                    .CreateTextLayout(&text, &format, width.clamp(2., 50000.), 1_000_000.)?;
            obj.SetTextAlignment(match p.align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
                Align::Justify => DWRITE_TEXT_ALIGNMENT_JUSTIFIED,
            })?;
            if !p.wrap {
                obj.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?
            }
            obj.SetIncrementalTabStop(p.tab.clamp(2., 2000.))?;
            let h = if p.line > 0. {
                p.line
            } else {
                (max * 1.19 * p.spacing).max(-p.line)
            }
            .clamp(2., 2048.);
            obj.SetLineSpacing(
                DWRITE_LINE_SPACING_METHOD_UNIFORM,
                h,
                (h * 0.5 + max * 0.34).min(h),
            )?;
            for (start, end, f) in spans {
                let range = DWRITE_TEXT_RANGE {
                    startPosition: start as u32,
                    length: (end - start) as u32,
                };
                if let Some(link) = &f.href {
                    links.push((range, link.clone()));
                }
                if f.family != base.family {
                    obj.SetFontFamilyName(&HSTRING::from(&f.family), range)?
                }
                if f.bold != base.bold {
                    obj.SetFontWeight(weight(f), range)?
                }
                if f.italic != base.italic {
                    obj.SetFontStyle(style(f), range)?
                }
                if size(f) != size(base) {
                    obj.SetFontSize(size(f), range)?
                }
                if f.underline {
                    obj.SetUnderline(true, range)?
                }
                if f.strike {
                    obj.SetStrikethrough(true, range)?
                }
                if !f.east.is_empty() && f.east != f.family {
                    let mut pos = start;
                    while pos < end {
                        let from = pos;
                        while pos < end
                            && matches!(text[pos],0x1100..=0x11ff|0x2e80..=0xd7ff|0xf900..=0xfaff|0xff00..=0xffef)
                        {
                            pos += 1
                        }
                        if pos > from {
                            obj.SetFontFamilyName(
                                &HSTRING::from(&f.east),
                                DWRITE_TEXT_RANGE {
                                    startPosition: from as u32,
                                    length: (pos - from) as u32,
                                },
                            )?
                        }
                        pos += 1;
                    }
                }
                colors.push((range, f.color, f.highlight, f.script));
            }
            let mut metrics = DWRITE_TEXT_METRICS::default();
            obj.GetMetrics(&mut metrics)?;
            let mut lines =
                vec![DWRITE_LINE_METRICS::default(); metrics.lineCount.min(131073) as usize];
            obj.GetLineMetrics(Some(&mut lines), &mut 0)?;
            Ok(Layout {
                obj,
                bytes: 0,
                links,
                colors,
                em: max,
                height: metrics.height,
                width: metrics.width,
                lines,
            })
        }
    }
    fn frame(&self, data: &[u8]) -> WinResult<IWICBitmapFrameDecode> {
        unsafe {
            let stream = self.wic.CreateStream()?;
            stream.InitializeFromMemory(data)?;
            self.wic
                .CreateDecoderFromStream(&stream, null(), WICDecodeMetadataCacheOnDemand)?
                .GetFrame(0)
        }
    }
    pub fn dimensions(&self, src: &Source) -> Option<(f32, f32)> {
        let bytes = src.bytes()?;
        let (mut w, mut h) = (0, 0);
        unsafe { self.frame(&bytes).ok()?.GetSize(&mut w, &mut h).ok()? }
        Some((w as f32 * 0.75, h as f32 * 0.75))
    }
    fn bitmap(
        &self,
        rt: &ID2D1RenderTarget,
        data: &[u8],
        w: u32,
        h: u32,
    ) -> WinResult<ID2D1Bitmap> {
        if data.get(40..44) == Some(b" EMF") || data.starts_with(b"\xd7\xcd\xc6\x9a") {
            return self.metafile(data, w, h).and_then(|p| upload(rt, &p));
        }
        unsafe {
            let frame = self.frame(data)?;
            let (mut iw, mut ih) = (0, 0);
            frame.GetSize(&mut iw, &mut ih)?;
            if iw == 0 || ih == 0 || u64::from(iw) * u64::from(ih) > 100_000_000 {
                return Err(windows::core::Error::empty());
            }
            let src = if iw > w * 2 && ih > h * 2 {
                let scaler = self.wic.CreateBitmapScaler()?;
                scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
                WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &scaler)?
            } else {
                WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &frame)?
            };
            rt.CreateBitmapFromWicBitmap(&src, None)
        }
    }
    pub fn draw(&self, page: &Page, size: (f32, f32), width: u32) -> Option<Picture> {
        let scale = width as f32 / size.0;
        let height = (size.1 * scale).round() as u32;
        if width == 0
            || height == 0
            || width > 16000
            || height > 32000
            || width * height > 32_000_000
        {
            return None;
        }
        unsafe {
            let bmp = self
                .wic
                .CreateBitmap(
                    width,
                    height,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnLoad,
                )
                .ok()?;
            let prop = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96. * scale,
                dpiY: 96. * scale,
                ..Default::default()
            };
            let rt = self.d2.CreateWicBitmapRenderTarget(&bmp, &prop).ok()?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&color(0), None).ok()?;
            rt.BeginDraw();
            rt.Clear(Some(&page.background.map(color).unwrap_or_default()));
            #[cfg(feature = "formats")]
            let images = predecode(page, scale);
            #[cfg(not(feature = "formats"))]
            let images = std::collections::HashMap::<usize, Picture>::new();
            for (index, command) in page.marks.iter().enumerate() {
                self.paint(&rt, &brush, command, scale, images.get(&index))
            }
            rt.EndDraw(None, None).ok()?;
            drop(rt);
            let mut pixels = vec![0; (width * height * 4) as usize];
            bmp.CopyPixels(null(), width * 4, &mut pixels).ok()?;
            Some(Picture {
                width,
                height,
                pixels,
            })
        }
    }
}

impl Renderer {
    fn paint(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        m: &Mark,
        scale: f32,
        prepared: Option<&Picture>,
    ) {
        unsafe {
            match m {
                Mark::Rect(r, pen, rad) => {
                    let shape = D2D1_ROUNDED_RECT {
                        rect: rect(*r),
                        radiusX: *rad,
                        radiusY: *rad,
                    };
                    if let Some(c) = pen.fill {
                        b.SetColor(&color(c));
                        rt.FillRoundedRectangle(&shape, b)
                    }
                    if let Some((c, w)) = pen.stroke {
                        b.SetColor(&color(c));
                        rt.DrawRoundedRectangle(&shape, b, w, None)
                    }
                }
                Mark::Ellipse(r, pen) => {
                    let shape = D2D1_ELLIPSE {
                        point: pt(r.x + r.w / 2., r.y + r.h / 2.),
                        radiusX: r.w / 2.,
                        radiusY: r.h / 2.,
                    };
                    if let Some(c) = pen.fill {
                        b.SetColor(&color(c));
                        rt.FillEllipse(&shape, b)
                    }
                    if let Some((c, w)) = pen.stroke {
                        b.SetColor(&color(c));
                        rt.DrawEllipse(&shape, b, w, None)
                    }
                }
                Mark::Line(r, c, w) => {
                    b.SetColor(&color(*c));
                    rt.DrawLine(pt(r.x, r.y), pt(r.x + r.w, r.y + r.h), b, *w, None)
                }
                Mark::Polygon(points, pen) => {
                    if let Some(&(x, y)) = points.first()
                        && let Ok(path) = self.d2.CreatePathGeometry()
                        && let Ok(sink) = path.Open()
                    {
                        sink.BeginFigure(pt(x, y), D2D1_FIGURE_BEGIN_FILLED);
                        for &(x, y) in points.iter().skip(1) {
                            sink.AddLine(pt(x, y))
                        }
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                        if sink.Close().is_ok() {
                            if let Some(c) = pen.fill {
                                b.SetColor(&color(c));
                                rt.FillGeometry(&path, b, None)
                            }
                            if let Some((c, w)) = pen.stroke {
                                b.SetColor(&color(c));
                                rt.DrawGeometry(&path, b, w, None)
                            }
                        }
                    }
                }
                Mark::Image(r, src, [l, t, right, bottom]) => {
                    let sx = (1. - l - right).clamp(0.01, 100.);
                    let sy = (1. - t - bottom).clamp(0.01, 100.);
                    let (w, h) = (
                        (r.w * scale / sx).clamp(1., 8192.) as u32,
                        (r.h * scale / sy).clamp(1., 8192.) as u32,
                    );
                    let image = if let Some(pic) = prepared {
                        upload(rt, pic)
                    } else {
                        let Some(bytes) = src.bytes() else { return };
                        self.bitmap(rt, &bytes, w, h)
                    };
                    if let Ok(bitmap) = image {
                        let dest =
                            Rect::new(r.x - l * r.w / sx, r.y - t * r.h / sy, r.w / sx, r.h / sy);
                        rt.PushAxisAlignedClip(&rect(*r), D2D1_ANTIALIAS_MODE_ALIASED);
                        rt.DrawBitmap(
                            &bitmap,
                            Some(&rect(dest)),
                            1.,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                        rt.PopAxisAlignedClip();
                    }
                }
                Mark::Rotate(r, a) => rt.SetTransform(&Matrix3x2::rotation_around(
                    *a,
                    pt(r.x + r.w / 2., r.y + r.h / 2.),
                )),
                Mark::Reset => rt.SetTransform(&Matrix3x2::identity()),
                Mark::Text(r, l, skip) => {
                    let clip = *skip > 0. || r.h + 0.2 < l.height;
                    if clip {
                        rt.PushAxisAlignedClip(&rect(*r), D2D1_ANTIALIAS_MODE_ALIASED)
                    }
                    let origin = pt(r.x, r.y - skip);
                    let default = l.colors.first().map_or(0, |x| x.1);
                    for &(range, _, highlight, _) in &l.colors {
                        if let Some(fill) = highlight {
                            b.SetColor(&color(fill));
                            let mut boxes = [DWRITE_HIT_TEST_METRICS::default(); 64];
                            let mut count = 0;
                            if l.obj
                                .HitTestTextRange(
                                    range.startPosition,
                                    range.length,
                                    origin.x,
                                    origin.y,
                                    Some(&mut boxes),
                                    &mut count,
                                )
                                .is_ok()
                            {
                                for item in boxes.iter().take(count as usize) {
                                    rt.FillRectangle(
                                        &rect(Rect::new(
                                            item.left,
                                            item.top,
                                            item.width,
                                            item.height,
                                        )),
                                        b,
                                    )
                                }
                            }
                        }
                    }
                    b.SetColor(&color(default));
                    for (script, offset) in [(0, 0.), (1, -0.34), (-1, 0.18)] {
                        if script != 0 && !l.colors.iter().any(|c| c.3 == script) {
                            continue;
                        }
                        for &(range, c, _, which) in &l.colors {
                            if c != default || which != script {
                                let ink = if script == which {
                                    color(c)
                                } else {
                                    D2D1_COLOR_F::default()
                                };
                                if let Ok(style) = rt.CreateSolidColorBrush(&ink, None) {
                                    let _ = l.obj.SetDrawingEffect(&style, range);
                                }
                            }
                        }
                        rt.DrawTextLayout(
                            pt(origin.x, origin.y + offset * l.em),
                            &l.obj,
                            b,
                            D2D1_DRAW_TEXT_OPTIONS_NO_SNAP,
                        );
                        for &(range, c, _, which) in &l.colors {
                            if c != default || which != script {
                                let _ = l.obj.SetDrawingEffect(None, range);
                            }
                        }
                    }
                    if clip {
                        rt.PopAxisAlignedClip()
                    }
                }
            }
        }
    }
}
