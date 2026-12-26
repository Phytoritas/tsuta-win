//! A fixed Latin font reserves two cells for a Hangul syllable. Shape Hangul
//! in the regular UI face instead. Drawing and cursor movement use the very
//! same runs and DirectWrite advances. A tab advances to the next Latin stop.
use crate::frame::{Canvas, Color, Rect, Style};
use std::ops::Range;
use tsuta_ui::canvas::composed;

struct Run {
    bytes: Range<usize>,
    style: Style,
    x: f32,
    width: f32,
}

pub(super) struct Layout {
    /// UTF-8 boundary in the displayed text and its distance from the left.
    pub stops: Vec<(usize, f32)>,
    runs: Vec<Run>,
}

fn hangul(c: char) -> bool {
    matches!(c, '가'..='힣' | '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}'
        | '\u{a960}'..='\u{a97f}' | '\u{d7b0}'..='\u{d7ff}' | '\u{ffa0}'..='\u{ffdc}')
}

impl Layout {
    pub fn new(canvas: &mut Canvas, text: &str, style: Style, cell: f32) -> Self {
        let mut layout = Self { stops: vec![(0, 0.)], runs: Vec::new() };
        let mut at = 0;
        let mut x = 0.;
        while at < text.len() {
            let part = &text[at..];
            if part.starts_with('\t') {
                let tab = cell * 4.;
                x = ((x / tab).floor() + 1.) * tab;
                at += 1;
                layout.stops.push((at, x));
                continue;
            }
            let korean = part.chars().next().is_some_and(hangul);
            let len = part
                .find(|c| match c {
                    '\t' => true,
                    ' ' | '\u{0300}'..='\u{036f}' | '\u{fe00}'..='\u{fe0f}' => false,
                    _ => hangul(c) != korean,
                })
                .unwrap_or(part.len());
            let style = if korean { style } else { style.fixed() };
            let word = &part[..len];
            let width = layout.shape(canvas, word, style, at, x);
            layout.runs.push(Run { bytes: at..at + len, style, x, width });
            x += width;
            at += len;
        }
        layout
    }

    fn shape(&mut self, canvas: &mut Canvas, word: &str, style: Style, at: usize, x: f32) -> f32 {
        // Canvas composes decomposed jamo and combining marks for display.
        // Retain each original file boundary, including those inside a cluster.
        let display = composed(word);
        let stops = canvas.stops_of(&display, style);
        if stops.len() == 1 {
            let mut width = 0.;
            for (i, c) in word.char_indices() {
                width += canvas.advance(c, style);
                self.stops.push((at + i + c.len_utf8(), x + width));
            }
            return width;
        }
        if display == word {
            self.stops.extend(stops.iter().skip(1).map(|&(i, w)| (at + i, x + w)));
        } else {
            for (i, c) in word.char_indices() {
                let end = i + c.len_utf8();
                let count = composed(&word[..end]).chars().count();
                self.stops.push((at + end, x + stops[count.min(stops.len() - 1)].1));
            }
        }
        let width = canvas.width(word, style);
        self.stops.last_mut().unwrap().1 = x + width;
        width
    }

    pub fn draw(&self, canvas: &mut Canvas, text: &str, area: Rect, ink: Color) {
        canvas.clipped(area, |c| {
            for run in &self.runs {
                let rect = Rect { x: area.x + run.x, w: run.width + 1., ..area };
                c.label(&text[run.bytes.clone()], rect, run.style, ink);
            }
        });
    }
}
