//! One choice of zones for a caption button, Win+Z and a moving window.
mod layout;
mod picker;
#[cfg(test)]
mod tests;
pub(crate) use picker::Picker;

use crate::panel::*;
use crate::parts;
use crate::screens::switcher::position;
use crate::screens::tidy::layout::{FOCUS, MINI_RADIUS, SMALL_RADIUS};
use crate::state::{Command, State, What};
use crate::words;
use layout::{Cell, Layout};
use std::time::Duration;
use tsuta_shell::snap::Plan;
use tsuta_shell::{Monitor, Rect as Pixels, WindowId};
use tsuta_ui::canvas::{Align, Canvas};
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::layers::Motion;

pub(crate) struct Split {
    pub window: WindowId,
    pub monitor: Monitor,
    pub mode: Mode,
}

pub(crate) enum Mode {
    Hover(Pixels),
    Keys(Pixels),
    Drag { target: Option<Pixels>, over: Option<(Plan, usize)> },
    Fill { plan: Plan, zone: usize, space: Pixels, occupied: Vec<WindowId> },
}

impl Split {
    pub fn dragging(&self) -> bool {
        matches!(self.mode, Mode::Drag { .. })
    }

    pub fn manners(&self) -> Manners {
        match self.mode {
            Mode::Drag { .. } => Manners { through: true, ..Manners::QUIET },
            Mode::Hover(_) => Manners { leaves: true, ..Manners::QUIET },
            _ => Manners::SCREEN,
        }
    }

    pub fn units(&self, area: Pixels, scale: f32) -> Rect {
        let origin = self.monitor.area;
        Rect::new(
            (area.left - origin.left) as f32 / scale,
            (area.top - origin.top) as f32 / scale,
            area.width() as f32 / scale,
            area.height() as f32 / scale,
        )
    }

    pub fn plate(&self, scale: f32) -> Option<Rect> {
        let Mode::Drag { target: Some(target), .. } = self.mode else { return None };
        Some(self.units(target, scale))
    }
}

#[derive(Default)]
pub(crate) struct Pane {
    layout: Layout,
    manners: Option<Manners>,
    selected: Option<usize>,
    pressed: Option<usize>,
    /// After the first number, the labels move from layouts to zones.
    numbered: Option<usize>,
    pointer: Option<Point>,
}

impl Pane {
    fn point(&mut self, index: Option<usize>, cx: &mut Cx) {
        if self.selected != index {
            for i in [self.selected, index].into_iter().flatten() {
                cx.orders.repaint_area(self.layout.tiles[self.layout.cells[i].tile].inset(-3.0, -3.0));
            }
            self.selected = index;
        }
    }

    fn choose(&self, index: usize, cx: &mut Cx) {
        let Some(split) = &cx.state.split else { return };
        if !split.dragging()
            && let Some(cell) = self.layout.cells.get(index)
        {
            cx.send(Command::SnapTo {
                window: split.window,
                monitor: split.monitor.handle,
                plan: cell.plan,
                zone: cell.zone,
                fill: false,
            });
            cx.orders.close();
        }
    }

    fn number(&mut self, index: usize, cx: &mut Cx) {
        if let Some(tile) = self.numbered {
            if let Some(i) = self.layout.cells.iter().position(|cell| cell.tile == tile && cell.zone == index) {
                self.choose(i, cx);
            }
        } else if let Some(i) = self.layout.cells.iter().position(|cell| cell.tile == index) {
            self.numbered = Some(index);
            self.selected = Some(i);
            cx.orders.repaint();
        }
    }

    fn caption(&self, cell: Cell) -> String {
        let tile = self.layout.tiles[cell.tile];
        let side = |middle: f32, there: f32| {
            if (middle - there).abs() < 1.0 {
                0
            } else if middle < there {
                -1
            } else {
                1
            }
        };
        let (a, b) = (cell.area.center(), tile.center());
        let place = match (side(a.x, b.x), side(a.y, b.y)) {
            (-1, -1) => words::either("왼쪽 위", "Top left"),
            (1, -1) => words::either("오른쪽 위", "Top right"),
            (-1, 1) => words::either("왼쪽 아래", "Bottom left"),
            (1, 1) => words::either("오른쪽 아래", "Bottom right"),
            (0, -1) => words::either("위", "Top"),
            (0, 1) => words::either("아래", "Bottom"),
            (-1, 0) => words::either("왼쪽", "Left"),
            (1, 0) => words::either("오른쪽", "Right"),
            _ => words::either("가운데", "Center"),
        };
        let name = match cell.plan {
            Plan::Halves | Plan::Sides => words::either("반반 나누기", "Halves"),
            Plan::TwoThirds => words::either("2대 1로 나누기", "Two thirds and one third"),
            Plan::Thirds => words::either("세 칸 배치", "Thirds"),
            Plan::HalfAndQuarters => words::either("절반과 두 칸", "Half and two quarters"),
            Plan::Quarters => words::either("네 칸 배치", "Quarters"),
            Plan::WideMiddle => words::either("넓은 가운데 칸", "Wide middle"),
        };
        format!("{} {name}, {} {place}", cell.tile + 1, cell.zone + 1)
    }
}

impl Panel for Pane {
    fn place(&mut self, room: &Room, state: &State, canvas: &mut Canvas) -> Rect {
        let Some(split) = &state.split else { return Rect::default() };
        self.manners = Some(split.manners());
        self.layout = Layout::new(split, room, canvas.scale());
        self.layout.bounds
    }

    fn manners(&self) -> Manners {
        self.manners.unwrap_or(Manners::QUIET)
    }

    fn holds(&self, at: Point) -> bool {
        !self.manners().through && self.layout.pane.contains(at)
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        parts::pane_backdrop(view)
    }

    fn opened(&mut self, cx: &mut Cx) {
        let Some(split) = &cx.state.split else { return };
        self.selected = match split.mode {
            Mode::Keys(_) if !self.layout.cells.is_empty() => Some(0),
            Mode::Drag { over: Some(over), .. } => self.layout.index(over),
            _ => None,
        };
        self.pressed = None;
        self.numbered = None;
        self.pointer = position(cx);
        if !self.manners().focus {
            cx.send(self.layout.report(&split.monitor, cx.scale));
        }
        cx.stage.all.fade_to(0.0, Motion::AT_ONCE);
        parts::appear(cx.stage);
        cx.orders.repaint();
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        if !self.manners().focus {
            cx.send(Command::SnapPane(None, Vec::new()));
        }
        Duration::ZERO
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        if what == What::Snap
            && let Some(Split { mode: Mode::Drag { over, .. }, .. }) = &cx.state.split
        {
            self.point(over.and_then(|hit| self.layout.index(hit)), cx);
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, changed: Rect, view: &View) {
        let desk = view.desk;
        parts::floating(canvas, view);
        for (tile, &area) in self.layout.tiles.iter().enumerate() {
            if changed.overlap(area.inset(-3.0, -3.0)).is_empty() {
                continue;
            }
            let numbered = self.numbered == Some(tile);
            let dim = self.numbered.is_some() && !numbered;
            let back = if numbered { desk.theme.open } else { desk.fill };
            canvas.round(area, SMALL_RADIUS, back);
            canvas.outline(area, SMALL_RADIUS, 1.0, desk.line);
            for (i, cell) in self.layout.cells.iter().enumerate().filter(|(_, cell)| cell.tile == tile) {
                let zone = cell.area.inset(2.0, 2.0);
                let chosen = self.selected == Some(i);
                let colour = if chosen {
                    desk.chosen
                } else if dim {
                    desk.fill_strong
                } else {
                    desk.theme.open
                };
                canvas.round(zone, MINI_RADIUS + 1.0, colour);
                if chosen {
                    canvas.outline(zone, MINI_RADIUS + 1.0, FOCUS, desk.accent);
                    if self.pressed == Some(i) {
                        canvas.round(zone, MINI_RADIUS + 1.0, desk.chosen_ink.fade(0.16));
                    }
                } else {
                    canvas.outline(zone, MINI_RADIUS + 1.0, 1.0, desk.accent.fade(if dim { 0.16 } else { 0.38 }));
                }
                if numbered {
                    let ink = if chosen { desk.chosen_ink } else { desk.ink };
                    canvas.text(&(cell.zone + 1).to_string(), zone, parts::bold(12.0).aligned(Align::Center), ink);
                }
            }
            if numbered {
                canvas.outline(area.inset(-2.0, -2.0), SMALL_RADIUS + 2.0, FOCUS, desk.accent);
            } else if self.manners().focus && !dim {
                let key = area.centered(20.0, 18.0);
                canvas.round(key, 4.0, desk.ground.alpha(1.0));
                canvas.outline(key, 4.0, 1.0, desk.line);
                canvas.text(&(tile + 1).to_string(), key, parts::bold(12.0).aligned(Align::Center), desk.ink);
            }
        }
    }

    fn pointer(&mut self, pointer: Pointer, _: Mods, cx: &mut Cx) {
        let at = match pointer {
            Pointer::Move(at) | Pointer::Down(at, ..) | Pointer::Up(at, ..) => at,
            Pointer::Leave => {
                self.pressed = None;
                if !self.manners().focus {
                    self.point(None, cx);
                }
                return;
            }
            Pointer::Wheel(..) => return,
        };
        let index = self.layout.at(at);
        if index.is_some() {
            cx.orders.cursor(Cursor::Hand);
        }
        if matches!(pointer, Pointer::Move(_)) {
            let now = position(cx).unwrap_or(at);
            if self.pointer.replace(now) == Some(now) {
                return;
            }
        }
        if let Some(index) = index {
            if self.numbered.is_some_and(|tile| self.layout.cells[index].tile != tile) {
                self.numbered = None;
                cx.orders.repaint();
            }
            self.point(Some(index), cx);
        } else if !self.manners().focus {
            self.point(None, cx);
        }
        match pointer {
            Pointer::Down(_, Button::Left, _) => {
                self.pressed = index;
                if let Some(i) = index {
                    cx.orders.repaint_area(self.layout.cells[i].area);
                }
            }
            Pointer::Up(_, Button::Left) => {
                if let Some(i) = self.pressed.take() {
                    if index == Some(i) {
                        self.choose(i, cx);
                    } else {
                        cx.orders.repaint_area(self.layout.cells[i].area);
                    }
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, key: Key, mods: Mods, cx: &mut Cx) -> bool {
        match key {
            Key::Letter(digit @ '1'..='9') if !mods.ctrl && !mods.alt => self.number(digit as usize - '1' as usize, cx),
            Key::Enter | Key::Space => {
                if let Some(i) = self.selected {
                    self.choose(i, cx);
                }
            }
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Tab | Key::Home | Key::End => {
                let next = self.layout.next(self.selected.unwrap_or(0), self.numbered, key, mods.shift);
                self.point(next, cx);
            }
            Key::Backspace if self.numbered.take().is_some() => cx.orders.repaint(),
            _ => return false,
        }
        true
    }

    fn confirming(&self) -> bool {
        true
    }

    fn names(&self, _: &View) -> Vec<Named> {
        if self.manners().through {
            return Vec::new();
        }
        self.layout
            .cells
            .iter()
            .enumerate()
            .map(|(i, &cell)| Named { area: cell.area, name: self.caption(cell), role: Role::Entry(self.selected == Some(i)) })
            .collect()
    }
}
