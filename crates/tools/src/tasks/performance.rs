use super::sample::{MAX_INTERVAL, Snapshot};
use super::table::{bytes, percent, rate};
use crate::frame::{Align, Color, Point, Rect, Style, Theme, Ui, Weight, tr};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const PERIOD: Duration = Duration::from_secs(60);
pub(super) const GRAPH: u64 = 200;
pub(super) const COUNT: usize = 5;

fn metrics(t: Theme) -> [(&'static str, Color); COUNT] {
    [
        ("CPU", t.accent),
        (tr("메모리", "Memory"), Color::rgb(if t.dark { 0x82b9fe } else { 0x2668af })),
        ("GPU", Color::rgb(if t.dark { 0xc49efa } else { 0x7747ad })),
        (tr("디스크", "Disk"), Color::rgb(if t.dark { 0xf8bc73 } else { 0x986010 })),
        (tr("네트워크", "Network"), Color::rgb(if t.dark { 0x79d3dd } else { 0x117980 })),
    ]
}

fn value(i: usize, v: Option<f64>) -> String {
    if i < 3 { percent(v.map(|x| x as f32)) } else { rate(v) }
}

#[derive(Default)]
pub(super) struct History {
    records: VecDeque<(Instant, [Option<f64>; COUNT])>,
    pub focus: Option<usize>,
}

impl History {
    pub fn compact(area: Rect) -> bool {
        area.h < 260. || area.w < 500.
    }

    pub fn add(&mut self, now: Instant, s: &Snapshot) {
        let memory = s.memory.and_then(|(used, total)| (total > 0).then(|| used as f64 / total as f64));
        self.records.push_back((now, [s.cpu.map(f64::from), memory, s.gpu.map(f64::from), s.disk, s.net]));
        while self.records.front().is_some_and(|(then, _)| now.saturating_duration_since(*then) > PERIOD) {
            self.records.pop_front();
        }
    }

    fn trace(&self, ui: &mut Ui<'_>, plot: Rect, i: usize, color: Color, peak: f64) -> Option<(Point, f32, f64)> {
        let end = self.records.back()?.0;
        let max = if i < 3 { 1. } else { peak.max(1.) };
        let mut previous: Option<(Point, Instant)> = None;
        let mut closest = None;
        let mut distance = plot.w / 30.;
        for (at, record) in &self.records {
            let Some(sample) = record[i] else {
                previous = None;
                continue;
            };
            let age = end.saturating_duration_since(*at).as_secs_f32();
            let x = plot.right() - plot.w * age / PERIOD.as_secs_f32();
            let y = plot.bottom() - plot.h * (sample / max).clamp(0., 1.) as f32;
            let p = Point { x, y };
            if let Some((before, time)) = previous
                && at.saturating_duration_since(time) < MAX_INTERVAL
            {
                ui.canvas.line(before, p, 1.8, color);
            }
            if (x - ui.point.x).abs() < distance {
                distance = (x - ui.point.x).abs();
                closest = Some((p, age, sample));
            }
            previous = Some((p, *at));
        }
        if let Some((last, _)) = previous {
            ui.canvas.circle(last, if plot.h < 30. { 2. } else { 2.7 }, color);
        }
        closest
    }

    pub fn summary(&self, ui: &mut Ui<'_>, area: Rect) {
        let t = ui.theme;
        let width = (area.w + 6.) / COUNT as f32;
        for (i, (title, color)) in metrics(t).into_iter().enumerate() {
            let card = Rect::new(area.x + i as f32 * width, area.y, width - 6., area.h);
            let id = GRAPH + i as u64;
            let current = value(i, self.records.back().and_then(|(_, v)| v[i]));
            ui.hit(card, id, &format!("{title}, {current}"));
            let hot = ui.focused == Some(id) || card.contains(ui.point);
            ui.canvas.round(card, 8., if hot { t.hover } else { color.alpha(0.055) });
            ui.canvas.outline(card.inset(0.5, 0.5), 8., 1., if hot { color } else { color.alpha(0.14) });
            let inner = card.inset(9., 0.);
            let tall = inner.w < 145.;
            let label = Rect::new(inner.x, card.y + 2., if tall { inner.w } else { inner.w - 86. }, 21.);
            let number = if tall {
                Rect::new(inner.x, card.y + 19., inner.w, 20.)
            } else {
                Rect::new(inner.right() - 86., label.y, 86., label.h)
            };
            ui.canvas.text(title, label, Style::new(12., Weight::Medium), t.ink);
            let style = Style::new(13., Weight::Semibold).tabular().aligned(if tall { Align::Left } else { Align::Right });
            ui.canvas.text(&current, number, style, color);
            let plot = Rect::new(inner.x, number.bottom() + 3., inner.w, card.bottom() - number.bottom() - 10.);
            if let Some(peak) = self.records.iter().filter_map(|(_, v)| v[i]).reduce(f64::max) {
                self.trace(ui, plot, i, color, peak);
            }
        }
    }

    pub fn draw(&self, ui: &mut Ui<'_>, area: Rect, sample: &Snapshot) {
        let t = ui.theme;
        let focused = self.focus.or_else(|| Self::compact(area).then_some(0));
        let gap = 9.;
        let h = (area.h - 2. * gap) / 3.;
        let w = (area.w - gap) * 0.5;
        for (i, (title, color)) in metrics(t).into_iter().enumerate() {
            let card = if let Some(active) = focused {
                let width = area.w / COUNT as f32;
                ui.tab(Rect::new(area.x + width * i as f32, area.y, width, 28.), GRAPH + i as u64, title, i == active);
                if i != active {
                    continue;
                }
                Rect::new(area.x, area.y + 34., area.w, (area.h - 34.).max(1.))
            } else if i == 0 {
                Rect::new(area.x, area.y, area.w, h)
            } else {
                Rect::new(area.x + ((i - 1) % 2) as f32 * (w + gap), area.y + ((i - 1) / 2 + 1) as f32 * (h + gap), w, h)
            };
            let hovered = card.contains(ui.point);
            ui.canvas.round(card, 10., if hovered { t.hover } else { t.capsule });
            ui.canvas.outline(
                card.inset(0.5, 0.5),
                10.,
                1.,
                if ui.focused == Some(GRAPH + i as u64) { color } else { t.capsule_edge },
            );
            let label = match (i, sample.memory) {
                (0, _) => format!("CPU  ·  {} {}", sample.cores, tr("논리 프로세서", "logical processors")),
                (1, Some((used, total))) if card.w >= 345. => {
                    format!("{title}  ·  {} / {}", bytes(used), bytes(total))
                }
                _ => title.to_string(),
            };
            let current = value(i, self.records.back().and_then(|(_, v)| v[i]));
            let inner = card.inset(13., 0.);
            let head = Rect::new(inner.x, card.y, inner.w, 33.);
            let figure = Rect::new(head.right() - 114., head.y, 114., head.h);
            let field = Rect::new(head.x, head.y, head.w - 118., head.h);
            ui.canvas.text(&label, field, Style::new(13., Weight::Medium), t.ink);
            ui.canvas.text(&current, figure, Style::new(16., Weight::Semibold).tabular().aligned(Align::Right), color);
            if focused.is_none() {
                ui.hit(card, GRAPH + i as u64, &format!("{label}, {current}"));
            }
            let plot = Rect::new(inner.x, head.bottom() + 2., inner.w, card.h - head.h - 14.);
            if plot.h < 5. {
                continue;
            }
            let peak = self.records.iter().filter_map(|(_, v)| v[i]).reduce(f64::max);
            for k in 0..=6 {
                let x = plot.x + plot.w * k as f32 / 6.;
                ui.canvas.line(Point { x, y: plot.y }, Point { x, y: plot.bottom() }, 1., t.line);
            }
            for k in 0..=3 {
                let y = plot.y + plot.h * k as f32 / 3.;
                ui.canvas.line(Point { x: plot.x, y }, Point { x: plot.right(), y }, 1., t.line);
            }
            let Some(peak) = peak else {
                let waiting = if self.records.len() < 2 {
                    tr("측정 중…", "Measuring…")
                } else {
                    tr("측정값 없음", "Unavailable")
                };
                ui.canvas.text(waiting, plot, Style::new(12., Weight::Regular).aligned(Align::Center), t.ink_soft);
                continue;
            };
            let closest = self.trace(ui, plot, i, color, peak);
            let stamp = Style::new(11., Weight::Regular).tabular();
            if i >= 3 && plot.h >= 40. {
                ui.canvas.text(&value(i, Some(peak)), Rect::new(plot.x + 4., plot.y, 100., 19.), stamp, t.ink_soft);
            }
            if plot.w >= 136.
                && plot.contains(ui.point)
                && let Some((p, age, sample)) = closest
            {
                ui.canvas.line(Point { x: p.x, y: plot.y }, Point { x: p.x, y: plot.bottom() }, 1., color);
                ui.canvas.circle(p, 3.5, color);
                let tip = Rect::new((p.x - 68.).clamp(plot.x, plot.right() - 136.), plot.y, 136., 24.);
                ui.canvas.round(tip, 5., t.popup);
                ui.canvas.text(&format!("−{age:.0} s   {}", value(i, Some(sample))), tip, stamp.aligned(Align::Center), t.ink);
            }
        }
    }
}
