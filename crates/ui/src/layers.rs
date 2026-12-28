//! Parts of a window that Windows moves by itself, on the graphics card and without this thread. A layer also knows
//! where it is at every moment, so the same screen can be painted into a picture without any window.

use crate::canvas::Canvas;
use crate::geometry::{Color, Point, Rect};
use crate::graphics::Device;
use crate::motion::Curve;
use std::cell::{Cell, OnceCell, RefCell};
use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use trellis_files::api::Picture;
use windows::Foundation::TimeSpan;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorInterop};
use windows::Win32::System::WinRT::IActivationFactory;
use windows::core::{HSTRING, Interface, Result, h};
use windows_numerics::{Matrix3x2, Vector2, Vector3};

thread_local! {
    static AHEAD: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

/// The time by which layers move. It is the usual one, except for pictures that do not want to wait.
pub fn now() -> Instant {
    Instant::now() + AHEAD.get()
}

/// Lets time pass at once. Only for a [Stage::without_window], because Windows does not follow.
pub fn pass(time: Duration) {
    AHEAD.set(AHEAD.get() + time);
}

/// How something goes to its new place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub time: Duration,
    pub delay: Duration,
    pub curve: Curve,
    /// Begins anew whenever it ends.
    pub again: bool,
}

impl Motion {
    pub const AT_ONCE: Motion = Motion::new(0, Curve::STEADY);

    pub const fn new(milliseconds: u64, curve: Curve) -> Motion {
        Motion { time: Duration::from_millis(milliseconds), delay: Duration::ZERO, curve, again: false }
    }

    pub const fn after(self, milliseconds: u64) -> Motion {
        Motion { delay: Duration::from_millis(milliseconds), ..self }
    }

    pub const fn forever(self) -> Motion {
        Motion { again: true, ..self }
    }
}

/// A number on its way.
#[derive(Clone)]
struct Track {
    from: f32,
    to: f32,
    start: Option<Instant>,
    motion: Motion,
    /// Windows still has an animation that holds the value.
    held: bool,
}

impl Track {
    fn still(value: f32) -> Track {
        Track { from: value, to: value, start: None, motion: Motion::AT_ONCE, held: false }
    }

    fn go(&mut self, to: f32, now: Instant, motion: Motion) {
        let from = self.at(now);
        let moves = !motion.time.is_zero();
        *self = Track { from, to, start: moves.then_some(now), motion, held: self.held || moves };
    }

    fn at(&self, now: Instant) -> f32 {
        let Some(start) = self.start else { return self.to };
        let since = now.saturating_duration_since(start);
        let Some(since) = since.checked_sub(self.motion.delay) else { return self.from };
        let mut part = since.as_secs_f32() / self.motion.time.as_secs_f32();
        if self.motion.again {
            part = part.fract();
        } else if part >= 1.0 {
            return self.to;
        }
        self.from + (self.to - self.from) * self.motion.curve.at(part)
    }
}

/// What Windows composition has for this thread. It lives as long as the thread.
struct Works {
    compositor: Compositor,
    /// Belongs to one Direct2D device and is made anew with the next one.
    graphics: RefCell<Option<(ID2D1Device, CompositionGraphicsDevice)>>,
}

thread_local! {
    static WORKS: OnceCell<ManuallyDrop<Works>> = const { OnceCell::new() };
}

/// The compositor all windows of this thread share.
pub(crate) fn compositor() -> Result<Compositor> {
    crate::graphics::ensure_queue()?;
    WORKS.with(|works| {
        if let Some(works) = works.get() {
            return Ok(works.compositor.clone());
        }
        // A process-wide activation factory can outlive the last COM apartment.
        // Acquire it once per window thread and keep only that thread's compositor.
        let factory = windows_core::factory::<Compositor, IActivationFactory>()?;
        let compositor: Compositor = unsafe { factory.ActivateInstance()? }.cast()?;
        let _ = works.set(ManuallyDrop::new(Works { compositor: compositor.clone(), graphics: RefCell::default() }));
        Ok(compositor)
    })
}

fn graphics(device: &Device) -> Result<CompositionGraphicsDevice> {
    let compositor = compositor()?;
    let own = unsafe { device.context.GetDevice()? };
    WORKS.with(|works| {
        let mut kept = works.get().map(|works| works.graphics.borrow_mut());
        if let Some(Some((known, graphics))) = kept.as_deref()
            && known.as_raw() == own.as_raw()
        {
            return Ok(graphics.clone());
        }
        let made = unsafe { compositor.cast::<ICompositorInterop>()?.CreateGraphicsDevice(&own)? };
        if let Some(kept) = &mut kept {
            **kept = Some((own, made.clone()));
        }
        Ok(made)
    })
}

/// Lets go of what belongs to a lost device.
pub fn forget_device() {
    WORKS.with(|works| {
        if let Some(works) = works.get() {
            works.graphics.borrow_mut().take();
        }
    });
}

/// The look of a ring. It is placed by its middle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ring {
    pub radius: f32,
    /// The largest radius it will get.
    pub most: f32,
    pub width: f32,
    pub color: Color,
    pub fill: Option<Color>,
    /// Length of a dash and of the space behind it, both as a part of the width.
    pub dashes: Option<(f32, f32)>,
}

impl Ring {
    pub const fn new(radius: f32, width: f32, color: Color) -> Ring {
        Ring { radius, most: radius, width, color, fill: None, dashes: None }
    }

    fn room(&self) -> f32 {
        self.most + self.width / 2.0 + 1.0
    }
}

enum Kind {
    Group,
    Image { bitmap: RefCell<Option<ID2D1Bitmap1>>, surface: RefCell<Option<CompositionDrawingSurface>> },
    Ring(Ring, Option<CompositionEllipseGeometry>),
    Plate { radius: f32, stroke: f32, color: Color, geometry: Option<CompositionRoundedRectangleGeometry> },
}

/// Everything that can move.
struct Tracks {
    x: Track,
    y: Track,
    opacity: Track,
    scale: Track,
    turn: Track,
    width: Track,
    height: Track,
    radius: Track,
    part: Track,
    clip: Option<[Track; 4]>,
}

struct Node {
    kind: Kind,
    /// Pixels in a unit of length, for the parts of a window that are measured in pixels.
    unit: Cell<f32>,
    /// Stays where it is when the layer is scaled or turned.
    center: Cell<Point>,
    visual: Option<ContainerVisual>,
    clip: RefCell<Option<InsetClip>>,
    tracks: RefCell<Tracks>,
    children: RefCell<Vec<Layer>>,
}

/// A part of a window with a place, an opacity and a size of its own. Copies name the same part.
#[derive(Clone)]
pub struct Layer(Rc<Node>);

impl Layer {
    fn new(kind: Kind, visual: Option<ContainerVisual>, size: (f32, f32)) -> Layer {
        let still = Track::still;
        let radius = if let Kind::Ring(ring, _) = &kind { ring.radius } else { 0.0 };
        let tracks = Tracks {
            x: still(0.0),
            y: still(0.0),
            opacity: still(1.0),
            scale: still(1.0),
            turn: still(0.0),
            width: still(size.0),
            height: still(size.1),
            radius: still(radius),
            part: still(1.0),
            clip: None,
        };
        let layer = Layer(Rc::new(Node {
            kind,
            unit: Cell::new(1.0),
            center: Cell::default(),
            visual,
            clip: RefCell::default(),
            tracks: RefCell::new(tracks),
            children: RefCell::default(),
        }));
        layer.turn_about(Point { x: size.0 / 2.0, y: size.1 / 2.0 });
        layer
    }

    /// Wraps a part of a window that is there already.
    pub(crate) fn of(visual: ContainerVisual) -> Layer {
        Layer::new(Kind::Group, Some(visual), (0.0, 0.0))
    }

    pub fn is_same(&self, other: &Layer) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// Puts another layer on top of those that are in this one.
    pub fn add(&self, layer: &Layer) {
        if let (Some(own), Some(new)) = (&self.0.visual, &layer.0.visual) {
            let _ = own.Children().and_then(|children| children.InsertAtTop(new));
        }
        self.0.children.borrow_mut().push(layer.clone());
    }

    pub fn remove(&self, layer: &Layer) {
        if let (Some(own), Some(old)) = (&self.0.visual, &layer.0.visual) {
            let _ = own.Children().and_then(|children| children.Remove(old));
        }
        self.0.children.borrow_mut().retain(|known| !known.is_same(layer));
    }

    pub fn clear(&self) {
        for layer in self.0.children.take() {
            if let (Some(own), Some(old)) = (&self.0.visual, &layer.0.visual) {
                let _ = own.Children().and_then(|children| children.Remove(old));
            }
        }
    }

    /// The place that stays where it is when the layer is scaled or turned. In the middle when nothing is said.
    pub fn turn_about(&self, center: Point) {
        self.0.center.set(center);
        if let Some(visual) = &self.0.visual {
            let unit = self.0.unit.get();
            let _ = visual.SetCenterPoint(Vector3 { x: center.x * unit, y: center.y * unit, z: 0.0 });
        }
    }

    pub fn move_to(&self, place: Point, motion: Motion) {
        let now = self::now();
        let mut tracks = self.0.tracks.borrow_mut();
        tracks.x.go(place.x, now, motion);
        tracks.y.go(place.y, now, motion);
        // A ring is placed by its middle, its picture by the corner.
        let (back, unit) = (self.middle(), self.0.unit.get());
        let Some(visual) = &self.0.visual else { return };
        let Tracks { x, y, .. } = &mut *tracks;
        give(visual, [(h!("Offset.X"), x), (h!("Offset.Y"), y)], -back, unit, |[x, y]| {
            visual.SetOffset(Vector3 { x, y, z: 0.0 })
        });
    }

    pub fn fade_to(&self, opacity: f32, motion: Motion) {
        let mut tracks = self.0.tracks.borrow_mut();
        tracks.opacity.go(opacity, self::now(), motion);
        if let Some(visual) = &self.0.visual {
            give(visual, [(h!("Opacity"), &mut tracks.opacity)], 0.0, 1.0, |[opacity]| visual.SetOpacity(opacity));
        }
    }

    pub fn scale_to(&self, scale: f32, motion: Motion) {
        let mut tracks = self.0.tracks.borrow_mut();
        tracks.scale.go(scale, self::now(), motion);
        if let Some(visual) = &self.0.visual {
            let mut other = tracks.scale.clone();
            give(visual, [(h!("Scale.X"), &mut tracks.scale), (h!("Scale.Y"), &mut other)], 0.0, 1.0, |[x, y]| {
                visual.SetScale(Vector3 { x, y, z: 1.0 })
            });
        }
    }

    /// Turns to an angle in degrees.
    pub fn turn_to(&self, angle: f32, motion: Motion) {
        let mut tracks = self.0.tracks.borrow_mut();
        tracks.turn.go(angle, self::now(), motion);
        if let Some(visual) = &self.0.visual {
            give(visual, [(h!("RotationAngleInDegrees"), &mut tracks.turn)], 0.0, 1.0, |[angle]| {
                visual.SetRotationAngleInDegrees(angle)
            });
        }
    }

    /// Changes the size of a plate or of a picture, whose pixels are stretched.
    pub fn size_to(&self, width: f32, height: f32, motion: Motion) {
        let now = self::now();
        let mut tracks = self.0.tracks.borrow_mut();
        tracks.width.go(width, now, motion);
        tracks.height.go(height, now, motion);
        let Tracks { width, height, .. } = &mut *tracks;
        let names = [h!("Size.X"), h!("Size.Y")];
        if let Kind::Plate { stroke, geometry: Some(geometry), .. } = &self.0.kind {
            let (mut width, mut height) = (width.clone(), height.clone());
            give(geometry, [(names[0], &mut width), (names[1], &mut height)], -*stroke, 1.0, |[x, y]| {
                geometry.SetSize(Vector2 { x, y })
            });
        }
        if let Some(visual) = &self.0.visual {
            give(visual, [(names[0], width), (names[1], height)], 0.0, 1.0, |[x, y]| visual.SetSize(Vector2 { x, y }));
        }
    }

    /// Changes the radius of a ring, up to the largest one it was made for.
    pub fn radius_to(&self, radius: f32, motion: Motion) {
        if let Kind::Ring(ring, geometry) = &self.0.kind {
            let mut tracks = self.0.tracks.borrow_mut();
            tracks.radius.go(radius.clamp(0.0, ring.most), self::now(), motion);
            if let Some(geometry) = geometry {
                let mut other = tracks.radius.clone();
                let both = [(h!("Radius.X"), &mut tracks.radius), (h!("Radius.Y"), &mut other)];
                give(geometry, both, 0.0, 1.0, |[x, y]| geometry.SetRadius(Vector2 { x, y }));
            }
        }
    }

    /// Shows only this part of a ring, from the top and with the clock.
    pub fn part_to(&self, part: f32, motion: Motion) {
        if let Kind::Ring(_, geometry) = &self.0.kind {
            let mut tracks = self.0.tracks.borrow_mut();
            tracks.part.go(part.clamp(0.0, 1.0), self::now(), motion);
            if let Some(geometry) = geometry {
                give(geometry, [(h!("TrimEnd"), &mut tracks.part)], 0.0, 1.0, |[part]| geometry.SetTrimEnd(part));
            }
        }
    }

    /// Cuts off so much at the left, the top, the right and the bottom. For a layer with a size.
    pub fn cut_to(&self, sides: [f32; 4], motion: Motion) {
        const NAMES: [&HSTRING; 4] = [h!("LeftInset"), h!("TopInset"), h!("RightInset"), h!("BottomInset")];
        let now = self::now();
        let mut tracks = self.0.tracks.borrow_mut();
        let clip = tracks.clip.get_or_insert_with(|| std::array::from_fn(|_| Track::still(0.0)));
        clip.iter_mut().zip(sides).for_each(|(track, side)| track.go(side, now, motion));
        let Some(visual) = &self.0.visual else { return };
        let mut own = self.0.clip.borrow_mut();
        if own.is_none() {
            *own = visual.Compositor().and_then(|compositor| compositor.CreateInsetClip()).ok();
            if let Some(own) = &*own {
                let _ = visual.SetClip(own);
            }
        }
        if let Some(own) = &*own {
            let sides = clip.each_mut();
            let mut names = NAMES.into_iter();
            let sides = sides.map(|track| (names.next().unwrap_or(NAMES[0]), track));
            give(own, sides, 0.0, 1.0, |[left, top, right, bottom]| {
                own.SetLeftInset(left)?;
                own.SetTopInset(top)?;
                own.SetRightInset(right)?;
                own.SetBottomInset(bottom)
            });
        }
    }

    /// Where it is now.
    pub fn opacity(&self, now: Instant) -> f32 {
        self.0.tracks.borrow().opacity.at(now)
    }

    pub fn place(&self, now: Instant) -> Point {
        let tracks = self.0.tracks.borrow();
        Point { x: tracks.x.at(now), y: tracks.y.at(now) }
    }

    fn size(&self) -> (f32, f32) {
        let tracks = self.0.tracks.borrow();
        (tracks.width.to, tracks.height.to)
    }

    fn middle(&self) -> f32 {
        if let Kind::Ring(ring, _) = &self.0.kind { ring.room() } else { 0.0 }
    }

    /// From its own places to those of the layer it lies in.
    fn transform(&self, now: Instant) -> Matrix3x2 {
        let tracks = self.0.tracks.borrow();
        let center = self.0.center.get();
        let (center, back, scale) = (Vector2 { x: center.x, y: center.y }, self.middle(), tracks.scale.at(now));
        Matrix3x2::scale_around(scale, scale, center)
            * Matrix3x2::rotation_around(tracks.turn.at(now), center)
            * Matrix3x2::translation(tracks.x.at(now) - back, tracks.y.at(now) - back)
    }

    /// Paints it as it is at this moment, with everything in it.
    fn paint(&self, canvas: &mut Canvas, now: Instant, opacity: f32) {
        let tracks = self.0.tracks.borrow();
        let opacity = opacity * tracks.opacity.at(now);
        if opacity <= 0.001 {
            return;
        }
        let (width, height) = (tracks.width.at(now), tracks.height.at(now));
        let back = self.middle();
        let clip = tracks.clip.as_ref().map(|clip| {
            let [left, top, right, bottom] = std::array::from_fn(|index| clip[index].at(now));
            Rect::new(left, top, (width - left - right).max(0.0), (height - top - bottom).max(0.0))
        });
        canvas.placed(self.transform(now), |canvas| {
            let draw = |canvas: &mut Canvas| {
                match &self.0.kind {
                    Kind::Group => {}
                    Kind::Image { bitmap, .. } => {
                        if let Some(bitmap) = &*bitmap.borrow() {
                            canvas.bitmap(bitmap, Rect::new(0.0, 0.0, width, height), opacity);
                        }
                    }
                    Kind::Ring(ring, _) => {
                        let radius = tracks.radius.at(now);
                        let middle = Point { x: back, y: back };
                        if let Some(fill) = ring.fill {
                            canvas.circle(middle, radius, fill.fade(opacity));
                        }
                        canvas.dashed_ring(
                            middle,
                            radius,
                            ring.width,
                            tracks.part.at(now),
                            ring.dashes,
                            ring.color.fade(opacity),
                        );
                    }
                    Kind::Plate { radius, stroke, color, .. } => {
                        let area = Rect::new(0.0, 0.0, width, height);
                        if *stroke > 0.0 {
                            canvas.outline(area, *radius, *stroke, color.fade(opacity));
                        } else {
                            canvas.round(area, *radius, color.fade(opacity));
                        }
                    }
                }
                self.0.children.borrow().iter().for_each(|layer| layer.paint(canvas, now, opacity));
            };
            match clip {
                Some(clip) => canvas.clipped(clip, draw),
                None => draw(canvas),
            }
        });
    }
}

/// Hands new values to Windows, which moves them there. Values that just change are set without an animation, because
/// each of those costs time at its beginning and wakes the program at its end.
fn give<const N: usize>(
    what: &impl Interface,
    parts: [(&HSTRING, &mut Track); N],
    shift: f32,
    unit: f32,
    set: impl FnOnce([f32; N]) -> Result<()>,
) {
    if parts.iter().any(|(_, track)| track.start.is_some()) {
        return parts.iter().for_each(|(name, track)| start(what, name, track, shift, unit));
    }
    let object = parts.iter().any(|(_, track)| track.held).then(|| what.cast::<CompositionObject>());
    let values = parts.map(|(name, track)| {
        if std::mem::take(&mut track.held)
            && let Some(Ok(object)) = &object
        {
            let _ = object.StopAnimation(name);
        }
        (track.to + shift) * unit
    });
    let _ = set(values);
}

/// Lets Windows carry out what the track says.
fn start(what: &impl Interface, name: &HSTRING, track: &Track, shift: f32, unit: f32) {
    let value = |at: f32| (at + shift) * unit;
    let begin = || -> Result<()> {
        let what: CompositionObject = what.cast()?;
        let compositor = what.Compositor()?;
        let animation = compositor.CreateScalarKeyFrameAnimation()?;
        animation.InsertKeyFrame(0.0, value(track.from))?;
        animation.InsertKeyFrameWithEasingFunction(1.0, value(track.to), &easing(&compositor, track.motion.curve)?)?;
        animation.SetDuration(span(track.motion.time))?;
        if !track.motion.delay.is_zero() {
            animation.SetDelayTime(span(track.motion.delay))?;
            animation.SetDelayBehavior(AnimationDelayBehavior::SetInitialValueBeforeDelay)?;
        }
        if track.motion.again {
            animation.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        }
        what.StartAnimation(name, &animation)
    };
    let _ = begin();
}

fn span(time: Duration) -> TimeSpan {
    TimeSpan { duration: (time.as_nanos() / 100) as i64 }
}

fn easing(compositor: &Compositor, curve: Curve) -> Result<CompositionEasingFunction> {
    let (from, to) = curve.pulls();
    let point = |(x, y)| Vector2 { x, y };
    compositor.CreateCubicBezierEasingFunction(point(from), point(to))?.cast()
}

/// The layers of one window. From below there are the shadow of the window, the body with the blurred desktop, what
/// lies under the painted picture, the painted picture itself, and what lies above it. Lengths are device independent
/// pixels.
pub struct Stage {
    device: Device,
    compositor: Option<Compositor>,
    scale: Cell<f32>,
    /// Everything in the window, for moving it as a whole.
    pub all: Layer,
    /// Under the body, for what surrounds it.
    pub behind: Layer,
    pub body: Layer,
    pub below: Layer,
    /// The painted picture. Its size is that of the window.
    pub content: Layer,
    pub above: Layer,
}

impl Stage {
    /// Layers without a window, for pictures.
    pub fn without_window(device: &Device, scale: f32) -> Stage {
        let group = || Layer::new(Kind::Group, None, (0.0, 0.0));
        Stage {
            device: device.clone(),
            compositor: None,
            scale: Cell::new(scale),
            all: group(),
            behind: group(),
            body: group(),
            below: group(),
            content: group(),
            above: group(),
        }
    }

    pub(crate) fn in_window(device: &Device, visuals: [&ContainerVisual; 6]) -> Result<Stage> {
        let [all, behind, body, below, content, above] = visuals.map(|visual| Layer::of(visual.clone()));
        let compositor = Some(compositor()?);
        Ok(Stage { device: device.clone(), compositor, scale: Cell::new(1.0), all, behind, body, below, content, above })
    }

    pub fn scale(&self) -> f32 {
        self.scale.get()
    }

    /// Follows the monitor. Painted layers have to be painted again.
    pub fn set_scale(&self, scale: f32) {
        self.scale.set(scale);
        for layer in [&self.behind, &self.below, &self.above] {
            if let Some(visual) = &layer.0.visual {
                let _ = visual.SetScale(Vector3 { x: scale, y: scale, z: 1.0 });
            }
        }
        for layer in [&self.all, &self.body, &self.content] {
            layer.0.unit.set(scale);
            layer.turn_about(layer.0.center.get());
        }
    }

    /// Takes everything away that was added, and lets the window stand still.
    pub fn clear(&self) {
        for layer in [&self.behind, &self.below, &self.above] {
            layer.clear();
        }
        for layer in [&self.all, &self.body, &self.content, &self.behind, &self.below, &self.above] {
            layer.move_to(Point::default(), Motion::AT_ONCE);
            layer.fade_to(1.0, Motion::AT_ONCE);
        }
        for layer in [&self.all, &self.body, &self.content] {
            layer.scale_to(1.0, Motion::AT_ONCE);
        }
    }

    /// An empty layer that holds others.
    pub fn group(&self) -> Layer {
        let visual = self.compositor.as_ref().and_then(|compositor| compositor.CreateContainerVisual().ok());
        Layer::new(Kind::Group, visual, (0.0, 0.0))
    }

    /// A layer that is painted now and only moved afterwards. Not to be used while a window is being painted.
    pub fn painted(&self, canvas: &mut Canvas, width: f32, height: f32, paint: impl FnOnce(&mut Canvas)) -> Layer {
        let layer = self.image(width, height);
        self.paint_again(&layer, canvas, paint);
        layer
    }

    /// Another layer that shows the same painting, for one that stays as it is.
    pub fn twin(&self, layer: &Layer) -> Layer {
        let (width, height) = layer.size();
        let twin = self.image(width, height);
        if let (Kind::Image { bitmap: known, .. }, Kind::Image { bitmap, .. }) = (&layer.0.kind, &twin.0.kind) {
            *bitmap.borrow_mut() = known.borrow().clone();
        }
        if let (Some(known), Some(own)) = (&layer.0.visual, &twin.0.visual) {
            let share = || own.cast::<SpriteVisual>()?.SetBrush(&known.cast::<SpriteVisual>()?.Brush()?);
            let _ = share();
        }
        twin
    }

    /// Paints a painted layer anew, in the size it has.
    pub fn paint_again(&self, layer: &Layer, canvas: &mut Canvas, paint: impl FnOnce(&mut Canvas)) {
        let Kind::Image { bitmap, .. } = &layer.0.kind else { return };
        let scale = self.scale();
        let (width, height) = {
            let tracks = layer.0.tracks.borrow();
            (tracks.width.to, tracks.height.to)
        };
        let size = ((width * scale).ceil().max(1.0) as u32, (height * scale).ceil().max(1.0) as u32);
        let Ok(painted) = canvas.painted(size, scale, paint) else { return };
        if layer.0.visual.is_none() {
            *bitmap.borrow_mut() = Some(painted);
            return;
        }
        let whole = D2D_RECT_F { left: 0.0, top: 0.0, right: size.0 as f32, bottom: size.1 as f32 };
        self.fill(layer, size, |context, _| unsafe {
            let mode = D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR;
            context.DrawBitmap(&painted, Some(&whole), 1.0, mode, None, None);
            Ok(())
        });
    }

    /// A photo that fills the area and is cut at the sides that are too long. Its pixels are taken as they are, so
    /// decode it at the size it is shown in.
    pub fn photo(&self, picture: &Arc<Picture>, width: f32, height: f32) -> Layer {
        const BAND: u32 = 256;
        let layer = self.image(width, height);
        let Kind::Image { bitmap, .. } = &layer.0.kind else { return layer };
        let size = (picture.width.max(1), picture.height.max(1));
        if layer.0.visual.is_none() {
            *bitmap.borrow_mut() = Canvas::bitmap_of(&self.device.context, picture, 0, size.1).ok();
            return layer;
        }
        // In bands, so that the photo is not in memory another time.
        self.fill(&layer, size, |context, _| {
            for top in (0..size.1).step_by(BAND as usize) {
                let height = BAND.min(size.1 - top);
                let band = Canvas::bitmap_of(context, picture, top, height)?;
                let (top, bottom) = (top as f32, (top + height) as f32);
                let place = D2D_RECT_F { left: 0.0, top, right: size.0 as f32, bottom };
                unsafe {
                    context.DrawBitmap(&band, Some(&place), 1.0, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None, None);
                    context.Flush(None, None)?;
                }
            }
            Ok(())
        });
        layer
    }

    pub fn ring(&self, ring: Ring) -> Layer {
        let room = ring.room() * 2.0;
        let make = |compositor: &Compositor| -> Result<(ContainerVisual, CompositionEllipseGeometry)> {
            let geometry = compositor.CreateEllipseGeometry()?;
            geometry.SetCenter(Vector2 { x: room / 2.0, y: room / 2.0 })?;
            geometry.SetRadius(Vector2 { x: ring.radius, y: ring.radius })?;
            let shape = compositor.CreateSpriteShapeWithGeometry(&geometry)?;
            shape.SetStrokeThickness(ring.width)?;
            shape.SetStrokeBrush(&brush(compositor, ring.color)?)?;
            shape.SetStrokeStartCap(CompositionStrokeCap::Round)?;
            shape.SetStrokeEndCap(CompositionStrokeCap::Round)?;
            if let Some(fill) = ring.fill {
                shape.SetFillBrush(&brush(compositor, fill)?)?;
            }
            if let Some((dash, space)) = ring.dashes {
                // Windows counts pixels here, and leaves dashes without a length out.
                shape.StrokeDashArray()?.Append((dash * ring.width).max(0.01))?;
                shape.StrokeDashArray()?.Append(space * ring.width)?;
                shape.SetStrokeDashCap(CompositionStrokeCap::Round)?;
            }
            Ok((shapes(compositor, &shape, room, room)?.cast()?, geometry))
        };
        let (visual, geometry) = self.compositor.as_ref().and_then(|compositor| make(compositor).ok()).unzip();
        let layer = Layer::new(Kind::Ring(ring, geometry), visual, (room, room));
        // A ring starts centred on its parent's origin, even when only the parent ever moves.
        layer.move_to(Point::default(), Motion::AT_ONCE);
        layer
    }

    /// An area of one colour with round corners.
    pub fn plate(&self, width: f32, height: f32, radius: f32, color: Color) -> Layer {
        self.rounded(width, height, radius, 0.0, color)
    }

    /// Only the border of a plate, inside its edges even as the plate changes size.
    pub fn outline(&self, width: f32, height: f32, radius: f32, stroke: f32, color: Color) -> Layer {
        self.rounded(width, height, radius, stroke, color)
    }

    fn rounded(&self, width: f32, height: f32, radius: f32, stroke: f32, color: Color) -> Layer {
        let make = |compositor: &Compositor| -> Result<(ContainerVisual, CompositionRoundedRectangleGeometry)> {
            let geometry = compositor.CreateRoundedRectangleGeometry()?;
            let inset = stroke / 2.0;
            let radius = (radius - inset).max(0.0);
            geometry.SetOffset(Vector2 { x: inset, y: inset })?;
            geometry.SetSize(Vector2 { x: width - stroke, y: height - stroke })?;
            geometry.SetCornerRadius(Vector2 { x: radius, y: radius })?;
            let shape = compositor.CreateSpriteShapeWithGeometry(&geometry)?;
            if stroke > 0.0 {
                shape.SetStrokeThickness(stroke)?;
                shape.SetStrokeBrush(&brush(compositor, color)?)?;
            } else {
                shape.SetFillBrush(&brush(compositor, color)?)?;
            }
            Ok((shapes(compositor, &shape, width, height)?.cast()?, geometry))
        };
        let (visual, geometry) = self.compositor.as_ref().and_then(|compositor| make(compositor).ok()).unzip();
        Layer::new(Kind::Plate { radius, stroke, color, geometry }, visual, (width, height))
    }

    fn image(&self, width: f32, height: f32) -> Layer {
        let make = |compositor: &Compositor| -> Result<ContainerVisual> {
            let visual = compositor.CreateSpriteVisual()?;
            visual.SetSize(Vector2 { x: width, y: height })?;
            visual.cast()
        };
        let visual = self.compositor.as_ref().and_then(|compositor| make(compositor).ok());
        Layer::new(Kind::Image { bitmap: RefCell::default(), surface: RefCell::default() }, visual, (width, height))
    }

    fn fill(&self, layer: &Layer, size: (u32, u32), draw: impl FnOnce(&ID2D1DeviceContext, POINT) -> Result<()>) {
        let Kind::Image { surface, .. } = &layer.0.kind else { return };
        let work = || -> Result<()> {
            let wanted = SizeInt32 { Width: size.0 as i32, Height: size.1 as i32 };
            let mut kept = surface.borrow_mut();
            if kept.as_ref().is_none_or(|kept| kept.SizeInt32().ok() != Some(wanted)) {
                let (format, alpha) = (DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied);
                let made = graphics(&self.device)?.CreateDrawingSurface2(wanted, format, alpha)?;
                if let (Some(compositor), Some(visual)) = (&self.compositor, &layer.0.visual) {
                    let brush = compositor.CreateSurfaceBrushWithSurface(&made)?;
                    brush.SetStretch(CompositionStretch::UniformToFill)?;
                    visual.cast::<SpriteVisual>()?.SetBrush(&brush)?;
                }
                *kept = Some(made);
            }
            let Some(surface) = &*kept else { return Ok(()) };
            let surface: ICompositionDrawingSurfaceInterop = surface.cast()?;
            let mut place = POINT::default();
            unsafe {
                let whole = RECT { left: 0, top: 0, right: wanted.Width, bottom: wanted.Height };
                let context: ID2D1DeviceContext = surface.BeginDraw(Some(&whole), &mut place)?;
                context.SetDpi(96.0, 96.0);
                context.SetTransform(&Matrix3x2::translation(place.x as f32, place.y as f32));
                context.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
                let drawn = draw(&context, place);
                context.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                surface.EndDraw()?;
                drawn
            }
        };
        let _ = work();
    }

    /// Paints everything as it is at this moment, for a stage without a window. The area is that of the window, the
    /// ground stands for the blurred desktop, and the content is what the window would paint.
    pub fn paint(
        &self,
        canvas: &mut Canvas,
        area: Rect,
        now: Instant,
        ground: impl FnOnce(&mut Canvas),
        content: impl FnOnce(&mut Canvas),
    ) {
        let faded = |layer: &Layer| layer.0.tracks.borrow().opacity.at(now);
        canvas.faded(area, faded(&self.all), |canvas| {
            canvas.placed(self.all.transform(now), |canvas| {
                self.behind.paint(canvas, now, 1.0);
                canvas.faded(area, faded(&self.body), |canvas| {
                    canvas.placed(self.body.transform(now), |canvas| {
                        ground(canvas);
                        self.below.paint(canvas, now, 1.0);
                        canvas.faded(area, faded(&self.content), |canvas| {
                            canvas.placed(self.content.transform(now), content);
                        });
                    });
                });
                self.above.paint(canvas, now, 1.0);
            });
        });
    }
}

fn brush(compositor: &Compositor, color: Color) -> Result<CompositionColorBrush> {
    let part = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    compositor.CreateColorBrushWithColor(windows::UI::Color {
        A: part(color.a),
        R: part(color.r),
        G: part(color.g),
        B: part(color.b),
    })
}

fn shapes(compositor: &Compositor, shape: &CompositionSpriteShape, width: f32, height: f32) -> Result<ShapeVisual> {
    let visual = compositor.CreateShapeVisual()?;
    visual.SetSize(Vector2 { x: width, y: height })?;
    visual.Shapes()?.Append(shape)?;
    // Without this the edges have steps.
    visual.SetBorderMode(CompositionBorderMode::Soft)?;
    Ok(visual)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(start: Instant, milliseconds: u64) -> Instant {
        start + Duration::from_millis(milliseconds)
    }

    #[test]
    fn a_track_waits_goes_and_arrives() {
        let start = Instant::now();
        let mut track = Track::still(10.0);
        track.go(110.0, start, Motion::new(200, Curve::STEADY).after(100));
        assert_eq!((track.at(start), track.at(after(start, 99))), (10.0, 10.0));
        assert!((track.at(after(start, 200)) - 60.0).abs() < 0.01);
        assert_eq!(track.at(after(start, 300)), 110.0);
        // On the way it sets out from where it is.
        track.go(10.0, after(start, 200), Motion::new(100, Curve::STEADY));
        assert!((track.at(after(start, 200)) - 60.0).abs() < 0.01);
        track.go(5.0, after(start, 250), Motion::AT_ONCE);
        assert_eq!(track.at(after(start, 250)), 5.0);
    }

    #[test]
    fn an_endless_way_begins_again() {
        let start = Instant::now();
        let mut track = Track::still(0.0);
        let motion = Motion::new(200, Curve::STEADY);
        track.go(1.0, start, motion.forever());
        assert!((track.at(after(start, 500)) - 0.5).abs() < 0.01);
    }

    #[test]
    fn composition_restarts_on_a_new_window_thread() -> Result<()> {
        // Run this test alone to let the first thread close the last COM apartment.
        for _ in 0..2 {
            std::thread::spawn(|| -> Result<()> {
                let _apartment = windows_core::init_sta()?;
                compositor()?.CreateContainerVisual()?;
                Ok(())
            })
            .join()
            .unwrap()?;
        }
        Ok(())
    }

    #[test]
    fn native_and_offscreen_layers_start_and_move_about_the_same_point() -> Result<()> {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        let compare = || -> Result<()> {
            // Real composition visuals, without a window or a desktop target.
            let device = Device::quick()?;
            let compositor = compositor()?;
            let visuals = std::array::from_fn(|_| compositor.CreateContainerVisual().unwrap());
            let native = Stage::in_window(&device, visuals.each_ref())?;
            native.set_scale(1.5);
            let picture = Stage::without_window(&device, 1.5);
            let check = |layer: &Layer, other: &Layer| -> Result<()> {
                let visual = layer.0.visual.as_ref().unwrap();
                let center = visual.CenterPoint()?;
                let center = Vector2 { x: center.x, y: center.y };
                let scale = visual.Scale()?;
                let offset = visual.Offset()?;
                let matrix = Matrix3x2::scale_around(scale.x, scale.y, center)
                    * Matrix3x2::rotation_around(visual.RotationAngleInDegrees()?, center)
                    * Matrix3x2::translation(offset.x, offset.y);
                assert_eq!(matrix, other.transform(now()));
                Ok(())
            };
            let ring = Ring { most: 113.0, ..Ring::new(69.0, 2.0, Color::rgb(0xFFFFFF)) };
            let outline = |stage: &Stage| stage.outline(60.0, 30.0, 8.0, 2.0, ring.color);
            let rim = outline(&native);
            rim.size_to(80.0, 40.0, Motion::AT_ONCE);
            let Kind::Plate { geometry: Some(geometry), .. } = &rim.0.kind else { panic!() };
            assert_eq!(geometry.Offset()?, Vector2 { x: 1.0, y: 1.0 });
            assert_eq!(geometry.Size()?, Vector2 { x: 78.0, y: 38.0 });
            assert_eq!(geometry.CornerRadius()?, Vector2 { x: 7.0, y: 7.0 });
            for (layer, other) in [
                (rim, outline(&picture)),
                (native.ring(ring), picture.ring(ring)),
                (native.image(60.0, 30.0), picture.image(60.0, 30.0)),
                (native.group(), picture.group()),
            ] {
                check(&layer, &other)?;
                for part in [&layer, &other] {
                    part.move_to(Point { x: -12.0, y: 48.0 }, Motion::AT_ONCE);
                    part.scale_to(1.25, Motion::AT_ONCE);
                    part.turn_to(90.0, Motion::AT_ONCE);
                }
                check(&layer, &other)?;
            }
            Ok(())
        };
        let result = compare();
        unsafe { CoUninitialize() };
        result
    }

    #[test]
    fn a_resized_outline_leaves_the_middle_clear() -> Result<()> {
        let device = Device::quick()?;
        let stage = Stage::without_window(&device, 1.0);
        let mut canvas = Canvas::new(device)?;
        let rim = stage.outline(12.0, 12.0, 4.0, 2.0, Color::rgb(0xFFFFFF));
        rim.size_to(24.0, 16.0, Motion::AT_ONCE);
        let image = canvas.picture_of((28, 20), 1.0, |canvas| rim.paint(canvas, now(), 1.0))?;
        let alpha = |x: usize| image.pixels[(8 * 28 + x) * 4 + 3];
        assert_eq!([0, 1, 2, 12, 21, 22, 23, 24].map(alpha), [255, 255, 0, 0, 0, 255, 255, 0]);
        Ok(())
    }

    #[test]
    fn layers_come_and_go() {
        let stage = Stage::without_window(&Device::quick().unwrap(), 1.0);
        let ring = stage.ring(Ring::new(8.0, 3.0, Color::rgb(0xFFFFFF)));
        let plate = stage.plate(10.0, 10.0, 2.0, Color::rgb(0));
        stage.below.add(&ring);
        stage.below.add(&plate);
        ring.move_to(Point { x: 20.0, y: 30.0 }, Motion::AT_ONCE);
        assert_eq!(ring.place(Instant::now()), Point { x: 20.0, y: 30.0 });
        stage.below.remove(&ring);
        assert!(stage.below.0.children.borrow().iter().all(|layer| layer.is_same(&plate)));
        stage.clear();
        assert!(stage.below.0.children.borrow().is_empty());
    }
}
