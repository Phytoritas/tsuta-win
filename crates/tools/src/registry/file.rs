//! .reg edits are parsed in full before the first registry write.
use super::{
    edit::Edit,
    key::{Path, bad_name},
    value::{Value, unhex, utf16},
};
use crate::{
    admin::{Result, msg},
    frame::tr,
};
use std::{
    fmt::Write as _,
    fs,
    io::{BufWriter, Write},
    path::Path as FilePath,
};
use windows::Win32::Globalization::*;

const HEADER: &str = "Windows Registry Editor Version 5.00";

fn invalid() -> String {
    tr("올바른 레지스트리 파일이 아니에요", "Invalid registry file").into()
}

fn ansi(bytes: &[u8]) -> Result<String> {
    if bytes.is_empty() {
        return Ok(String::new());
    }
    let mut text = vec![0; bytes.len()];
    let n = unsafe { MultiByteToWideChar(CP_ACP, MB_ERR_INVALID_CHARS, bytes, Some(&mut text)) };
    if n == 0 {
        return Err(invalid());
    }
    String::from_utf16(&text[..n as usize]).map_err(msg)
}

fn decode(bytes: &[u8]) -> Result<String> {
    if let Some(bytes) = bytes.strip_prefix(&[0xff, 0xfe]) {
        if !bytes.len().is_multiple_of(2) {
            return Err(invalid());
        }
        let units: Vec<_> = bytes.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
        String::from_utf16(&units).map_err(msg)
    } else if bytes.starts_with(b"REGEDIT4") {
        ansi(bytes)
    } else {
        std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)).map(String::from).map_err(msg)
    }
}

fn quoted(input: &str) -> Result<(String, &str)> {
    let mut out = String::new();
    let mut chars = input.strip_prefix('"').ok_or_else(invalid)?.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Ok((out, chars.as_str().trim_start())),
            '\\' => match chars.next() {
                Some(c @ ('\\' | '"')) => out.push(c),
                _ => return Err(invalid()),
            },
            _ => out.push(c),
        }
    }
    Err(invalid())
}

fn assignment(line: &str, legacy: bool) -> Result<(String, Option<Value>)> {
    let (name, rest) = if let Some(rest) = line.strip_prefix('@') { (String::new(), rest.trim_start()) } else { quoted(line)? };
    let data = rest.strip_prefix('=').ok_or_else(invalid)?.trim_start();
    if data == "-" {
        return Ok((name, None));
    }
    let value = if data.starts_with('"') {
        let (value, tail) = quoted(data)?;
        if !tail.is_empty() && !tail.starts_with(';') {
            return Err(invalid());
        }
        Value::parse(1, &value, false)?
    } else {
        let (kind, body) = data.split_once(':').ok_or_else(invalid)?;
        let kind = kind.to_ascii_lowercase();
        let body = body.split(';').next().unwrap().trim();
        if kind == "dword" {
            let dword = u32::from_str_radix(body, 16).map_err(|_| invalid())?;
            Value { kind: 4, bytes: dword.to_le_bytes().to_vec() }
        } else {
            let kind = if kind == "hex" {
                3
            } else {
                let code = kind.strip_prefix("hex(").and_then(|k| k.strip_suffix(')')).ok_or_else(invalid)?;
                u32::from_str_radix(code, 16).map_err(|_| invalid())?
            };
            let mut bytes = unhex(body)?;
            if legacy && matches!(kind, 1 | 2 | 7) {
                bytes = utf16(&ansi(&bytes)?);
            }
            Value { kind, bytes }
        }
    };
    Ok((name, Some(value)))
}

pub fn read(file: &FilePath) -> Result<Vec<Edit>> {
    parse(&decode(&fs::read(file).map_err(msg)?)?)
}

fn parse(data: &str) -> Result<Vec<Edit>> {
    let data = data.trim_end_matches('\0');
    if data.contains('\0') {
        return Err(invalid());
    }
    let mut lines = data.lines().enumerate();
    let header = lines.next().ok_or_else(invalid)?.1.trim();
    let legacy = header == "REGEDIT4";
    if header != HEADER && !legacy {
        return Err(invalid());
    }
    let mut changes = Vec::new();
    let mut current = None;
    while let Some((number, line)) = lines.next() {
        let line = line.trim();
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if let Some(section) = line.strip_prefix('[') {
            let section = section.strip_suffix(']').ok_or_else(invalid)?;
            if let Some(name) = section.strip_prefix('-') {
                let path = Path::parse(name)?;
                path.parent().ok_or_else(bad_name)?;
                changes.push(Edit::Remove(path));
                current = None;
            } else {
                let path = Path::parse(section)?;
                changes.push(Edit::Ensure(path.clone()));
                current = Some(path);
            }
        } else {
            let path = current.as_ref().ok_or_else(invalid)?;
            let mut full = line.to_owned();
            while full.ends_with('\\') {
                full.pop();
                full.push_str(lines.next().ok_or_else(invalid)?.1.trim());
            }
            let (name, value) = assignment(&full, legacy).map_err(|e| format!("{} · {e}", number + 1))?;
            changes.push(Edit::Value(path.clone(), name, value));
        }
    }
    Ok(changes)
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn line(name: &str, value: &Value) -> Result<String> {
    if name.contains(['\r', '\n']) {
        return Err(bad_name());
    }
    let name = if name.is_empty() { "@".into() } else { quote(name) };
    if value.kind == 1
        && let Some(text) = value.string()
        && !text.contains(['\n', '\r'])
    {
        return Ok(format!("{name}={}\r\n", quote(&text)));
    }
    if value.kind == 4
        && let Some(n) = value.number()
    {
        return Ok(format!("{name}=dword:{n:08x}\r\n"));
    }
    let mut result = if value.kind == 3 { format!("{name}=hex:") } else { format!("{name}=hex({:x}):", value.kind) };
    let mut column = result.len();
    for (i, byte) in value.bytes.iter().enumerate() {
        if i != 0 {
            result.push(',');
            if column >= 76 {
                result.push_str("\\\r\n  ");
                column = 2;
            }
        }
        let _ = write!(result, "{byte:02x}");
        column += 3;
    }
    result.push_str("\r\n");
    Ok(result)
}

fn write_tree(writer: &mut impl Write, root: Path) -> Result<()> {
    let mut pending = vec![root];
    while let Some(path) = pending.pop() {
        if path.sub.contains(['\n', '\r']) {
            return Err(bad_name());
        }
        let content = path.list()?;
        writer.write_all(&utf16(&format!("\r\n[{}]\r\n", path.full()))).map_err(msg)?;
        for (name, value) in content.values {
            writer.write_all(&utf16(&line(&name, &value)?)).map_err(msg)?;
        }
        for child in content.children.into_iter().rev() {
            pending.push(path.child(&child)?);
        }
    }
    Ok(())
}

pub fn export(file: &FilePath, roots: Vec<Path>) -> Result<()> {
    let temporary = file.with_file_name(format!(
        ".tsuta-{}-{}.reg.tmp",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
    ));
    let f = fs::File::create_new(&temporary).map_err(msg)?;
    let result = (|| {
        let mut writer = BufWriter::new(f);
        writer.write_all(&utf16(&format!("\u{feff}{HEADER}\r\n"))).map_err(msg)?;
        for root in roots {
            write_tree(&mut writer, root)?;
        }
        writer.flush().map_err(msg)?;
        drop(writer);
        fs::rename(&temporary, file).map_err(msg)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_registry_files_including_malformed_and_unknown_types() {
        for kind in (0..=11).chain([0xab]) {
            for data in [&[1, 0, 0, 0][..], &[b'\\', 0, 34, 0, 0, 0], &[0xff; 120], &[]] {
                let value = Value { kind, bytes: data.to_vec() };
                let encoded = line("가\\\"나", &value).unwrap();
                let text = format!("\u{feff}{HEADER}\r\n\r\n[HKEY_CURRENT_USER\\Sample]\r\n{encoded}");
                let edits = parse(&decode(&utf16(&text)).unwrap()).unwrap();
                assert_eq!(edits[1], Edit::Value(Path::parse("HKCU\\Sample").unwrap(), "가\\\"나".into(), Some(value)));
            }
        }
    }

    #[test]
    fn recognize_deletes_and_reject_broken_imports() {
        let s = "REGEDIT4\r\n[HKCU\\A]\r\n@=-\r\n[-HKCU\\B]\r\n";
        let edits = parse(s).unwrap();
        assert!(matches!(edits[1], Edit::Value(_, _, None)));
        assert!(matches!(edits[2], Edit::Remove(_)));
        assert!(parse(&format!("{s}[-HKCU]")).is_err());
        assert!(parse(&format!("{s}@=hex:aa,\\")).is_err());
        assert!(parse("REGEDIT4\n[HKCU\\A]\n@=\"unterminated").is_err());
    }
}
