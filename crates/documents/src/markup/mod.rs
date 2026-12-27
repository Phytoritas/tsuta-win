//! Read-only markup. No scripts, browser, HTTP client or notebook kernel.
mod html;
mod preview;
#[cfg(not(feature = "formats"))]
use crate::flow::measures::*;
#[cfg(feature = "formats")]
use crate::{api::Document, flow::package::*};
use crate::{
    api::{Ink, Trouble},
    flow::*,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use html::Images;
pub use preview::Markdown;
#[cfg(feature = "formats")]
use serde_json::Value;
use std::path::Path;

fn body(ink: Ink) -> Font {
    Font {
        family: "Pretendard".into(),
        east: "Pretendard".into(),
        size: 12.4,
        color: ink.text,
        ..Default::default()
    }
}
fn mono(ink: Ink) -> Font {
    Font {
        family: "Cascadia Mono".into(),
        size: 10.6,
        ..body(ink)
    }
}
fn paragraph(ink: Ink) -> Paragraph {
    Paragraph {
        spacing: 1.3,
        after: 8.,
        ..Paragraph::new(body(ink))
    }
}
fn shade(ink: Ink) -> u32 {
    let mut result = 0u32;
    for k in [0, 8, 16] {
        result |= ((((ink.ground >> k) & 255) * 3 + ((ink.line >> k) & 255)) / 4) << k
    }
    result
}
fn embedded(base64: &str) -> Option<Source> {
    if base64.len() > 24 << 20 {
        return None;
    }
    let encoded = base64
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect::<Vec<_>>();
    Some(Source::Bytes(STANDARD.decode(encoded).ok()?.into()))
}
#[cfg(feature = "formats")]
fn decode(bytes: &[u8]) -> String {
    if let Some((enc, offset)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc.decode(&bytes[offset..]).0.into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => encoding_rs::EUC_KR.decode(bytes).0.into_owned(),
    }
}
fn markdown(s: &str, ink: Ink, images: Images) -> Vec<Block> {
    markdown_with(s, ink, images, &mut |_, _| {})
}

fn markdown_with(
    s: &str,
    ink: Ink,
    images: Images,
    trace: &mut dyn FnMut(&str, std::ops::Range<usize>),
) -> Vec<Block> {
    use pulldown_cmark::{Event, Options, Parser};
    let flags = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH;
    let mut html = String::new();
    let events = Parser::new_ext(s, flags)
        .into_offset_iter()
        .map(|(event, span)| {
            match &event {
                Event::Text(t)
                | Event::Code(t)
                | Event::InlineMath(t)
                | Event::DisplayMath(t)
                | Event::Html(t) => trace(t, span),
                Event::TaskListMarker(checked) => trace(if *checked { "☑" } else { "☐" }, span),
                Event::SoftBreak | Event::HardBreak => trace("\n", span),
                _ => {}
            }
            event
        });
    pulldown_cmark::html::push_html(&mut html, events);
    html::read(&html, ink, images)
}
#[cfg(feature = "formats")]
fn lines(value: &Value) -> String {
    if let Some(a) = value.as_array() {
        a.iter().filter_map(|v| v.as_str()).collect()
    } else {
        value.as_str().unwrap_or("").to_owned()
    }
}
#[cfg(feature = "formats")]
fn code(blocks: &mut Vec<Block>, ink: Ink, text: &str, input: bool) {
    let mut p = paragraph(ink);
    p.left = 10.;
    p.right = 8.;
    p.base = mono(ink);
    if input {
        p.fill = Some(shade(ink));
        p.rule = Some(ink.accent)
    }
    p.add(text.trim_end());
    blocks.push(p.into())
}
#[cfg(feature = "formats")]
fn notebook(data: &[u8], ink: Ink, path: &Path) -> Result<Vec<Block>, Trouble> {
    let doc: Value = serde_json::from_slice(data).map_err(|_| Trouble::Broken)?;
    let cells = doc["cells"].as_array().ok_or(Trouble::Broken)?;
    let mut blocks = vec![];
    for c in cells.iter().take(5000) {
        let source = lines(&c["source"]);
        if c["cell_type"] == "markdown" {
            blocks.extend(markdown(&source, ink, Images::Local(path)));
        } else {
            let mut label = paragraph(ink);
            label.base = Font {
                size: 9.,
                color: ink.soft,
                ..mono(ink)
            };
            label.before = 6.;
            label.after = 4.;
            label.add(&format!(
                "In [{}]",
                c["execution_count"]
                    .as_u64()
                    .map(|n| n.to_string())
                    .unwrap_or_default()
            ));
            blocks.push(label.into());
            code(&mut blocks, ink, &source, true)
        }
        if let Some(outputs) = c["outputs"].as_array() {
            for output in outputs.iter().take(2000) {
                let data = &output["data"];
                if let Some(source) = ["image/png", "image/jpeg"].iter().find_map(|key| {
                    embedded(&lines(&data[key]))
                        .filter(|src| matches!(src,Source::Bytes(b) if !b.is_empty()))
                }) {
                    blocks.push(Block::Image(Image::new(source, 0., 0.)))
                } else if !data["text/html"].is_null() {
                    blocks.extend(html::read(&lines(&data["text/html"]), ink, Images::None))
                } else if let Some(text) = [&data["text/plain"], &output["text"], &output["evalue"]]
                    .into_iter()
                    .find(|s| !s.is_null())
                {
                    code(&mut blocks, ink, &lines(text), false)
                }
            }
        }
    }
    Ok(blocks)
}
#[cfg(feature = "formats")]
fn epub(bytes: &[u8], ink: Ink) -> Result<Vec<Block>, Trouble> {
    let pkg = Package::new(bytes)?;
    let container = pkg.xml("META-INF/container.xml")?;
    let root = parse(&container)?;
    let name = root
        .root_element()
        .desc("rootfile")
        .ok_or(Trouble::Broken)?
        .attr("full-path");
    let content = pkg.xml(name)?;
    let doc = parse(&content)?;
    let mut items = Links::new();
    for item in doc.descendants().filter(|e| e.name() == "item") {
        if let Some(key) = resolve(name, item.attr("href")) {
            items.insert(item.attr("id").into(), key);
        }
    }
    let mut blocks = Vec::new();
    let mut remaining = 12 << 20;
    for item in doc
        .descendants()
        .filter(|n| n.name() == "itemref")
        .take(512)
    {
        if item.attr("linear") == "no" {
            continue;
        }
        if let Some(key) = items.get(item.attr("idref"))
            && let Ok(data) = pkg.read(key, remaining)
        {
            remaining -= data.len();
            let part = html::read(&decode(&data), ink, Images::Embedded(&pkg, key));
            if !part.is_empty() && !blocks.is_empty() {
                blocks.push(Block::Page)
            }
            blocks.extend(part);
            if remaining == 0 || blocks.len() > 50_000 {
                break;
            }
        }
    }
    Ok(blocks)
}
#[cfg(feature = "formats")]
pub fn open(path: &Path, bytes: &[u8], ink: Ink) -> Result<Box<dyn Document>, Trouble> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ext != "epub" && bytes.len() > 32 << 20 {
        return Err(Trouble::Unsupported);
    }
    let blocks = match ext.as_str() {
        "html" | "htm" => html::read(&decode(bytes), ink, Images::Local(path)),
        "md" | "markdown" => markdown(&decode(bytes), ink, Images::Local(path)),
        "ipynb" => notebook(bytes, ink, path)?,
        "epub" => epub(bytes, ink)?,
        _ => return Err(Trouble::Unsupported),
    };
    let width = f32::from(ink.width).clamp(160., 900.);
    let side = (width * 0.036).max(12.);
    Book::open(
        blocks,
        Section {
            size: (width, 840.),
            margin: [side, 12., side, 12.],
            ..Default::default()
        },
        false,
    )
}

#[cfg(all(test, feature = "formats"))]
mod tests;
