mod layout;
use super::{EDIT, Notepad, SCROLL, document::Document};
use crate::frame::{Align, Point, Rect, Style, Ui, Weight, tr};
use layout::Layout;

pub(super) struct Row {
    y: f32,
    stops: Vec<(usize, f32)>,
    next: usize,
}

impl Row {
    fn x(&self, at: usize) -> f32 {
        self.stops.iter().rev().find(|(index, _)| *index <= at).map_or(0., |(_, x)| *x)
    }

    fn index(&self, x: f32) -> usize {
        self.stops.iter().min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).map_or(0, |(at, _)| *at)
    }

    fn bounds(&self) -> (usize, usize) {
        (self.stops[0].0, self.stops.last().unwrap().0)
    }
}

impl Notepad {
    pub(super) fn index_at(&self, point: Point) -> usize {
        self.rows.iter().rev().find(|row| row.y <= point.y).or_else(|| self.rows.first()).map_or(0, |row| row.index(point.x))
    }

    pub(super) fn vertical(&mut self, up: bool, extend: bool) {
        let doc = &mut self.tabs[self.active];
        let Some((index, row)) = self.rows.iter().enumerate().rfind(|(_, r)| {
            let (a, b) = r.bounds();
            (a..=b).contains(&doc.caret)
        }) else {
            self.follow = true;
            return;
        };
        let x = row.x(doc.caret);
        if let Some(row) = self.rows.get(if up { index.wrapping_sub(1) } else { index + 1 }) {
            doc.set(row.index(x), extend);
        } else {
            let next = if up { doc.previous(row.bounds().0) } else { row.next };
            if next == doc.caret && !up {
                return;
            }
            let start = doc.line_start(next);
            let end = doc.line_end(next);
            let column = doc.caret.saturating_sub(row.bounds().0);
            doc.set(doc.boundary((start + column).min(end)), extend);
        }
        self.follow = true;
    }

    pub(super) fn scroll(&mut self, steps: i32) {
        let doc = &mut self.tabs[self.active];
        if steps > 0 {
            for _ in 0..steps {
                if doc.top == 0 {
                    break;
                }
                let width = self.rows.first().map_or(1, |row| row.stops.len());
                doc.top = doc.nearby_start(doc.previous(doc.top), width);
            }
        } else if steps < 0 {
            if let Some(row) = self.rows.get((-steps) as usize) {
                doc.top = row.bounds().0;
            } else if let Some(row) = self.rows.last() {
                doc.top = row.next.min(doc.len());
            }
        }
        self.follow = false;
    }

    pub(super) fn draw_text(&mut self, ui: &mut Ui<'_>, area: Rect) {
        if area.w < 20. || area.h < 10. {
            return;
        }
        let font = Style::new(self.zoom as f32, Weight::Regular);
        let height = (font.size * 1.55).ceil();
        let gutter = if self.numbers { (font.size * 4.5).min(area.w * 0.2) } else { 4. };
        let t = ui.theme;
        let width = (area.w - gutter - 14.).max(1.);
        let page = (area.h / height).floor().max(1.) as usize;
        let cell = ui.canvas.advance('0', font.fixed()).max(1.);
        let columns = (width / cell).floor().max(1.) as usize;
        let doc = &mut self.tabs[self.active];
        if self.follow {
            let displayed = self.rows.iter().any(|r| {
                let (a, b) = r.bounds();
                (a..=b).contains(&doc.caret)
            });
            if !displayed || doc.caret < doc.top {
                let mut at = doc.nearby_start(doc.caret, columns * 4 + 8);
                if doc.caret - at > columns {
                    at = doc.caret;
                    for _ in 0..columns / 2 {
                        at = doc.previous(at);
                    }
                } else {
                    for _ in 0..page.saturating_sub(2).min(6) {
                        if at == 0 || at <= doc.top {
                            break;
                        }
                        at = doc.nearby_start(doc.previous(at), columns * 4 + 8);
                    }
                }
                doc.top = at;
            }
            self.follow = false;
        }
        self.rows.clear();
        let mut at = doc.top.min(doc.len());
        let mut line = self.lines.number(doc, ui.hwnd.0 as isize);
        let mut continuation = false;
        let mut visible_caret = false;
        let mut accessible = String::new();
        let selection = doc.selected();
        let mut current = None;
        for index in 0..page {
            let y = area.y + index as f32 * height;
            if self.numbers
                && !continuation
                && let Some(line) = line
            {
                ui.canvas.text(
                    &(line + 1).to_string(),
                    Rect::new(area.x, y, gutter - 9., height),
                    Style::new((font.size - 2.).max(9.), Weight::Regular).tabular().aligned(Align::Right),
                    t.ink_faint,
                );
            }
            let x = area.x + gutter;
            let row_area = Rect::new(x, y, width, height);
            let (mut text, positions, mut next, newline) = read_row(doc, at, columns * 3 + 8);
            let mut layout = Layout::new(ui.canvas, &text, font, cell);
            let stops = &layout.stops;
            let fit = stops.partition_point(|(_, offset)| *offset <= width).saturating_sub(1).max(1);
            let mut cut = fit.min(positions.len() - 1);
            let overflowing = cut + 1 < positions.len() || !newline && next < doc.len();
            if overflowing
                && self.wrap
                && let Some(space) = text[..stops[cut].0].rfind(char::is_whitespace)
                && space > 0
            {
                cut = stops.partition_point(|(i, _)| *i <= space).min(cut);
            }
            if cut + 1 < positions.len() {
                text.truncate(stops[cut].0);
                // Joining and ligatures can change at the new end of a run.
                layout = Layout::new(ui.canvas, &text, font, cell);
            }
            let end = positions[cut];
            if overflowing {
                next = if self.wrap { end } else { doc.next(doc.line_end(end)) };
            }
            let coords = layout.stops.iter().zip(&positions).map(|((_, offset), p)| (*p, x + offset)).collect();
            let row = Row { stops: coords, y, next };
            if selection.start < next && selection.end > at {
                let a = row.x(selection.start.max(at));
                let b = if selection.end > end { row_area.right() } else { row.x(selection.end) };
                if b > a {
                    ui.canvas.fill(Rect::new(a, y, b - a, height), t.accent_soft);
                }
            }
            layout.draw(ui.canvas, &text, row_area, t.ink);
            if (at..=end).contains(&doc.caret) && !(overflowing && self.wrap && doc.caret == end && next == end) {
                let caret = Rect::new(row.x(doc.caret), y + 2., 1.4, height - 4.);
                if ui.focused.is_none_or(|id| id == EDIT) {
                    ui.canvas.fill(caret, t.accent);
                    ui.caret(caret);
                }
                visible_caret = true;
                let col = positions.partition_point(|pos| *pos < doc.caret);
                current = line.map(|line| (line + 1, col + 1));
            }
            accessible.push_str(&text);
            accessible.push('\n');
            self.rows.push(row);
            if end == doc.len() || next <= at {
                break;
            }
            continuation = overflowing && self.wrap;
            if !continuation {
                line = line.map(|line| line + 1);
            }
            at = next;
        }
        ui.document(area, EDIT, if accessible.trim().is_empty() { tr("본문", "Document") } else { &accessible });
        let visible = self.rows.last().map_or(1, |r| r.next.saturating_sub(doc.top) + usize::from(r.next == doc.len()));
        ui.scrollbar(Rect::new(area.right() - 10., area.y, 10., area.h), SCROLL, doc.top, visible, doc.len().saturating_add(1));
        let status = if let Some((ln, col)) = current.filter(|_| visible_caret) {
            format!("{} {ln}   {} {col}", tr("줄", "Ln"), tr("열", "Col"))
        } else {
            format!("{} / {}", doc.caret, doc.len())
        };
        self.status = status;
    }
}

fn read_row(doc: &Document, at: usize, limit: usize) -> (String, Vec<usize>, usize, bool) {
    let bytes = doc.bytes(at..(at + limit * 4 + 4).min(doc.len()));
    let mut text = String::new();
    let mut positions = vec![at];
    let mut delta = 0;
    while delta < bytes.len() && positions.len() <= limit {
        let (ch, n) = doc.encoding().scalar(&bytes[delta..]);
        if matches!(ch, '\r' | '\n') {
            return (text, positions, doc.next(at + delta), true);
        }
        delta += n;
        text.push(ch);
        positions.push(at + delta);
    }
    (text, positions, at + delta, false)
}

#[test]
#[ignore = "uses the offscreen DirectWrite renderer"]
fn mixed_text_keeps_file_boundaries_and_measured_advances() {
    use crate::frame::Canvas;
    use tsuta_ui::graphics::Device;
    let mut pad = Notepad::default();
    let korean = "식물의 잎과 줄기";
    let line = format!("iiii  {korean}\t12.50\nWWWW  {korean}\t98.00\n");
    pad.text(&line).unwrap();
    pad.text(&"한글A".repeat(50)).unwrap();
    pad.doc_mut().set(0, false);
    let font = Style::new(pad.zoom as f32, Weight::Regular);
    let mut canvas = Canvas::new(Device::quick().unwrap()).unwrap();
    let natural = canvas.width(korean, font);
    let latin = canvas.width("iiii  ", font.fixed());
    for (dark, scale) in [(false, 1.), (true, 1.5)] {
        crate::frame::snapshot(&mut pad, (490. * scale) as u32, (640. * scale) as u32, scale, dark).unwrap();
        let first = &pad.rows[0];
        let second = &pad.rows[1];
        let left = first.x(0);
        let start = 6;
        let end = start + korean.len();
        let second_start = line.find("WWWW").unwrap();
        assert!((first.x(start) - left - latin).abs() < 0.01);
        assert!((first.x(end) - first.x(start) - natural).abs() < 0.01);
        for offset in [start, end, end + 1] {
            assert!((first.x(offset) - second.x(second_start + offset)).abs() < 0.01);
        }
        for row in &pad.rows {
            for &(position, x) in &row.stops {
                assert_eq!(pad.index_at(Point { x, y: row.y + 1. }), position);
                assert_eq!(pad.doc().boundary(position), position);
            }
        }
        assert!(pad.rows.len() > 3);
        assert_eq!(pad.rows[2].bounds().1, pad.rows[3].bounds().0);
        assert_eq!(pad.rows.last().unwrap().bounds().1, pad.doc().len());
    }
}
