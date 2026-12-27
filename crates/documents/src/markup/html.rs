use super::*;
use scraper::{ElementRef, Html};
use std::{
    fs,
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Prefix},
};
use windows::{Win32::Storage::FileSystem::*, core::HSTRING};
pub(super) enum Images<'a> {
    Local(&'a Path),
    #[cfg(feature = "formats")]
    Embedded(&'a Package, &'a str),
    None,
}

// The Markdown writer escapes UTF-8 names, including Hangul. Check paths *after*
// decoding them, so encoded separators and dot segments cannot evade validation.
fn image_name(value: &str) -> Option<String> {
    if value.is_empty() || value.len() > 32768 {
        return None;
    }
    let mut bytes = Vec::with_capacity(value.len());
    let mut input = value.bytes();
    while let Some(byte) = input.next() {
        let decoded = if byte == b'%' {
            let hi = (input.next()? as char).to_digit(16)?;
            let lo = (input.next()? as char).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else {
            byte
        };
        if decoded.is_ascii_control() || matches!(decoded, b':' | b'\\') {
            return None;
        }
        bytes.push(decoded);
    }
    let name = String::from_utf8(bytes).ok()?;
    (!name.starts_with('/') && !name.split('/').any(|part| part.trim_end() == "..")).then_some(name)
}

impl Images<'_> {
    fn load(&self, value: &str) -> Option<Source> {
        if value.starts_with("data:image/") {
            return embedded(value.split_once(";base64,")?.1);
        }
        match self {
            Self::None => None,
            #[cfg(feature = "formats")]
            Self::Embedded(pkg, key) => Some(Source::Part((*pkg).clone(), resolve(key, value)?)),
            Self::Local(path) => {
                let name = image_name(value)?;
                let mut file = path.parent()?.to_owned();
                let Component::Prefix(prefix) = file.components().next()? else {
                    return None;
                };
                let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
                    return None;
                };
                if unsafe { GetDriveTypeW(&HSTRING::from(format!("{}:\\", drive as char))) } != 3 {
                    return None;
                }
                let excluded = FILE_ATTRIBUTE_REPARSE_POINT.0
                    | FILE_ATTRIBUTE_OFFLINE.0
                    | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
                    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
                let mut parent = std::path::PathBuf::new();
                for component in file.components() {
                    parent.push(component);
                    if matches!(component, Component::Normal(_))
                        && fs::symlink_metadata(&parent).ok()?.file_attributes() & excluded != 0
                    {
                        return None;
                    }
                }
                let components = Path::new(&name).components();
                let mut count = 0;
                for part in components {
                    if part == Component::CurDir {
                        continue;
                    }
                    let Component::Normal(part) = part else {
                        return None;
                    };
                    let part = part.to_str()?;
                    let raw = part.split('.').next()?.trim().to_ascii_uppercase();
                    if raw.is_empty()
                        || part.ends_with(['.', ' '])
                        || matches!(raw.as_str(), "CON" | "PRN" | "NUL" | "AUX")
                        || raw
                            .strip_prefix("COM")
                            .or_else(|| raw.strip_prefix("LPT"))
                            .is_some_and(|n| {
                                matches!(
                                    n,
                                    "0" | "1"
                                        | "2"
                                        | "3"
                                        | "4"
                                        | "5"
                                        | "6"
                                        | "7"
                                        | "8"
                                        | "9"
                                        | "¹"
                                        | "²"
                                        | "³"
                                )
                            })
                    {
                        return None;
                    }
                    file.push(part);
                    let info = fs::symlink_metadata(&file).ok()?;
                    if info.file_attributes() & excluded != 0 {
                        return None;
                    }
                    count += 1;
                    if count > 12 {
                        return None;
                    }
                }
                if !matches!(
                    file.extension()?.to_str()?.to_ascii_lowercase().as_str(),
                    "png" | "jpeg" | "jpg" | "gif" | "bmp" | "tif" | "tiff" | "webp"
                ) {
                    return None;
                }
                let f = fs::OpenOptions::new()
                    .read(true)
                    .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
                    .custom_flags(FILE_FLAG_OPEN_NO_RECALL.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
                    .open(file)
                    .ok()?;
                let info = f.metadata().ok()?;
                if info.file_attributes() & excluded != 0 || info.len() > 12 << 20 {
                    return None;
                }
                let mut bytes = Vec::new();
                f.take(12 << 20).read_to_end(&mut bytes).ok()?;
                Some(Source::Bytes(bytes.into()))
            }
        }
    }
}

#[test]
fn local_names_use_utf8_and_stay_under_the_document() {
    assert_eq!(
        image_name("%ED%95%9C%20%EA%B8%80.bmp").as_deref(),
        Some("한 글.bmp")
    );
    for value in [
        "%2F%2Fshare/test.png",
        "a/%2e%2e/file.png",
        "C%3a/foo.png",
        "%5c%5Chost/file.png",
        "a%00.png",
    ] {
        assert!(image_name(value).is_none());
    }
}
#[derive(Clone)]
struct Style {
    font: Font,
    left: f32,
    pre: bool,
    quote: bool,
    align: Align,
}
struct Reader<'a> {
    ink: Ink,
    images: Images<'a>,
    p: Paragraph,
    blocks: Vec<Block>,
    lists: Vec<Option<usize>>,
    pending_space: bool,
    budget: usize,
    attempts: usize,
}
pub(super) fn read(data: &str, ink: Ink, images: Images<'_>) -> Vec<Block> {
    let doc = Html::parse_document(data);
    let base = Style {
        font: body(ink),
        left: 0.,
        pre: false,
        quote: false,
        align: Align::Left,
    };
    let mut reader = Reader {
        images,
        ink,
        p: paragraph(ink),
        blocks: vec![],
        lists: vec![],
        pending_space: false,
        budget: 32 << 20,
        attempts: 128,
    };
    reader.walk(doc.root_element(), &base, 0);
    reader.flush();
    reader.blocks
}
fn hidden(n: ElementRef) -> bool {
    n.attr("hidden").is_some()
        || n.attr("aria-hidden") == Some("true")
        || matches!(
            n.value().name(),
            "head"
                | "script"
                | "style"
                | "form"
                | "button"
                | "iframe"
                | "canvas"
                | "object"
                | "embed"
                | "svg"
                | "noscript"
                | "template"
                | "audio"
                | "video"
                | "nav"
        )
}
fn simple_css(style: &mut Style, css: &str, ink: Ink) -> bool {
    for prop in css.split(';') {
        let Some((key, value)) = prop.split_once(':') else {
            continue;
        };
        let v = value.trim();
        match key.trim() {
            "display" if v == "none" => return false,
            "visibility" if v == "hidden" => return false,
            "font-weight" => style.font.bold = v == "bold" || number(v) >= 600.,
            "font-style" => style.font.italic = v == "italic",
            "text-decoration" => {
                style.font.underline = v.contains("underline");
                style.font.strike = v.contains("line-through")
            }
            "text-align" => {
                style.align = match v {
                    "center" => Align::Center,
                    "right" => Align::Right,
                    "justify" => Align::Justify,
                    _ => Align::Left,
                }
            }
            "font-size" if v.ends_with("pt") || v.ends_with("px") => {
                style.font.size = length(v).clamp(9., 32.)
            }
            "white-space" if v.starts_with("pre") => style.pre = true,
            "color" => {
                if let Some(c) = rgb(v) {
                    let light = (((c >> 16) & 255) * 3 + ((c >> 8) & 255) * 6 + (c & 255)) / 10;
                    if (ink.dark && light > 125) || (!ink.dark && light < 160) {
                        style.font.color = c
                    }
                }
            }
            _ => {}
        }
    }
    true
}
impl Reader<'_> {
    fn flush(&mut self) {
        if !self.p.runs.is_empty() {
            self.blocks
                .push(std::mem::replace(&mut self.p, paragraph(self.ink)).into())
        }
        self.pending_space = false;
    }
    fn text(&mut self, s: &str, style: &Style) {
        if style.pre {
            self.p.push(s, &style.font);
            return;
        }
        for part in s.split_inclusive(char::is_whitespace) {
            let word = part.trim_end();
            if !word.is_empty() {
                if self.pending_space && !self.p.runs.is_empty() {
                    self.p.push(" ", &style.font)
                }
                self.p.push(word, &style.font);
            }
            self.pending_space = word.len() != part.len();
        }
    }
    fn table(&mut self, elem: ElementRef, style: &Style, depth: usize) {
        let mut rows = Vec::new();
        let mut widths: Vec<f32> = vec![];
        let mut active = std::collections::HashMap::<usize, usize>::new();
        for tr in elem
            .descendants()
            .filter_map(ElementRef::wrap)
            .filter(|el| {
                el.value().name() == "tr"
                    && el
                        .ancestors()
                        .filter_map(ElementRef::wrap)
                        .find(|a| a.value().name() == "table")
                        == Some(elem)
            })
            .take(3000)
        {
            let mut row = Row::default();
            let mut pos = 0;
            for cell in tr
                .child_elements()
                .filter(|c| matches!(c.value().name(), "td" | "th"))
                .take(128)
            {
                while active.get(&pos).is_some_and(|end| *end > rows.len()) {
                    row.cells.push(Cell {
                        skip: true,
                        ..Default::default()
                    });
                    pos += 1
                }
                let mut st = style.clone();
                let head = cell.value().name() == "th";
                st.font.bold |= head;
                st.font.size = 11.;
                let before = self.blocks.len();
                self.walk(cell, &st, depth + 1);
                self.flush();
                let mut content = self.blocks.split_off(before);
                for block in &mut content {
                    if let Block::P(p) = block {
                        p.after = 0.;
                        p.before = 0.;
                        p.left = 0.
                    }
                }
                let down = cell
                    .attr("rowspan")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 64);
                if down > 1 {
                    active.insert(pos, rows.len() + down);
                }
                let span = cell
                    .attr("colspan")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 64);
                if widths.len() <= pos {
                    widths.resize(pos + 1, 3.)
                }
                let length = cell.text().flat_map(str::chars).take(28).count().max(3) as f32;
                if span == 1 {
                    widths[pos] = widths[pos].max(length.sqrt())
                }
                row.cells.push(Cell {
                    content,
                    down,
                    width: span as f32,
                    fill: head.then(|| shade(self.ink)),
                    border: Some((self.ink.line, 0.6)),
                    ..Default::default()
                });
                pos += span;
            }
            if !row.cells.is_empty() {
                rows.push(row)
            }
        }
        for r in &mut rows {
            let mut i = 0;
            for c in &mut r.cells {
                let n = (c.width as usize).max(1);
                c.width = widths.iter().skip(i).take(n).sum::<f32>().max(2.);
                i += n;
            }
        }
        self.blocks.push(Block::Table(rows));
    }
    fn walk(&mut self, n: ElementRef, base: &Style, depth: usize) {
        if depth > 72 || hidden(n) || self.blocks.len() > 60_000 {
            return;
        }
        let key = n.value().name();
        let mut s = base.clone();
        let block = matches!(
            key,
            "p" | "div"
                | "section"
                | "article"
                | "header"
                | "footer"
                | "main"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "hr"
                | "figure"
                | "figcaption"
                | "pre"
                | "blockquote"
                | "li"
                | "ol"
                | "ul"
                | "dt"
                | "dd"
                | "table"
        );
        if block {
            self.flush()
        }
        if !simple_css(&mut s, n.attr("style").unwrap_or(""), self.ink) {
            return;
        }
        match key {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                s.font.bold = true;
                s.font.size = match key {
                    "h1" => 24.,
                    "h2" => 19.,
                    "h3" => 16.,
                    _ => 14.,
                };
                self.p.before = if self.blocks.is_empty() { 0. } else { 12. };
                self.p.after = 8.;
            }
            "b" | "strong" | "dt" => s.font.bold = true,
            "i" | "em" => s.font.italic = true,
            "small" | "figcaption" => {
                s.font.size = 10.;
                s.font.color = self.ink.soft
            }
            "del" | "strike" | "s" => s.font.strike = true,
            "a" => {
                s.font.href = n.attr("href").filter(|s| s.len() <= 4096).map(Into::into);
                s.font.color = self.ink.accent;
                s.font.underline = true
            }
            "u" | "ins" => s.font.underline = true,
            "sup" => s.font.script = 1,
            "sub" => s.font.script = -1,
            "pre" => {
                s.pre = true;
                s.left += 10.;
                s.font = mono(self.ink)
            }
            "code" | "kbd" => {
                s.font = Font {
                    href: s.font.href.clone(),
                    ..mono(self.ink)
                };
                s.font.highlight = Some(shade(self.ink))
            }
            "blockquote" => {
                s.quote = true;
                s.left += 14.;
                s.font.color = self.ink.soft
            }
            "br" => {
                self.p.push("\n", &s.font);
                return;
            }
            "hr" => {
                self.p.fill = Some(self.ink.line);
                self.p.line = 2.;
                self.p.add(" ")
            }
            "ol" | "ul" => {
                self.lists.push(
                    (key == "ol")
                        .then(|| n.attr("start").and_then(|v| v.parse().ok()).unwrap_or(1)),
                );
                s.left += 16.
            }
            "li" => {
                let bullet = match self.lists.last_mut() {
                    Some(Some(i)) => {
                        let text = format!("{i}. ");
                        *i = i.saturating_add(1);
                        text
                    }
                    _ => "• ".into(),
                };
                self.p.push(&bullet, &s.font);
                self.p.after = 4.;
                self.p.indent = -13.;
            }
            "input" if n.attr("type") == Some("checkbox") => {
                if self.p.runs.len() == 1 && self.p.runs[0].0 == "• " {
                    self.p.runs.clear()
                }
                self.p.push(
                    if n.attr("checked").is_some() {
                        "☑ "
                    } else {
                        "☐ "
                    },
                    &Font {
                        color: self.ink.accent,
                        ..s.font.clone()
                    },
                );
                return;
            }
            "table" => {
                if depth < 40 {
                    self.table(n, &s, depth)
                }
                return;
            }
            "img" => {
                if self.budget > 0
                    && self.attempts > 0
                    && let Some(src) = n.attr("src").and_then(|v| {
                        self.attempts -= 1;
                        self.images.load(v)
                    })
                {
                    self.budget = self.budget.saturating_sub(match &src {
                        Source::Bytes(bytes) => bytes.len(),
                        #[cfg(feature = "formats")]
                        Source::Part(..) => 0,
                    });
                    self.flush();
                    self.blocks.push(Block::Image(Image::new(
                        src,
                        n.attr("width").map_or(0., number) * 0.75,
                        0.,
                    )));
                } else if let Some(alt) = n.attr("alt") {
                    self.text(alt, &s)
                }
                return;
            }
            _ => {}
        }
        for child in n.children() {
            if let Some(el) = ElementRef::wrap(child) {
                self.walk(el, &s, depth + 1)
            } else if let Some(text) = child.value().as_text() {
                if text.trim().is_empty() && self.p.runs.is_empty() && !s.pre {
                    continue;
                }
                self.p.align = s.align;
                self.p.left = s.left;
                if s.quote {
                    self.p.rule = Some(self.ink.accent)
                }
                if s.pre {
                    self.p.fill = Some(shade(self.ink));
                    self.p.right = 10.;
                    self.p.spacing = 1.2
                }
                self.text(text, &s)
            }
        }
        if matches!(key, "ul" | "ol") {
            self.lists.pop();
        }
        // The line break in front of the end of a code block is no line of its own.
        if key == "pre"
            && let Some((tail, _)) = self.p.runs.last_mut()
        {
            tail.truncate(tail.trim_end_matches(['\n', '\r']).len());
        }
        if block {
            self.flush()
        }
    }
}
