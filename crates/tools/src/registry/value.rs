//! Keep the original bytes even when a value has the wrong length for its tag.
use crate::frame::tr;

pub const TYPES: &[&str] = &[
    "REG_NONE",
    "REG_SZ",
    "REG_EXPAND_SZ",
    "REG_BINARY",
    "REG_DWORD",
    "REG_DWORD_BIG_ENDIAN",
    "REG_LINK",
    "REG_MULTI_SZ",
    "REG_RESOURCE_LIST",
    "REG_FULL_RESOURCE_DESCRIPTOR",
    "REG_RESOURCE_REQUIREMENTS_LIST",
    "REG_QWORD",
];

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Value {
    pub kind: u32,
    pub bytes: Vec<u8>,
}

impl Value {
    pub fn label(&self) -> String {
        TYPES.get(self.kind as usize).map(|s| s.to_string()).unwrap_or_else(|| format!("REG_{}", self.kind))
    }

    pub fn string(&self) -> Option<String> {
        if !matches!(self.kind, 1 | 2 | 7) || !self.bytes.len().is_multiple_of(2) {
            return None;
        }
        let units: Vec<_> = self.bytes.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
        let text = String::from_utf16(&units).ok()?;
        let body = text.strip_suffix(if self.kind == 7 { "\0\0" } else { "\0" })?;
        match self.kind {
            1 | 2 if !body.contains('\0') => Some(body.to_owned()),
            7 if !body.contains(['\n', '\r']) => Some(body.replace('\0', "\r\n")),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<u64> {
        let b = self.bytes.as_slice();
        match self.kind {
            4 => Some(u32::from_le_bytes(b.try_into().ok()?).into()),
            5 => Some(u32::from_be_bytes(b.try_into().ok()?).into()),
            11 => Some(u64::from_le_bytes(b.try_into().ok()?)),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<String> {
        if let Some(n) = self.number() {
            return Some(n.to_string());
        }
        self.string()
    }

    pub fn display(&self) -> String {
        if let Some(n) = self.number() {
            let width = self.bytes.len() * 2;
            return format!("0x{n:0width$x} ({n})");
        }
        if let Some(text) = self.string() {
            return text.replace("\r\n", "  ").replace(['\r', '\n'], " ");
        }
        hex(&self.bytes)
    }

    pub fn preview(&self, width: f32) -> String {
        // A binary value can be several MiB. Expand only bytes the cell can show.
        if self.number().is_none() && !matches!(self.kind, 1 | 2 | 7) {
            let visible = (width.max(1.0) as usize).min(self.bytes.len());
            return hex(&self.bytes[..visible]);
        }
        self.display()
    }

    pub fn parse(kind: u32, s: &str, binary: bool) -> Result<Self, String> {
        let err = || tr("값의 형식을 확인해 주세요", "Check the value format").to_owned();
        let bytes = if binary {
            unhex(s)?
        } else {
            match kind {
                1 | 2 if !s.contains('\0') => utf16(&format!("{s}\0")),
                7 if !s.contains('\0') => {
                    let text = s.replace("\r\n", "\n").replace(['\r', '\n'], "\0");
                    utf16(&format!("{text}\0\0"))
                }
                4 | 5 | 11 => {
                    let text = s.trim();
                    let n: u64 = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
                        Some(hex) => u64::from_str_radix(hex, 16),
                        None => text.parse(),
                    }
                    .map_err(|_| err())?;
                    match kind {
                        4 => u32::try_from(n).map_err(|_| err())?.to_le_bytes().to_vec(),
                        5 => u32::try_from(n).map_err(|_| err())?.to_be_bytes().to_vec(),
                        _ => n.to_le_bytes().to_vec(),
                    }
                }
                1 | 2 | 7 => return Err(err()),
                _ => unhex(s)?,
            }
        };
        Ok(Value { kind, bytes })
    }
}

pub fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

pub fn hex(bytes: &[u8]) -> String {
    const DIGIT: &[u8] = b"0123456789ABCDEF";
    let mut text = String::with_capacity(bytes.len().saturating_mul(3));
    for b in bytes {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push(DIGIT[(b >> 4) as usize] as char);
        text.push(DIGIT[(b & 15) as usize] as char);
    }
    text
}

pub fn unhex(text: &str) -> Result<Vec<u8>, String> {
    let bad = || tr("16진수 두 자리씩 입력해 주세요", "Enter pairs of hex digits").to_owned();
    let mut data = Vec::new();
    for word in text.split(|c: char| c.is_ascii_whitespace() || c == ',') {
        if !word.len().is_multiple_of(2) || !word.is_ascii() {
            return Err(bad());
        }
        for pair in word.as_bytes().as_chunks::<2>().0 {
            data.push(u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).map_err(|_| bad())?);
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_sign_extension_or_lossy_string_conversion() {
        for (kind, text) in [(4, "0xffffffff"), (5, "0x10203"), (11, "18446744073709551615"), (7, "가\r\n😀"), (1, "")] {
            let value = Value::parse(kind, text, false).unwrap();
            assert_eq!(Value::parse(kind, &value.text().unwrap(), false).unwrap(), value);
        }
        assert_eq!(Value::parse(5, "0x10203", false).unwrap().bytes, [0, 1, 2, 3]);
        assert!(Value::parse(4, "4294967296", false).is_err());
        assert!(Value::parse(1, "00 D8 00 00", true).unwrap().string().is_none());
        assert!(unhex("f").is_err());
    }
}
