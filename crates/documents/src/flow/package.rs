//! XML parts are read on demand. Relationship targets never escape the package.
use crate::api::Trouble;
use roxmltree::{Document as Xml, Node};
use std::{
    cell::RefCell,
    collections::HashMap,
    io::{Cursor, Read},
    rc::Rc,
};

pub type Links = HashMap<String, String>;
type Archive = zip::ZipArchive<Cursor<Vec<u8>>>;
#[derive(Clone)]
pub struct Package(Rc<RefCell<Archive>>);

impl Package {
    pub fn new(data: &[u8]) -> Result<Self, Trouble> {
        if data.starts_with(b"\xd0\xcf\x11\xe0") {
            return Err(Trouble::Locked);
        }
        if data.len() > 512 << 20 {
            return Err(Trouble::Unsupported);
        }
        let z = zip::ZipArchive::new(Cursor::new(data.to_vec())).map_err(|_| Trouble::Broken)?;
        if z.len() > 50_000 {
            return Err(Trouble::Unsupported);
        }
        Ok(Self(Rc::new(RefCell::new(z))))
    }
    pub fn read(&self, key: &str, limit: usize) -> Result<Vec<u8>, Trouble> {
        let mut zip = self.0.borrow_mut();
        let mut entry = zip.by_name(key.trim_start_matches('/')).map_err(|e| {
            if e.to_string().to_lowercase().contains("password") {
                Trouble::Locked
            } else {
                Trouble::Broken
            }
        })?;
        if entry.size() > limit as u64 {
            return Err(Trouble::Unsupported);
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        (&mut entry)
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Trouble::Broken)?;
        if bytes.len() > limit {
            return Err(Trouble::Unsupported);
        }
        Ok(bytes)
    }
    pub fn xml(&self, key: &str) -> Result<String, Trouble> {
        let data = self.read(key, 16 << 20)?;
        if let Some((enc, skip)) = encoding_rs::Encoding::for_bom(&data) {
            return Ok(enc.decode(&data[skip..]).0.into_owned());
        }
        String::from_utf8(data).map_err(|_| Trouble::Broken)
    }
    pub fn links(&self, key: &str) -> Links {
        let (dir, file) = key.rsplit_once('/').unwrap_or(("", key));
        let Ok(data) = self.xml(&format!("{dir}/_rels/{file}.rels")) else {
            return Links::new();
        };
        let Ok(xml) = parse(&data) else {
            return Links::new();
        };
        xml.root_element()
            .elements()
            .filter(|n| n.attr("TargetMode") != "External")
            .filter_map(|n| Some((n.attr("Id").to_owned(), resolve(key, n.attr("Target"))?)))
            .collect()
    }
}

pub fn resolve(key: &str, target: &str) -> Option<String> {
    if target.is_empty() || target.contains([':', '\\']) || target.starts_with("//") {
        return None;
    }
    let mut parts = Vec::new();
    if !target.starts_with('/')
        && let Some((parent, _)) = key.rsplit_once('/')
    {
        parts.extend(parent.split('/').filter(|p| !p.is_empty()));
    }
    for p in target.split('/') {
        match p {
            "." | "" => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(p),
        }
    }
    Some(parts.join("/").replace("%20", " "))
}
pub fn parse(data: &str) -> Result<Xml<'_>, Trouble> {
    Xml::parse_with_options(
        data,
        roxmltree::ParsingOptions {
            nodes_limit: 450_000,
            ..Default::default()
        },
    )
    .map_err(|_| Trouble::Broken)
}

pub trait Element<'a>: Copy {
    fn name(self) -> &'a str;
    fn attr(self, key: &str) -> &'a str;
    fn num(self, key: &str) -> f32 {
        number(self.attr(key))
    }
    fn val(self) -> &'a str {
        self.attr("val")
    }
    fn child(self, name: &str) -> Option<Self>;
    fn desc(self, name: &str) -> Option<Self>;
    fn elements(self) -> impl Iterator<Item = Self>;
    fn children_named(self, name: &'a str) -> impl Iterator<Item = Self> {
        self.elements().filter(move |n| n.name() == name)
    }
}
impl<'a, 'b: 'a> Element<'a> for Node<'a, 'b> {
    fn name(self) -> &'a str {
        self.tag_name().name()
    }
    fn attr(self, key: &str) -> &'a str {
        self.attributes()
            .find(|a| a.name() == key)
            .map_or("", |a| a.value())
    }
    fn child(self, name: &str) -> Option<Self> {
        self.elements().find(|n| n.name() == name)
    }
    fn desc(self, name: &str) -> Option<Self> {
        self.descendants()
            .find(|n| n.is_element() && n.name() == name)
    }
    fn elements(self) -> impl Iterator<Item = Self> {
        self.children().filter(Node::is_element)
    }
}

pub use super::measures::{length, number, rgb};

#[derive(Clone)]
pub struct Theme {
    pub colors: Links,
    pub major: String,
    pub minor: String,
    pub east: String,
}
impl Default for Theme {
    fn default() -> Self {
        Self {
            colors: [
                ("dk1", "000000"),
                ("lt1", "FFFFFF"),
                ("dk2", "1F497D"),
                ("lt2", "EEECE1"),
                ("accent1", "4472C4"),
                ("accent2", "ED7D31"),
                ("accent3", "A5A5A5"),
                ("accent4", "FFC000"),
                ("accent5", "5B9BD5"),
                ("accent6", "70AD47"),
                ("hlink", "0563C1"),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect(),
            major: "Calibri Light".into(),
            minor: "Calibri".into(),
            east: "맑은 고딕".into(),
        }
    }
}
impl Theme {
    pub fn read(pkg: &Package, key: &str) -> Self {
        let mut result = Self::default();
        if let Ok(data) = pkg.xml(key)
            && let Ok(xml) = parse(&data)
        {
            let root = xml.root_element();
            if let Some(n) = root.desc("clrScheme") {
                for color in n.elements() {
                    if let Some(c) = color.elements().next() {
                        let val = if c.name() == "sysClr" {
                            c.attr("lastClr")
                        } else {
                            c.val()
                        };
                        if rgb(val).is_some() {
                            result.colors.insert(color.name().into(), val.into());
                        }
                    }
                }
            }
            for (key, dst) in [
                ("majorFont", &mut result.major),
                ("minorFont", &mut result.minor),
            ] {
                if let Some(font) = root.desc(key) {
                    if let Some(l) = font
                        .child("latin")
                        .filter(|v| !v.attr("typeface").is_empty())
                    {
                        *dst = l.attr("typeface").into()
                    }
                    if let Some(e) = font
                        .elements()
                        .find(|f| f.attr("script") == "Hang" && !f.attr("typeface").is_empty())
                    {
                        result.east = e.attr("typeface").into();
                    }
                }
            }
        }
        result
    }
    pub fn get(&self, name: &str) -> Option<u32> {
        let key = match name {
            "bg1" | "background1" | "light1" => "lt1",
            "bg2" | "background2" | "light2" => "lt2",
            "tx1" | "text1" | "dark1" => "dk1",
            "tx2" | "text2" | "dark2" => "dk2",
            s => s,
        };
        rgb(self.colors.get(key)?)
    }
}
