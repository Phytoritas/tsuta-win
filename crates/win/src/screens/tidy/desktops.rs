//! The desktop strip, above the monitor map. A single desktop needs only the plus.
use super::layout::{FOCUS, PADDING, TILE_RADIUS};
use super::{Part, Plan, Tidy, plan};
use crate::panel::*;
use crate::session::{self, Action};
use crate::state::Command;
use crate::{parts, words};
use std::ops::Range;
use tsuta_shell::WindowId;
use tsuta_shell::desktops::{Action as Change, Desktops};
use tsuta_ui::canvas::{Align, Canvas};
use tsuta_ui::geometry::Rect;
use tsuta_ui::icons::Icon;

pub const HEIGHT: f32 = 36.0;
const CHIP: f32 = 28.0;
const GAP: f32 = 6.0;

#[derive(Default)]
pub(super) struct Strip {
    desks: Desktops,
    ids: Vec<(WindowId, bool)>,
    counts: Vec<usize>,
    request: u64,
}

pub(super) struct Counts(u64, Vec<usize>);

impl Strip {
    pub(super) fn height(&self) -> f32 {
        if self.desks.order.len() > 1 { HEIGHT } else { 0.0 }
    }

    fn visible(&self, plan: &Plan) -> Range<usize> {
        let total = self.desks.order.len();
        if total < 2 {
            return 0..0;
        }
        let room = plan.pane.w - PADDING * 2.0 - (CHIP + GAP);
        let fit = (room / 124.0).floor() as usize;
        let count = total.min(fit.max(1));
        let from = self.desks.current.unwrap_or(0).saturating_sub(count / 2).min(total - count);
        from..from + count
    }

    pub(super) fn parts(&self, plan: &Plan) -> impl Iterator<Item = Part> {
        let visible = self.visible(plan);
        let menu = (!visible.is_empty() && visible.len() < self.desks.order.len()).then_some(Part::MoreDesktops);
        let add = (!tsuta_shell::desktop::active()).then_some(Part::NewDesktop);
        visible.map(Part::Desktop).chain(menu).chain(add)
    }

    pub(super) fn area(&self, part: Part, plan: &Plan) -> Rect {
        let visible = self.visible(plan);
        if visible.is_empty() {
            let hint = plan.hint();
            return Rect::new(plan.pane.right() - PADDING - CHIP, hint.center().y - CHIP * 0.5, CHIP, CHIP);
        }
        let count = visible.len();
        let more = count < self.desks.order.len();
        let space = (1 + usize::from(more)) as f32 * (CHIP + GAP);
        let pitch = ((plan.pane.w - PADDING * 2.0 - space) / count as f32).min(184.0);
        let x = plan.pane.x + PADDING;
        let y = plan.pane.y + 10.0;
        let end = x + count as f32 * pitch;
        match part {
            Part::Desktop(index) if visible.contains(&index) => {
                Rect::new(x + (index - visible.start) as f32 * pitch, y, pitch - GAP, CHIP)
            }
            Part::NewDesktop => Rect::new(end + if more { CHIP + GAP } else { 0.0 }, y, CHIP, CHIP),
            Part::MoreDesktops => Rect::new(end, y, CHIP, CHIP),
            _ => Rect::default(),
        }
    }

    pub(super) fn named(&self, part: Part) -> (String, Role) {
        match part {
            Part::Desktop(index) => {
                let name = session::name(&self.desks, index);
                let label = self.counts.get(index).map_or(name.clone(), |&count| format!("{name}, {}", words::windows(count)));
                (label, Role::Entry(self.desks.current == Some(index)))
            }
            Part::NewDesktop => (words::either("새 데스크톱", "New desktop").into(), Role::Button),
            _ => (words::either("모든 데스크톱", "All desktops").into(), Role::Button),
        }
    }

    pub(super) fn press(&self, part: Part, cx: &mut Cx) {
        let action = match part {
            Part::NewDesktop => Change::Add,
            Part::Desktop(index) if Some(index) != self.desks.current => {
                let Some(desktop) = self.desks.order.get(index) else { return };
                Change::Go(desktop.id)
            }
            _ => {
                cx.orders.from(self.area(part, &plan(&cx.view)));
                return cx.send(Command::Menu(session::desktop_menu(&self.desks)));
            }
        };
        cx.send(Command::System(Action::Desktop(action)));
    }
}

impl Tidy {
    pub(super) fn read_desktops(&mut self, cx: &mut Cx) {
        let state = &cx.state.session;
        let strip = &mut self.strip;
        let changed = strip.desks != state.desktops;
        if changed {
            let before = strip.height();
            strip.desks.clone_from(&state.desktops);
            if before != strip.height() {
                cx.orders.place_again();
            }
            if self.focus.is_some_and(Part::desktop) {
                self.focus = None;
            }
            if self.pressed.is_some_and(Part::desktop) {
                self.pressed = None;
            }
            if self.over.is_some_and(Part::desktop) {
                self.over = None;
            }
            cx.orders.repaint();
        }
        let ids = state.windows.iter().map(|entry| (entry.window, entry.here)).collect::<Vec<_>>();
        if !changed && ids == strip.ids && self.open {
            return;
        }
        strip.ids = ids;
        strip.request += 1;
        strip.counts.clear();
        if strip.height() == 0.0 {
            return;
        }
        if !state.real {
            strip.counts.clone_from(&state.sample_counts);
            return;
        }
        let ids = strip.ids.iter().map(|&(id, _)| id).collect::<Vec<_>>();
        let (desks, request) = (strip.desks.clone(), strip.request);
        cx.orders.work(move || Counts(request, desks.counts(&ids).unwrap_or_default()));
    }

    pub(super) fn counted(&mut self, counts: Counts, cx: &mut Cx) {
        if self.open && counts.0 == self.strip.request {
            self.strip.counts = counts.1;
            let pane = plan(&cx.view).pane;
            cx.orders.repaint_area(Rect { h: HEIGHT + 6.0, ..pane });
        }
    }

    pub(super) fn paint_desktops(&self, canvas: &mut Canvas, view: &View) {
        let (desk, plan) = (view.desk, plan(view));
        for part in self.strip.parts(&plan) {
            let area = self.strip.area(part, &plan);
            let active = matches!(part, Part::Desktop(i) if Some(i) == self.strip.desks.current);
            if active {
                canvas.round(area, TILE_RADIUS, desk.theme.open);
            }
            parts::touch(canvas, area, TILE_RADIUS, self.over == Some(part), self.pressed == Some(part), view);
            if self.focus == Some(part) {
                canvas.outline(area.inset(-1.5, -1.5), TILE_RADIUS, FOCUS, desk.accent);
            }
            let Part::Desktop(index) = part else {
                let icon = if part == Part::NewDesktop { Icon::Plus } else { Icon::Down };
                parts::sign(canvas, icon, area.centered(16.0, 16.0), desk.ink_soft);
                continue;
            };
            let text = session::name(&self.strip.desks, index);
            let name = if active { parts::strong() } else { parts::body(view.state.dark) };
            let mut line = area.inset(10.0, 0.0);
            if active {
                let arrow = Rect::new(line.right() - 11.0, line.center().y - 5.5, 11.0, 11.0);
                parts::sign(canvas, Icon::Down, arrow, desk.accent);
                line.w -= 18.0;
            }
            if let Some(count) = self.strip.counts.get(index) {
                let count = count.to_string();
                let small = parts::small(view.state.dark).tabular();
                canvas.text(&count, line, small.aligned(Align::Right), desk.ink_soft);
                line.w -= canvas.width(&count, small) + 10.0;
            }
            canvas.text(&text, line, name, if active { desk.accent } else { desk.ink });
        }
    }
}
