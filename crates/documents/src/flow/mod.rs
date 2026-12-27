//! A point-based display list shared by paginated text and fixed-layout slides.
pub(crate) mod measures;
#[cfg(feature = "formats")]
pub(crate) mod odf;
#[cfg(feature = "formats")]
pub(crate) mod package;
mod pages;
mod paint;
#[cfg(feature = "formats")]
use package::Package;
pub(crate) use pages::Book;
pub(crate) use paint::{Layout, Renderer};
use std::rc::Rc;

#[derive(Clone, PartialEq)]
pub struct Font {
    pub family: String,
    pub east: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: u32,
    pub highlight: Option<u32>,
    pub script: i8,
    pub href: Option<std::sync::Arc<str>>,
}
impl Default for Font {
    fn default() -> Self {
        Self {
            family: "Times New Roman".into(),
            east: "맑은 고딕".into(),
            size: 11.,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            color: 0,
            highlight: None,
            script: 0,
            href: None,
        }
    }
}
#[derive(Default, Clone, Copy, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}
#[derive(Clone)]
pub struct Paragraph {
    pub runs: Vec<(String, Font)>,
    pub base: Font,
    pub align: Align,
    pub left: f32,
    pub right: f32,
    pub indent: f32,
    pub before: f32,
    pub after: f32,
    pub spacing: f32,
    pub line: f32,
    pub tab: f32,
    pub fill: Option<u32>,
    pub rule: Option<u32>,
    pub wrap: bool,
}
impl Default for Paragraph {
    fn default() -> Self {
        Self {
            runs: Vec::new(),
            base: Font::default(),
            align: Align::Left,
            left: 0.,
            right: 0.,
            indent: 0.,
            before: 0.,
            after: 0.,
            spacing: 1.,
            line: 0.,
            tab: 36.,
            fill: None,
            rule: None,
            wrap: true,
        }
    }
}
impl Paragraph {
    pub fn new(base: Font) -> Self {
        Self {
            base,
            ..Default::default()
        }
    }
    pub fn push(&mut self, s: &str, font: &Font) {
        if s.is_empty() {
            return;
        }
        if let Some((tail, style)) = self.runs.last_mut()
            && style == font
        {
            tail.push_str(s)
        } else {
            self.runs.push((s.into(), font.clone()))
        }
    }
    pub fn add(&mut self, s: &str) {
        self.push(s, &self.base.clone())
    }
    pub fn text(&self) -> String {
        self.runs.iter().map(|(s, _)| s.as_str()).collect()
    }
}
#[derive(Clone)]
pub enum Source {
    #[cfg(feature = "formats")]
    Part(Package, String),
    Bytes(Rc<[u8]>),
}
impl Source {
    pub fn bytes(&self) -> Option<Rc<[u8]>> {
        match self {
            #[cfg(feature = "formats")]
            Source::Part(pkg, key) => Some(pkg.read(key, 48 << 20).ok()?.into()),
            Source::Bytes(data) => Some(data.clone()),
        }
    }
}
#[derive(Clone, Copy, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn inset(self, h: f32, v: f32) -> Self {
        Self::new(
            self.x + h,
            self.y + v,
            (self.w - h * 2.).max(1.),
            (self.h - v * 2.).max(1.),
        )
    }
}
#[derive(Clone)]
pub struct Image {
    pub src: Source,
    pub w: f32,
    pub h: f32,
    pub anchor: Option<(f32, f32)>,
    pub behind: bool,
    pub align: Align,
    pub crop: [f32; 4],
}
impl Image {
    pub fn new(src: Source, w: f32, h: f32) -> Self {
        Self {
            src,
            w,
            h,
            anchor: None,
            behind: false,
            align: Align::Center,
            crop: [0.; 4],
        }
    }
}
#[derive(Clone, Default)]
pub struct Cell {
    pub content: Vec<Block>,
    pub width: f32,
    pub fill: Option<u32>,
    pub border: Option<(u32, f32)>,
    pub down: usize,
    pub skip: bool,
}
#[derive(Clone, Default)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub height: f32,
}
#[derive(Clone)]
pub struct Section {
    pub size: (f32, f32),
    pub margin: [f32; 4],
    pub columns: usize,
    pub gap: f32,
    pub head: Vec<Block>,
    pub foot: Vec<Block>,
    pub header: f32,
    pub footer: f32,
    pub title_page: bool,
    pub first_head: Vec<Block>,
    pub first_foot: Vec<Block>,
}
impl Default for Section {
    fn default() -> Self {
        Self {
            size: (595.3, 841.9),
            margin: [72.; 4],
            columns: 1,
            gap: 18.,
            head: vec![],
            foot: vec![],
            header: 36.,
            footer: 36.,
            title_page: false,
            first_head: vec![],
            first_foot: vec![],
        }
    }
}
#[derive(Clone)]
pub enum Block {
    P(Paragraph),
    Image(Image),
    Table(Vec<Row>),
    Page,
    Column,
    Section(Box<Section>, bool),
    Note(Vec<Block>),
    TextBox {
        content: Vec<Block>,
        area: Rect,
        horizontal: Align,
        vertical: Align,
    },
}
impl From<Paragraph> for Block {
    fn from(p: Paragraph) -> Self {
        Self::P(p)
    }
}
#[derive(Default, Clone, Copy)]
pub struct Pen {
    pub fill: Option<u32>,
    pub stroke: Option<(u32, f32)>,
}
pub enum Mark {
    Text(Rect, Layout, f32),
    Rect(Rect, Pen, f32),
    Ellipse(Rect, Pen),
    Line(Rect, u32, f32),
    Polygon(Vec<(f32, f32)>, Pen),
    Image(Rect, Source, [f32; 4]),
    Rotate(Rect, f32),
    Reset,
}
#[derive(Default)]
pub struct Page {
    pub marks: Vec<Mark>,
    pub words: String,
    pub background: Option<u32>,
}
impl Page {
    pub fn box_fill(&mut self, r: Rect, color: u32) {
        self.marks.push(Mark::Rect(
            r,
            Pen {
                fill: Some(color),
                stroke: None,
            },
            0.,
        ));
    }
    pub fn words(&mut self, text: &str) {
        if !self.words.is_empty() {
            self.words.push('\n')
        }
        self.words.push_str(text);
    }
    pub fn add_layout(&mut self, r: Rect, layout: Layout, skip: f32) {
        self.marks.push(Mark::Text(r, layout, skip));
    }
}
#[cfg(all(test, feature = "formats"))]
pub(crate) mod tests;
