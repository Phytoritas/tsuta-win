//! Folder pictures as icon files of Windows, in every size it asks for.

use crate::canvas::Canvas;
use crate::emblems::{Emblem, SIDE};
use crate::geometry::{Color, Rect};
use crate::graphics::Device;
use crate::icons::Icon;
use windows::core::Result;

pub const SIZES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];
/// With seven samples per pixel both sides of a folder, 112 of the 128 units of an emblem, land on whole pixels.
const SAMPLES: u32 = 7;
/// On a smaller folder a sign would only be a blot, and its colour has to do.
const SIGN_FROM: u32 = 32;

/// Straight BGRA from the top, with its side in pixels.
pub type Frame = (u32, Vec<u8>);

/// A folder in all sizes. The sign stands on its front.
pub fn folder(emblem: Emblem, sign: Option<Icon>) -> Result<Vec<u8>> {
    // Large pictures of the emblem stay in the canvas, so each folder gets one of its own.
    let mut canvas = Canvas::new(Device::quick()?)?;
    let frames: Result<Vec<Frame>> = SIZES.into_iter().map(|side| Ok((side, frame(&mut canvas, emblem, sign, side)?))).collect();
    Ok(pack(&frames?))
}

fn frame(canvas: &mut Canvas, emblem: Emblem, sign: Option<Icon>, side: u32) -> Result<Vec<u8>> {
    let samples = if side >= 64 && matches!(emblem, Emblem::Location(..)) { 3 } else { SAMPLES };
    let width = side * samples;
    let area = place(side, samples);
    let picture = canvas.picture_of((width, width), 1.0, |canvas| {
        canvas.emblem(emblem, area, 1.0);
        if let Some(sign) = sign.filter(|_| side >= SIGN_FROM) {
            let unit = area.w / SIDE;
            let length = unit * if side < 64 { 44.0 } else { 38.0 };
            let middle = Rect::new(area.x, area.y + 68.0 * unit, area.w, 36.0 * unit).centered(length, length);
            canvas.icon(sign, middle, length * if side < 64 { 0.1 } else { 0.085 }, Color::rgb(0xFFFFFF).alpha(0.96));
        }
    })?;
    Ok(reduce(&picture.pixels, side as usize, samples as usize))
}

/// Where the emblem stands in a picture of this side, in samples. A pixel stays clear on each side from 20 to 40.
pub fn place(side: u32, samples: u32) -> Rect {
    let margin = match side {
        16 => 0,
        20..=40 => 1,
        _ => (side + 15) / 30,
    };
    let (whole, samples) = ((side * samples) as f32, samples as f32);
    let extent = (side - 2 * margin) as f32 * samples * SIDE / 112.0;
    let mut area = Rect::new(0.0, 0.0, whole, whole).centered(extent, extent);
    if side <= 48 {
        // The base at y = 111 should end on a full row, too.
        let bottom = area.y + extent * 111.0 / SIDE;
        area.y += (bottom / samples).round() * samples - bottom;
    }
    area
}

/// The mean of the samples while the colours are still multiplied with the opacity, and straight colours after that.
fn reduce(pixels: &[u8], side: usize, samples: usize) -> Vec<u8> {
    let width = side * samples;
    let count = (samples * samples) as u32;
    let mut out = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        for x in 0..side {
            let mut sum = [0u32; 4];
            for row in y * samples..(y + 1) * samples {
                let from = (row * width + x * samples) * 4;
                for pixel in pixels[from..from + samples * 4].as_chunks::<4>().0 {
                    for (sum, value) in sum.iter_mut().zip(pixel) {
                        *sum += u32::from(*value);
                    }
                }
            }
            let opacity = sum[3];
            let straight = |sum: u32| (sum * 255 + opacity / 2).checked_div(opacity).unwrap_or(0).min(255) as u8;
            out.extend([straight(sum[0]), straight(sum[1]), straight(sum[2]), ((opacity + count / 2) / count) as u8]);
        }
    }
    out
}

/// Windows DIBs have bottom-up rows of straight BGRA and a DWORD-aligned AND mask.
pub fn pack(frames: &[Frame]) -> Vec<u8> {
    let mut data = Vec::new();
    for word in [0u16, 1, frames.len() as u16] {
        data.extend(word.to_le_bytes());
    }
    let mut offset = 6 + 16 * frames.len() as u32;
    for (side, pixels) in frames {
        let n = *side as u8; // 256 is encoded as zero.
        let length = 40 + pixels.len() as u32 + side.div_ceil(32) * 4 * side;
        data.extend([n, n, 0, 0, 1, 0, 32, 0]);
        data.extend(length.to_le_bytes());
        data.extend(offset.to_le_bytes());
        offset += length;
    }
    for &(side, ref pixels) in frames {
        for word in [40, side, side * 2] {
            data.extend(word.to_le_bytes());
        }
        data.extend([1, 0, 32, 0]);
        data.extend([0; 24]);
        let rows = pixels.chunks_exact(side as usize * 4).rev();
        for row in rows.clone() {
            data.extend_from_slice(row);
        }
        for row in rows {
            let mut mask = vec![0; side.div_ceil(32) as usize * 4];
            for (i, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
                if pixel[3] == 0 {
                    mask[i / 8] |= 0x80 >> (i % 8);
                }
            }
            data.extend(mask);
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emblems::Tone;

    #[test]
    fn a_folder_has_every_size_and_clear_corners() {
        let file = folder(Emblem::Folder(Tone::Rain), Some(Icon::Photo)).unwrap();
        assert_eq!(file[..6], [0, 0, 1, 0, 10, 0]);
        for (index, side) in SIZES.into_iter().enumerate() {
            let entry = &file[6 + index * 16..][..16];
            assert_eq!(entry[0], side as u8);
            let number = |at: usize| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize;
            let picture = &file[number(12)..][..number(8)];
            let pixel = |x: u32, y: u32| &picture[40 + (((side - 1 - y) * side + x) * 4) as usize..][..4];
            assert_eq!((pixel(0, 0)[3], pixel(side - 1, 0)[3]), (0, 0), "{side}");
            assert_eq!(pixel(side / 2, side * 2 / 3)[3], 255, "{side}");
        }
    }

    #[test]
    fn half_clear_pixels_keep_their_colour() {
        // Two of four samples are a full red, multiplied with their opacity.
        let red = [0, 0, 255, 255];
        let pixels: Vec<u8> = [red, [0; 4], red, [0; 4]].concat();
        assert_eq!(reduce(&pixels, 1, 2), [0, 0, 255, 128]);
        assert_eq!(reduce(&[0; 16], 1, 2), [0; 4]);
    }
}
