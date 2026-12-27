use super::*;
use crate::api::{Document, Picture, Trouble};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub struct Book {
    blocks: VecDeque<Block>,
    section: Section,
    first: bool,
    renderer: Renderer,
    pages: Vec<Page>,
    sizes: Vec<(f32, f32)>,
    paper: bool,
}
impl Book {
    #[cfg(feature = "formats")]
    pub fn open(
        blocks: Vec<Block>,
        section: Section,
        paper: bool,
    ) -> Result<Box<dyn Document>, Trouble> {
        Ok(Box::new(Self::new(blocks, section, paper)?))
    }

    pub(crate) fn new(blocks: Vec<Block>, section: Section, paper: bool) -> Result<Self, Trouble> {
        if blocks.is_empty() {
            return Err(Trouble::Broken);
        }
        let mut book = Self {
            blocks: blocks.into(),
            section,
            first: true,
            renderer: Renderer::new()?,
            pages: Vec::new(),
            sizes: Vec::new(),
            paper,
        };
        book.advance();
        Ok(book)
    }
    pub(crate) fn page(&mut self, index: usize) -> Option<(&Page, (f32, f32))> {
        while self.pages.len() <= index && !self.blocks.is_empty() {
            self.advance()
        }
        Some((self.pages.get(index)?, *self.sizes.get(index)?))
    }
    fn advance(&mut self) {
        if self.pages.len() >= 5000 {
            self.blocks.clear();
            return;
        }
        while matches!(self.blocks.front(), Some(Block::Section(..))) {
            if let Some(Block::Section(s, _)) = self.blocks.pop_front() {
                self.section = *s;
                self.first = true
            }
        }
        let s = &self.section;
        let (w, h) = (s.size.0.clamp(30., 5000.), s.size.1.clamp(30., 5000.));
        let [l, t, r, b] = s.margin;
        let mut columns = s.columns.clamp(1, 16);
        let mut gap = s.gap;
        let mut page = Page {
            background: self.paper.then_some(0xffffff),
            ..Default::default()
        };
        let mut end = t;
        {
            let (head, foot) = if s.title_page && self.first {
                (&s.first_head, &s.first_foot)
            } else {
                (&s.head, &s.foot)
            };
            let n = self.pages.len() + 1;
            self.renderer
                .fixed(&mut page, head, Rect::new(l, s.header, w - l - r, t), n);
            self.renderer.fixed(
                &mut page,
                foot,
                Rect::new(l, h - s.footer - 14., w - l - r, b),
                n,
            );
        }
        self.first = false;
        let mut bottom = (h - b).max(t + 16.);
        let mut next = None;
        let mut col = 0;
        let mut top = t;
        'columns: while col < columns {
            let column = ((w - l - r - gap * (columns - 1) as f32) / columns as f32).max(16.);
            let x = l + (column + gap) * col as f32;
            col += 1;
            let mut y = top;
            let mut after = 0f32;
            while let Some(block) = self.blocks.pop_front() {
                let avail = bottom - y;
                match block {
                    Block::Page => break 'columns,
                    Block::Column => break,
                    Block::Section(new, continuous) => {
                        if !continuous || new.size != s.size {
                            next = Some(new);
                            break 'columns;
                        }
                        if new.columns != columns {
                            columns = new.columns.clamp(1, 16);
                            gap = new.gap;
                            top = end;
                            col = 0;
                            next = Some(new);
                            if top + 18. >= bottom {
                                break 'columns;
                            }
                            continue 'columns;
                        }
                        next = Some(new);
                    }
                    Block::P(mut p) => {
                        let gap = if y <= t {
                            p.before
                        } else {
                            p.before.max(after)
                        };
                        let width = (column - p.left - p.right - p.indent.max(0.)).max(4.);
                        let Some(layout) = self.renderer.layout(&p, width) else {
                            continue;
                        };
                        let mut height = layout.height;
                        let mut partial = false;
                        if gap + height > avail + 0.1 {
                            if y > t
                                && (height + gap <= bottom - t
                                    && (!self.paper || layout.lines.len() <= 3)
                                    || avail
                                        < gap + layout.lines.first().map_or(0., |line| line.height))
                            {
                                self.blocks.push_front(Block::P(p));
                                break;
                            }
                            let mut count = 0;
                            height = 0.;
                            for line in &layout.lines {
                                if height + line.height + gap > avail + 0.1 && count > 0 {
                                    break;
                                }
                                count += line.length as usize;
                                height += line.height;
                            }
                            if count > 0
                                && count
                                    < p.runs
                                        .iter()
                                        .map(|(v, _)| v.encode_utf16().count())
                                        .sum::<usize>()
                            {
                                let rest = split(&mut p, count);
                                self.blocks.push_front(Block::P(rest));
                                partial = true;
                            }
                        }
                        y += gap;
                        let rect = Rect::new(x + p.left + p.indent, y, width, height);
                        paragraph(&mut page, &p, layout, rect);
                        y += height;
                        after = p.after;
                        if partial {
                            end = end.max(y);
                            break;
                        }
                    }
                    Block::Image(img) => {
                        let (mut iw, mut ih) = (img.w, img.h);
                        if !(iw > 0. && ih > 0.) {
                            let Some((bw, bh)) = self.renderer.dimensions(&img.src) else {
                                continue;
                            };
                            if iw > 0. {
                                ih = iw * bh / bw
                            } else if ih > 0. {
                                iw = ih * bw / bh
                            } else {
                                iw = bw;
                                ih = bh
                            }
                        }
                        let k = if img.anchor.is_some() {
                            1.
                        } else {
                            1f32.min(column / iw).min((bottom - t) / ih)
                        };
                        iw *= k;
                        ih *= k;
                        let (left, top) = if let Some(pos) = img.anchor {
                            pos
                        } else {
                            if y > t && ih + after > avail + 0.1 {
                                self.blocks.push_front(Block::Image(img));
                                break;
                            }
                            let left = x + match img.align {
                                Align::Center => (column - iw) / 2.,
                                Align::Right => column - iw,
                                _ => 0.,
                            };
                            let top = y + after;
                            y = top + ih;
                            after = if self.paper { 0. } else { 8. };
                            (left, top)
                        };
                        let mark = Mark::Image(Rect::new(left, top, iw, ih), img.src, img.crop);
                        if img.behind {
                            page.marks.insert(0, mark)
                        } else {
                            page.marks.push(mark)
                        }
                    }
                    Block::Table(mut rows) => {
                        let mut taken = 0;
                        y += after;
                        after = 0.;
                        for row in &rows {
                            let height = self.renderer.row_height(row, column);
                            if y > t && y + height > bottom + 0.1 {
                                break;
                            }
                            self.renderer
                                .row(&mut page, row, Rect::new(x, y, column, height));
                            y += height;
                            taken += 1;
                            if y >= bottom {
                                break;
                            }
                        }
                        if taken < rows.len() {
                            rows.drain(..taken);
                            self.blocks.push_front(Block::Table(rows));
                            end = end.max(y);
                            break;
                        }
                        if !self.paper {
                            after = 10.
                        }
                    }
                    Block::TextBox {
                        content,
                        mut area,
                        horizontal,
                        vertical,
                    } => {
                        area.x += match horizontal {
                            Align::Center => (w - area.w) / 2.,
                            Align::Right => w - area.w,
                            _ => 0.,
                        };
                        area.y += match vertical {
                            Align::Center => (h - area.h) / 2.,
                            Align::Right => h - area.h,
                            _ => 0.,
                        };
                        self.renderer
                            .fixed(&mut page, &content, area.inset(7.2, 3.6), 0)
                    }
                    Block::Note(blocks) => {
                        let height = self.renderer.fixed_height(&blocks, column) + 5.;
                        bottom = (bottom - height).max(y);
                        page.marks
                            .push(Mark::Line(Rect::new(x, bottom, 90., 0.), 0, 0.6));
                        self.renderer.fixed(
                            &mut page,
                            &blocks,
                            Rect::new(x, bottom + 5., column, height),
                            0,
                        );
                    }
                }
                end = end.max(y);
            }
        }
        if let Some(section) = next {
            self.section = *section;
            self.first = true
        }
        self.sizes.push((
            w,
            if self.paper {
                h
            } else {
                (end + b).clamp(18., h)
            },
        ));
        self.pages.push(page);
    }
}
impl Document for Book {
    fn sizes(&self) -> &[(f32, f32)] {
        &self.sizes
    }
    fn more(&mut self) -> bool {
        let start = Instant::now();
        while !self.blocks.is_empty() && start.elapsed() < Duration::from_millis(9) {
            self.advance()
        }
        !self.blocks.is_empty()
    }
    fn paper(&self) -> bool {
        self.paper
    }
    fn draw(&mut self, page: usize, width: u32) -> Option<Picture> {
        self.renderer
            .draw(self.pages.get(page)?, *self.sizes.get(page)?, width)
    }
    fn text(&mut self, found: &mut dyn FnMut(usize, &str) -> bool) {
        let mut at = 0;
        loop {
            while at < self.pages.len() {
                if !found(at, &self.pages[at].words) {
                    return;
                }
                at += 1
            }
            if self.blocks.is_empty() {
                return;
            }
            self.advance()
        }
    }
}
fn split(p: &mut Paragraph, mut count: usize) -> Paragraph {
    let runs = std::mem::take(&mut p.runs);
    let mut tail = p.clone();
    tail.indent = 0.;
    tail.before = 0.;
    for (text, font) in runs {
        if count == 0 {
            tail.runs.push((text, font));
            continue;
        }
        let mut offset = 0;
        for c in text.chars() {
            if count < c.len_utf16() {
                break;
            }
            count -= c.len_utf16();
            offset += c.len_utf8();
        }
        if offset > 0 {
            p.push(&text[..offset], &font)
        }
        tail.push(&text[offset..], &font);
    }
    tail
}
fn paragraph(page: &mut Page, p: &Paragraph, mut layout: Layout, r: Rect) {
    if let Some(fill) = p.fill {
        page.box_fill(Rect::new(r.x - 4., r.y, r.w + 8., r.h), fill)
    }
    if let Some(rule) = p.rule {
        page.marks
            .push(Mark::Line(Rect::new(r.x - 7., r.y, 0., r.h), rule, 2.))
    }
    let text = p.text();
    layout.bytes = text.len();
    page.words(&text);
    page.add_layout(r, layout, 0.);
}
impl Renderer {
    pub fn fixed_height(&self, blocks: &[Block], width: f32) -> f32 {
        blocks
            .iter()
            .map(|block| match block {
                Block::P(p) => self
                    .layout(p, width - p.left - p.right)
                    .map_or(0., |l| l.height + p.before + p.after),
                Block::Image(i) => i.h * (width / i.w.max(1.)).min(1.),
                Block::Table(rows) => rows.iter().map(|r| self.row_height(r, width)).sum(),
                _ => 0.,
            })
            .sum()
    }
    pub fn fixed(&self, page: &mut Page, blocks: &[Block], r: Rect, n: usize) {
        let mut y = r.y;
        for block in blocks {
            match block {
                Block::P(p) => {
                    let mut p = p.clone();
                    if n != 0 {
                        for (text, _) in &mut p.runs {
                            if text.contains('\u{f001}') {
                                *text = text.replace('\u{f001}', &n.to_string())
                            }
                        }
                    }
                    y += p.before;
                    let width = (r.w - p.left - p.right - p.indent.max(0.)).max(1.);
                    if let Some(layout) = self.layout(&p, width) {
                        let area = Rect::new(r.x + p.left + p.indent, y, width, layout.height);
                        paragraph(page, &p, layout, area);
                        y += area.h + p.after;
                    }
                }
                Block::Image(img) => {
                    let scale = (r.w / img.w.max(1.)).min(1.);
                    let (left, top) = img.anchor.unwrap_or((r.x, y));
                    page.marks.push(Mark::Image(
                        Rect::new(left, top, img.w * scale, img.h * scale),
                        img.src.clone(),
                        img.crop,
                    ));
                    if img.anchor.is_none() {
                        y += img.h * scale
                    }
                }
                Block::Table(rows) => {
                    for row in rows {
                        let h = self.row_height(row, r.w);
                        self.row(page, row, Rect::new(r.x, y, r.w, h));
                        y += h;
                    }
                }
                _ => {}
            }
        }
    }
    pub fn row_height(&self, row: &Row, width: f32) -> f32 {
        let total = row
            .cells
            .iter()
            .map(|c| c.width.max(1.))
            .sum::<f32>()
            .max(1.);
        row.cells
            .iter()
            .filter(|c| !c.skip)
            .map(|c| {
                (self.fixed_height(&c.content, (width * c.width.max(1.) / total - 8.).max(2.)) + 4.)
                    / c.down.max(1) as f32
            })
            .fold(row.height.max(4.), f32::max)
    }
    pub fn row(&self, page: &mut Page, row: &Row, area: Rect) {
        let mut x = area.x;
        let total = row
            .cells
            .iter()
            .map(|c| c.width.max(1.))
            .sum::<f32>()
            .max(1.);
        for c in &row.cells {
            let w = area.w * c.width.max(1.) / total;
            if !c.skip {
                let r = Rect::new(x, area.y, w, area.h * c.down.max(1) as f32);
                page.marks.push(Mark::Rect(
                    r,
                    Pen {
                        stroke: c.border,
                        fill: c.fill,
                    },
                    0.,
                ));
                self.fixed(page, &c.content, r.inset(4., 2.), 0);
            }
            x += w;
        }
    }
}
