//! Spreadsheet preview. Retain the displayed strings only, including cached
//! formula values. No calculation, macros or external links are executed.
mod formats;
use crate::api::{Table, Trouble};
use calamine::{Data, Reader, Sheets};
use std::{borrow::Cow, io::Cursor};

const ROWS: usize = 50_000;
const COLS: usize = 512;
const CELLS: usize = 500_000;
pub fn open(bytes: &[u8]) -> Result<Vec<Table>, Trouble> {
    if bytes.starts_with(&[9, 0, 4, 0]) {
        return biff2(bytes).map(|t| vec![t]);
    }
    if !bytes.starts_with(b"PK") && !bytes.starts_with(b"\xd0\xcf\x11\xe0") {
        return delimited(bytes).map(|t| vec![t]);
    }
    let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|_| {
        if bytes
            .windows(26)
            .any(|a| a == b"E\0n\0c\0r\0y\0p\0t\0e\0d\0P\0a\0c\0k\0")
        {
            Trouble::Locked
        } else {
            Trouble::Broken
        }
    })?;
    let mac = match &book {
        Sheets::Xlsx(b) => b.has_1904_epoch(),
        Sheets::Xlsb(b) => b.has_1904_epoch(),
        Sheets::Xls(b) => b.has_1904_epoch(),
        Sheets::Ods(_) => false,
    };
    let mut options = ssfmt::FormatOptions::default();
    if mac {
        options.date_system = ssfmt::DateSystem::Date1904
    }
    let other = match &book {
        Sheets::Xls(_) => formats::xls(bytes),
        Sheets::Xlsb(_) => formats::xlsb(bytes),
        _ => None,
    };
    let displayed = if matches!(&book, Sheets::Ods(_)) {
        formats::ods(bytes)
    } else {
        None
    };
    let names = book.sheet_names();
    let mut tables = Vec::new();
    let mut cells = CELLS;
    for (sheet, name) in names.into_iter().enumerate() {
        let Ok(range) = book.worksheet_range(&name) else {
            continue;
        };
        let styles = book.worksheet_style(&name).ok();
        let (y, x) = range.start().unwrap_or_default();
        let mut t = empty(name);
        for (r, row) in range.rows().enumerate() {
            let width = row.len().min(COLS);
            if r >= ROWS || width > cells {
                t.truncated = true;
                break;
            }
            if row.len() > width {
                t.truncated = true
            }
            let formatted = row[..width]
                .iter()
                .enumerate()
                .map(|(c, value)| {
                    let at = (y + r as u32, x + c as u32);
                    if let Some(s) = other
                        .as_ref()
                        .and_then(|v| v.shown(sheet, at, value, &options))
                    {
                        return s;
                    }
                    if let Some(text) = displayed
                        .as_ref()
                        .and_then(|v| v.get(sheet))
                        .and_then(|s| s.get(&at))
                    {
                        return text.clone();
                    }
                    let format = styles
                        .as_ref()
                        .and_then(|s| s.get((y + r as u32, x + c as u32)))
                        .and_then(|s| s.number_format.as_ref());
                    shown(value, format.map(|f| f.format_code.as_str()), &options)
                })
                .collect();
            t.rows.push(formatted);
            cells -= width;
        }
        tables.push(t);
    }
    if tables.is_empty() {
        Err(Trouble::Broken)
    } else {
        Ok(tables)
    }
}
fn shown(value: &Data, format: Option<&str>, options: &ssfmt::FormatOptions) -> String {
    let n = match value {
        Data::DateTime(date) => date.as_f64(),
        Data::Float(f) => *f,
        Data::Int(i) => *i as f64,
        Data::Bool(b) => return if *b { "TRUE" } else { "FALSE" }.into(),
        _ => return value.to_string(),
    };
    if let Some(code) = format
        && !code.is_empty()
        && !code.eq_ignore_ascii_case("General")
        && let Ok(s) = ssfmt::format(n, code, options)
    {
        return s;
    }
    if let Data::DateTime(date) = value {
        let (year, m, d, h, min, sec, _) = date.to_ymd_hms_milli();
        if date.is_duration() || n < 1. {
            return format!("{:02}:{min:02}:{sec:02}", (n * 24.).floor() as i64);
        }
        let mut s = format!("{year:04}-{m:02}-{d:02}");
        if (h, min, sec) != (0, 0, 0) {
            s.push_str(&format!(" {h:02}:{min:02}:{sec:02}"))
        }
        return s;
    }
    value.to_string()
}
fn empty(name: String) -> Table {
    Table {
        name,
        heading: false,
        rows: Vec::new(),
        truncated: false,
    }
}
fn decode(bytes: &[u8]) -> Cow<'_, str> {
    if let Some((enc, n)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc.decode(&bytes[n..]).0;
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.into();
    }
    encoding_rs::EUC_KR.decode(bytes).0
}
fn delimited(bytes: &[u8]) -> Result<Table, Trouble> {
    let data = decode(bytes);
    if data.contains('\0') {
        return Err(Trouble::Broken);
    }
    let mut t = empty("Sheet1".into());
    if data.trim_start().starts_with('<') {
        let html = scraper::Html::parse_document(&data);
        let tr = scraper::Selector::parse("tr").unwrap();
        let cells = scraper::Selector::parse("th,td").unwrap();
        for row in html.select(&tr) {
            let mut values = Vec::new();
            for cell in row.select(&cells) {
                if values.len() == COLS {
                    t.truncated = true;
                    break;
                }
                if t.rows.is_empty() && cell.value().name() == "th" {
                    t.heading = true
                }
                values.push(cell.text().collect::<String>().trim().into());
            }
            if !values.is_empty() {
                t.rows.push(values)
            }
            if t.rows.len() >= ROWS {
                t.truncated = true;
                break;
            }
        }
    } else {
        let delim = b";,\t"
            .iter()
            .copied()
            .max_by_key(|&d| {
                data.lines()
                    .take(32)
                    .filter(|l| l.as_bytes().contains(&d))
                    .count()
            })
            .unwrap();
        let mut reader = csv::ReaderBuilder::new()
            .delimiter(delim)
            .has_headers(false)
            .flexible(true)
            .from_reader(data.as_bytes());
        let mut cells = CELLS;
        let mut row = csv::StringRecord::new();
        while reader.read_record(&mut row).map_err(|_| Trouble::Broken)? {
            if t.rows.len() >= ROWS || row.len() > cells {
                t.truncated = true;
                break;
            }
            if row.len() > COLS {
                t.truncated = true
            }
            cells -= row.len();
            t.rows
                .push(row.iter().take(COLS).map(String::from).collect());
        }
    }
    if t.rows.is_empty() {
        Err(Trouble::Broken)
    } else {
        Ok(t)
    }
}

// Older instruments write bare BIFF2 records without an OLE container.
// Numbers and cached formulas start after row, column and 3 attribute bytes.
fn biff2(mut bytes: &[u8]) -> Result<Table, Trouble> {
    let mut t = empty("Sheet1".into());
    let mut cells = CELLS;
    let mut formats = Vec::new();
    while bytes.len() >= 4 {
        let kind = u16::from_le_bytes([bytes[0], bytes[1]]);
        let len = u16::from_le_bytes([bytes[2], bytes[3]]) as usize;
        let data = bytes.get(4..4 + len).ok_or(Trouble::Broken)?;
        bytes = &bytes[len + 4..];
        if kind == 10 {
            break;
        }
        if kind == 0x2f {
            return Err(Trouble::Locked);
        }
        if kind == 0x1e && len > 1 {
            formats.push(decode(&data[1..]));
            continue;
        }
        if !(2..=6).contains(&kind) || len < 8 {
            continue;
        }
        let row = u16::from_le_bytes([data[0], data[1]]) as usize;
        let col = u16::from_le_bytes([data[2], data[3]]) as usize;
        if row >= ROWS || col >= COLS {
            t.truncated = true;
            continue;
        }
        let payload = &data[7..];
        let value = match kind {
            2 if len >= 9 => u16::from_le_bytes([data[7], data[8]]).to_string(),
            3 | 6 if len >= 15 => {
                let n = f64::from_le_bytes(payload[..8].try_into().unwrap());
                if !n.is_finite() {
                    continue;
                }
                let fmt = (data[5] & 63) as usize;
                if let Some(code) = formats.get(fmt) {
                    ssfmt::format_default(n, code).unwrap_or_else(|_| n.to_string())
                } else if fmt > 0 {
                    ssfmt::format_with_id_default(n, fmt as u32).unwrap_or_else(|_| n.to_string())
                } else {
                    n.to_string()
                }
            }
            4 => decode(
                payload
                    .get(1..=payload[0] as usize)
                    .ok_or(Trouble::Broken)?,
            )
            .into_owned(),
            5 => if payload[0] == 0 { "FALSE" } else { "TRUE" }.into(),
            _ => continue,
        };
        if t.rows.len() <= row {
            t.rows.resize_with(row + 1, Vec::new)
        }
        let line = &mut t.rows[row];
        if line.len() <= col {
            let add = col + 1 - line.len();
            if add > cells {
                t.truncated = true;
                break;
            }
            cells -= add;
            line.resize(col + 1, String::new());
        }
        line[col] = value;
    }
    if t.rows.is_empty() {
        Err(Trouble::Broken)
    } else {
        Ok(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn instrument_biff2() {
        let mut data = vec![
            9, 0, 4, 0, 16, 0, 2, 0, 4, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 1, b'A', 6, 0, 15, 0, 1, 0,
            0, 0, 0, 0, 0,
        ];
        data.extend_from_slice(&1.25_f64.to_le_bytes());
        data.extend_from_slice(&[10, 0, 0, 0]);
        let t = open(&data).unwrap();
        assert_eq!(t[0].rows, [["A"], ["1.25"]]);
        assert!(open(&data[..30]).is_err());
    }
    #[test]
    fn text_and_html_disguised_as_xls() {
        let t = open(b"x\ty\r\n1\t3\r\n").unwrap();
        assert_eq!(t[0].rows, [["x", "y"], ["1", "3"]]);
        let t = open(
            "<table><tr><th>한글</th><th>양</th></tr><tr><td>A</td><td>3%</td></tr></table>"
                .as_bytes(),
        )
        .unwrap();
        assert!(t[0].heading);
        assert_eq!(t[0].rows, [["한글", "양"], ["A", "3%"]]);
    }
    #[test]
    fn ragged_rows_keep_quoted_fields_and_their_own_width() {
        let data = "\u{feff}잎,줄기,꽃\r\n\"1,2\",\r\n3\r\n";
        let t = open(data.as_bytes()).unwrap();
        assert_eq!(t[0].rows[0], ["잎", "줄기", "꽃"]);
        assert_eq!(t[0].rows[1], ["1,2", ""]);
        assert_eq!(t[0].rows[2], ["3"]);
        assert!(!t[0].truncated);
    }
    #[test]
    fn excel_formats() {
        let opt = ssfmt::FormatOptions::default();
        assert_eq!(shown(&Data::Float(0.123), Some("0.0%"), &opt), "12.3%");
        assert_eq!(
            shown(&Data::Float(12345.6), Some("#,##0.00"), &opt),
            "12,345.60"
        );
        assert_eq!(
            shown(&Data::Float(45292.), Some("yyyy-mm-dd"), &opt),
            "2024-01-01"
        );
    }
}

#[test]
fn binary_workbook_cell_style_is_a_percentage() {
    use std::io::Write;
    fn record(id: u16, bytes: &[u8]) -> Vec<u8> {
        let mut data = if id < 128 {
            vec![id as u8]
        } else {
            vec![(id & 127) as u8 | 128, (id >> 7) as u8]
        };
        data.push(bytes.len() as u8);
        data.extend_from_slice(bytes);
        data
    }
    let book = [
        record(0x83, &[]),
        record(0x8f, &[]),
        record(
            0x9c,
            &[
                0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, b'r', 0, 1, 0, 0, 0, b'A', 0,
            ],
        ),
        record(0x90, &[]),
        record(0x84, &[]),
    ]
    .concat();
    let mut number = vec![0; 8];
    number[4] = 1;
    number.extend(0.125_f64.to_le_bytes());
    let sheet = [
        record(0x81, &[]),
        record(0x94, &[0; 16]),
        record(0x91, &[]),
        record(0, &[0; 4]),
        record(5, &number),
        record(0x92, &[]),
        record(0x82, &[]),
    ]
    .concat();
    let mut percent = [0; 16];
    percent[2] = 10;
    let styles = [
        record(0x116, &[]),
        record(0x269, &2u32.to_le_bytes()),
        record(0x2f, &[0; 16]),
        record(0x2f, &percent),
        record(0x26a, &[]),
        record(0x117, &[]),
    ]
    .concat();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (path,data) in [("xl/workbook.bin",book),("xl/styles.bin",styles),("xl/worksheets/sheet1.bin",sheet),("xl/_rels/workbook.bin.rels",br#"<Relationships><Relationship Id="r" Target="worksheets/sheet1.bin"/></Relationships>"#.to_vec())]{
 zip.start_file(path,zip::write::SimpleFileOptions::default()).unwrap();
 zip.write_all(&data).unwrap();
 }
    let tables = open(&zip.finish().unwrap().into_inner()).unwrap();
    assert_eq!(tables[0].rows, [["12.50%"]]);
}
