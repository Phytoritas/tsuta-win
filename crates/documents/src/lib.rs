pub mod api;
#[cfg(feature = "formats")]
mod archive;
mod filter;
pub use filter::available as has_filter;
pub use filter::text as filter_text;
#[cfg(feature = "markdown")]
pub mod flow;
#[cfg(feature = "formats")]
mod hwp;
#[cfg(feature = "markdown")]
pub mod markup;
mod pdf;
#[cfg(feature = "formats")]
mod sheets;
#[cfg(feature = "formats")]
pub mod slides;
#[cfg(feature = "formats")]
mod vector;
#[cfg(feature = "formats")]
pub mod word;
#[cfg(feature = "formats")]
mod xps;
use api::*;
use std::path::Path;
pub enum Opened {
    Pages(Box<dyn Document>),
    Tables(Vec<Table>),
    Text(String),
    Picture(Picture),
}
pub fn supports(ext: &str) -> bool {
    if !cfg!(feature = "formats") {
        return ext == "pdf";
    }
    reader_supports(ext)
}
/// Win sends documents to Trellis even when Win itself only links the PDF reader.
pub fn reader_supports(ext: &str) -> bool {
    matches!(
        ext,
        "zip"
            | "cbz"
            | "jar"
            | "apk"
            | "jwpub"
            | "7z"
            | "rar"
            | "tar"
            | "tgz"
            | "gz"
            | "bz2"
            | "xz"
            | "zst"
            | "xls"
            | "xlsx"
            | "xlsb"
            | "xlsm"
            | "ods"
            | "csv"
            | "tsv"
            | "cell"
            | "pdf"
            | "xps"
            | "oxps"
            | "hwp"
            | "hwpx"
            | "hwt"
            | "svg"
            | "svgz"
            | "ttf"
            | "otf"
            | "ttc"
            | "docx"
            | "docm"
            | "dotx"
            | "dotm"
            | "odt"
            | "rtf"
            | "pptx"
            | "pptm"
            | "ppsx"
            | "ppsm"
            | "odp"
            | "md"
            | "markdown"
            | "html"
            | "htm"
            | "epub"
            | "ipynb"
    )
}
#[cfg(feature = "formats")]
pub fn open(path: &Path, bytes: &[u8], ink: Ink, edge: u32) -> Result<Opened, Trouble> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let doc = match ext.as_str() {
        "xls" | "xlsx" | "xlsb" | "xlsm" | "ods" | "csv" | "tsv" | "cell" => {
            return sheets::open(bytes).map(Opened::Tables);
        }
        "zip" | "cbz" | "jar" | "apk" | "jwpub" | "7z" | "rar" | "tar" | "tgz" | "gz" | "bz2"
        | "xz" | "zst" => return archive::list(ext.as_str(), bytes).map(Opened::Tables),
        "pdf" => pdf::open(bytes),
        "xps" | "oxps" => {
            return xps::text(bytes)
                .or_else(|_| filter::text(path, bytes))
                .map(Opened::Text);
        }
        "hwp" | "hwpx" | "hwt" => hwp::open(bytes),
        "svg" | "svgz" => return vector::svg(bytes, edge, false).map(Opened::Picture),
        "ttf" | "otf" | "ttc" => return vector::font(bytes, edge, ink).map(Opened::Picture),
        "docx" | "docm" | "dotx" | "dotm" | "odt" | "rtf" => word::open(path, bytes, ink),
        "pptx" | "pptm" | "ppsx" | "ppsm" | "odp" => slides::open(path, bytes, ink),
        "md" | "markdown" | "html" | "htm" | "epub" | "ipynb" => markup::open(path, bytes, ink),
        _ => return filter::text(path, bytes).map(Opened::Text),
    }?;
    Ok(Opened::Pages(doc))
}
#[cfg(not(feature = "formats"))]
pub fn open(path: &Path, bytes: &[u8], _ink: Ink, _edge: u32) -> Result<Opened, Trouble> {
    match path.extension() {
        Some(ext) if ext.eq_ignore_ascii_case("pdf") => pdf::open(bytes).map(Opened::Pages),
        _ => filter::text(path, bytes).map(Opened::Text),
    }
}
