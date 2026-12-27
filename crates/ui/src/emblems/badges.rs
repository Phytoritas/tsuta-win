//! Pictures shared by Trellis, the bar and the individual tools.
use super::places::{fold, glass, line};
use super::{Layer, Shades, Tone};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Badge {
    Notepad,
    Registry,
    Tasks,
    Calculator,
    Events,
    Devices,
    Disks,
    Player,
    System,
    Fixed,
    Usb,
    Optical,
    Remote,
    Phone,
    Portable,
    File,
    Text,
    Markdown,
    Archive,
    Shortcut,
    Shared,
}

use Badge::*;

impl Badge {
    pub fn document(extension: &str) -> Self {
        match extension {
            "md" | "markdown" => Markdown,
            "txt" | "log" | "ini" | "cfg" | "conf" => Text,
            "zip" | "7z" | "rar" | "tar" | "tgz" | "gz" | "bz2" | "xz" | "zst" | "alz" | "egg" | "cab" | "cbz" | "jar"
            | "apk" | "jwpub" => Archive,
            _ => File,
        }
    }

    pub const TOOLS: [Self; 8] = [Notepad, Registry, Tasks, Calculator, Events, Devices, Disks, Player];
    pub const DEVICES: [Self; 7] = [System, Fixed, Usb, Optical, Remote, Phone, Portable];
    pub const FILES: [Self; 6] = [File, Text, Markdown, Archive, Shortcut, Shared];

    pub const fn tone(self) -> Tone {
        match self {
            Registry | Optical => Tone::Plum,
            Tasks | System | Remote | Markdown => Tone::Rain,
            Calculator | Fixed | File | Portable => Tone::Mist,
            Events | Archive => Tone::Ginkgo,
            Devices | Phone => Tone::Sunset,
            Player => Tone::Camellia,
            Notepad | Disks | Usb | Text | Shortcut | Shared => Tone::Jade,
        }
    }
}

pub(super) fn layers(which: Badge, shades: Shades) -> Vec<Layer> {
    let Shades { hex: [deep, dark, middle, fresh, bright, pale, mist], fold: seam, paper } = shades;
    let face = [bright, middle, dark];
    let rim = [fresh, middle, dark];
    let back = [middle, dark, deep];
    let shadow = [seam, dark, deep];
    let page = [paper, paper, mist];
    let light = [mist, pale, bright];
    let white = [0xffffff, 0xfaffff, 0xe9f7f7];
    let steel = [0x68849a, 0x3c536b, 0x132d44];
    let silver = [0xf4fcff, 0xd3e3ee, 0x8faabb];
    let honey = [0xffe390, 0xffb432, 0xe86532];

    match which {
        Notepad => {
            let cover = "M 27 15 H 90 Q 103 15 103 28 V 103 Q 103 116 90 116 H 27 Q 14 116 14 103 V 28 Q 14 15 27 15 Z";
            vec![
                glass(cover, face),
                fold(cover, shadow),
                glass("M 22 38 H 95 V 99 Q 95 106 88 106 H 29 Q 22 106 22 99 Z", page),
                line("M 35 11 V 24 M 58 11 V 24 M 81 11 V 24", 8., steel),
                line("M 35 54 H 78 M 35 70 H 61 M 35 86 H 49", 6., back),
                glass("M 55 105 L 60 82 L 105 37 Q 110 32 115 37 L 119 41 Q 124 46 119 51 L 74 96 Z", back),
                glass("M 56 102 L 61 82 L 74 95 Z", honey),
                glass("M 55 104 L 57 94 L 64 100 Z", steel),
                glass("M 60 82 L 102 40 L 117 55 L 75 97 Z", honey),
                glass("M 102 40 L 107 35 Q 111 31 116 36 L 121 41 Q 125 45 121 50 L 117 55 Z", steel),
                line("M 66 82 L 103 45", 2., white),
            ]
        }
        Registry => vec![
            glass(
                "M 40 24 L 63 11 L 86 24 V 51 L 63 64 L 40 51 Z M 12 73 L 35 60 L 58 73 V 100 L 35 113 L 12 100 Z M 69 73 L 92 60 L 115 73 V 100 L 92 113 L 69 100 Z",
                back,
            ),
            glass("M 40 24 L 63 37 V 64 L 40 51 Z M 12 73 L 35 86 V 113 L 12 100 Z M 69 73 L 92 86 V 113 L 69 100 Z", face),
            glass(
                "M 40 24 L 63 11 L 86 24 L 63 37 Z M 12 73 L 35 60 L 58 73 L 35 86 Z M 69 73 L 92 60 L 115 73 L 92 86 Z",
                light,
            ),
            line("M 42 25 L 63 37 L 84 25 M 14 74 L 35 86 L 56 74 M 71 74 L 92 86 L 113 74", 2., page),
        ],
        Tasks => {
            let screen = "M 22 19 H 106 Q 120 19 120 33 V 95 Q 120 109 106 109 H 22 Q 8 109 8 95 V 33 Q 8 19 22 19 Z";
            vec![
                glass(screen, face),
                fold(screen, shadow),
                line("M 20 70 H 37 L 53 41 L 71 89 L 87 59 H 108", 9., page),
                line("M 24 25 H 103 Q 112 25 113 34", 2., light),
            ]
        }
        Calculator => {
            let body = "M 32 10 H 96 Q 109 10 109 23 V 104 Q 109 117 96 117 H 32 Q 19 117 19 104 V 23 Q 19 10 32 10 Z";
            vec![
                glass(body, back),
                fold(body, shadow),
                glass("M 35 21 H 93 Q 99 21 99 27 V 39 Q 99 45 93 45 H 35 Q 29 45 29 39 V 27 Q 29 21 35 21 Z", page),
                line("M 36 61 H 47 M 36 80 H 47 M 36 99 H 47 M 62 61 H 73 M 62 80 H 73 M 62 99 H 73", 11., light),
                glass("M 85 60 A 7 7 0 0 1 99 60 V 99 A 7 7 0 0 1 85 99 Z", honey),
            ]
        }
        Events => vec![
            glass("M 23 16 H 85 Q 97 16 97 28 V 100 Q 97 112 85 112 H 23 Q 11 112 11 100 V 28 Q 11 16 23 16 Z", face),
            glass("M 19 32 H 89 V 98 Q 89 104 83 104 H 25 Q 19 104 19 98 Z", page),
            line("M 31 48 H 76 M 31 64 H 54 M 31 80 H 46", 6., steel),
            glass("M 52 84 A 34 34 0 1 1 120 84 A 34 34 0 1 1 52 84 Z", steel),
            glass("M 59 84 A 27 27 0 1 1 113 84 A 27 27 0 1 1 59 84 Z", light),
            line("M 86 66 V 84 L 99 91", 6., steel),
        ],
        Devices => vec![
            glass("M 20 19 H 94 Q 106 19 106 31 V 83 Q 106 95 94 95 H 20 Q 8 95 8 83 V 31 Q 8 19 20 19 Z", steel),
            glass("M 16 28 H 98 V 78 H 16 Z", silver),
            line("M 37 55 H 55 M 46 46 V 64", 9., steel),
            glass("M 27 99 H 58 L 48 110 H 23 Q 17 110 19 105 Z", steel),
            glass(
                "M 101 42 C 80 38 68 55 74 72 L 48 98 A 11 11 0 0 0 64 114 L 90 88 C 109 91 124 76 119 58 L 104 73 L 92 69 L 87 56 Z",
                face,
            ),
            glass("M 52 106 A 4 4 0 1 1 60 106 A 4 4 0 1 1 52 106 Z", page),
        ],
        Disks => vec![
            glass("M 14 33 H 114 V 93 C 114 124 14 124 14 93 Z", steel),
            glass("M 14 61 C 14 90 114 90 114 61 V 85 C 114 114 14 114 14 85 Z", face),
            glass("M 14 34 H 114 V 55 C 114 84 14 84 14 55 Z", back),
            glass("M 14 34 C 14 4 114 4 114 34 C 114 64 14 64 14 34 Z", light),
            glass("M 48 34 A 16 7 0 1 1 80 34 A 16 7 0 1 1 48 34 Z", steel),
            line("M 29 61 L 36 64 M 29 85 L 36 88", 5., white),
        ],
        Player => {
            let disc = "M 10 64 A 54 54 0 1 1 118 64 A 54 54 0 1 1 10 64 Z";
            vec![
                glass(disc, face),
                fold(disc, shadow),
                line("M 26 43 A 43 43 0 0 1 87 28", 2., light),
                glass("M 47 39 Q 47 31 55 35 L 93 59 Q 101 64 93 69 L 55 93 Q 47 97 47 89 Z", white),
            ]
        }
        System | Fixed | Remote | Optical => {
            let body = "M 25 31 Q 27 21 37 21 H 91 Q 101 21 103 31 L 119 82 H 9 Z";
            let mut layers = vec![
                glass(body, light),
                glass("M 21 70 H 107 Q 119 70 119 82 V 96 Q 119 108 107 108 H 21 Q 9 108 9 96 V 82 Q 9 70 21 70 Z", back),
                line("M 24 87 H 55 M 24 91 H 55", 3., light),
                glass("M 92 89 A 6 6 0 1 1 104 89 A 6 6 0 1 1 92 89 Z", white),
            ];
            match which {
                System => layers.push(glass(
                    "M 44 34 H 61 V 46 H 44 Z M 66 34 H 83 V 46 H 66 Z M 44 50 H 61 V 62 H 44 Z M 66 50 H 83 V 62 H 66 Z",
                    back,
                )),
                Remote => layers.extend([
                    line("M 41 56 Q 64 35 87 56 M 34 45 Q 64 18 94 45", 6., back),
                    glass("M 58 58 A 6 6 0 1 1 70 58 A 6 6 0 1 1 58 58 Z", back),
                ]),
                Optical => layers.extend([
                    glass("M 46 48 A 37 37 0 1 1 120 48 A 37 37 0 1 1 46 48 Z", face),
                    glass("M 83 48 L 58 24 Q 69 12 88 14 Z M 83 48 L 108 72 Q 95 84 78 82 Z", light),
                    glass("M 71 48 A 12 12 0 1 1 95 48 A 12 12 0 1 1 71 48 Z", page),
                    glass("M 76 48 A 7 7 0 1 1 90 48 A 7 7 0 1 1 76 48 Z", steel),
                ]),
                _ => {}
            }
            layers
        }
        Usb => {
            let body = "M 40 40 H 88 Q 97 40 97 49 V 91 Q 97 117 64 117 Q 31 117 31 91 V 49 Q 31 40 40 40 Z";
            vec![
                glass("M 43 12 H 85 V 56 H 43 Z", silver),
                line("M 54 23 V 31 M 74 23 V 31", 7., steel),
                glass(body, face),
                fold(body, shadow),
                line("M 49 64 L 64 79 L 79 64 M 64 54 V 92", 6., page),
            ]
        }
        Phone => vec![
            glass("M 44 9 H 84 Q 99 9 99 24 V 104 Q 99 119 84 119 H 44 Q 29 119 29 104 V 24 Q 29 9 44 9 Z", steel),
            glass("M 44 17 H 84 Q 91 17 91 24 V 98 H 37 V 24 Q 37 17 44 17 Z", light),
            glass("M 37 56 C 57 71 72 44 91 56 V 98 H 37 Z", face),
            glass("M 37 78 C 57 60 72 94 91 70 V 98 H 37 Z", back),
            glass("M 49 13 H 79 V 21 Q 79 25 75 25 H 53 Q 49 25 49 21 Z", steel),
            glass("M 54 106 H 74 V 110 H 54 Z", white),
        ],
        Portable => vec![
            glass(
                "M 16 36 H 34 L 43 21 H 81 L 90 36 H 110 Q 120 36 120 46 V 97 Q 120 107 110 107 H 18 Q 8 107 8 97 V 46 Q 8 36 16 36 Z",
                face,
            ),
            glass("M 32 70 A 32 32 0 1 1 96 70 A 32 32 0 1 1 32 70 Z", silver),
            glass("M 39 70 A 25 25 0 1 1 89 70 A 25 25 0 1 1 39 70 Z", steel),
            glass("M 57 61 A 8 8 0 1 1 73 61 A 8 8 0 1 1 57 61 Z M 97 46 H 110 V 53 H 97 Z", white),
        ],
        File | Text | Markdown | Archive => {
            let sheet = "M 33 12 H 77 L 107 42 V 104 Q 107 116 95 116 H 33 Q 21 116 21 104 V 24 Q 21 12 33 12 Z";
            let mut layers = vec![glass(sheet, page), line(sheet, 6., rim), glass("M 75 12 L 107 44 H 84 Q 75 44 75 35 Z", face)];
            match which {
                Text => layers.extend([
                    line("M 37 44 H 57 M 37 61 H 90 M 37 78 H 90 M 37 95 H 68",7., back),
                    glass("M 74 101 L 76 86 L 107 55 L 120 68 L 89 99 Z",honey),
                    glass("M 74 101 L 76 86 L 89 99 Z",steel),
                ]),
                Markdown => layers.extend([
                    glass("M 22 50 H 106 Q 118 50 118 62 V 92 Q 118 104 106 104 H 22 Q 10 104 10 92 V 62 Q 10 50 22 50 Z", back),
                    line("M 26 89 V 65 L 43 80 L 60 65 V 89 M 88 63 V 88 M 76 79 L 88 91 L 100 79",7.,white),
                ]),
                Archive => layers.extend([
                    glass("M 44 15 H 55 V 25 H 66 V 35 H 55 V 45 H 66 V 55 H 55 V 65 H 44 V 55 H 55 V 45 H 44 V 35 H 55 V 25 H 44 Z",back),
                    glass("M 43 64 H 67 L 74 94 Q 76 102 68 102 H 42 Q 34 102 36 94 Z",face),
                    glass("M 47 84 H 63 V 93 H 47 Z",white),
                ]),
                _=>{}
            }
            layers
        }
        Shortcut | Shared => {
            let tile = "M 28 11 H 100 Q 117 11 117 28 V 100 Q 117 117 100 117 H 28 Q 11 117 11 100 V 28 Q 11 11 28 11 Z";
            let mut layers = vec![glass(tile, face), fold(tile, shadow), line(tile, 6., white)];
            if which == Shortcut {
                layers.push(glass("M 28 95 Q 27 48 67 47 V 27 L 103 57 L 67 87 V 67 Q 44 66 28 95 Z", white));
            } else {
                layers.extend([
                    line("M 87 34 L 38 64 L 87 94",9.,white),
                    glass("M 22 64 A 15 15 0 1 1 52 64 A 15 15 0 1 1 22 64 Z M 72 34 A 15 15 0 1 1 102 34 A 15 15 0 1 1 72 34 Z M 72 94 A 15 15 0 1 1 102 94 A 15 15 0 1 1 72 94 Z",white),
                ]);
            }
            layers
        }
    }
}
