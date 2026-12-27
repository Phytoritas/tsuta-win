//! The editor needs both the pixels Trellis shows and hit targets in those pixels.
//! Keep DirectWrite objects on the thread that laid out the pages.
use super::*;
use crate::api::{Document, Picture};
use std::{ops::Range, sync::Arc};
use windows::Win32::Graphics::DirectWrite::DWRITE_HIT_TEST_METRICS;

pub struct Markdown {
    book: Book,
}

/// UTF-8 byte range in the page's text, with its measured rectangle in points.
pub struct Hit {
    pub bytes: Range<usize>,
    pub area: Rect,
    pub link: Option<Arc<str>>,
}

impl Markdown {
    pub fn open(source: &str, path: &Path, ink: Ink, height: f32) -> Result<Self, Trouble> {
        Self::tracked(source, path, ink, height, &mut |_, _| {})
    }

    /// The same parser pass feeds the editor's source map. In particular, text
    /// immediately following a long link is never looked up in its destination.
    pub fn tracked(
        source: &str,
        path: &Path,
        ink: Ink,
        height: f32,
        trace: &mut dyn FnMut(&str, Range<usize>),
    ) -> Result<Self, Trouble> {
        let mut blocks = markdown_with(source, ink, Images::Local(path), trace);
        if blocks.is_empty() {
            blocks.push(paragraph(ink).into());
        }
        let width = f32::from(ink.width).clamp(80., 1500.);
        let side = (width * 0.036).clamp(10., 30.);
        let section = Section {
            size: (width, height.clamp(80., 2400.)),
            margin: [side, 6., side, 6.],
            ..Default::default()
        };
        Ok(Self {
            book: Book::new(blocks, section, false)?,
        })
    }

    pub fn page(&mut self, index: usize) -> Option<(&str, (f32, f32))> {
        let (page, size) = self.book.page(index)?;
        Some((&page.words, size))
    }

    pub fn draw(&mut self, index: usize, width: u32) -> Option<Picture> {
        self.book.draw(index, width)
    }

    /// Hit-test only pages in view. Paginated paragraphs may share an oversized layout.
    pub fn hits(&mut self, index: usize) -> Vec<Hit> {
        let mut hits = Vec::new();
        let Some((page, _)) = self.book.page(index) else {
            return hits;
        };
        let mut at = 0;
        for mark in &page.marks {
            let Mark::Text(rect, layout, skip) = mark else {
                continue;
            };
            if at > 0 {
                at += 1;
            }
            let Some(text) = page.words.get(at..at + layout.bytes) else {
                break;
            };
            let mut pos = 0;
            for (byte, ch) in text.char_indices() {
                let mut m = DWRITE_HIT_TEST_METRICS::default();
                let ok = unsafe {
                    layout
                        .obj
                        .HitTestTextPosition(pos, false, &mut 0., &mut 0., &mut m)
                };
                if ok.is_ok() && m.top < rect.h + skip && m.top + m.height > *skip {
                    let link = layout.links.iter().find(|(r, _)| {
                        (r.startPosition..r.startPosition + r.length).contains(&pos)
                    });
                    hits.push(Hit {
                        bytes: at + byte..at + byte + ch.len_utf8(),
                        area: Rect::new(rect.x + m.left, rect.y + m.top - skip, m.width, m.height),
                        link: link.map(|(_, href)| href.clone()),
                    });
                }
                pos += ch.len_utf16() as u32;
            }
            at += layout.bytes;
        }
        hits
    }

    /// Copy visible text, without punctuation used for styling or a layout pass.
    pub fn plain(source: &str) -> String {
        fn append(out: &mut String, blocks: Vec<Block>) {
            for block in blocks {
                match block {
                    Block::P(p) => {
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str(&p.text());
                    }
                    Block::Table(rows) => {
                        for row in rows {
                            for cell in row.cells {
                                append(out, cell.content);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut text = String::new();
        append(&mut text, markdown(source, Ink::default(), Images::None));
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

    #[test]
    fn local_bitmap_and_link_boxes_use_the_same_page_as_visible_text() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
        let folder = std::env::temp_dir().join(format!("markdown-view-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let image = folder.join("한 글.bmp");
        let mut bmp = vec![0u8; 54 + 12 * 12 * 3];
        bmp[..2].copy_from_slice(b"BM");
        let size = bmp.len() as u32;
        bmp[2..6].copy_from_slice(&size.to_le_bytes());
        bmp[10] = 54;
        bmp[14] = 40;
        bmp[18] = 12;
        bmp[22] = 12;
        bmp[26] = 1;
        bmp[28] = 24;
        for pixel in bmp[54..].as_chunks_mut::<3>().0 {
            pixel[2] = 255;
        }
        std::fs::write(&image, bmp).unwrap();
        let source = "# 한글 🦀\n\n**bold** and [안녕](https://example.org/) [^a]\n\n![missing](한%20글.bmp)\n\n![remote](//network/a.jpg)\n\n[^a]: footnote";
        let mut page =
            Markdown::open(source, &folder.join("file.md"), Ink::default(), 600.).unwrap();
        std::fs::remove_file(&image).unwrap();
        std::fs::remove_dir(folder).unwrap();
        let text = page.page(0).unwrap().0.to_owned();
        assert!(
            text.contains("remote") && text.contains("footnote") && !text.contains("missing"),
            "{text}"
        );
        let hits = page.hits(0);
        let link = hits
            .iter()
            .filter(|h| h.link.as_deref() == Some("https://example.org/"))
            .map(|h| &text[h.bytes.clone()])
            .collect::<String>();
        assert_eq!(link.trim(), "안녕");
        assert!(hits.iter().any(|h| h.link.as_deref() == Some("#a")));
        assert!(
            hits.iter()
                .all(|h| text.get(h.bytes.clone()).is_some() && h.area.h > 0.)
        );
        let picture = page.draw(0, 1000).unwrap();
        assert!(
            picture
                .pixels
                .as_chunks::<4>()
                .0
                .contains(&[0, 0, 255, 255])
        );
        drop(page);
        unsafe { CoUninitialize() };
    }
}
