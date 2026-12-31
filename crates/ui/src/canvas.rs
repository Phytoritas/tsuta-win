//! Drawing over Direct2D. All lengths are device independent pixels.

use crate::emblems::{self, Emblem, Layer, Place, Ramp};
use crate::fonts::{FontFile, Fonts};
use crate::geometry::{Color, Point, Rect};
use crate::glass::Light;
use crate::graphics::Device;
use crate::icons::{self, Icon};
use crate::outline::{self, Corner, Stem};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::sync::Arc;
use trellis_files::api::Picture;
use windows::Win32::Globalization::{NormalizationC, NormalizeString};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{BOOL, HSTRING, Interface, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular = 400,
    Medium = 500,
    Semibold = 600,
    Bold = 700,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// What stays readable when a line is too long.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Keep {
    Start,
    /// The middle of a name is left out. Names that begin alike differ in their ends, which also show what kind of
    /// file it is.
    Ends,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub size: f32,
    pub weight: Weight,
    pub align: Align,
    pub keep: Keep,
    /// Every character has the same width.
    pub fixed: bool,
    /// Every digit has the same width.
    pub tabular: bool,
    /// Room added behind every character, as a part of the size. Large headings stand closer with a little less
    /// than nothing.
    pub tracking: f32,
    /// Set in the font for titles, see [Canvas::use_title_font].
    pub titled: bool,
}

impl Style {
    pub const fn new(size: f32, weight: Weight) -> Style {
        Style { size, weight, align: Align::Left, keep: Keep::Start, fixed: false, tabular: false, tracking: 0.0, titled: false }
    }

    pub const fn aligned(self, align: Align) -> Style {
        Style { align, ..self }
    }

    pub const fn keeping(self, keep: Keep) -> Style {
        Style { keep, ..self }
    }

    pub const fn fixed(self) -> Style {
        Style { fixed: true, ..self }
    }

    pub const fn tabular(self) -> Style {
        Style { tabular: true, ..self }
    }

    pub const fn tracked(self, tracking: f32) -> Style {
        Style { tracking, ..self }
    }

    pub const fn titled(self) -> Style {
        Style { titled: true, ..self }
    }

    /// For the width of a text, which nothing else in the style changes.
    const fn measured(self) -> Style {
        self.aligned(Align::Left).keeping(Keep::Start)
    }

    pub fn line_height(&self) -> f32 {
        self.size * LINE
    }
}

/// Line height and baseline as parts of the font size. The baseline puts the middle of Hangul and
/// capital letters into the middle of the line, whatever fallback font a character comes from.
const LINE: f32 = 1.4;
const BASELINE: f32 = 1.05;
const UNLIMITED: f32 = 100_000.0;
/// So many bytes pictures may take before those out of sight make room.
const MOST_BYTES: usize = 224 << 20;
// Each shaped line also owns DirectWrite allocations. A rapid scroll can see
// thousands of different names before the old 240-frame window expires.
const MAX_LAYOUTS: usize = 2048;

struct Layout {
    text: Box<str>,
    inner: IDWriteTextLayout,
    width: f32,
    height: f32,
    cut: bool,
    used: Cell<u64>,
}

struct Format {
    format: IDWriteTextFormat,
    ellipsis: IDWriteInlineObject,
}

struct Held {
    /// Keeps the address, which is the key, from being used again.
    picture: Arc<Picture>,
    bitmap: ID2D1Bitmap1,
    used: u64,
}

/// A drawing that was made once and is copied from then on.
#[derive(Clone)]
struct Stamp {
    bitmap: ID2D1Bitmap1,
    used: u64,
}

/// A shadow or a light around an area, as in a style sheet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shade {
    pub down: f32,
    /// Width of the soft edge, half of it on each side of the border.
    pub blur: f32,
    /// Makes it larger than the area, or smaller below zero.
    pub grow: f32,
    pub color: Color,
}

/// Colour that spreads from a place and is gone at the radius. Both are parts of the width and height of what
/// it lies on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wash {
    pub center: (f32, f32),
    pub radius: (f32, f32),
    pub color: Color,
}

/// A shape that is ready to be drawn.
pub struct Shape(ID2D1PathGeometry1);

impl Shape {
    pub fn geometry(&self) -> &ID2D1Geometry {
        &self.0
    }
}

/// Letter, size, weight, font, tabular figures and tracking.
type Letter = (char, u32, Weight, (bool, bool), bool, u32);

pub struct Canvas {
    pub device: Device,
    context: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    round_ends: ID2D1StrokeStyle1,
    /// Digits of equal width.
    figures: IDWriteTypography,
    /// Physical pixels per device independent pixel.
    scale: f32,
    frame: u64,
    language: trellis_words::Language,
    family: HSTRING,
    fixed_family: HSTRING,
    title: Option<Rc<Fonts>>,
    /// Stands in for the font of Korean screens where that is not installed.
    brought: Option<Rc<Fonts>>,
    formats: HashMap<(u32, Weight, bool, bool), Rc<Format>>,
    layouts: HashMap<u64, Rc<Layout>>,
    advances: HashMap<Letter, f32>,
    icons: HashMap<Icon, (ID2D1PathGeometry1, bool)>,
    pictures: HashMap<usize, Held>,
    grain: ID2D1BitmapBrush1,
    /// By side in physical pixels.
    emblems: HashMap<(Emblem, u32), Stamp>,
    softened: HashMap<Softened, Stamp>,
    /// Draws the stamps while the window is being drawn.
    aside: Option<ID2D1DeviceContext>,
}

fn vector(point: Point) -> Vector2 {
    Vector2 { x: point.x, y: point.y }
}

fn color(value: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: value.r, g: value.g, b: value.b, a: value.a }
}

fn edges(area: Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: area.x, top: area.y, right: area.right(), bottom: area.bottom() }
}

fn rounded(area: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
    let radius = radius.min(area.w / 2.0).min(area.h / 2.0).max(0.0);
    D2D1_ROUNDED_RECT { rect: edges(area), radiusX: radius, radiusY: radius }
}

impl Canvas {
    pub fn new(device: Device) -> Result<Canvas> {
        unsafe {
            let context = device.context.clone();
            let brush = context.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
            let round_ends = device.d2d_factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    ..Default::default()
                },
                None,
            )?;
            let language = trellis_words::Language::current();
            let family = ui_font(&device.dwrite, language);
            // Korean letters of the first ones are exactly two Latin letters wide.
            let fixed = ["Maple Mono Normal NF KR", "Maple Mono NF KR", "D2Coding", "Cascadia Mono", "Consolas"];
            let fixed_family = first_font(&device.dwrite, &fixed);
            let grain = grain(&context)?;
            let figures = device.dwrite.CreateTypography()?;
            figures.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 })?;
            Ok(Canvas {
                device,
                context,
                brush,
                round_ends,
                figures,
                scale: 1.0,
                frame: 0,
                language,
                family,
                fixed_family,
                title: None,
                brought: None,
                formats: HashMap::new(),
                layouts: HashMap::new(),
                advances: HashMap::new(),
                icons: HashMap::new(),
                pictures: HashMap::new(),
                grain,
                emblems: HashMap::new(),
                softened: HashMap::new(),
                aside: None,
            })
        }
    }

    /// A short-lived drawing on the same device can share the shadow masks.
    /// Its other images and text layouts go away with the drawing.
    pub fn draft(&self) -> Canvas {
        Canvas {
            device: self.device.clone(),
            context: self.context.clone(),
            brush: self.brush.clone(),
            round_ends: self.round_ends.clone(),
            figures: self.figures.clone(),
            scale: self.scale,
            frame: self.frame,
            language: self.language,
            family: self.family.clone(),
            fixed_family: self.fixed_family.clone(),
            title: self.title.clone(),
            brought: self.brought.clone(),
            formats: self.formats.clone(),
            layouts: HashMap::new(),
            advances: HashMap::new(),
            icons: HashMap::new(),
            pictures: HashMap::new(),
            grain: self.grain.clone(),
            emblems: HashMap::new(),
            softened: self.softened.clone(),
            aside: None,
        }
    }

    /// Call before each picture. Forgets text and images that were not shown for a while.
    pub fn begin(&mut self, scale: f32) {
        let language = trellis_words::Language::current();
        if language != self.language {
            self.language = language;
            self.family = ui_font(&self.device.dwrite, language);
            self.forget_text();
        }
        self.scale = scale;
        self.frame += 1;
        let oldest = self.frame.saturating_sub(240);
        if self.layouts.len() >= MAX_LAYOUTS {
            let recent = self.frame.saturating_sub(2);
            self.layouts.retain(|_, layout| layout.used.get() >= recent);
        }
        // A preview can be replaced on every opening. Once only the canvas
        // holds it, no caller can reuse its address to find the bitmap.
        let crowded = self.pictures.len() > 600;
        let mut bytes = 0;
        self.pictures.retain(|_, held| {
            if Arc::strong_count(&held.picture) == 1 || (crowded && held.used < oldest) {
                return false;
            }
            bytes += held.picture.pixels.len();
            true
        });
        if bytes > MOST_BYTES {
            let last = self.frame.saturating_sub(2);
            self.pictures.retain(|_, held| held.used >= last);
        }
        if self.emblems.len() > 160 {
            self.emblems.retain(|_, stamp| stamp.used >= oldest);
        }
        if self.softened.len() > 48 {
            self.softened.retain(|_, stamp| stamp.used >= oldest);
        }
    }

    /// Frees what can be made again, while nothing is drawn for a longer time.
    pub fn rest(&mut self) {
        self.pictures.clear();
        self.layouts.clear();
        self.emblems.clear();
        self.softened.clear();
        self.aside = None;
    }

    /// The same, and the driver gives back its reserve as well. Fonts, text formats and the device stay ready. Call
    /// it once all windows are out of sight for a while, see [`Cooldown`](crate::graphics::Cooldown).
    pub fn cool(&mut self) {
        self.pictures.clear();
        // Windows keeps about 16 KB for every line of text that was shaped.
        self.layouts.clear();
        self.device.trim();
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Moves a coordinate to the nearest physical pixel edge.
    pub fn snap(&self, value: f32) -> f32 {
        (value * self.scale).round() / self.scale
    }

    pub fn snapped(&self, area: Rect) -> Rect {
        let x = self.snap(area.x);
        let y = self.snap(area.y);
        Rect::new(x, y, self.snap(area.right()) - x, self.snap(area.bottom()) - y)
    }

    fn paint(&self, value: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&color(value)) };
        &self.brush
    }

    pub fn fill(&self, area: Rect, value: Color) {
        if !area.is_empty() && value.a > 0.0 {
            unsafe { self.context.FillRectangle(&edges(area), self.paint(value)) };
        }
    }

    pub fn round(&self, area: Rect, radius: f32, value: Color) {
        if !area.is_empty() && value.a > 0.0 {
            unsafe { self.context.FillRoundedRectangle(&rounded(area, radius), self.paint(value)) };
        }
    }

    /// A border that lies completely inside the area.
    pub fn outline(&self, area: Rect, radius: f32, width: f32, value: Color) {
        let inner = area.inset(width / 2.0, width / 2.0);
        if !inner.is_empty() && value.a > 0.0 {
            let shape = rounded(inner, radius - width / 2.0);
            unsafe { self.context.DrawRoundedRectangle(&shape, self.paint(value), width, None) };
        }
    }

    pub fn circle(&self, center: Point, radius: f32, value: Color) {
        let shape = D2D1_ELLIPSE { point: vector(center), radiusX: radius, radiusY: radius };
        unsafe { self.context.FillEllipse(&shape, self.paint(value)) };
    }

    pub fn line(&self, from: Point, to: Point, width: f32, value: Color) {
        unsafe { self.context.DrawLine(vector(from), vector(to), self.paint(value), width, None) };
    }

    /// An open arc of a circle, in turns clockwise from the top.
    pub fn arc(&self, center: Point, radius: f32, from: f32, length: f32, width: f32, value: Color) {
        let at = |turn: f32| {
            let angle = turn * std::f32::consts::TAU;
            Point { x: center.x + radius * angle.sin(), y: center.y - radius * angle.cos() }
        };
        let drawn = self.shape(|sink| unsafe {
            sink.BeginFigure(vector(at(from)), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: vector(at(from + length.min(0.999))),
                size: D2D_SIZE_F { width: radius, height: radius },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if length > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        });
        if let Ok(path) = drawn {
            unsafe { self.context.DrawGeometry(&path, self.paint(value), width, &self.round_ends) };
        }
    }

    /// The branch between two folders, level at both ends with round bends between them.
    pub fn branch(&self, from: Point, to: Point, width: f32, value: Color) {
        let middle = (from.x + to.x) / 2.0;
        let drop = to.y - from.y;
        let bend = ((to.x - from.x) / 2.0).min(drop.abs() / 2.0);
        let down = drop.signum();
        let drawn = self.shape(|sink| unsafe {
            sink.BeginFigure(vector(from), D2D1_FIGURE_BEGIN_HOLLOW);
            if bend > 0.5 {
                sink.AddLine(Vector2 { x: middle - bend, y: from.y });
                sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                    point1: Vector2 { x: middle, y: from.y },
                    point2: Vector2 { x: middle, y: from.y + bend * down },
                });
                sink.AddLine(Vector2 { x: middle, y: to.y - bend * down });
                sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                    point1: Vector2 { x: middle, y: to.y },
                    point2: Vector2 { x: middle + bend, y: to.y },
                });
            }
            sink.AddLine(vector(to));
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
        });
        if let Ok(path) = drawn {
            unsafe { self.context.DrawGeometry(&path, self.paint(value), width, None) };
        }
    }

    fn shape(&self, trace: impl FnOnce(&ID2D1GeometrySink)) -> Result<ID2D1PathGeometry1> {
        unsafe {
            let path = self.device.d2d_factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            trace(&sink);
            sink.Close()?;
            Ok(path)
        }
    }

    pub fn icon(&mut self, icon: Icon, area: Rect, width: f32, value: Color) {
        if !self.icons.contains_key(&icon) {
            let (data, filled) = icons::shape(icon);
            let Ok(path) = self.shape(|sink| trace(data, filled, sink)) else {
                return;
            };
            self.icons.insert(icon, (path, filled));
        }
        let (path, filled) = &self.icons[&icon];
        let grow = area.w / 24.0;
        unsafe {
            let mut before = Matrix3x2::identity();
            self.context.GetTransform(&mut before);
            let place = Matrix3x2 { m11: grow, m12: 0.0, m21: 0.0, m22: grow, m31: area.x, m32: area.y };
            self.context.SetTransform(&(place * before));
            if *filled {
                self.context.FillGeometry(path, self.paint(value), None);
            } else {
                self.context.DrawGeometry(path, self.paint(value), width / grow, &self.round_ends);
            }
            self.context.SetTransform(&before);
        }
    }

    fn stops(&self, stops: &[(f32, Color)]) -> Result<ID2D1GradientStopCollection1> {
        let stops: Vec<_> =
            stops.iter().map(|(position, value)| D2D1_GRADIENT_STOP { position: *position, color: color(*value) }).collect();
        unsafe {
            self.context.CreateGradientStopCollection(
                &stops,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_COLOR_SPACE_SRGB,
                D2D1_BUFFER_PRECISION_8BPC_UNORM,
                D2D1_EXTEND_MODE_CLAMP,
                D2D1_COLOR_INTERPOLATION_MODE_PREMULTIPLIED,
            )
        }
    }

    /// Fills the area with colours that change along the line between two points.
    pub fn blend(&self, area: Rect, radius: f32, from: Point, to: Point, stops: &[(f32, Color)]) {
        if area.is_empty() {
            return;
        }
        if let Ok(brush) = self.linear(from, to, stops) {
            unsafe { self.context.FillRoundedRectangle(&rounded(area, radius), &brush) };
        }
    }

    /// A border inside the area with colours that change along the line between two points.
    pub fn blend_outline(&self, area: Rect, radius: f32, width: f32, from: Point, to: Point, stops: &[(f32, Color)]) {
        let inner = area.inset(width / 2.0, width / 2.0);
        if let Ok(brush) = self.linear(from, to, stops) {
            unsafe { self.context.DrawRoundedRectangle(&rounded(inner, radius - width / 2.0), &brush, width, None) };
        }
    }

    fn linear(&self, from: Point, to: Point, stops: &[(f32, Color)]) -> Result<ID2D1LinearGradientBrush> {
        let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: vector(from), endPoint: vector(to) };
        let stops = self.stops(stops)?;
        unsafe { self.context.CreateLinearGradientBrush(&ends, None, &stops) }
    }

    /// A soft light that fades out towards the given radius.
    pub fn glow(&self, area: Rect, center: Point, radius: Point, value: Color) {
        self.glow_in(area, 0.0, center, radius, value);
    }

    /// The same in an area with round corners.
    pub fn glow_in(&self, area: Rect, corner: f32, center: Point, radius: Point, value: Color) {
        if area.is_empty() || value.a <= 0.0 {
            return;
        }
        let stops = [(0.0, value), (0.35, value.fade(0.72)), (0.7, value.fade(0.22)), (1.0, value.alpha(0.0))];
        let made = self.stops(&stops).and_then(|stops| unsafe {
            self.context.CreateRadialGradientBrush(
                &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    center: vector(center),
                    gradientOriginOffset: Vector2 { x: 0.0, y: 0.0 },
                    radiusX: radius.x,
                    radiusY: radius.y,
                },
                None,
                &stops,
            )
        });
        if let Ok(brush) = made {
            unsafe {
                match corner > 0.0 {
                    true => self.context.FillRoundedRectangle(&rounded(area, corner), &brush),
                    false => self.context.FillRectangle(&edges(area), &brush),
                }
            };
        }
    }

    /// A soft shadow around the area, slightly lower than the area itself.
    pub fn shadow(&self, area: Rect, radius: f32, spread: f32, value: Color) {
        const STEPS: usize = 14;
        for step in 0..STEPS {
            let part = step as f32 / STEPS as f32;
            let grow = spread * (1.0 - part);
            let layer = area.inset(-grow, -grow).moved(0.0, spread * 0.28);
            self.round(layer, radius + grow, value.fade((0.25 + part) / STEPS as f32));
        }
    }

    /// The fine grain of frosted glass. It also hides the steps in very soft colour changes.
    pub fn grain(&self, area: Rect, opacity: f32) {
        self.grain_in(area, 0.0, opacity);
    }

    /// The same in an area with round corners.
    pub fn grain_in(&self, area: Rect, corner: f32, opacity: f32) {
        let pixel = 1.0 / self.scale;
        unsafe {
            self.grain.SetOpacity(opacity);
            self.grain.SetTransform(&Matrix3x2 { m11: pixel, m12: 0.0, m21: 0.0, m22: pixel, m31: 0.0, m32: 0.0 });
            match corner > 0.0 {
                true => self.context.FillRoundedRectangle(&rounded(area, corner), &self.grain),
                false => self.context.FillRectangle(&edges(area), &self.grain),
            }
        }
    }

    /// Copies and blurs what was drawn inside the area so far. Nothing may be clipped at that time.
    pub fn frost(&self, area: Rect) -> Option<Frost> {
        self.frost_in(area, 15.0, None)
    }

    /// The same with another blur, a standard deviation in units of length, and in the light of a pane of glass. It
    /// shows in a picture what Windows does behind a real window.
    pub fn frost_in(&self, area: Rect, blur: f32, light: Option<Light>) -> Option<Frost> {
        let area = self.snapped(area);
        let pixel = |value: f32| (value.max(0.0) * self.scale).round() as u32;
        let from =
            D2D_RECT_U { left: pixel(area.x), top: pixel(area.y), right: pixel(area.right()), bottom: pixel(area.bottom()) };
        let size = D2D_SIZE_U { width: from.right - from.left, height: from.bottom - from.top };
        let dpi = 96.0 * self.scale;
        let about = D2D1_BITMAP_PROPERTIES1 { pixelFormat: PIXELS, dpiX: dpi, dpiY: dpi, ..Default::default() };
        let part = D2D1_IMAGE_BRUSH_PROPERTIES {
            sourceRectangle: D2D_RECT_F { left: 0.0, top: 0.0, right: area.w, bottom: area.h },
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
        };
        let transform = Matrix3x2 { m31: area.x, m32: area.y, ..Matrix3x2::identity() };
        let brush = unsafe {
            let copy = self.context.CreateBitmap(size, None, 0, &about).ok()?;
            copy.CopyFromRenderTarget(None, &self.context, Some(&from)).ok()?;
            let effect = self.context.CreateEffect(&CLSID_D2D1GaussianBlur).ok()?;
            effect.SetInput(0, &copy, true);
            let (spread, edge) =
                (D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32);
            effect.SetValue(spread, D2D1_PROPERTY_TYPE_FLOAT, &blur.to_ne_bytes()).ok()?;
            effect.SetValue(edge, D2D1_PROPERTY_TYPE_ENUM, &D2D1_BORDER_MODE_HARD.0.to_ne_bytes()).ok()?;
            let ink = D2D1_BRUSH_PROPERTIES { opacity: 1.0, transform };
            let mut seen = effect.GetOutput().ok()?;
            if let Some(light) = light {
                let matrix = self.context.CreateEffect(&CLSID_D2D1ColorMatrix).ok()?;
                matrix.SetInput(0, &seen, true);
                let values: Vec<u8> = light.matrix().iter().flat_map(|value| value.to_ne_bytes()).collect();
                let name = D2D1_COLORMATRIX_PROP_COLOR_MATRIX.0 as u32;
                matrix.SetValue(name, D2D1_PROPERTY_TYPE_MATRIX_5X4, &values).ok()?;
                seen = matrix.GetOutput().ok()?;
            }
            self.context.CreateImageBrush(&seen, &part, Some(&ink)).ok()?
        };
        Some(Frost(brush))
    }

    /// Puts the blurred copy in place of what is there.
    pub fn frosted(&self, frost: &Frost, area: Rect, radius: f32) {
        unsafe {
            self.context.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
            self.context.FillRoundedRectangle(&rounded(self.snapped(area), radius), &frost.0);
            self.context.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
        }
    }

    /// The same in a shape of any form.
    pub fn frosted_shape(&self, frost: &Frost, shape: &Shape) {
        unsafe { self.context.FillGeometry(shape.geometry(), &frost.0, None) };
    }

    /// Draws only inside the area.
    pub fn clipped<R>(&mut self, area: Rect, draw: impl FnOnce(&mut Canvas) -> R) -> R {
        let area = self.snapped(Rect { w: area.w.max(0.0), h: area.h.max(0.0), ..area });
        unsafe { self.context.PushAxisAlignedClip(&edges(area), D2D1_ANTIALIAS_MODE_ALIASED) };
        let result = draw(self);
        unsafe { self.context.PopAxisAlignedClip() };
        result
    }

    /// Draws everything as one group that is partly see-through.
    pub fn faded<R>(&mut self, area: Rect, opacity: f32, draw: impl FnOnce(&mut Canvas) -> R) -> R {
        if opacity >= 0.999 {
            return draw(self);
        }
        self.grouped(area, opacity.max(0.0), None, draw)
    }

    /// Draws only inside the area. Where something is hidden behind the left or right side, the
    /// picture fades out towards it. The amounts tell how much is hidden.
    pub fn soft_sides<R>(&mut self, area: Rect, left: f32, right: f32, draw: impl FnOnce(&mut Canvas) -> R) -> R {
        let ends = (Point { x: area.x, y: 0.0 }, Point { x: area.right(), y: 0.0 });
        self.soft(area, ends, area.w, left, right, draw)
    }

    /// The same towards the upper and the lower side.
    pub fn soft_ends<R>(&mut self, area: Rect, above: f32, below: f32, draw: impl FnOnce(&mut Canvas) -> R) -> R {
        let ends = (Point { x: 0.0, y: area.y }, Point { x: 0.0, y: area.bottom() });
        self.soft(area, ends, area.h, above, below, draw)
    }

    fn soft<R>(
        &mut self,
        area: Rect,
        (from, to): (Point, Point),
        length: f32,
        before: f32,
        behind: f32,
        draw: impl FnOnce(&mut Canvas) -> R,
    ) -> R {
        const FADE: f32 = 26.0;
        let (before, behind) = ((before / FADE).clamp(0.0, 1.0), (behind / FADE).clamp(0.0, 1.0));
        if before + behind < 0.01 || length < FADE * 3.0 {
            return self.clipped(area, draw);
        }
        let ink = |amount: f32| Color::rgb(0).alpha(1.0 - amount);
        let part = FADE / length;
        let stops = [(0.0, ink(before)), (part, ink(0.0)), (1.0 - part, ink(0.0)), (1.0, ink(behind))];
        let brush = self.linear(from, to, &stops).and_then(|brush| brush.cast::<ID2D1Brush>()).ok();
        self.grouped(area, 1.0, brush, draw)
    }

    fn grouped<R>(&mut self, area: Rect, opacity: f32, brush: Option<ID2D1Brush>, draw: impl FnOnce(&mut Canvas) -> R) -> R {
        self.masked(area, opacity, brush, None, draw)
    }

    /// Draws only inside the shape, whose edge stays smooth.
    fn masked<R>(
        &mut self,
        area: Rect,
        opacity: f32,
        brush: Option<ID2D1Brush>,
        shape: Option<ID2D1Geometry>,
        draw: impl FnOnce(&mut Canvas) -> R,
    ) -> R {
        let smooth = shape.is_some();
        let mut layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: edges(area),
            geometricMask: ManuallyDrop::new(shape),
            maskAntialiasMode: if smooth { D2D1_ANTIALIAS_MODE_PER_PRIMITIVE } else { D2D1_ANTIALIAS_MODE_ALIASED },
            maskTransform: Matrix3x2::identity(),
            opacity,
            opacityBrush: ManuallyDrop::new(brush),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        unsafe {
            self.context.PushLayer(&layer, None);
            ManuallyDrop::drop(&mut layer.opacityBrush);
            ManuallyDrop::drop(&mut layer.geometricMask);
        }
        let result = draw(self);
        unsafe { self.context.PopLayer() };
        result
    }

    /// The picture on the side of the device, which stays there while it is used.
    fn held(&mut self, picture: &Arc<Picture>) -> Option<ID2D1Bitmap1> {
        let (key, frame) = (Arc::as_ptr(picture) as usize, self.frame);
        if !self.pictures.contains_key(&key) {
            let bitmap = self.upload(picture).ok()?;
            self.pictures.insert(key, Held { picture: picture.clone(), bitmap, used: frame });
        }
        let held = self.pictures.get_mut(&key)?;
        held.used = frame;
        Some(held.bitmap.clone())
    }

    /// Only the shape of a picture, in another colour.
    pub fn stencil(&mut self, picture: &Arc<Picture>, area: Rect, color: Color) {
        let Some(bitmap) = self.held(picture) else {
            return;
        };
        let from = Rect::new(0.0, 0.0, picture.width as f32, picture.height as f32);
        unsafe {
            // Windows demands this mode for a mask. The area lies on whole pixels.
            let before = self.context.GetAntialiasMode();
            self.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            let area = edges(self.snapped(area));
            self.context.FillOpacityMask(&bitmap, self.paint(color), Some(&area), Some(&edges(from)));
            self.context.SetAntialiasMode(before);
        }
    }

    /// Fills the area with the picture, cutting off what sticks out on the longer side.
    pub fn picture(&mut self, picture: &Arc<Picture>, area: Rect, radius: f32, opacity: f32) {
        if area.is_empty() || picture.width == 0 || picture.height == 0 {
            return;
        }
        let Some(bitmap) = self.held(picture) else {
            return;
        };
        let (width, height) = (picture.width as f32, picture.height as f32);
        let grow = (area.w / width).max(area.h / height);
        let transform = Matrix3x2 {
            m11: grow,
            m12: 0.0,
            m21: 0.0,
            m22: grow,
            m31: area.x + (area.w - width * grow) / 2.0,
            m32: area.y + (area.h - height * grow) / 2.0,
        };
        // Anything but the plain size needs the careful way, or thin lines break up.
        let fits = (grow * self.scale - 1.0).abs() < 0.001;
        let made = unsafe {
            self.context.CreateBitmapBrush(
                &bitmap,
                Some(&D2D1_BITMAP_BRUSH_PROPERTIES1 {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: if fits {
                        D2D1_INTERPOLATION_MODE_LINEAR
                    } else {
                        D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC
                    },
                }),
                Some(&D2D1_BRUSH_PROPERTIES { opacity, transform }),
            )
        };
        if let Ok(brush) = made {
            unsafe { self.context.FillRoundedRectangle(&rounded(area, radius), &brush) };
        }
    }

    /// The icon of a program, on whole pixels so that its edges stay clear.
    pub fn app_icon(&mut self, picture: &Arc<Picture>, area: Rect) {
        let side = |length: f32| self.snap(length).max(1.0 / self.scale);
        let area = Rect::new(self.snap(area.x), self.snap(area.y), side(area.w), side(area.h));
        self.picture(picture, area, 0.0, 1.0);
    }

    fn upload(&self, picture: &Picture) -> Result<ID2D1Bitmap1> {
        debug_assert_eq!(picture.pixels.len(), picture.width as usize * picture.height as usize * 4);
        bitmap(&self.context, &picture.pixels, picture.width, picture.height)
    }
}

/// Colours in the order blue, green, red, opacity, multiplied with the opacity already.
const PIXELS: D2D1_PIXEL_FORMAT =
    D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };

/// What the screens of Tsuta Win need beyond the columns of Trellis.
impl Canvas {
    /// The font for texts in a [Style::titled] style. It stays in memory and nothing is installed.
    pub fn use_title_font(&mut self, bytes: &'static [u8]) -> Result<()> {
        self.title = Some(Rc::new(Fonts::new(&self.device.dwrite, &[FontFile::Plain(bytes)])?));
        self.forget_text();
        Ok(())
    }

    /// Whether the title font can write a letter. Others are borrowed from the usual font.
    pub fn title_font_has(&self, letter: char) -> bool {
        self.title.as_ref().is_some_and(|title| title.has(letter))
    }

    /// Whether the font the Korean screens are drawn for is installed.
    pub fn has_korean_font(&self) -> bool {
        KOREAN[..2].contains(&first_font(&self.device.dwrite, &KOREAN).to_string_lossy().as_str())
    }

    /// Writes Korean screens in a font that came with the program. Meant for a PC without
    /// [Canvas::has_korean_font]. Letters it lacks come from the fonts of Windows, one by one.
    pub fn use_korean_font(&mut self, files: &[FontFile]) -> Result<()> {
        self.brought = Some(Rc::new(Fonts::new(&self.device.dwrite, files)?));
        self.forget_text();
        Ok(())
    }

    fn forget_text(&mut self) {
        self.formats.clear();
        self.layouts.clear();
        self.advances.clear();
    }

    /// Several areas with round corners as one shape, such as the panes of a window that stand apart.
    pub fn rounds(&self, areas: &[(Rect, f32)]) -> Option<Shape> {
        let trace = |sink: &ID2D1GeometrySink| {
            areas.iter().filter(|(area, _)| !area.is_empty()).for_each(|(area, radius)| trace_rounded(sink, *area, *radius));
        };
        self.shape(trace).ok().map(Shape)
    }

    /// Paints a picture that is used again and again. Not to be called while a window is being painted.
    pub(crate) fn painted(
        &mut self,
        (width, height): (u32, u32),
        scale: f32,
        paint: impl FnOnce(&mut Canvas),
    ) -> Result<ID2D1Bitmap1> {
        let context = self.context.clone();
        let done = target(&context, width, height)?;
        let mut before = (0.0, 0.0);
        unsafe {
            context.GetDpi(&mut before.0, &mut before.1);
            context.SetDpi(96.0 * scale, 96.0 * scale);
        }
        let own = std::mem::replace(&mut self.scale, scale);
        let drawn = draw_on(&context, &done, || paint(self));
        self.scale = own;
        unsafe { context.SetDpi(before.0, before.1) };
        drawn.map(|()| done)
    }

    /// Paints into the memory of the program, for pictures that are saved. The colours are multiplied with the
    /// opacity, and what nothing was painted on stays empty.
    pub fn picture_of(&mut self, (width, height): (u32, u32), scale: f32, paint: impl FnOnce(&mut Canvas)) -> Result<Picture> {
        let painted = self.painted((width, height), scale, paint)?;
        let about = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: PIXELS,
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        unsafe {
            let readable = self.context.CreateBitmap(D2D_SIZE_U { width, height }, None, 0, &about)?;
            readable.CopyFromBitmap(None, &painted, None)?;
            let rows = readable.Map(D2D1_MAP_OPTIONS_READ)?;
            let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
            for row in 0..height as usize {
                let line = rows.bits.add(row * rows.pitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(line, width as usize * 4));
            }
            readable.Unmap()?;
            Ok(Picture { width, height, pixels })
        }
    }

    /// Some rows of a picture.
    pub(crate) fn bitmap_of(context: &ID2D1DeviceContext, picture: &Picture, top: u32, rows: u32) -> Result<ID2D1Bitmap1> {
        let line = picture.width as usize * 4;
        let rows_of = top as usize * line..(top + rows) as usize * line;
        let pixels = picture.pixels.get(rows_of).ok_or(windows::Win32::Foundation::E_INVALIDARG)?;
        bitmap(context, pixels, picture.width, rows)
    }

    /// Fills the area with the picture, cutting off what sticks out on the longer side.
    pub(crate) fn bitmap(&self, bitmap: &ID2D1Bitmap1, area: Rect, opacity: f32) {
        let size = unsafe { bitmap.GetSize() };
        let grow = (area.w / size.width).max(area.h / size.height);
        let whole = Rect::new(0.0, 0.0, size.width, size.height);
        let part = edges(whole.centered(area.w / grow, area.h / grow));
        let mode = D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC;
        unsafe { self.context.DrawBitmap(bitmap, Some(&edges(area)), opacity, mode, Some(&part), None) };
    }

    /// Draws in a place that is moved, scaled or turned.
    /// Draws with the origin at another place, for pictures of several windows.
    pub fn moved<R>(&mut self, x: f32, y: f32, draw: impl FnOnce(&mut Canvas) -> R) -> R {
        self.placed(Matrix3x2 { m31: x, m32: y, ..Matrix3x2::identity() }, draw)
    }

    pub(crate) fn placed<R>(&mut self, place: Matrix3x2, draw: impl FnOnce(&mut Canvas) -> R) -> R {
        let mut before = Matrix3x2::identity();
        unsafe {
            self.context.GetTransform(&mut before);
            self.context.SetTransform(&(place * before));
        }
        let result = draw(self);
        unsafe { self.context.SetTransform(&before) };
        result
    }

    /// Draws only inside the shape. The area is the one that is drawn on.
    pub fn within<R>(&mut self, area: Rect, shape: &Shape, draw: impl FnOnce(&mut Canvas) -> R) -> R {
        self.within_shape(area, Some(shape.geometry().clone()), draw)
    }

    pub(crate) fn within_shape<R>(&mut self, area: Rect, shape: Option<ID2D1Geometry>, draw: impl FnOnce(&mut Canvas) -> R) -> R {
        if shape.is_some() { self.masked(area, 1.0, None, shape, draw) } else { draw(self) }
    }

    /// A part of a ring, from the top and with the clock. Dashes and the spaces between them are parts of the width.
    pub fn dashed_ring(&self, center: Point, radius: f32, width: f32, part: f32, dashes: Option<(f32, f32)>, value: Color) {
        let Some((dash, space)) = dashes else {
            return self.ring(center, radius, width, part, value.alpha(0.0), value);
        };
        let whole = D2D1_ELLIPSE { point: vector(center), radiusX: radius, radiusY: radius };
        let about = D2D1_STROKE_STYLE_PROPERTIES1 {
            dashCap: D2D1_CAP_STYLE_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_CUSTOM,
            ..Default::default()
        };
        if let Ok(style) = unsafe { self.device.d2d_factory.CreateStrokeStyle(&about, Some(&[dash, space])) } {
            unsafe { self.context.DrawEllipse(&whole, self.paint(value), width, &style) };
        }
    }

    /// None for a shape without an area.
    pub fn shape_of(&self, corners: &[Corner]) -> Option<Shape> {
        (corners.len() > 2).then(|| self.traced(corners, true).ok().map(Shape)).flatten()
    }

    fn traced(&self, corners: &[Corner], closed: bool) -> Result<ID2D1PathGeometry1> {
        self.shape(|sink| {
            let bends = outline::bends(corners, closed);
            let Some(first) = bends.first() else { return };
            let (begin, end) = match closed {
                true => (D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED),
                false => (D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN),
            };
            unsafe {
                sink.BeginFigure(vector(first.behind), begin);
                for bend in bends.iter().skip(1).chain(closed.then_some(first)) {
                    sink.AddLine(vector(bend.before));
                    if bend.before != bend.behind {
                        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                            point1: vector(bend.corner),
                            point2: vector(bend.behind),
                        });
                    }
                }
                sink.EndFigure(end);
            }
        })
    }

    pub fn fill_shape(&self, shape: &Shape, value: Color) {
        unsafe { self.context.FillGeometry(&shape.0, self.paint(value), None) };
    }

    /// A line in the middle of the border of the shape.
    pub fn outline_shape(&self, shape: &Shape, width: f32, value: Color) {
        unsafe { self.context.DrawGeometry(&shape.0, self.paint(value), width, &self.round_ends) };
    }

    /// Joins an area with one or several others, see [`outline::stem`].
    pub fn stem(&self, from: Rect, to: &[Rect], look: Stem, value: Color) {
        if let Some(shape) = self.shape_of(&outline::stem(from, to, look)) {
            self.fill_shape(&shape, value);
        }
    }

    /// A dotted stem for what is not there now. The gap is the distance between the middles of two dots.
    pub fn dotted_stem(&self, from: Point, to: Point, radius: f32, width: f32, gap: f32, value: Color) {
        let round = D2D1_CAP_STYLE_ROUND;
        let about = D2D1_STROKE_STYLE_PROPERTIES1 {
            startCap: round,
            endCap: round,
            dashCap: round,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_CUSTOM,
            ..Default::default()
        };
        let dashes = [0.0, gap / width];
        let line = self.traced(&outline::stem_line(from, to, radius), false);
        let dots = unsafe { self.device.d2d_factory.CreateStrokeStyle(&about, Some(&dashes)) };
        if let (Ok(line), Ok(dots)) = (line, dots) {
            unsafe { self.context.DrawGeometry(&line, self.paint(value), width, &dots) };
        }
    }

    /// A ring whose filled part grows clockwise from the top. The radius reaches the middle of the line.
    pub fn ring(&self, center: Point, radius: f32, width: f32, part: f32, track: Color, value: Color) {
        let whole = D2D1_ELLIPSE { point: vector(center), radiusX: radius, radiusY: radius };
        let full = part >= 0.999;
        if !full && track.a > 0.0 {
            unsafe { self.context.DrawEllipse(&whole, self.paint(track), width, None) };
        }
        if full {
            unsafe { self.context.DrawEllipse(&whole, self.paint(value), width, None) };
        } else if part > 0.0 {
            self.arc(center, radius, 0.0, part, width, value);
        }
    }

    pub fn wash(&self, area: Rect, radius: f32, wash: &Wash) {
        let made = self.stops(&[(0.0, wash.color), (1.0, wash.color.alpha(0.0))]).and_then(|stops| unsafe {
            self.context.CreateRadialGradientBrush(
                &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    center: Vector2 { x: area.x + area.w * wash.center.0, y: area.y + area.h * wash.center.1 },
                    gradientOriginOffset: Vector2 { x: 0.0, y: 0.0 },
                    radiusX: area.w * wash.radius.0,
                    radiusY: area.h * wash.radius.1,
                },
                None,
                &stops,
            )
        });
        if let Ok(brush) = made {
            unsafe { self.context.FillRoundedRectangle(&rounded(area, radius), &brush) };
        }
    }

    /// Draws only inside an area with round corners.
    pub fn clipped_round<R>(&mut self, area: Rect, radius: f32, draw: impl FnOnce(&mut Canvas) -> R) -> R {
        let shape = unsafe { self.device.d2d_factory.CreateRoundedRectangleGeometry(&rounded(area, radius)) };
        let shape = shape.and_then(|shape| shape.cast::<ID2D1Geometry>()).ok();
        self.masked(area, 1.0, None, shape, draw)
    }

    /// A soft shadow or light around the area. Nothing of it is drawn below the area, so a pane that is partly
    /// see-through keeps its colour.
    pub fn shade(&mut self, area: Rect, radius: f32, shade: Shade) {
        let source = area.inset(-shade.grow, -shade.grow).moved(0.0, shade.down);
        if source.is_empty() || shade.color.a <= 0.0 {
            return;
        }
        let (soft, density) = Softened::new(source, (radius + shade.grow).max(0.0), shade.blur, self.scale);
        self.prepare_mask(soft);
        let Some(stamp) = self.softened.get_mut(&soft) else {
            return;
        };
        stamp.used = self.frame;
        let mask = stamp.bitmap.clone();
        let reach = f32::from(soft.reach) / density;
        let outer = self.snapped(source.inset(-reach, -reach));
        let pieces = |core, start, length| {
            let mut pieces = pieces(core, soft.reach, start, length, density);
            pieces.iter_mut().for_each(|piece| piece.to = (self.snap(piece.to.0), self.snap(piece.to.1)));
            pieces
        };
        let (across, down) = (pieces(soft.core.0, outer.x, outer.w), pieces(soft.core.1, outer.y, outer.h));
        let draw = |canvas: &Canvas, part: Rect| unsafe {
            canvas.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            let ink = canvas.paint(shade.color);
            for row in down.iter().filter_map(|row| row.within(part.y, part.bottom())) {
                for column in across.iter().filter_map(|column| column.within(part.x, part.right())) {
                    let to = D2D_RECT_F { left: column.to.0, top: row.to.0, right: column.to.1, bottom: row.to.1 };
                    let from = D2D_RECT_F { left: column.from.0, top: row.from.0, right: column.from.1, bottom: row.from.1 };
                    canvas.context.FillOpacityMask(&mask, ink, Some(&to), Some(&from));
                }
            }
            canvas.context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        };
        // Beside the area nothing has to be cut out.
        let inner = self.snapped(area);
        draw(self, Rect::new(outer.x, outer.y, outer.w, inner.y - outer.y));
        draw(self, Rect::new(outer.x, inner.bottom(), outer.w, outer.bottom() - inner.bottom()));
        draw(self, Rect::new(outer.x, inner.y, inner.x - outer.x, inner.h));
        draw(self, Rect::new(inner.right(), inner.y, outer.right() - inner.right(), inner.h));
        let side = self.snap(radius + 0.5 / self.scale).min(inner.w / 2.0).min(inner.h / 2.0);
        if side <= 0.0 {
            return;
        }
        // Only the four round corners need a mask, which costs as much memory and time as it is large.
        let hole = self.shape(|sink| {
            for (part, radius) in [(inner.inset(-1.0, -1.0), 0.0), (area, radius)] {
                trace_rounded(sink, part, radius);
            }
        });
        let Ok(hole) = hole.and_then(|hole| hole.cast::<ID2D1Geometry>()) else {
            return;
        };
        for x in [inner.x, inner.right() - side] {
            for y in [inner.y, inner.bottom() - side] {
                let corner = Rect::new(x, y, side, side);
                self.masked(corner, 1.0, None, Some(hole.clone()), |canvas| draw(canvas, corner));
            }
        }
    }

    /// Build the reusable mask for a large pane without drawing it or making a window.
    pub fn prepare_shade(&mut self, scale: f32, radius: f32, shade: Shade) {
        if shade.color.a > 0.0 {
            // Softened caps both axes as soon as the middle can be stretched.
            let large = Rect::new(0.0, 0.0, UNLIMITED, UNLIMITED);
            let (soft, _) = Softened::new(large, (radius + shade.grow).max(0.0), shade.blur, scale);
            let had_context = self.aside.is_some();
            self.prepare_mask(soft);
            if !had_context {
                self.aside = None;
            }
        }
    }

    fn prepare_mask(&mut self, soft: Softened) {
        if !self.softened.contains_key(&soft)
            && let Ok(bitmap) = self.soften(soft)
        {
            self.softened.insert(soft, Stamp { bitmap, used: self.frame });
        }
    }

    /// A blurred area as small as it can be, white on nothing.
    fn soften(&mut self, soft: Softened) -> Result<ID2D1Bitmap1> {
        let context = self.beside()?;
        let (width, height) = soft.size();
        let reach = f32::from(soft.reach);
        let core = Rect::new(reach, reach, soft.core.0 as f32 / 4.0, soft.core.1 as f32 / 4.0);
        unsafe {
            let sharp = target(&context, width, height)?;
            let brush = context.CreateSolidColorBrush(&color(Color::rgb(0xFFFFFF)), None)?;
            draw_on(&context, &sharp, || {
                context.FillRoundedRectangle(&rounded(core, soft.radius as f32 / 4.0), &brush);
            })?;
            let blur = context.CreateEffect(&CLSID_D2D1GaussianBlur)?;
            blur.SetInput(0, &sharp, true);
            let spread = D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32;
            blur.SetValue(spread, D2D1_PROPERTY_TYPE_FLOAT, &soft.deviation().to_ne_bytes())?;
            let done = target(&context, width, height)?;
            let blurred = blur.GetOutput()?;
            draw_on(&context, &done, || {
                let copy = D2D1_COMPOSITE_MODE_SOURCE_OVER;
                context.DrawImage(&blurred, None, None, D2D1_INTERPOLATION_MODE_LINEAR, copy);
            })?;
            Ok(done)
        }
    }

    /// A folder or the start mark in a square. Its place is moved to whole pixels, where it is sharpest.
    pub fn emblem(&mut self, emblem: Emblem, area: Rect, opacity: f32) {
        if let Emblem::SignedFolder(tone, sign) = emblem {
            self.emblem(Emblem::Folder(tone), area, opacity);
            self.folder_sign(sign, area, opacity, area.w * self.scale);
            return;
        }
        let side = (area.w * self.scale).round() as u32;
        if side == 0 || opacity <= 0.0 {
            return;
        }
        let key = (emblem, side);
        if !self.emblems.contains_key(&key) {
            let Ok(bitmap) = self.stamp(emblem, side) else {
                return;
            };
            self.emblems.insert(key, Stamp { bitmap, used: 0 });
        }
        let length = side as f32 / self.scale;
        let place = edges(Rect::new(self.snap(area.x), self.snap(area.y), length, length));
        let Some(stamp) = self.emblems.get_mut(&key) else {
            return;
        };
        stamp.used = self.frame;
        let exact = D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR;
        unsafe { self.context.DrawBitmap(&stamp.bitmap, Some(&place), opacity.min(1.0), exact, None, None) };
    }

    pub(crate) fn folder_sign(&mut self, sign: Icon, area: Rect, opacity: f32, pixels: f32) {
        let unit = area.w / emblems::SIDE;
        let length = unit
            * if pixels < 32. {
                52.
            } else if pixels < 64. {
                44.
            } else {
                38.
            };
        let middle = Rect::new(area.x, area.y + 68. * unit, area.w, 36. * unit).centered(length, length);
        self.icon(
            sign,
            middle,
            length
                * if pixels < 32. {
                    0.14
                } else if pixels < 64. {
                    0.1
                } else {
                    0.085
                },
            Color::rgb(0xFFFFFF).alpha(0.96 * opacity),
        );
    }

    fn stamp(&mut self, emblem: Emblem, side: u32) -> Result<ID2D1Bitmap1> {
        let context = self.beside()?;
        let done = target(&context, side, side)?;
        let grow = side as f32 / emblems::SIDE;
        let whole = Matrix3x2 { m11: grow, m22: grow, ..Matrix3x2::default() };
        let mut result = Ok(());
        draw_on(&context, &done, || {
            result = emblem.layers().iter().try_for_each(|layer| self.draw_layer(&context, layer, whole));
            unsafe { context.SetTransform(&Matrix3x2::identity()) };
        })?;
        result.map(|()| done)
    }

    fn draw_layer(&self, context: &ID2D1DeviceContext, layer: &Layer, whole: Matrix3x2) -> Result<()> {
        // Direct2D knows no bounds of a line, so even a line is traced as something to fill.
        let path = self.shape(|sink| trace(layer.path, true, sink))?;
        unsafe {
            let bounds = path.GetBounds(None)?;
            let brush = self.ramp(context, &layer.ramp, bounds, layer.opacity)?;
            context.SetTransform(&layer.place.map_or(whole, |place| placed(place) * whole));
            if let Some(width) = layer.line {
                context.DrawGeometry(&path, &brush, width, &self.round_ends);
                return Ok(());
            }
            let Some(within) = layer.within else {
                context.FillGeometry(&path, &brush, None);
                return Ok(());
            };
            let limit = self.shape(|sink| trace(within, true, sink))?;
            let mut combined = Ok(());
            let inside = self.shape(|sink| {
                combined = path.CombineWithGeometry(&limit, D2D1_COMBINE_MODE_INTERSECT, None, 0.02, sink);
            })?;
            combined?;
            context.FillGeometry(&inside, &brush, None);
        }
        Ok(())
    }

    /// Colours across the bounds of a shape.
    fn ramp(&self, context: &ID2D1DeviceContext, ramp: &Ramp, bounds: D2D_RECT_F, opacity: f32) -> Result<ID2D1Brush> {
        let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: Vector2 { x: ramp.from.0, y: ramp.from.1 },
            endPoint: Vector2 { x: ramp.to.0, y: ramp.to.1 },
        };
        let transform = Matrix3x2 {
            m11: bounds.right - bounds.left,
            m12: 0.0,
            m21: 0.0,
            m22: bounds.bottom - bounds.top,
            m31: bounds.left,
            m32: bounds.top,
        };
        let ink = D2D1_BRUSH_PROPERTIES { opacity, transform };
        let stops = self.stops(&ramp.stops)?;
        unsafe { context.CreateLinearGradientBrush(&ends, Some(&ink), &stops)?.cast() }
    }

    /// The window is in the middle of being drawn when a stamp is missing, so another context makes it.
    fn beside(&mut self) -> Result<ID2D1DeviceContext> {
        if let Some(context) = &self.aside {
            return Ok(context.clone());
        }
        let context = unsafe { self.context.GetDevice()?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)? };
        Ok(self.aside.insert(context).clone())
    }
}

/// Everything that decides how a softened area looks, so that areas of any size share one small stamp. Lengths are
/// pixels of the stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Softened {
    /// Size of the area in quarters.
    core: (u32, u32),
    /// Radius of its corners in quarters.
    radius: u32,
    /// Standard deviation of the blur in 64ths.
    deviation: u32,
    /// How far the blur goes beyond the area.
    reach: u16,
}

/// A part of a stamp and where it goes, along one side.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    from: (f32, f32),
    to: (f32, f32),
}

impl Piece {
    /// The part between two places on the screen.
    fn within(&self, start: f32, end: f32) -> Option<Piece> {
        let to = (self.to.0.max(start), self.to.1.min(end));
        if to.0 >= to.1 {
            return None;
        }
        let grow = (self.from.1 - self.from.0) / (self.to.1 - self.to.0);
        let from = |place: f32| self.from.0 + (place - self.to.0) * grow;
        Some(Piece { from: (from(to.0), from(to.1)), to })
    }
}

impl Softened {
    /// A wide blur has no fine parts, so its stamp gets by with fewer pixels than the screen.
    const FINEST: f32 = 8.0;

    /// Together with the pixels of the stamp that go into one device independent pixel.
    fn new(area: Rect, radius: f32, blur: f32, scale: f32) -> (Softened, f32) {
        let screen = (blur / 2.0 * scale).max(0.01);
        let density = scale * (Softened::FINEST / screen).min(1.0);
        let deviation = screen * density / scale;
        let radius = radius.min(area.w / 2.0).min(area.h / 2.0) * density;
        let reach = (deviation * 3.0).ceil() + 1.0;
        // From here on the middle of the area looks the same however long it is.
        let most = 2.0 * (reach + radius) + 2.0;
        let quarters = |length: f32| ((length * density).min(most) * 4.0).round().max(1.0) as u32;
        let soft = Softened {
            core: (quarters(area.w), quarters(area.h)),
            radius: (radius * 4.0).round() as u32,
            deviation: (deviation * 64.0).round().max(1.0) as u32,
            reach: reach as u16,
        };
        (soft, density)
    }

    fn deviation(&self) -> f32 {
        self.deviation as f32 / 64.0
    }

    fn size(&self) -> (u32, u32) {
        let whole = |core: u32| core.div_ceil(4) + 2 * u32::from(self.reach);
        (whole(self.core.0), whole(self.core.1))
    }
}

/// Both ends of a stamp keep their size, and what is between them is stretched.
fn pieces(core: u32, reach: u16, start: f32, length: f32, density: f32) -> Vec<Piece> {
    let stamp = core as f32 / 4.0 + 2.0 * f32::from(reach);
    let end = start + length;
    if length * density <= stamp + 1.0 {
        return vec![Piece { from: (0.0, stamp), to: (start, end) }];
    }
    let kept = (stamp / 2.0 - 0.5).floor();
    let (first, last) = (start + kept / density, end - kept / density);
    vec![
        Piece { from: (0.0, kept), to: (start, first) },
        Piece { from: (kept, stamp - kept), to: (first, last) },
        Piece { from: (stamp - kept, stamp), to: (last, end) },
    ]
}

/// Grows, turns and moves a path to its place.
fn placed(place: Place) -> Matrix3x2 {
    let (sine, cosine) = place.turn.to_radians().sin_cos();
    let (across, down) = place.grow;
    Matrix3x2 { m11: across * cosine, m12: across * sine, m21: -down * sine, m22: down * cosine, m31: place.x, m32: place.y }
}

/// Adds an area with round corners as one figure.
fn trace_rounded(sink: &ID2D1GeometrySink, area: Rect, radius: f32) {
    let radius = radius.min(area.w / 2.0).min(area.h / 2.0).max(0.0);
    let (left, right) = (area.x + radius, area.right() - radius);
    let (top, bottom) = (area.y + radius, area.bottom() - radius);
    let point = |x, y| Vector2 { x, y };
    let arc = |point| D2D1_ARC_SEGMENT {
        point,
        size: D2D_SIZE_F { width: radius, height: radius },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    unsafe {
        sink.BeginFigure(point(left, area.y), D2D1_FIGURE_BEGIN_FILLED);
        for (line, round) in [
            (point(right, area.y), point(area.right(), top)),
            (point(area.right(), bottom), point(right, area.bottom())),
            (point(left, area.bottom()), point(area.x, bottom)),
            (point(area.x, top), point(left, area.y)),
        ] {
            sink.AddLine(line);
            sink.AddArc(&arc(round));
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    }
}

fn target(context: &ID2D1DeviceContext, width: u32, height: u32) -> Result<ID2D1Bitmap1> {
    let about = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: PIXELS,
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
        ..Default::default()
    };
    unsafe { context.CreateBitmap(D2D_SIZE_U { width, height }, None, 0, &about) }
}

/// Draws on an empty bitmap.
fn draw_on(context: &ID2D1DeviceContext, bitmap: &ID2D1Bitmap1, draw: impl FnOnce()) -> Result<()> {
    unsafe {
        context.SetTarget(bitmap);
        context.BeginDraw();
        context.Clear(Some(&D2D1_COLOR_F::default()));
        draw();
        let drawn = context.EndDraw(None, None);
        context.SetTarget(None);
        drawn
    }
}

/// A blurred copy of a part of the picture, the ground of glass that floats above it.
pub struct Frost(ID2D1ImageBrush);

fn bitmap(context: &ID2D1DeviceContext, pixels: &[u8], width: u32, height: u32) -> Result<ID2D1Bitmap1> {
    let about = D2D1_BITMAP_PROPERTIES1 { pixelFormat: PIXELS, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
    unsafe { context.CreateBitmap(D2D_SIZE_U { width, height }, Some(pixels.as_ptr().cast()), width * 4, &about) }
}

/// Black and white dots of different strength, in a tile that repeats.
fn grain(context: &ID2D1DeviceContext) -> Result<ID2D1BitmapBrush1> {
    const SIDE: u32 = 128;
    let mut seed = 0x9E37_79B9u32;
    let dots = (0..SIDE * SIDE).flat_map(|_| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let strength = (seed >> 24) as u8;
        let shade = if seed & 1 == 0 { 0 } else { strength };
        [shade, shade, shade, strength]
    });
    let tile = bitmap(context, &dots.collect::<Vec<u8>>(), SIDE, SIDE)?;
    let repeated = D2D1_BITMAP_BRUSH_PROPERTIES1 {
        extendModeX: D2D1_EXTEND_MODE_WRAP,
        extendModeY: D2D1_EXTEND_MODE_WRAP,
        interpolationMode: D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    };
    unsafe { context.CreateBitmapBrush(&tile, Some(&repeated), None) }
}

/// Text.
impl Canvas {
    /// One line in the middle of the area. Returns true when it had to be cut.
    pub fn text(&mut self, text: &str, area: Rect, style: Style, value: Color) -> bool {
        if text.is_empty() || area.w <= 1.0 {
            return false;
        }
        let Some(layout) = self.layout(text, style, area.w, false) else {
            return false;
        };
        let top = area.y + (area.h - style.line_height()) / 2.0;
        self.draw_layout(&layout, Point { x: area.x, y: top }, value);
        layout.cut
    }

    /// A single measured line, shared across widths whenever it fits. Returns its uncut width.
    pub fn label(&mut self, text: &str, area: Rect, style: Style, value: Color) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let Some(line) = self.layout(text, style.measured(), UNLIMITED, false) else {
            return 0.0;
        };
        if line.width > area.w {
            self.text(text, area, style, value);
        } else {
            let x = match style.align {
                Align::Left => area.x,
                Align::Right => area.right() - line.width,
                Align::Center => area.center().x - line.width / 2.0,
            };
            let y = area.y + (area.h - style.line_height()) / 2.0;
            self.draw_layout(&line, Point { x, y }, value);
        }
        line.width
    }

    /// Several lines from the top of the area. Returns their height.
    pub fn paragraph(&mut self, text: &str, area: Rect, style: Style, value: Color) -> f32 {
        let Some(layout) = self.layout(text, style, area.w, true) else {
            return 0.0;
        };
        self.draw_layout(&layout, Point { x: area.x, y: area.y }, value);
        layout.height
    }

    pub fn paragraph_height(&mut self, text: &str, width: f32, style: Style) -> f32 {
        self.layout(text, style, width, true).map_or(0.0, |layout| layout.height)
    }

    pub fn width(&mut self, text: &str, style: Style) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        self.layout(text, style.measured(), UNLIMITED, false).map_or(0.0, |layout| layout.width)
    }

    /// Adds up the widths of single characters. Quick enough for thousands of names.
    pub fn rough_width(&mut self, text: &str, style: Style) -> f32 {
        composed(text).chars().map(|letter| self.advance(letter, style)).sum()
    }

    /// Thousands of names in one column use the same style. Look up the common advances
    /// just once, keeping the same order of additions as rough_width.
    pub fn rough_widths(&mut self, style: Style) -> impl FnMut(&str) -> f32 + '_ {
        let mut widths = [None; 130];
        move |text| {
            composed(text)
                .chars()
                .map(|letter| {
                    let index = match letter {
                        '\0'..='\x7f' => letter as usize,
                        '가'..='힣' => 128,
                        '\u{4E00}'..='\u{9FFF}' => 129,
                        _ => return self.advance(letter, style),
                    };
                    *widths[index].get_or_insert_with(|| self.advance(letter, style))
                })
                .sum()
        }
    }

    /// The width of one character.
    pub fn advance(&mut self, letter: char, style: Style) -> f32 {
        // All syllables are as wide as each other, and so are all Chinese characters.
        let alike = match letter {
            '가'..='힣' => '가',
            '\u{4E00}'..='\u{9FFF}' => '\u{4E00}',
            _ => letter,
        };
        let font = (style.fixed, style.titled);
        let key = (alike, style.size.to_bits(), style.weight, font, style.tabular, style.tracking.to_bits());
        if let Some(advance) = self.advances.get(&key) {
            return *advance;
        }
        if letter.is_ascii_graphic() {
            // All of them together take no longer than one. The spaces keep them from joining each other.
            let letters: String = ('!'..='~').flat_map(|letter| [letter, ' ']).collect();
            let stops = self.stops_of(&letters, style);
            for (letter, around) in ('!'..='~').zip(stops.windows(2).step_by(2)) {
                self.advances.insert((letter, key.1, key.2, key.3, key.4, key.5), around[1].1 - around[0].1);
            }
            if let Some(advance) = self.advances.get(&key) {
                return *advance;
            }
        }
        let advance = self.width(alike.encode_utf8(&mut [0; 4]), style);
        self.advances.insert(key, advance);
        advance
    }

    /// Horizontal position in front of every character and behind the last one, with byte indexes.
    pub fn stops_of(&mut self, text: &str, style: Style) -> Vec<(usize, f32)> {
        let mut stops = vec![(0, 0.0)];
        let Some(layout) = self.layout(text, style.measured(), UNLIMITED, false) else {
            return stops;
        };
        let mut position = 0;
        let mut last = 0.0f32;
        for (index, letter) in text.char_indices() {
            position += letter.len_utf16() as u32;
            let (mut x, mut y) = (0.0, 0.0);
            let mut metrics = DWRITE_HIT_TEST_METRICS::default();
            if unsafe { layout.inner.HitTestTextPosition(position, false, &mut x, &mut y, &mut metrics) }.is_ok() {
                last = last.max(x);
            }
            stops.push((index + letter.len_utf8(), last));
        }
        stops
    }

    fn draw_layout(&self, layout: &Layout, at: Point, value: Color) {
        unsafe {
            self.context.DrawTextLayout(
                Vector2 { x: at.x, y: self.snap(at.y) },
                &layout.inner,
                self.paint(value),
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    fn layout(&mut self, text: &str, style: Style, width: f32, wrap: bool) -> Option<Rc<Layout>> {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        (style.size.to_bits(), style.weight, style.align, style.keep, style.fixed, style.tabular).hash(&mut hasher);
        (width.to_bits(), wrap, style.tracking.to_bits(), style.titled).hash(&mut hasher);
        let key = hasher.finish();
        if let Some(layout) = self.layouts.get(&key)
            && *layout.text == *text
        {
            layout.used.set(self.frame);
            return Some(layout.clone());
        }
        let layout = Rc::new(self.build(text, style, width, wrap)?);
        if self.layouts.len() < MAX_LAYOUTS {
            self.layouts.insert(key, layout.clone());
        }
        Some(layout)
    }

    fn build(&mut self, text: &str, style: Style, width: f32, wrap: bool) -> Option<Layout> {
        let ends = style.keep == Keep::Ends && !wrap;
        // Letters next to each other are sometimes narrower than one by one.
        if !ends || self.rough_width(text, style) <= width * 1.02 + 1.0 {
            let whole = self.build_layout(text, style, width, wrap).ok()?;
            if !ends || !whole.cut {
                return Some(whole);
            }
        }
        match self.build_ends(text, style, width) {
            Some(short) => Some(Layout { text: text.into(), cut: true, ..short }),
            None => self.build_layout(text, style, width, wrap).ok(),
        }
    }

    /// The start and the end of a line that is too long, with a sign for what is missing between them.
    fn build_ends(&mut self, text: &str, style: Style, width: f32) -> Option<Layout> {
        let letters: Vec<char> = composed(text).chars().collect();
        let widths: Vec<f32> = letters.iter().map(|letter| self.advance(*letter, style)).collect();
        let mut room = width - self.advance('…', style);
        for _ in 0..4 {
            let (head, tail) = ends(&letters, &widths, room);
            if head == 0 || tail == 0 {
                break;
            }
            let head: String = letters[..head].iter().collect();
            let tail: String = letters[letters.len() - tail..].iter().collect();
            let short = format!("{}…{}", head.trim_end(), tail.trim_start());
            // Letters next to each other are sometimes wider than one by one, too.
            let over = self.width(&short, style) - width;
            if over <= 0.0 {
                return self.build_layout(&short, style, width, false).ok().filter(|layout| !layout.cut);
            }
            room -= over + 0.5;
        }
        None
    }

    /// Digits beside Korean letters are shaped with these, and there the font does not widen them. Tells the place of
    /// each and the room it lacks to be as wide as the others.
    fn narrow_digits(&mut self, text: &str, style: Style) -> Vec<(u32, f32)> {
        let is_korean = |letter: char| matches!(letter, '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '가'..='힣');
        if !style.tabular || text.is_ascii() {
            return Vec::new();
        }
        // Signs and digits belong to the letters in front of them, at the start to the ones behind.
        let mut beside = text.chars().find(|letter| letter.is_alphabetic()).is_some_and(is_korean);
        let (mut place, mut narrow) = (0, Vec::new());
        for letter in text.chars() {
            if letter.is_alphabetic() {
                beside = is_korean(letter);
            } else if beside && letter.is_ascii_digit() {
                let lacks = self.advance(letter, style) - self.advance(letter, Style { tabular: false, ..style });
                if lacks.abs() > 0.01 {
                    narrow.push((place, lacks));
                }
            }
            place += letter.len_utf16() as u32;
        }
        narrow
    }

    fn build_layout(&mut self, text: &str, style: Style, width: f32, wrap: bool) -> Result<Layout> {
        let format = self.format(style)?;
        let narrow = self.narrow_digits(&composed(text), style);
        let letters: Vec<u16> = composed(text).encode_utf16().collect();
        unsafe {
            let inner = self.device.dwrite.CreateTextLayout(&letters, &format.format, width.max(1.0), UNLIMITED)?;
            inner.SetTextAlignment(match style.align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            let whole = DWRITE_TEXT_RANGE { startPosition: 0, length: letters.len() as u32 };
            if style.tabular {
                inner.SetTypography(&self.figures, whole)?;
            }
            if style.tracking != 0.0 {
                inner.cast::<IDWriteTextLayout1>()?.SetCharacterSpacing(0.0, style.tracking * style.size, 0.0, whole)?;
            }
            for (digit, lacks) in narrow {
                let place = DWRITE_TEXT_RANGE { startPosition: digit, length: 1 };
                let behind = style.tracking * style.size + lacks / 2.0;
                inner.cast::<IDWriteTextLayout1>()?.SetCharacterSpacing(lacks / 2.0, behind, 0.0, place)?;
            }
            if wrap {
                inner.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            } else {
                let by_letters =
                    DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                inner.SetTrimming(&by_letters, &format.ellipsis)?;
            }
            let mut metrics = DWRITE_TEXT_METRICS::default();
            inner.GetMetrics(&mut metrics)?;
            let mut lines = [DWRITE_LINE_METRICS::default(); 1];
            let mut count = 0;
            let cut = !wrap && inner.GetLineMetrics(Some(&mut lines), &mut count).is_ok() && lines[0].isTrimmed.as_bool();
            Ok(Layout {
                text: text.into(),
                inner,
                width: metrics.widthIncludingTrailingWhitespace,
                height: metrics.height,
                cut,
                used: Cell::new(self.frame),
            })
        }
    }

    fn format(&mut self, style: Style) -> Result<Rc<Format>> {
        let title = self.title.as_deref().filter(|_| style.titled);
        let key = (style.size.to_bits(), style.weight, style.fixed, title.is_some());
        if let Some(format) = self.formats.get(&key) {
            return Ok(format.clone());
        }
        let korean = self.language == trellis_words::Language::Korean;
        let brought = title.or(self.brought.as_deref().filter(|_| korean && !style.fixed));
        let family = match brought {
            Some(fonts) => fonts.family(),
            None if style.fixed => &self.fixed_family,
            None => &self.family,
        };
        let format = unsafe {
            let format = self.device.dwrite.CreateTextFormat(
                family,
                brought.map(Fonts::collection),
                DWRITE_FONT_WEIGHT(style.weight as i32),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                style.size,
                if korean { w!("ko-KR") } else { w!("en-US") },
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, style.size * LINE, style.size * BASELINE)?;
            let ellipsis = self.device.dwrite.CreateEllipsisTrimmingSign(&format)?;
            Rc::new(Format { format, ellipsis })
        };
        self.formats.insert(key, format.clone());
        Ok(format)
    }
}

/// The first two are the same font.
const KOREAN: [&str; 4] = ["Pretendard", "Pretendard Variable", "Noto Sans KR", "Malgun Gothic"];

fn ui_font(dwrite: &IDWriteFactory3, language: trellis_words::Language) -> HSTRING {
    if language == trellis_words::Language::Korean {
        first_font(dwrite, &KOREAN)
    } else {
        first_font(dwrite, &["Segoe UI Variable Text", "Segoe UI"])
    }
}

fn first_font(dwrite: &IDWriteFactory3, names: &[&str]) -> HSTRING {
    let factory: &IDWriteFactory = dwrite;
    let mut fonts = None;
    unsafe {
        if factory.GetSystemFontCollection(&mut fonts, false).is_ok()
            && let Some(fonts) = fonts
        {
            for name in names {
                let (mut index, mut exists) = (0, BOOL::default());
                let name = HSTRING::from(*name);
                if fonts.FindFamilyName(&name, &mut index, &mut exists).is_ok() && exists.as_bool() {
                    return name;
                }
            }
        }
    }
    HSTRING::from("Segoe UI")
}

/// How many letters of a line stay at its start and at its end when the middle is left out, given the width of each.
/// The end gets the smaller part, or as much as the ending of a file name needs.
fn ends(letters: &[char], widths: &[f32], room: f32) -> (usize, usize) {
    let dot = letters.iter().rposition(|letter| *letter == '.').filter(|dot| *dot > 0 && letters.len() - dot <= 9);
    let ending: f32 = dot.map_or(0.0, |dot| widths[dot..].iter().sum());
    let part = if ending <= room * 0.7 { ending.max(room * 0.4) } else { room * 0.4 };
    let count = |widths: &mut dyn Iterator<Item = &f32>, room: f32| {
        let mut taken = 0.0;
        widths
            .take_while(|width| {
                taken += **width;
                taken <= room + 0.01
            })
            .count()
    };
    let mut tail = count(&mut widths.iter().rev(), part);
    // A sign without a width belongs to the letter in front of it.
    while tail > 0 && widths[letters.len() - tail] == 0.0 {
        tail -= 1;
    }
    let (start, end) = widths.split_at(letters.len() - tail);
    (count(&mut start.iter(), room - end.iter().sum::<f32>()), tail)
}

/// Names from macOS store Hangul and accents in pieces. Puts them together for display.
pub fn composed(text: &str) -> Cow<'_, str> {
    let in_pieces = text.chars().any(|letter| {
        matches!(letter,
            '\u{0300}'..='\u{036F}' | '\u{1100}'..='\u{11FF}' | '\u{3099}'..='\u{309A}'
            | '\u{A960}'..='\u{A97F}' | '\u{D7B0}'..='\u{D7FF}')
    });
    if !in_pieces {
        return Cow::Borrowed(text);
    }
    let letters: Vec<u16> = text.encode_utf16().collect();
    let mut whole = vec![0u16; letters.len() + 16];
    let length = unsafe { NormalizeString(NormalizationC, &letters, Some(&mut whole)) };
    if length <= 0 {
        return Cow::Borrowed(text);
    }
    Cow::Owned(String::from_utf16_lossy(&whole[..length as usize]))
}

/// Turns SVG path data with absolute commands into a Direct2D figure.
fn trace(data: &str, filled: bool, sink: &ID2D1GeometrySink) {
    let mut numbers = Vec::new();
    let mut command = ' ';
    let mut at = Vector2 { x: 0.0, y: 0.0 };
    let mut open = false;
    let begin = if filled { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW };
    let mut run = |command: char, numbers: &[f32]| unsafe {
        let end = |count: usize| Vector2 { x: numbers[count - 2], y: numbers[count - 1] };
        match command {
            'M' => {
                if open {
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                }
                at = end(2);
                sink.BeginFigure(at, begin);
                open = true;
            }
            'L' => {
                at = end(2);
                sink.AddLine(at);
            }
            'H' => {
                at.x = numbers[0];
                sink.AddLine(at);
            }
            'V' => {
                at.y = numbers[0];
                sink.AddLine(at);
            }
            'Q' => {
                at = end(4);
                sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: end(2), point2: at });
            }
            'C' => {
                at = end(6);
                sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: end(2), point2: end(4), point3: at });
            }
            'A' => {
                at = end(7);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: at,
                    size: D2D_SIZE_F { width: numbers[0], height: numbers[1] },
                    rotationAngle: numbers[2],
                    arcSize: if numbers[3] != 0.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
                    sweepDirection: if numbers[4] != 0.0 {
                        D2D1_SWEEP_DIRECTION_CLOCKWISE
                    } else {
                        D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
                    },
                });
            }
            'Z' => {
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                open = false;
            }
            _ => {}
        }
    };
    for word in data.split([' ', ',', '\n']).filter(|word| !word.is_empty()) {
        let mut rest = word;
        if let Some(letter) = word.chars().next().filter(char::is_ascii_alphabetic) {
            command = letter;
            numbers.clear();
            rest = &word[1..];
        }
        if let Ok(number) = rest.parse::<f32>() {
            numbers.push(number);
        }
        let needed = match command {
            'M' | 'L' => 2,
            'H' | 'V' => 1,
            'Q' => 4,
            'C' => 6,
            'A' => 7,
            _ => 0,
        };
        if numbers.len() == needed {
            run(command, &numbers);
            numbers.clear();
        }
    }
    if open {
        unsafe { sink.EndFigure(D2D1_FIGURE_END_OPEN) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_widths_match_individual_measurements() {
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let style = Style::new(14.0, Weight::Bold);
        let names = ["한글 1.txt", "한글 11.txt", "한글 🙂", "植物の葉", "café", "é", "한글 1.txt"];
        let widths = names.map(|name| canvas.rough_width(name, style));
        assert_eq!(names.map(canvas.rough_widths(style)), widths);
    }

    #[test]
    fn replacing_a_preview_keeps_only_the_pictures_still_in_use() {
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let picture = || Arc::new(Picture { width: 32, height: 24, pixels: vec![0; 32 * 24 * 4] });
        let icon = picture();
        let first = canvas.held(&icon).unwrap();
        for _ in 0..16 {
            canvas.begin(1.5);
            let preview = picture();
            canvas.held(&preview).unwrap();
            assert_eq!(canvas.pictures.len(), 2);
        }
        canvas.begin(1.5);
        assert_eq!(canvas.pictures.len(), 1);
        assert_eq!(first, canvas.held(&icon).unwrap());
    }

    #[test]
    fn every_layer_of_an_emblem_has_room_for_its_colours() {
        let canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let places = emblems::Location::ALL.map(|place| Emblem::Location(place, emblems::Tone::Jade));
        let badges = emblems::Badge::TOOLS
            .into_iter()
            .chain(emblems::Badge::DEVICES)
            .chain(emblems::Badge::FILES)
            .map(|badge| Emblem::Badge(badge, badge.tone()));
        for emblem in
            emblems::Tone::ALL.map(Emblem::Folder).into_iter().chain([Emblem::Mark, Emblem::MarkDusk]).chain(places).chain(badges)
        {
            for layer in emblem.layers() {
                let path = canvas.shape(|sink| trace(layer.path, true, sink)).unwrap();
                let bounds = unsafe { path.GetBounds(None) }.unwrap();
                assert!(bounds.right - bounds.left > 1.0 && bounds.bottom - bounds.top > 1.0, "{}", layer.path);
                assert!(layer.place.is_some() || (bounds.left >= 0.0 && bounds.right <= emblems::SIDE));
            }
        }
    }

    #[test]
    fn digits_beside_korean_letters_are_as_wide_as_each_other() {
        let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
        let style = Style::new(14.0, Weight::Regular).tracked(-0.012).tabular();
        let [ones, eights] = ["1월 11일 1:11", "8월 88일 8:88"].map(|text| canvas.width(text, style));
        assert!((ones - eights).abs() < 0.1, "{ones} {eights}");
    }

    #[test]
    fn a_soft_stamp_is_small_and_covers_the_whole_length() {
        let screen = Rect::new(0.0, 0.0, 3840.0, 2160.0);
        let (soft, density) = Softened::new(screen, 10.0, 64.0, 2.0);
        assert!(soft.size().0 <= 128 && soft.size().1 <= 128);
        // A larger area takes the same stamp.
        assert_eq!(Softened::new(Rect::new(9.0, 9.0, 900.0, 700.0), 10.0, 64.0, 2.0).0, soft);
        let reach = f32::from(soft.reach) / density;
        let found = pieces(soft.core.0, soft.reach, -reach, screen.w + reach * 2.0, density);
        assert_eq!((found[0].to.0, found[2].to.1), (-reach, screen.w + reach));
        assert!(found.windows(2).all(|pair| pair[0].to.1 == pair[1].to.0 && pair[0].from.1 == pair[1].from.0));
        // The ends keep their size.
        assert!(((found[0].to.1 - found[0].to.0) * density - found[0].from.1).abs() < 0.001);
        let half = Piece { from: (10.0, 20.0), to: (100.0, 200.0) }.within(150.0, 500.0);
        assert_eq!(half, Some(Piece { from: (15.0, 20.0), to: (150.0, 200.0) }));
        assert_eq!(found[0].within(5000.0, 6000.0), None);
        let (small, density) = Softened::new(Rect::new(0.0, 0.0, 14.0, 14.0), 7.0, 5.0, 2.0);
        let reach = f32::from(small.reach) / density;
        assert_eq!(pieces(small.core.0, small.reach, 0.0, 14.0 + reach * 2.0, density).len(), 1);
    }

    #[test]
    fn hangul_in_pieces_is_put_together() {
        assert_eq!(composed("\u{1100}\u{116A}\u{1109}\u{1175}\u{11AF}.jpg"), "과실.jpg");
        assert!(matches!(composed("과실.jpg"), Cow::Borrowed(_)));
    }

    #[test]
    fn both_ends_of_a_long_name_stay() {
        let cut = |name: &str, room: f32| {
            let letters: Vec<char> = name.chars().collect();
            let widths: Vec<f32> = letters.iter().map(|letter| if *letter == '\u{FE0F}' { 0.0 } else { 10.0 }).collect();
            let (head, tail) = ends(&letters, &widths, room);
            (letters[..head].iter().collect::<String>(), letters[letters.len() - tail..].iter().collect::<String>())
        };
        let both = |head: &str, tail: &str| (head.to_owned(), tail.to_owned());
        assert_eq!(cut("기공 전도도 분석 v12.docx", 100.0), both("기공 전도", ".docx"));
        assert_eq!(cut("기공 전도도 분석 v12.docx", 150.0), both("기공 전도도 분석", "2.docx"));
        assert_eq!(cut("amd64_windows_9818_c8366", 100.0), both("amd64_", "8366"));
        // An ending longer than the room does not push the start away.
        assert_eq!(cut("사진 목록.markdown", 60.0), both("사진 목", "wn"));
        assert_eq!(cut("연구 노트 ❤\u{FE0F}", 40.0), both("연구 ", "❤\u{FE0F}"));
        assert_eq!(cut("연구", 5.0), both("", ""));
    }
}
