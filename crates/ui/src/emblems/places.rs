//! The shell's places, cut from the same glass and paper as the folders.
use super::{Layer, Shades, Tone, three};
use crate::icons::Icon;
use windows::Win32::UI::Shell::*;
use windows::core::GUID;

pub const KNOWN: [(&str, GUID, Tone, Icon); 6] = [
    ("desktop", FOLDERID_Desktop, Tone::Moss, Icon::Desktop),
    ("downloads", FOLDERID_Downloads, Tone::Jade, Icon::Download),
    ("documents", FOLDERID_Documents, Tone::Mist, Icon::TextLines),
    ("pictures", FOLDERID_Pictures, Tone::Rain, Icon::Photo),
    ("music", FOLDERID_Music, Tone::Sunset, Icon::Note),
    ("videos", FOLDERID_Videos, Tone::Plum, Icon::PlayFull),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Location {
    Home,
    Gallery,
    Computer,
    Network,
    Libraries,
    Profile,
    Bin,
    FullBin,
    Controls,
    Linux,
}

use Location::*;

impl Location {
    pub const ALL: [Self; 10] = [Home, Gallery, Computer, Network, Libraries, Profile, Bin, FullBin, Controls, Linux];

    pub const fn name(self) -> &'static str {
        match self {
            Home => "home",
            Gallery => "gallery",
            Computer => "computer",
            Network => "network",
            Libraries => "libraries",
            Profile => "profile",
            Bin => "bin",
            FullBin => "bin-full",
            Controls => "controls",
            Linux => "linux",
        }
    }

    pub const fn classes(self) -> &'static [&'static str] {
        match self {
            Home => &["{F874310E-B6B7-47DC-BC84-B9E6B38F5903}", "{679F85CB-0220-4080-B29B-5540CC05AAB6}"],
            Gallery => &["{E88865EA-0E1C-4E20-9AA6-EDCD0212C87C}"],
            Computer => &["{20D04FE0-3AEA-1069-A2D8-08002B30309D}"],
            Network => &["{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}"],
            Libraries => &["{031E4825-7B94-4DC3-B131-E946B44C8DD5}"],
            Profile => &["{59031A47-3F72-44A7-89C5-5595FE6B30EE}"],
            Bin => &["{645FF040-5081-101B-9F08-00AA002F954E}"],
            FullBin => &[],
            Controls => &["{26EE0668-A00A-44D7-9371-BEB064C98683}", "{21EC2020-3AEA-1069-A2DD-08002B30309D}"],
            Linux => &["{B2B4A4D1-2754-4140-A2EB-9A76D9D7CDC6}"],
        }
    }
}

pub(super) fn glass(path: &'static str, colours: [u32; 3]) -> Layer {
    Layer::new(path, three((0.25, 0.0), (0.60, 1.0), colours))
}

pub(super) fn line(path: &'static str, width: f32, colours: [u32; 3]) -> Layer {
    Layer { line: Some(width), ..glass(path, colours) }
}

pub(super) fn fold(clip: &'static str, colours: [u32; 3]) -> Layer {
    let wave = "M 6 76 C 48 102 67 72 122 76 V 122 H 6 Z";
    Layer { within: Some(clip), opacity: 0.55, ..glass(wave, colours) }
}

pub(super) fn layers(place: Location, shades: Shades) -> Vec<Layer> {
    let Shades { hex: [deep, dark, middle, fresh, bright, pale, mist], fold: seam, paper } = shades;
    let face = [bright, middle, dark];
    let rim = [fresh, middle, dark];
    let back = [middle, dark, deep];
    let shadow = [seam, dark, deep];
    let page = [paper, mist, pale];
    let white = [paper, paper, mist];
    let light = [mist, pale, bright];
    match place {
        Home => {
            let house = "M 20 52 L 64 15 L 108 52 V 100 Q 108 112 96 112 H 32 Q 20 112 20 100 Z";
            vec![
                glass(house, face),
                fold(house, shadow),
                glass("M 47 112 V 78 A 17 17 0 0 1 81 78 V 112 Z", page),
                line("M 24 62 L 64 27 L 104 62", 8., back),
                glass(
                    "M 10 53 L 55 13 Q 64 5 73 13 L 118 53 Q 124 59 118 66 Q 113 72 106 66 L 64 29 L 22 66 Q 15 72 10 66 Q 4 59 10 53 Z",
                    rim,
                ),
                line("M 13 52 L 56 14 Q 64 7 72 14 L 115 52", 2., light),
            ]
        }
        Gallery => {
            let photo = "M 21 27 H 95 A 12 12 0 0 1 107 39 V 100 Q 107 112 95 112 H 21 Q 9 112 9 100 V 39 Q 9 27 21 27 Z";
            let hill = "M 9 90 L 33 65 Q 39 58 46 65 L 79 99 L 96 112 H 21 Q 9 112 9 100 Z";
            vec![
                glass("M 36 14 H 106 Q 120 14 120 28 V 86 Q 120 100 106 100 H 36 Q 23 100 23 86 V 28 Q 23 14 36 14 Z", back),
                glass(photo, light),
                glass("M 58 50 A 11 11 0 1 1 80 50 A 11 11 0 1 1 58 50 Z", white),
                glass("M 32 112 L 78 69 Q 85 62 91 69 L 107 85 V 100 Q 107 112 95 112 Z", back),
                glass(hill, face),
                fold(hill, shadow),
                line("M 10 90 L 33 65 Q 39 58 46 65 L 90 109", 1.8, white),
            ]
        }
        Computer => {
            let screen = "M 21 24 H 107 Q 112 24 112 29 V 78 H 16 V 29 Q 16 24 21 24 Z";
            vec![
                glass("M 49 83 H 79 L 82 105 H 46 Z", back),
                glass("M 38 102 H 90 A 5 5 0 0 1 90 112 H 38 A 5 5 0 0 1 38 102 Z", face),
                glass("M 20 16 H 108 Q 120 16 120 28 V 82 Q 120 94 108 94 H 20 Q 8 94 8 82 V 28 Q 8 16 20 16 Z", back),
                glass(screen, light),
                Layer { within: Some(screen), ..glass("M 12 42 C 46 73 69 23 116 47 V 82 H 12 Z", face) },
                Layer { within: Some(screen), ..glass("M 12 62 C 56 39 74 76 116 52 V 82 H 12 Z", rim) },
                glass("M 60 84.5 H 68 A 1.5 1.5 0 0 1 68 87.5 H 60 A 1.5 1.5 0 0 1 60 84.5 Z", white),
            ]
        }
        Network => {
            let globe = "M 10 64 A 54 54 0 1 1 118 64 A 54 54 0 1 1 10 64 Z";
            vec![
                glass(globe, face),
                fold(globe, shadow),
                line("M 64 14 C 36 27 36 101 64 114 C 92 101 92 27 64 14 Z", 7., white),
                line("M 19 44 Q 64 55 109 44 M 19 84 Q 64 73 109 84", 7., white),
                line(globe, 3., rim),
            ]
        }
        Libraries => vec![
            glass("M 16 21 H 31 Q 38 21 38 28 V 105 Q 38 112 31 112 H 16 Q 9 112 9 105 V 28 Q 9 21 16 21 Z", back),
            glass("M 48 12 H 63 Q 70 12 70 19 V 105 Q 70 112 63 112 H 48 Q 41 112 41 105 V 19 Q 41 12 48 12 Z", face),
            glass(
                "M 78 30 L 92 26 Q 99 24 101 31 L 119 99 Q 121 106 114 108 L 100 112 Q 93 114 91 107 L 73 39 Q 71 32 78 30 Z",
                rim,
            ),
            glass("M 9 36 H 38 V 43 H 9 Z M 41 29 H 70 V 36 H 41 Z M 76 50 L 104 42 L 106 49 L 78 57 Z", page),
            glass("M 9 92 H 38 V 99 H 9 Z M 41 92 H 70 V 99 H 41 Z M 88 93 L 116 85 L 118 92 L 90 100 Z", page),
        ],
        Profile => {
            let pocket = super::POCKET;
            vec![
                glass(super::BACK, back),
                glass(super::PAPER_EDGE, light),
                glass(super::PAPER, page),
                glass(pocket, face),
                fold(pocket, shadow),
                line(super::POCKET_RIM, 1.5, white),
                glass("M 47 45 A 17 17 0 1 1 81 45 A 17 17 0 1 1 47 45 Z", back),
                glass("M 37 89 Q 39 71 64 71 Q 89 71 91 89 Q 91 96 84 96 H 44 Q 37 96 37 89 Z", white),
            ]
        }
        Bin | FullBin => {
            let cup = "M 19 41 H 109 L 100 105 Q 98 116 86 116 H 42 Q 30 116 28 105 Z";
            let mut layers = vec![glass("M 17 37 C 17 20 111 20 111 37 Q 64 58 17 37 Z", back)];
            if place == FullBin {
                layers.extend([
                    glass("M 22 27 L 47 8 L 76 34 L 42 55 Z", face),
                    glass("M 45 43 L 82 9 L 104 20 L 92 49 Z", light),
                    glass("M 50 44 L 64 23 L 83 42 Z", page),
                ]);
            }
            layers.extend([
                glass(cup, face),
                fold(cup, shadow),
                glass("M 17 36 Q 64 48 111 36 L 110 45 Q 64 57 18 45 Z", page),
                line("M 48 69 L 50 94 M 64 70 V 95 M 80 69 L 78 94", 6., white),
            ]);
            layers
        }
        Controls => vec![
            glass("M 21 17 H 107 Q 120 17 120 30 V 98 Q 120 111 107 111 H 21 Q 8 111 8 98 V 30 Q 8 17 21 17 Z", face),
            line("M 35 34 V 94 M 64 34 V 94 M 93 34 V 94", 8., back),
            glass(
                "M 24 54 A 11 11 0 1 1 46 54 A 11 11 0 1 1 24 54 Z M 53 78 A 11 11 0 1 1 75 78 A 11 11 0 1 1 53 78 Z M 82 45 A 11 11 0 1 1 104 45 A 11 11 0 1 1 82 45 Z",
                white,
            ),
        ],
        Linux => vec![
            glass(
                "M 64 9 C 91 9 91 34 95 48 C 98 62 119 77 112 94 Q 109 100 100 95 Q 87 112 64 112 Q 41 112 28 95 Q 19 100 16 94 C 9 77 30 62 33 48 C 37 34 37 9 64 9 Z",
                back,
            ),
            glass("M 64 34 C 52 19 39 35 45 52 C 33 71 27 104 64 104 C 101 104 95 71 83 52 C 89 35 76 19 64 34 Z", page),
            glass("M 50 42 A 4 6 0 1 1 58 42 A 4 6 0 1 1 50 42 Z M 70 42 A 4 6 0 1 1 78 42 A 4 6 0 1 1 70 42 Z", [deep; 3]),
            glass(
                "M 50 52 Q 64 41 78 52 Q 80 55 64 63 Q 48 55 50 52 Z M 26 101 Q 36 89 52 105 Q 59 117 40 117 Q 12 117 26 101 Z M 102 101 Q 92 89 76 105 Q 69 117 88 117 Q 116 117 102 101 Z",
                [0xFFD96F, 0xFFB535, 0xE98822],
            ),
        ],
    }
}
