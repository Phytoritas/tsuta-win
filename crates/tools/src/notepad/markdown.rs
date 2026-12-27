//! Read-only Markdown over the same source document. No preview data enters a draft.
mod render;

use super::*;
use crate::frame::Point;
use render::{Frame, Glyph, Request, Worker};
use std::ops::Range;
use std::sync::Arc;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

#[derive(Default)]
pub(super) struct Preview {
    worker: Option<Worker>,
    requested: Option<Request>,
    presented: Option<Request>,
    frame: Option<Frame>,
    generation: u64,
    typing: bool,
    failed: bool,
    area: Rect,
    factor: f32,
    link: Option<Arc<str>>,
}

impl Preview {
    pub fn edited(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.typing = true;
        self.link = None;
    }

    pub fn contains(&self, point: Point) -> bool {
        self.area.contains(point)
    }

    fn request(&mut self, ui: &Ui<'_>, doc: &Document, zoom: u16) {
        let ink = ui.theme.page_ink(((self.area.w - 12.) * 12.4 / zoom as f32).round().clamp(80., 900.) as u16);
        self.factor = (zoom as f32 / 12.4).min((self.area.w - 12.) / f32::from(ink.width));
        let pixels = (f32::from(ink.width) * ui.scale * self.factor).round().clamp(1., 4096.) as u32;
        let height = (self.area.h / self.factor).ceil().clamp(80., 2400.) as u16;
        let request = Request { generation: self.generation, ink, pixels, height, top: doc.top };
        if self.requested != Some(request) {
            if self.worker.is_none() {
                self.worker = Worker::new();
            }
            self.failed = self.worker.as_ref().is_none_or(|w| !w.submit(request, doc, ui.hwnd.0 as isize, self.typing));
            self.requested = Some(request);
            self.typing = false;
        }
        if let Some(worker) = &self.worker {
            while let Ok((key, frame)) = worker.replies.try_recv() {
                if key == request {
                    self.presented = Some(key);
                    self.failed = frame.is_none();
                    self.frame = frame;
                }
            }
        }
    }

    fn origin(&self, frame: &Frame) -> Point {
        let width = self.requested.map_or(0., |req| f32::from(req.ink.width) * self.factor);
        Point { x: self.area.x + (self.area.w - 12. - width) * 0.5, y: self.area.y - frame.offset * self.factor }
    }

    fn hit(&self, point: Point) -> Option<(&Glyph, Point)> {
        if self.presented != self.requested {
            return None;
        }
        let frame = self.frame.as_ref()?;
        let origin = self.origin(frame);
        let p = Point { x: (point.x - origin.x) / self.factor, y: (point.y - origin.y) / self.factor };
        let glyph = frame.pages.iter().flat_map(|s| &s.glyphs).min_by_key(|g| {
            let r = g.area;
            let dx = (p.x - r.right()).max(r.x - p.x).max(0.);
            let dy = (p.y - r.bottom()).max(r.y - p.y).max(0.);
            ((dy * 10.) as u32, (dx * 10.) as u32)
        })?;
        Some((glyph, p))
    }

    fn at(&self, point: Point) -> Option<usize> {
        let (glyph, p) = self.hit(point)?;
        Some(if p.x > glyph.area.center().x { glyph.file.end } else { glyph.file.start })
    }

    fn link_at(&self, point: Point) -> Option<Arc<str>> {
        if !self.contains(point) {
            return None;
        }
        let (glyph, p) = self.hit(point)?;
        glyph.area.contains(p).then(|| glyph.link.clone()).flatten()
    }

    fn selection(&self, selected: Range<usize>) -> Option<String> {
        if self.presented != self.requested {
            return None;
        }
        let pages = &self.frame.as_ref()?.pages;
        if selected.start < pages.first()?.span.start || selected.end > pages.last()?.span.end {
            return None;
        }
        let mut result = String::new();
        for page in pages {
            let mut hits = page.glyphs.iter().filter(|g| g.file.start < selected.end && g.file.end > selected.start);
            if let Some(first) = hits.next() {
                let last = hits.next_back().unwrap_or(first);
                if !result.is_empty() {
                    result.push('\n');
                }
                result.push_str(&page.text[first.bytes.start..last.bytes.end]);
            }
        }
        Some(result)
    }

    fn draw(&mut self, ui: &mut Ui<'_>, area: Rect, doc: &Document, zoom: u16) {
        if area.w < 30. || area.h < 10. {
            return;
        }
        self.area = area;
        self.request(ui, doc, zoom);
        let t = ui.theme;
        if self.failed || self.frame.is_none() {
            let label = if self.failed {
                tr("미리 보기를 열 수 없어요. 원문을 확인해 주세요.", "Preview unavailable. Open the source.")
            } else {
                tr("미리 보기를 준비하고 있어요…", "Preparing preview…")
            };
            ui.canvas.text(
                label,
                Rect::new(area.x + 12., area.y + 6., area.w - 24., 28.),
                Style::new(13., Weight::Regular),
                t.ink_soft,
            );
            return;
        }
        let frame = self.frame.as_ref().unwrap();
        let origin = self.origin(frame);
        let factor = self.factor;
        let width = self.requested.unwrap().ink.width as f32 * factor;
        let selected = doc.selected();
        let mut accessible = String::new();
        let mut end = doc.top;
        let scale = ui.scale;
        ui.canvas.clipped(area, |canvas| {
            for page in &frame.pages {
                let mut rect = Rect::new(origin.x, origin.y + page.top * factor, width, page.height * factor);
                if rect.overlap(area).is_empty() {
                    continue;
                }
                // Use one bitmap pixel per display pixel, including at fractional DPI.
                if (rect.w * scale - page.picture.width as f32).abs() < 1. {
                    rect = Rect::new(
                        canvas.snap(rect.x),
                        canvas.snap(rect.y),
                        page.picture.width as f32 / scale,
                        page.picture.height as f32 / scale,
                    );
                }
                canvas.picture(&page.picture, rect, 0., 1.);
                accessible.push_str(&page.text);
                accessible.push('\n');
                for g in &page.glyphs {
                    let r = g.area;
                    let r = Rect::new(origin.x + r.x * factor, origin.y + r.y * factor, r.w * factor, r.h * factor);
                    if r.y >= area.bottom() || r.bottom() < area.y {
                        continue;
                    }
                    end = end.max(g.file.end);
                    if !selected.is_empty() && g.file.start < selected.end && g.file.end > selected.start {
                        canvas.fill(r, t.accent_soft);
                    }
                }
            }
        });
        ui.document(area, PREVIEW, if accessible.trim().is_empty() { "Markdown" } else { &accessible });
        let visible =
            if frame.last && frame.offset == 0. && frame.pages.last().is_some_and(|p| (p.top + p.height) * factor <= area.h + 1.)
            {
                doc.len()
            } else {
                end.saturating_sub(doc.top).max(1)
            };
        ui.scrollbar(Rect::new(area.right() - 10., area.y, 10., area.h), READ_SCROLL, doc.top, visible, doc.len());
    }
}

impl Notepad {
    pub(super) fn reading(&self) -> bool {
        match self.doc().mode() {
            Mode::Source => false,
            Mode::Preview => true,
            Mode::Split => self.reading,
        }
    }

    pub(super) fn selection(&self) -> String {
        let selected = self.doc().selected();
        if !self.reading() {
            return self.doc().text(selected);
        }
        self.preview
            .selection(selected.clone())
            .unwrap_or_else(|| trellis_documents::markup::Markdown::plain(&self.doc().text(selected)))
    }

    pub(super) fn switch(&mut self, id: u64) {
        if !self.doc().is_markdown() {
            return;
        }
        let mode = match (id, self.doc().mode()) {
            (SPLIT, Mode::Split) => Mode::Source,
            (SPLIT, _) => Mode::Split,
            (_, Mode::Preview) => Mode::Source,
            _ => Mode::Preview,
        };
        self.doc_mut().mode = Some(mode);
        self.reading = false;
        self.rows.clear();
        self.follow = false;
        if mode == Mode::Source {
            self.preview = Preview::default();
        }
    }

    pub(super) fn edit_source(&mut self) {
        if self.doc().mode() == Mode::Preview {
            self.switch(TOGGLE);
        }
        self.reading = false;
    }

    pub(super) fn draw_document(&mut self, ui: &mut Ui<'_>, area: Rect) {
        let preview = match self.doc().mode() {
            Mode::Source => return self.draw_text(ui, area),
            Mode::Split => {
                let half = (area.w - 9.) * 0.5;
                self.draw_text(ui, Rect { w: half, ..area });
                ui.canvas.fill(Rect::new(area.x + half + 4., area.y, 1., area.h), ui.theme.line);
                Rect::new(area.x + half + 9., area.y, half, area.h)
            }
            Mode::Preview => {
                self.status = tr("미리 보기", "Preview").into();
                if self.follow {
                    let selection = self.doc().selected();
                    self.doc_mut().top = self.doc().nearby_start(selection.start, 256);
                    self.follow = false;
                }
                area
            }
        };
        self.preview.draw(ui, preview, &self.tabs[self.active], self.zoom);
    }

    pub(super) fn read_scroll(&mut self, key: u16) {
        let delta = if matches!(key, 33 | 34) { self.preview.area.h * 0.9 } else { self.zoom as f32 * 1.6 };
        self.scroll_preview(if matches!(key, 33 | 38) { -delta } else { delta })
    }

    pub(super) fn scroll_preview(&mut self, delta: f32) {
        let Some(frame) = &self.preview.frame else { return };
        let offset = frame.offset + delta / self.preview.factor;
        if delta > 0.
            && frame.last
            && frame
                .pages
                .last()
                .is_some_and(|p| p.top + p.height <= frame.offset + self.preview.area.h / self.preview.factor + 1.)
        {
            return;
        }
        let at = if offset <= 0. && frame.pages.first().is_some_and(|p| p.span.start < 32) {
            0
        } else if let Some(glyph) = frame.pages.iter().flat_map(|s| &s.glyphs).find(|g| g.area.y + g.area.h * 0.5 >= offset) {
            glyph.file.start
        } else {
            frame.pages.last().map_or(0, |p| p.span.end)
        };
        self.doc_mut().top = self.doc().boundary(at);
        self.follow = false;
    }

    pub(super) fn preview_pointer(&mut self, cx: &mut Context, event: Event) -> io::Result<()> {
        self.reading = true;
        cx.blur();
        let link = self.preview.link_at(cx.point);
        match event {
            Event::Release(_) => {
                if let Some(url) = self.preview.link.take().filter(|s| Some(s) == link.as_ref()) {
                    if let Some(name) = url.strip_prefix('#') {
                        let tag = format!("[^{name}]:");
                        if let Some(found) =
                            self.doc().find(&Document::search(&tag, false, true).map_err(io::Error::other)?, 0)?
                        {
                            self.doc_mut().set(found.start, false);
                            self.follow = true;
                        }
                    } else if web_link(&url) {
                        let result =
                            unsafe { ShellExecuteW(Some(cx.hwnd), w!("open"), &HSTRING::from(&*url), None, None, SW_SHOWNORMAL) };
                        if result.0 as isize <= 32 {
                            return Err(io::Error::other(tr("링크를 열 수 없어요.", "Unable to open this link.")));
                        }
                    }
                }
            }
            Event::Right(_) => {
                if let Some(id) =
                    cx.menu(&[(COPY, tr("복사", "Copy")), (SELECT, tr("모두 선택", "Select all")), (FIND, tr("찾기", "Find"))])
                {
                    self.command(cx, id)?;
                }
            }
            _ => {
                self.preview.link = if matches!(event, Event::Click(_)) && !cx.shift { link } else { None };
                if let Some(at) = self.preview.at(cx.point) {
                    if matches!(event, Event::Double(_)) {
                        let start = self.doc().line_start(at);
                        let end = self.doc().line_end(at);
                        self.doc_mut().anchor = start;
                        self.doc_mut().caret = end;
                    } else {
                        self.doc_mut().set(at, cx.shift || matches!(event, Event::Drag(_)));
                    }
                }
            }
        }
        Ok(())
    }
}

fn web_link(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && !host.is_empty()
        && !host.contains('@')
        && !url.contains(['\\', '"', '<', '>'])
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests;
