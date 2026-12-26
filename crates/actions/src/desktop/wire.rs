//! One request, one list, then at most one command. The two ends are the same
//! executable. Paths use Windows letters so even an unpaired surrogate survives.
use super::{Entry, Icon, Request};
use std::{
    ffi::OsString,
    io::{self, ErrorKind, Read, Write},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

pub(super) const ITEMS: usize = 1024;
pub(super) const LEVELS: usize = 8;
pub(super) const EDGE: u32 = 128;
const BYTES: usize = 16 * 1024 * 1024;

fn bytes(out: &mut Vec<u8>, data: &[u8]) -> io::Result<()> {
    if out.len() + 4 + data.len() > BYTES {
        return Err(ErrorKind::InvalidInput.into());
    }
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    Ok(())
}

fn path(out: &mut Vec<u8>, p: &Path) -> io::Result<()> {
    let wide: Vec<_> = p
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    bytes(out, &wide)
}

pub(super) fn request(r: &Request) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    out.extend((r.window as i64).to_le_bytes());
    out.extend(r.x.to_le_bytes());
    out.extend(r.y.to_le_bytes());
    path(&mut out, &r.folder)?;
    for name in &r.paths {
        path(&mut out, name)?;
    }
    Ok(out)
}

pub(super) fn menu(items: &[Entry]) -> io::Result<Vec<u8>> {
    fn list(out: &mut Vec<u8>, items: &[Entry]) -> io::Result<()> {
        out.extend((items.len() as u32).to_le_bytes());
        for item in items {
            out.extend(item.id.to_le_bytes());
            out.extend([
                item.enabled as u8,
                item.checked as u8,
                item.line_before as u8,
            ]);
            bytes(out, item.text.as_bytes())?;
            bytes(out, item.verb.as_bytes())?;
            if let Some(icon) = &item.icon {
                out.extend(icon.width.to_le_bytes());
                out.extend(icon.height.to_le_bytes());
                bytes(out, &icon.pixels)?;
            } else {
                out.extend(0u32.to_le_bytes());
            }
            list(out, &item.children)?;
        }
        Ok(())
    }
    let mut out = Vec::new();
    list(&mut out, items)?;
    Ok(out)
}

pub(super) fn send(mut pipe: impl Write, data: &[u8]) -> io::Result<()> {
    if data.len() > BYTES {
        return Err(ErrorKind::InvalidInput.into());
    }
    pipe.write_all(&(data.len() as u32).to_le_bytes())?;
    pipe.write_all(data)?;
    pipe.flush()
}

pub(super) fn receive(mut pipe: impl Read) -> io::Result<Vec<u8>> {
    let mut length = [0u8; 4];
    pipe.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; length];
    pipe.read_exact(&mut data)?;
    Ok(data)
}

struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, tail) = self.0.split_first_chunk::<N>()?;
        self.0 = tail;
        Some(*head)
    }

    fn word(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take()?))
    }

    fn bytes(&mut self) -> Option<&[u8]> {
        let n = self.word()? as usize;
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }

    fn path(&mut self) -> Option<PathBuf> {
        let (wide, extra) = self.bytes()?.as_chunks::<2>();
        if !extra.is_empty() || wide.len() > 32767 || wide.contains(&[0, 0]) {
            return None;
        }
        Some(
            OsString::from_wide(
                &wide
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes)
                    .collect::<Vec<_>>(),
            )
            .into(),
        )
    }

    fn list(&mut self, levels: usize, left: &mut usize) -> Option<Vec<Entry>> {
        let count = self.word()? as usize;
        if count > 0 && (levels == 0 || count > *left) {
            return None;
        }
        *left -= count;
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            let id = self.word()?;
            let [enabled, checked, line_before] = self.take()?;
            let text = std::str::from_utf8(self.bytes()?).ok()?.to_owned();
            let verb = std::str::from_utf8(self.bytes()?).ok()?.to_owned();
            let icon = match self.word()? {
                0 => None,
                width => {
                    let height = self.word()?;
                    let pixels = self.bytes()?;
                    if width > EDGE
                        || height == 0
                        || height > EDGE
                        || pixels.len() != 4 * (width * height) as usize
                    {
                        return None;
                    }
                    Some(Icon {
                        width,
                        height,
                        pixels: pixels.to_vec(),
                    })
                }
            };
            let children = self.list(levels - 1, left)?;
            items.push(Entry {
                id,
                text,
                verb,
                icon,
                children,
                enabled: enabled != 0,
                checked: checked != 0,
                line_before: line_before != 0,
            });
        }
        Some(items)
    }
}

pub(super) fn parse_menu(bytes: &[u8]) -> Option<Vec<Entry>> {
    let mut reader = Reader(bytes);
    let mut left = ITEMS;
    let menu = reader.list(LEVELS, &mut left)?;
    reader.0.is_empty().then_some(menu)
}

pub(super) fn parse_request(bytes: &[u8]) -> Option<Request> {
    let mut reader = Reader(bytes);
    let window = i64::from_le_bytes(reader.take()?) as isize;
    let x = i32::from_le_bytes(reader.take()?);
    let y = i32::from_le_bytes(reader.take()?);
    let folder = reader.path()?;
    let mut paths = Vec::new();
    while !reader.0.is_empty() {
        let path = reader.path()?;
        if path.as_os_str().is_empty() || paths.len() >= 65535 {
            return None;
        }
        paths.push(path);
    }
    Some(Request {
        window,
        x,
        y,
        folder,
        paths,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_need_no_quoting_or_command_line() {
        let r = Request {
            window: 42,
            x: -1920,
            y: 561,
            folder: r"D:\".into(),
            paths: vec![
                r"D:\온실 관찰\새 파일.txt".into(),
                "::{GUID}".into(),
                OsString::from_wide(&[97, 0xd801, 98]).into(),
            ],
        };
        let data = request(&r).unwrap();
        let back = parse_request(&data).unwrap();
        assert_eq!((back.window, back.x, back.y), (42, -1920, 561));
        assert_eq!(r.folder, back.folder);
        assert_eq!(r.paths, back.paths);
        assert!(parse_request(&data[..data.len() - 1]).is_none());
    }

    #[test]
    fn incomplete_frames_and_bad_icon_sizes_never_reach_the_renderer() {
        let mut row = Entry {
            text: "여기".into(),
            enabled: true,
            id: 12,
            icon: Some(Icon {
                width: 1,
                height: 1,
                pixels: vec![1, 2, 3, 4],
            }),
            ..Entry::default()
        };
        let bytes = menu(std::slice::from_ref(&row)).unwrap();
        assert_eq!(parse_menu(&bytes).unwrap()[0], row);
        for end in 0..bytes.len() {
            assert!(parse_menu(&bytes[..end]).is_none());
        }
        row.icon.as_mut().unwrap().width = 2;
        assert!(parse_menu(&menu(&[row]).unwrap()).is_none());
        assert!(receive(&u32::MAX.to_le_bytes()[..]).is_err());
        assert!(parse_menu(&u32::MAX.to_le_bytes()).is_none());
    }
}
