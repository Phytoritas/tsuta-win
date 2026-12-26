use super::rows::{Choice, Row};
use crate::menu::{APART, EDGE, ROW, SIGN};
use crate::panel::{Named, Role, View, around};
use crate::parts::{self, body, strong};
use std::sync::Arc;
use tsuta_ui::canvas::{Align, Canvas, Keep};
use tsuta_ui::desk::ROW_RADIUS;
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::icons::Icon;

const GAP: f32 = 4.0;
const BUTTON: f32 = 45.0;

pub(super) struct List {
    pub rows: Arc<[Row]>,
    pub area: Rect,
    pub at: Option<usize>,
    pub first: usize,
    pub wheel: f32,
    width: f32,
    top: Option<f32>,
    tools: Vec<f32>,
}

impl List {
    pub fn new(rows: Arc<[Row]>, keyboard: bool) -> Self {
        let at = if keyboard { rows.iter().position(|row| !row.tool && row.enabled()) } else { None };
        Self { rows, area: Rect::default(), first: 0, at, wheel: 0.0, width: 0.0, top: None, tools: Vec::new() }
    }

    fn bar(&self) -> f32 {
        if self.tools.is_empty() { 0.0 } else { BUTTON + APART }
    }

    fn visible(&self) -> impl Iterator<Item = (usize, Rect)> {
        let pane = self.area;
        let mut x = pane.x + EDGE;
        let buttons = self.tools.iter().enumerate().map(move |(i, width)| {
            let button = Rect::new(x, pane.y + EDGE, *width, BUTTON);
            x += width;
            (i, button)
        });
        let mut y = pane.y + EDGE + self.bar();
        let first = self.tools.len() + self.first;
        let rows = self.rows.iter().enumerate().skip(first).map_while(move |(index, item)| {
            if index != first && item.apart {
                y += APART;
            }
            let row = Rect::new(pane.x + EDGE, y, pane.w - EDGE * 2.0, ROW);
            y += ROW;
            (y <= pane.bottom() - EDGE + 0.1).then_some((index, row))
        });
        buttons.chain(rows)
    }

    fn above(&self, mut last: usize) -> usize {
        let mut left = self.area.h - 2.0 * EDGE - self.bar() - ROW;
        while last > self.tools.len() {
            left -= ROW + if self.rows[last].apart { APART } else { 0.0 };
            if left < -0.1 {
                break;
            }
            last -= 1;
        }
        last.saturating_sub(self.tools.len())
    }

    pub fn last_page(&self) -> usize {
        self.above(self.rows.len().saturating_sub(1))
    }

    pub fn reveal(&mut self) {
        self.first = self.first.min(self.last_page());
        if let Some(at) = self.at
            && at >= self.tools.len()
        {
            self.first = self.first.clamp(self.above(at), at - self.tools.len());
        }
    }

    pub fn row_at(&self, at: Point) -> Option<usize> {
        let (i, _) = self.visible().find(|(_, r)| r.contains(at))?;
        self.rows[i].enabled().then_some(i)
    }

    pub fn names(&self) -> impl Iterator<Item = Named> {
        self.visible().map(|(i, area)| {
            let row = &self.rows[i];
            let role = if !row.enabled() {
                Role::Text
            } else if row.tool {
                Role::Button
            } else {
                Role::Entry(row.ticked || self.at == Some(i))
            };
            Named { area, name: row.text.clone(), role }
        })
    }

    pub fn paint(&self, canvas: &mut Canvas, pressed: Option<usize>, view: &View) {
        let desk = view.desk;
        let pane = self.area;
        canvas.pane(pane, desk, view.state.ground);
        if !self.tools.is_empty() {
            let y = pane.y + EDGE + BUTTON + APART / 2.0 - 0.5;
            canvas.fill(Rect::new(pane.x + 12.0, y, pane.w - 24.0, 1.0), desk.line);
        }
        let last = self.last_page();
        if last > 0 {
            let track = pane.inset(0.0, EDGE);
            let height = (track.h * (self.rows.len() - last) as f32 / self.rows.len() as f32).max(10.0);
            let y = track.y + (track.h - height) * self.first as f32 / last as f32;
            canvas.round(Rect::new(pane.right() - 5.0, y, 2.5, height), 1.25, desk.ink_faint.fade(0.65));
        }
        for (index, row) in self.visible() {
            let item = &self.rows[index];
            if index != self.first + self.tools.len() && item.apart {
                canvas.fill(Rect::new(row.x + 6.0, row.y - APART / 2.0 - 0.5, row.w - 12.0, 1.0), desk.line);
            }
            let hovered = self.at == Some(index) && item.enabled();
            parts::touch(canvas, row, ROW_RADIUS, hovered, hovered && pressed == Some(index), view);
            let sign = Rect::new(row.x + 10.0, row.y + (ROW - SIGN) / 2.0, SIGN, SIGN);
            let ink = if item.enabled() { desk.ink } else { desk.ink_faint };
            if item.tool {
                if let Some(icon) = item.icon {
                    parts::sign(canvas, icon, Rect::new(row.center().x - 8.5, row.y + 5.0, 17.0, 17.0), ink);
                }
                let label = Rect::new(row.x, row.y + 23.0, row.w, 18.0);
                canvas.text(&item.text, label, parts::small(view.state.dark).aligned(Align::Center), ink);
                continue;
            }
            match (&item.picture, item.icon) {
                _ if item.ticked => parts::sign(canvas, Icon::Check, sign, desk.accent),
                (Some(picture), _) => canvas.app_icon(picture, sign),
                (_, Some(icon)) => parts::sign(canvas, icon, sign, ink),
                _ => {}
            }
            let end = if matches!(item.choice, Choice::More(_)) {
                parts::sign(canvas, Icon::Right, Rect::new(row.right() - 23.0, sign.y + 1.0, 14.0, 14.0), ink);
                28.0
            } else {
                8.0
            };
            let style = if item.ticked { strong() } else { body(view.state.dark) };
            canvas.text(&item.text, Rect::new(row.x + 35.0, row.y, row.w - 35.0 - end, row.h), style.keeping(Keep::Ends), ink);
        }
    }
}

/// Place all lists in monitor coordinates before giving them one window.
pub(super) fn place(lists: &mut [List], free: Rect, at: Point, canvas: &mut Canvas, dark: bool) -> Rect {
    let mut parent: Option<Rect> = None;
    let mut bounds = Rect::default();
    for (depth, list) in lists.iter_mut().enumerate() {
        if list.width == 0.0 {
            list.tools = list
                .rows
                .iter()
                .take_while(|row| row.tool)
                .map(|row| (canvas.width(&row.text, parts::small(dark)).ceil() + 12.0).max(42.0))
                .collect();
            let widths = list.rows.iter().skip(list.tools.len()).map(|row| {
                let style = if row.ticked { strong() } else { body(dark) };
                canvas.width(&row.text, style) + if matches!(row.choice, Choice::More(_)) { 76.0 } else { 60.0 }
            });
            let min = if depth == 0 { 214.0_f32 } else { 172.0 };
            let tools = list.tools.iter().sum::<f32>();
            list.width = widths.fold(min.max(tools + 2.0 * EDGE), f32::max).ceil().min(360.0);
            if tools > 0.0 {
                let spare = (list.width.min(free.w) - 2.0 * EDGE - tools) / list.tools.len() as f32;
                for width in &mut list.tools {
                    *width += spare;
                }
            }
        }
        let lines = list.rows.iter().skip(list.tools.len() + 1).filter(|row| row.apart).count() as f32;
        let height = 2.0 * EDGE + list.bar() + (list.rows.len() - list.tools.len()) as f32 * ROW + APART * lines;
        let (w, h) = (list.width.min(free.w), height.min(free.h));
        let (x, y) = if let Some(row) = parent {
            let right = row.right() + EDGE + GAP;
            let left = row.x - EDGE - GAP - w;
            let prefer_right = right + w <= free.right() || left < free.x && free.right() - right > row.x - free.x;
            (if prefer_right { right } else { left }, row.y - EDGE)
        } else {
            let x = if at.x + w > free.right() { at.x - w } else { at.x };
            let y = if at.y + h > free.bottom() { at.y - h } else { at.y };
            (x, y)
        };
        let x = x.clamp(free.x, (free.right() - w).max(free.x));
        // New may grow after the pointer is already over Folder or Shortcut.
        let top = y.clamp(free.y, (free.bottom() - h).max(free.y));
        let y = list.top.unwrap_or(top).clamp(free.y, (free.bottom() - h.min(2.0 * EDGE + ROW + list.bar())).max(free.y));
        list.top = Some(y);
        let h = h.min(free.bottom() - y);
        list.area = Rect::new(x, y, w, h);
        list.reveal();
        parent = list.visible().find(|(i, _)| Some(*i) == list.at).map(|(_, row)| row);
        bounds = if depth == 0 { list.area } else { around(bounds, list.area) };
    }
    let window = parts::around(bounds);
    for list in lists {
        list.area = list.area.moved(-window.x, -window.y);
    }
    window
}
