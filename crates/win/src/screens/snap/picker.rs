//! The free zone itself holds the choices. Only the windows on the visible page get a DWM thumbnail.
use super::*;
use crate::screens::switcher::{Live, icon};
use crate::screens::tidy::layout::PADDING;
use crate::state::Open;
use tsuta_ui::canvas::Keep;
use tsuta_ui::desk::ROW_RADIUS;
use tsuta_ui::icons::Icon;
use tsuta_ui::motion::Curve;

const GAP: f32 = 8.0;
const LINE: f32 = 34.0;

#[derive(PartialEq)]
struct Choice {
    key: String,
    open: Open,
}

impl Split {
    fn candidates<'a>(&'a self, state: &'a State) -> impl Iterator<Item = (&'a str, &'a Open)> {
        state.apps.iter().flat_map(|app| app.windows.iter().map(move |open| (app.key.as_str(), open))).filter(|(_, open)| {
            open.here
                && open.monitor == self.monitor.handle
                && open.id != self.window
                && !open.held
                && matches!(&self.mode, Mode::Fill { occupied, .. } if !occupied.contains(&open.id))
        })
    }

    pub fn has_windows(&self, state: &State) -> bool {
        self.candidates(state).next().is_some()
    }

    fn choices(&self, state: &State) -> Vec<Choice> {
        let mut choices: Vec<_> =
            self.candidates(state).map(|(key, open)| Choice { key: key.into(), open: open.clone() }).collect();
        choices
            .sort_by_cached_key(|choice| state.switches.recent.iter().position(|id| *id == choice.open.id).unwrap_or(usize::MAX));
        choices
    }
}

struct Card {
    index: usize,
    area: Rect,
    picture: Rect,
}

#[derive(Default)]
struct Grid {
    pane: Rect,
    title: Rect,
    foot: Rect,
    cards: Vec<Card>,
    columns: usize,
    page: usize,
}

impl Grid {
    fn new(pane: Rect, count: usize, selected: usize) -> Self {
        let free = pane.inset(PADDING, PADDING);
        let width = free.w.max(1.0);
        let height = (free.h - 2.0 * LINE).max(1.0);
        let max_columns = ((width + GAP) / (198.0 + GAP)).clamp(1.0, 5.0) as usize;
        let max_rows = ((height + GAP) / (148.0 + GAP)).clamp(1.0, 4.0) as usize;
        // Aim for cards wider than tall. Balance the rows when all the windows fit.
        let across = ((count as f32 * width / (height * 1.5)).sqrt().ceil() as usize).clamp(1, max_columns);
        let rows = count.max(1).div_ceil(across).min(max_rows);
        let columns = count.max(1).div_ceil(rows).min(max_columns);
        let page = columns * rows;
        let cell_h = ((height + GAP) / rows as f32 - GAP).floor();
        let cell_w = ((width + GAP) / columns as f32 - GAP).floor();
        let cell_w = cell_w.min(if count == 1 { 560.0 } else { 348.0 }).min(((cell_h - 40.0) * 2.0).max(164.0));
        let cell_h = cell_h.min((cell_w * 0.625).round() + 40.0);
        let span = |size, n| (size + GAP) * n as f32 - GAP;
        let grid = pane.centered(span(cell_w, columns), span(cell_h, rows));
        let first = selected / page * page;
        let visible = count.saturating_sub(first).min(page).div_ceil(columns);
        let top = grid.center().y - span(cell_h, visible) * 0.5;
        let cards = (first..(first + page).min(count))
            .enumerate()
            .map(|(i, index)| {
                let (row, col) = (i / columns, i % columns);
                let across = columns.min(count - first - row * columns);
                let x = grid.center().x - span(cell_w, across) * 0.5 + (cell_w + GAP) * col as f32;
                let y = top + (cell_h + GAP) * row as f32;
                let area = Rect::new(x, y, cell_w, cell_h);
                let picture = Rect::new(x + 6.0, y + LINE, cell_w - 12.0, (cell_h - LINE - 6.0).max(0.0));
                Card { index, area, picture }
            })
            .collect();
        let title = Rect::new(grid.x, grid.y - LINE - 4.0, grid.w, LINE);
        let foot = Rect::new(grid.x, grid.bottom() + 4.0, grid.w, LINE);
        Self { pane, title, foot, cards, columns, page }
    }

    fn at(&self, point: Point) -> Option<usize> {
        self.cards.iter().find(|card| card.area.contains(point)).map(|card| card.index)
    }

    fn arrow(&self, back: bool) -> Rect {
        let x = if back { self.foot.x } else { self.foot.x + 82.0 };
        Rect::new(x, self.foot.y + 4.0, 26.0, 26.0)
    }
}

#[derive(Default)]
pub(crate) struct Picker {
    choices: Vec<Choice>,
    grid: Grid,
    pictures: Vec<Live>,
    selected: usize,
    pressed: Option<WindowId>,
    wheel: f32,
    pointer: Option<Point>,
}

impl Picker {
    fn show(&mut self, view: &View) {
        if view.window.0 == 0 {
            return;
        }
        let cards = self.grid.cards.iter().filter_map(|card| {
            let open = &self.choices.get(card.index)?.open;
            (!open.minimized && !card.picture.is_empty()).then_some((open.id, card.picture))
        });
        Live::show(&mut self.pictures, view, cards);
    }

    fn select(&mut self, index: usize, cx: &mut Cx) {
        if self.choices.is_empty() {
            return;
        }
        let index = index.min(self.choices.len() - 1);
        let before = std::mem::replace(&mut self.selected, index);
        if before == index {
            return;
        }
        if index / self.grid.page == before / self.grid.page {
            for card in self.grid.cards.iter().filter(|card| card.index == index || card.index == before) {
                cx.orders.repaint_area(card.area.inset(-1.0, -1.0));
            }
        } else {
            self.grid = Grid::new(self.grid.pane, self.choices.len(), index);
            self.show(cx);
            cx.orders.repaint();
        }
    }

    fn turn(&mut self, back: bool, cx: &mut Cx) {
        let page = self.grid.page;
        if back && self.selected >= page {
            self.select(self.selected - page, cx);
        } else if !back && (self.selected / page + 1) * page < self.choices.len() {
            self.select(self.selected + page, cx);
        }
    }

    fn fill(&self, cx: &mut Cx) {
        let Some(split) = &cx.state.split else { return };
        let Mode::Fill { plan, zone, .. } = split.mode else { return };
        if let Some(choice) = self.choices.get(self.selected) {
            cx.send(Command::SnapTo { window: choice.open.id, monitor: split.monitor.handle, plan, zone, fill: true });
            cx.orders.close();
        }
    }

    fn card(&self, canvas: &mut Canvas, view: &View, card: &Card) {
        let Some(choice) = self.choices.get(card.index) else { return };
        let Some(app) = view.state.app(&choice.key) else { return };
        let open = &choice.open;
        let (desk, area, picture) = (view.desk, card.area, card.picture);
        let selected = self.selected == card.index;
        let ink = if selected { desk.chosen_ink } else { desk.ink };
        canvas.round(area, ROW_RADIUS, if selected { desk.chosen } else { desk.fill });
        if !selected {
            canvas.outline(area, ROW_RADIUS, 1.0, desk.line);
        }
        icon(canvas, view, app, Rect::new(area.x + 10.0, area.y + 8.0, 18.0, 18.0));
        let line = Rect::new(area.x + 36.0, area.y, area.w - 46.0, LINE);
        let title = if open.title.is_empty() { app.name.as_str() } else { open.title.as_str() };
        let style = if selected { parts::bold(12.5) } else { parts::fact(view.state.dark) };
        canvas.text(title, line, style.keeping(Keep::Ends), ink);
        if picture.is_empty() {
            return;
        }
        canvas.round(picture, 5.0, desk.fill_strong);
        let samples = &view.state.switches.samples;
        if view.window.0 == 0 && !open.minimized && !samples.is_empty() {
            canvas.picture(&samples[card.index % samples.len()], picture, 5.0, 1.0);
        } else if !self.pictures.iter().any(|live| live.window == open.id) {
            let size = 42.0_f32.min(picture.h * 0.48);
            let label = open.minimized && picture.h >= 72.0;
            let place = picture.centered(size, size).moved(0.0, if label { -11.0 } else { 0.0 });
            icon(canvas, view, app, place);
            if label {
                let line = Rect::new(picture.x, place.bottom() + 3.0, picture.w, 21.0);
                canvas.text(words::switch_minimized(), line, parts::small(view.state.dark).aligned(Align::Center), ink);
            }
        }
    }

    fn labels(&self, canvas: &mut Canvas, view: &View) {
        let (desk, dark) = (view.desk, view.state.dark);
        let (title, foot) = (self.grid.title, self.grid.foot);
        let total = self.choices.len();
        let count = words::windows(total);
        let count_w = if total > 1 && title.w > 310.0 { canvas.width(&count, parts::small(dark)) + 8.0 } else { 0.0 };
        canvas.text(words::snap_pick(), Rect { w: title.w - count_w, ..title }, parts::strong(), desk.ink);
        if count_w > 0.0 {
            canvas.text(&count, title, parts::small(dark).aligned(Align::Right), desk.ink_soft);
        }
        let pages = total.div_ceil(self.grid.page);
        if pages > 1 {
            for back in [true, false] {
                let area = self.grid.arrow(back);
                let name = if back { Icon::Back } else { Icon::Forward };
                let page = self.selected / self.grid.page;
                let active = if back { page > 0 } else { page + 1 < pages };
                if active {
                    canvas.round(area, 6.0, desk.fill_strong);
                }
                parts::sign(canvas, name, area.centered(14.0, 14.0), if active { desk.ink } else { desk.ink_faint });
            }
            let text = format!("{}/{}", self.selected / self.grid.page + 1, pages);
            let place = Rect::new(foot.x + 26.0, foot.y, 56.0, foot.h);
            canvas.text(&text, place, parts::small(dark).aligned(Align::Center), desk.ink_soft);
        }
        if pages == 1 || foot.w > 220.0 {
            canvas.text(words::snap_skip(), foot, parts::small(dark).aligned(Align::Right), desk.ink_soft);
        }
    }
}

impl Panel for Picker {
    fn place(&mut self, _: &Room, state: &State, canvas: &mut Canvas) -> Rect {
        let Some(split) = &state.split else { return Rect::default() };
        let Mode::Fill { space, .. } = split.mode else { return Rect::default() };
        let pane = split.units(space, canvas.scale());
        parts::around(pane)
    }

    fn holds(&self, at: Point) -> bool {
        self.grid.pane.contains(at)
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        parts::pane_backdrop(view)
    }

    fn layers(&mut self, cx: &mut Cx) {
        if !self.choices.is_empty() {
            self.grid = Grid::new(parts::inner(cx.area), self.choices.len(), self.selected);
            self.show(cx);
        }
    }

    fn opened(&mut self, cx: &mut Cx) {
        let Some(split) = &cx.state.split else { return };
        self.choices = split.choices(cx.state);
        self.pressed = None;
        self.pointer = position(cx);
        self.wheel = 0.0;
        self.selected = 0;
        self.grid = Grid::new(parts::inner(cx.area), self.choices.len(), 0);
        self.show(cx);
        // Like Alt+Tab, keep live pictures in register from the first frame.
        if self.pictures.is_empty() {
            cx.stage.all.fade_to(0.86, Motion::AT_ONCE);
            cx.stage.all.fade_to(1.0, Motion::new(90, Curve::EVEN));
        } else {
            cx.stage.all.fade_to(1.0, Motion::AT_ONCE);
        }
        cx.orders.repaint();
    }

    fn closing(&mut self, _: &mut Cx) -> Duration {
        self.pictures.clear();
        self.choices.clear();
        Duration::ZERO
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        match what {
            What::Windows => {
                let Some(split) = &cx.state.split else { return };
                let choices = split.choices(cx.state);
                if choices.is_empty() {
                    cx.orders.close();
                } else if choices != self.choices {
                    let old = self.choices.get(self.selected).map(|choice| choice.open.id);
                    self.selected = choices
                        .iter()
                        .position(|choice| Some(choice.open.id) == old)
                        .unwrap_or_else(|| self.selected.min(choices.len() - 1));
                    self.choices = choices;
                    self.layers(cx);
                    cx.orders.repaint();
                }
            }
            What::Icons => cx.orders.repaint(),
            What::VirtualDesktops => cx.orders.close(),
            _ => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, changed: Rect, view: &View) {
        parts::floating(canvas, view);
        self.labels(canvas, view);
        for card in &self.grid.cards {
            if !card.area.inset(-1.0, -1.0).overlap(changed).is_empty() {
                self.card(canvas, view, card);
            }
        }
    }

    fn pointer(&mut self, pointer: Pointer, _: Mods, cx: &mut Cx) {
        match pointer {
            Pointer::Wheel(_, delta) => {
                self.wheel += delta;
                if self.wheel.abs() >= 1.0 {
                    self.turn(self.wheel > 0.0, cx);
                    self.wheel = self.wheel.fract();
                }
            }
            Pointer::Move(at) => {
                let now = position(cx).unwrap_or(at);
                let moved = self.pointer.replace(now) != Some(now);
                if let Some(index) = self.grid.at(at) {
                    cx.orders.cursor(Cursor::Hand);
                    if moved {
                        self.select(index, cx);
                    }
                } else if self.choices.len() > self.grid.page
                    && [true, false].iter().any(|&back| self.grid.arrow(back).contains(at))
                {
                    cx.orders.cursor(Cursor::Hand);
                }
            }
            Pointer::Down(at, Button::Left, _) => {
                if let Some(index) = self.grid.at(at) {
                    self.select(index, cx);
                    self.pressed = Some(self.choices[index].open.id);
                } else if self.choices.len() > self.grid.page && self.grid.arrow(true).contains(at) {
                    self.turn(true, cx);
                } else if self.choices.len() > self.grid.page && self.grid.arrow(false).contains(at) {
                    self.turn(false, cx);
                } else {
                    cx.orders.close();
                }
            }
            Pointer::Up(at, Button::Left) => {
                if let Some(window) = self.pressed.take()
                    && let Some(index) = self.grid.at(at)
                    && self.choices[index].open.id == window
                {
                    self.select(index, cx);
                    self.fill(cx);
                }
            }
            Pointer::Leave => self.pressed = None,
            _ => {}
        }
    }

    fn key(&mut self, key: Key, mods: Mods, cx: &mut Cx) -> bool {
        let count = self.choices.len();
        if count == 0 {
            return false;
        }
        let i = self.selected;
        let next = match key {
            Key::Enter | Key::Space => {
                self.fill(cx);
                return true;
            }
            Key::PageUp | Key::PageDown => {
                self.turn(key == Key::PageUp, cx);
                return true;
            }
            Key::Home => 0,
            Key::End => count - 1,
            Key::Up => i.saturating_sub(self.grid.columns),
            Key::Down => i + self.grid.columns,
            Key::Left => i.saturating_sub(1),
            Key::Right => i + 1,
            Key::Tab if mods.shift => (i + count - 1) % count,
            Key::Tab => (i + 1) % count,
            _ => return false,
        };
        self.select(next, cx);
        true
    }

    fn confirming(&self) -> bool {
        true
    }

    fn names(&self, view: &View) -> Vec<Named> {
        let mut labels: Vec<_> = self
            .grid
            .cards
            .iter()
            .filter_map(|card| {
                let choice = self.choices.get(card.index)?;
                let app = view.state.app(&choice.key)?;
                let name =
                    if choice.open.title.is_empty() { app.name.clone() } else { format!("{}, {}", app.name, choice.open.title) };
                Some(Named { area: card.area, name, role: Role::Entry(self.selected == card.index) })
            })
            .collect();
        if self.choices.len() > self.grid.page {
            for (back, name) in
                [(true, words::either("이전 쪽", "Previous page")), (false, words::either("다음 쪽", "Next page"))]
            {
                labels.push(Named { area: self.grid.arrow(back), name: name.into(), role: Role::Button });
            }
        }
        labels
    }
}
