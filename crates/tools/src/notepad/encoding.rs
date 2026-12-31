use encoding_rs::{EUC_KR, WINDOWS_1252};
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Le,
    Be,
    Korean,
    Western,
}

impl Encoding {
    pub fn detect(head: &[u8]) -> Self {
        if head.starts_with(&[0xff, 0xfe]) {
            return Self::Le;
        }
        if head.starts_with(&[0xfe, 0xff]) {
            return Self::Be;
        }
        if head.starts_with(&[0xef, 0xbb, 0xbf]) {
            return Self::Utf8Bom;
        }
        if std::str::from_utf8(head).err().is_none_or(|err| err.error_len().is_none()) {
            return Self::Utf8;
        }
        let (_, bad) = EUC_KR.decode_without_bom_handling(head);
        if !bad { Self::Korean } else { Self::Western }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Le => "UTF-16 LE",
            Self::Be => "UTF-16 BE",
            Self::Korean => "CP949",
            Self::Western => "Windows-1252",
        }
    }

    pub fn bom(self) -> &'static [u8] {
        match self {
            Self::Le => &[0xff, 0xfe],
            Self::Be => &[0xfe, 0xff],
            Self::Utf8Bom => &[0xef, 0xbb, 0xbf],
            _ => &[],
        }
    }

    pub fn wide(self) -> bool {
        matches!(self, Self::Le | Self::Be)
    }

    pub fn decode(self, bytes: &[u8]) -> String {
        match self {
            Self::Le | Self::Be => {
                let read = if self == Self::Le { u16::from_le_bytes } else { u16::from_be_bytes };
                char::decode_utf16(bytes.as_chunks::<2>().0.iter().copied().map(read))
                    .map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER))
                    .collect()
            }
            Self::Korean => EUC_KR.decode_without_bom_handling(bytes).0.into_owned(),
            Self::Western => WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned(),
            _ => String::from_utf8_lossy(bytes).into_owned(),
        }
    }

    pub fn encode(self, text: &str) -> io::Result<Vec<u8>> {
        Ok(match self {
            Self::Le => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            Self::Be => text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
            Self::Korean | Self::Western => {
                let encoder = if self == Self::Korean { EUC_KR } else { WINDOWS_1252 };
                let (bytes, _, bad) = encoder.encode(text);
                if bad {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        crate::frame::tr(
                            "이 문자 인코딩으로 저장할 수 없어요. UTF-8로 바꿔 주세요.",
                            "This character needs a different encoding. Choose UTF-8.",
                        ),
                    ));
                }
                bytes.into_owned()
            }
            _ => text.as_bytes().to_vec(),
        })
    }

    pub fn width(self, ch: char) -> usize {
        match self {
            Self::Le | Self::Be => ch.len_utf16() * 2,
            Self::Korean if !ch.is_ascii() => 2,
            Self::Korean | Self::Western => 1,
            _ => ch.len_utf8(),
        }
    }

    /// Walk from a known boundary to a complete scalar. Invalid bytes remain in the file.
    pub fn scalar(self, bytes: &[u8]) -> (char, usize) {
        let Some(&first) = bytes.first() else { return ('\0', 0) };
        if first < 0x80 && !self.wide() {
            return (first as char, 1);
        }
        let bad = char::REPLACEMENT_CHARACTER;
        match self {
            Self::Le | Self::Be => {
                let read = if self == Self::Le { u16::from_le_bytes } else { u16::from_be_bytes };
                if bytes.len() < 2 {
                    return (bad, 1);
                }
                match char::decode_utf16(bytes.as_chunks::<2>().0.iter().copied().take(2).map(read)).next() {
                    Some(Ok(ch)) => (ch, 2 * ch.len_utf16()),
                    _ => (bad, 2),
                }
            }
            Self::Korean | Self::Western => {
                let count = if self == Self::Korean && bytes.len() > 1 { 2 } else { 1 };
                // Both code pages map to the BMP. Decode one character without
                // allocating a String for each step through a legacy file.
                let codec = if self == Self::Korean { EUC_KR } else { WINDOWS_1252 };
                let mut units = [0xfffd; 2];
                let _ = codec.new_decoder_without_bom_handling().decode_to_utf16(&bytes[..count], &mut units, true);
                let ch = char::from_u32(units[0] as u32).unwrap_or(bad);
                (ch, if ch == bad { 1 } else { count })
            }
            _ => {
                let width = match first {
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf4 => 4,
                    _ => 1,
                };
                if let Some(ch) = bytes.get(..width).and_then(|b| std::str::from_utf8(b).ok()).and_then(|s| s.chars().next()) {
                    (ch, width)
                } else {
                    (bad, 1)
                }
            }
        }
    }
}

#[test]
fn legacy_scalars_match_decoding_including_incomplete_pairs() {
    for first in 128..=255u8 {
        for second in 0..=255u8 {
            let pair = [first, second];
            let expected = Encoding::Korean.decode(&pair).chars().next().unwrap();
            let width = if expected == char::REPLACEMENT_CHARACTER { 1 } else { 2 };
            assert_eq!(Encoding::Korean.scalar(&pair), (expected, width));
        }
        for codec in [Encoding::Korean, Encoding::Western] {
            let expected = codec.decode(&[first]).chars().next().unwrap();
            assert_eq!(codec.scalar(&[first]), (expected, 1));
        }
    }
}
