//! The pictures of Tsuta Win that keep their own colours: folders and the start mark. They are drawn as layers of
//! paths in a square of 128 units, so they stay sharp at every size.

use crate::geometry::Color;
use serde::{Deserialize, Serialize};

mod badges;
mod places;
pub use badges::Badge;
pub use places::{KNOWN, Location};

/// Side of the square all paths are written for.
pub const SIDE: f32 = 128.0;

/// The colour of a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Jade,
    Moss,
    Mist,
    Rain,
    Plum,
    Camellia,
    Ginkgo,
    Sunset,
}

impl Tone {
    pub const ALL: [Tone; 8] =
        [Tone::Jade, Tone::Moss, Tone::Mist, Tone::Rain, Tone::Plum, Tone::Camellia, Tone::Ginkgo, Tone::Sunset];

    const fn shades(self) -> Shades {
        let (hex, paper) = match self {
            Tone::Jade => ([0x034C48, 0x006559, 0x009679, 0x27BD87, 0x57D994, 0x9BF0C3, 0xE1FFEB], WARM),
            Tone::Moss => ([0x284E34, 0x3D703F, 0x649755, 0x86BB65, 0xA4D47E, 0xC4ED9F, 0xEDFAD8], WARM),
            Tone::Mist => ([0x2F4356, 0x476076, 0x6C8799, 0x8FAABB, 0xA9C0CF, 0xCBDFEA, 0xF1F8FE], WHITE),
            Tone::Rain => ([0x193973, 0x21559C, 0x307BD2, 0x519FF1, 0x82BCFF, 0xAFDFFF, 0xE2F4FF], WHITE),
            Tone::Plum => ([0x512565, 0x6E3591, 0x9053B6, 0xB17DE1, 0xC895F3, 0xE0BCFF, 0xF6E7FF], WHITE),
            Tone::Camellia => ([0x831E42, 0xAB2D51, 0xD94465, 0xF8728B, 0xFF93A4, 0xFFBFCB, 0xFFECEF], WHITE),
            Tone::Ginkgo => ([0x8D4B0B, 0xB86B0A, 0xE79C17, 0xFAB636, 0xFFCD57, 0xFFE390, 0xFFF6CF], WARM),
            Tone::Sunset => ([0x91311D, 0xBC4321, 0xE86532, 0xFF9853, 0xFFAF69, 0xFFD09B, 0xFFF0D0], WARM),
        };
        // Jade is a little deeper where the lower wave begins.
        let fold = if matches!(self, Tone::Jade) { 0x027B6B } else { hex[2] };
        Shades { hex, fold, paper }
    }
}

const WARM: u32 = 0xFFFEF1;
const WHITE: u32 = 0xFFFEFE;

struct Shades {
    /// From the darkest to the lightest.
    hex: [u32; 7],
    fold: u32,
    paper: u32,
}

/// A picture that is drawn once for each size and then only copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Emblem {
    Folder(Tone),
    SignedFolder(Tone, crate::icons::Icon),
    Location(Location, Tone),
    Badge(Badge, Tone),
    /// The ivy leaf around its berries, for light glass.
    Mark,
    /// The same for dark glass.
    MarkDusk,
}

/// Colours along a line, in parts of the bounds of what they fill.
#[derive(Clone, Debug, PartialEq)]
pub struct Ramp {
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub stops: Vec<(f32, Color)>,
}

/// Where a path stands that is written around its own middle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    /// Degrees, clockwise.
    pub turn: f32,
    pub grow: (f32, f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// SVG path data with absolute commands.
    pub path: &'static str,
    pub ramp: Ramp,
    pub opacity: f32,
    /// Thickness of a line. None for a filled shape.
    pub line: Option<f32>,
    /// Nothing is drawn outside of this path.
    pub within: Option<&'static str>,
    pub place: Option<Place>,
}

impl Layer {
    fn new(path: &'static str, ramp: Ramp) -> Layer {
        Layer { path, ramp, opacity: 1.0, line: None, within: None, place: None }
    }
}

const BACK: &str =
    "M 22 26 H 106 A 14 14 0 0 1 120 40 V 97 A 14 14 0 0 1 106 111 H 22 A 14 14 0 0 1 8 97 V 40 A 14 14 0 0 1 22 26 Z";
const PAPER_EDGE: &str = "M 29.5 18 H 98.5 A 9.5 9.5 0 0 1 108 27.5 V 92.5 A 9.5 9.5 0 0 1 98.5 102 H 29.5 A 9.5 9.5 0 0 1 20 92.5 V 27.5 A 9.5 9.5 0 0 1 29.5 18 Z";
const PAPER: &str = "M 29.75 19 H 98.25 A 8.75 8.75 0 0 1 107 27.75 V 92.25 A 8.75 8.75 0 0 1 98.25 101 H 29.75 A 8.75 8.75 0 0 1 21 92.25 V 27.75 A 8.75 8.75 0 0 1 29.75 19 Z";
const POCKET: &str = "M 8 71 C 8 64.14 12 59 19 59 C 36 59 42.3 67.3 60 67.3 C 80.2 67.3 91.5 56.75 109.9 56.75 Q 120 56.75 120 68 V 96 C 120 105.5 114.5 111 105 111 H 23 C 13.5 111 8 105.5 8 96 Z";
const POCKET_WAVE: &str = "M 4 77 C 29.8 96.5 50.4 99.9 79 87 C 95.7 79.5 107.4 78.1 123 80 V 113 H 4 Z";
const POCKET_RIM: &str =
    "M 8 71 C 8 64.14 12 59 19 59 C 36 59 42.3 67.3 60 67.3 C 80.2 67.3 91.5 56.75 109.9 56.75 Q 120 56.75 120 68";

const LEAF: &str = "M 48 121.8 C 21 121.8 1.7 84.8 8.4 53.6 C 10.8 42.6 12.1 35.75 9.2 24.5 Q 8.4 20.9 11.8 21.9 C 22.65 24.6 31.5 32.1 36 37.35 Q 38 39.8 40 36.25 C 51.3 15.5 70 16.3 87.2 6.6 Q 90.5 4.8 90.7 8.75 Q 92 24.6 83.3 39.6 Q 81.5 42.7 85.9 41.7 C 96.6 39.2 108.25 44.3 120.4 43.9 Q 124.1 43.8 122 47.2 C 107.4 71 97.6 83.5 72.3 77 C 54.3 72.3 36.7 76.3 32 90.2 C 28.4 100.7 36.1 114.4 46.5 114.4 C 63 114.4 64.1 82.7 99 91.2 C 74 93 78 121.8 48 121.8 Z";
const LEAF_LEFT: &str =
    "M 48 121.8 C 21 121.8 1.7 84.8 8.4 53.6 C 10.8 42.6 12.1 35.75 9.2 24.5 C 23.3 48.3 27 54 25 78 Q 22.5 115.25 48 121.8 Z";
const LEAF_TOP: &str =
    "M 23 91 C 20 75 32 51.6 40 36.25 C 51.3 15.5 70 16.3 87.2 6.6 Q 90.5 4.8 90.7 8.75 Q 70 31 50 50 C 40 59 28 70 23 91 Z";
const LEAF_FRONT: &str = "M 48 121.8 C 27.6 121.8 13.9 94 30.4 74 C 50.3 48.2 85.4 74.1 122 47.2 C 107.4 71 97.6 83.5 72.3 77 C 54.3 72.3 36.7 76.3 32 90.2 C 28.4 100.7 36.1 114.4 46.5 114.4 C 63 114.4 64.1 82.7 99 91.2 C 74 93 78 121.8 48 121.8 Z";
const BERRY: &str = "M -8.7 -6.5 C -4 -10.1 3 -10.7 7.5 -7.1 C 13.1 -2.5 11.3 5.5 4.8 8.6 C -.5 11.1 -7.5 9.6 -10 4.5 C -11.8 .6 -9.6 -2.7 -8.7 -6.5 Z";
const BERRY_SHINE: &str = "M -8.7 -6.5 C -4 -10.1 3 -10.7 7.5 -7.1 C -.5 -8.9 -2.9 -.2 -10.35 1.5 Q -10.62 -.4 -8.7 -6.5 Z";

impl Emblem {
    /// From the back to the front.
    pub fn layers(self) -> Vec<Layer> {
        match self {
            Emblem::Folder(tone) | Emblem::SignedFolder(tone, _) => folder(tone.shades()),
            Emblem::Location(place, tone) => places::layers(place, tone.shades()),
            Emblem::Badge(badge, tone) => badges::layers(badge, tone.shades()),
            Emblem::Mark => mark(&IVY),
            Emblem::MarkDusk => mark(&IVY_DUSK),
        }
    }
}

fn folder(Shades { hex: [deep, dark, middle, fresh, bright, pale, mist], fold, paper }: Shades) -> Vec<Layer> {
    let rim = [(0.0, 0.0), (0.036, 0.75), (0.29, 1.0), (0.79, 0.93), (0.97, 0.8), (1.0, 0.0)];
    let rim = rim.map(|(at, strength)| (at, Color::rgb(paper).alpha(strength)));
    vec![
        Layer::new(BACK, three((0.27, 0.0), (0.45, 1.0), [middle, dark, deep])),
        Layer::new(PAPER_EDGE, three((0.21, 0.04), (0.65, 0.94), [pale, bright, middle])),
        Layer::new(PAPER, three((0.4, 0.01), (0.5, 0.8), [paper, mist, pale])),
        Layer { opacity: 0.83, ..Layer::new(POCKET, three((0.32, 0.0), (0.65, 1.0), [fresh, middle, dark])) },
        Layer {
            opacity: 0.56,
            within: Some(POCKET),
            ..Layer::new(POCKET_WAVE, three((0.24, 0.0), (0.77, 1.0), [fold, dark, deep]))
        },
        Layer {
            opacity: 0.88,
            line: Some(1.4),
            ..Layer::new(POCKET_RIM, Ramp { from: (0.0, 0.0), to: (1.0, 0.0), stops: rim.to_vec() })
        },
    ]
}

struct Ivy {
    leaf: [u32; 3],
    light: [u32; 3],
    front: [u32; 3],
    berry: [u32; 3],
}

const IVY: Ivy = Ivy {
    leaf: [0x83DE75, 0x12B886, 0x00786E],
    light: [0xBAE969, 0x65D777, 0x00AB89],
    front: [0x15B98A, 0x00877A, 0x004B4F],
    berry: [0x737FC8, 0x474886, 0x27294F],
};

const IVY_DUSK: Ivy = Ivy {
    leaf: [0xABF586, 0x51DFAA, 0x11AF9B],
    light: [0xDBFB91, 0x84F299, 0x32DBAE],
    front: [0x62EAC4, 0x12BBAA, 0x00887E],
    berry: [0xBDCFFF, 0x9F9BEA, 0x736BCE],
};

fn mark(ivy: &Ivy) -> Vec<Layer> {
    let light = || three((0.06, 0.0), (0.64, 1.0), ivy.light);
    let mut layers = vec![
        Layer::new(LEAF, three((0.18, 0.04), (0.69, 1.0), ivy.leaf)),
        Layer { opacity: 0.85, ..Layer::new(LEAF_LEFT, light()) },
        Layer { opacity: 0.77, ..Layer::new(LEAF_TOP, light()) },
        Layer::new(LEAF_FRONT, three((0.49, 0.0), (0.58, 1.0), ivy.front)),
    ];
    let berries = [
        Place { x: 49.8, y: 94.0, turn: -21.0, grow: (1.19, 1.0115) },
        Place { x: 98.4, y: 105.7, turn: -30.0, grow: (1.425, 1.18275) },
    ];
    for place in berries.map(Some) {
        layers.push(Layer { place, ..Layer::new(BERRY, three((0.22, 0.03), (0.66, 0.98), ivy.berry)) });
        layers.push(Layer { place, opacity: 0.21, ..Layer::new(BERRY_SHINE, three((0.0, 0.0), (1.0, 1.0), [0xDBEDFF; 3])) });
    }
    layers
}

fn three(from: (f32, f32), to: (f32, f32), hex: [u32; 3]) -> Ramp {
    let stops = [0.0, 0.5, 1.0].into_iter().zip(hex.map(Color::rgb)).collect();
    Ramp { from, to, stops }
}
