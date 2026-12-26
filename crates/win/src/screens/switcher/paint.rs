use super::*;
use crate::parts::{bold, fact, sign, small, strong};
use crate::state::{App, Open};
use crate::words;
use layout::Card;
use tsuta_ui::canvas::{Align, Keep};
use tsuta_ui::desk::{BUTTON_RADIUS, ROW_RADIUS, STEM_WIDTH};
use tsuta_ui::emblems::{Emblem, Tone};
use tsuta_ui::geometry::Color;
use tsuta_ui::icons::Icon;
use tsuta_ui::outline::Stem;

pub(in crate::screens) fn icon(canvas: &mut Canvas, view: &View, app: &App, area: Rect) {
    if app.is_trellis() {
        canvas.emblem(Emblem::Folder(Tone::Jade), area, 1.0);
    } else if let Some(icon) = &app.icon {
        canvas.app_icon(icon, area);
    } else {
        canvas.round(area, 6.0, view.desk.fill_strong);
        let first = app.name.chars().next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
        canvas.text(&first, area, bold(area.h * 0.52).aligned(Align::Center), view.desk.ink);
    }
}

/// Side-by-side, stacked, portrait and mixed displays all share one physical coordinate system.
pub(in crate::screens) fn monitors(canvas: &Canvas, screens: &[Monitor], window: isize, area: Rect, ink: Color) {
    let Some(first) = screens.first() else { return };
    let whole = screens.iter().fold(first.area, |mut all, m| {
        all.left = all.left.min(m.area.left);
        all.right = all.right.max(m.area.right);
        all.top = all.top.min(m.area.top);
        all.bottom = all.bottom.max(m.area.bottom);
        all
    });
    let ratio = (area.w / whole.width().max(1) as f32).min(area.h / whole.height().max(1) as f32);
    let top = area.center().y - whole.height() as f32 * ratio / 2.0;
    for monitor in screens {
        let screen = monitor.area;
        let x = area.x + (screen.left - whole.left) as f32 * ratio;
        let y = top + (screen.top - whole.top) as f32 * ratio;
        let frame = Rect::new(x, y, screen.width() as f32 * ratio, screen.height() as f32 * ratio).inset(1.0, 1.0);
        if monitor.handle == window {
            canvas.round(frame, 1.5, ink);
        } else {
            canvas.outline(frame, 1.5, 1.0, ink.fade(0.6));
        }
    }
}

fn toward(screens: &[Monitor], from: isize, to: isize) -> Icon {
    let center = |id| {
        screens.iter().find(|m| m.handle == id).map(|m| (m.area.left + m.area.width() / 2, m.area.top + m.area.height() / 2))
    };
    let (Some((x, y)), Some((here, top))) = (center(from), center(to)) else { return Icon::Back };
    if (y - top).abs() > (x - here).abs() {
        if y < top { Icon::Down } else { Icon::Up }
    } else if x < here {
        Icon::Forward
    } else {
        Icon::Back
    }
}

impl Switcher {
    pub(super) fn draw(&self, canvas: &mut Canvas, view: &View, visit: &Visit, changed: Rect) {
        let desk = view.desk;
        let layout = &self.layout;
        let Some(group) = visit.group() else {
            canvas.text(words::switch_empty(), layout.pane, strong().aligned(Align::Center), desk.ink);
            self.footer(canvas, view, visit);
            return;
        };
        if let Some((_, app)) = layout.apps.iter().find(|(i, _)| *i == visit.app) {
            let end = |area: Rect| area.centered(STEM_WIDTH, area.h);
            let first = layout.cards.iter().take(layout.columns).map(|card| end(card.area)).collect::<Vec<_>>();
            canvas.stem(end(*app), &first, Stem { width: STEM_WIDTH, ..Stem::BAND.upright() }, desk.theme.open);
        }
        for &(i, area) in &layout.apps {
            if area.overlap(changed).is_empty() {
                continue;
            }
            let Some(group) = visit.groups.get(i) else { continue };
            let Some(app) = view.state.app(&group.key) else { continue };
            if i == visit.app {
                canvas.round(area, ROW_RADIUS, desk.theme.open);
            }
            let picture = area.centered(32.0, 32.0);
            icon(canvas, view, app, picture);
            if group.windows.len() > 1 {
                let count = group.windows.len().to_string();
                let width = (canvas.width(&count, bold(10.5)) + 7.0).max(16.0);
                let badge = Rect::new((picture.right() + 6.0).min(area.right() - 1.0) - width, area.y + 3.0, width, 16.0);
                canvas.round(badge, 8.0, desk.chosen);
                canvas.text(&count, badge, bold(10.5).aligned(Align::Center), desk.chosen_ink);
            }
            if group.windows.iter().any(|open| open.attention) {
                canvas.round(Rect::new(area.center().x - 6.0, area.bottom() - 5.5, 12.0, 2.5), 1.25, desk.warm);
            }
        }
        for card in &layout.cards {
            if !card.area.inset(-1.0, -1.0).overlap(changed).is_empty()
                && let Some(open) = group.windows.get(card.index)
            {
                self.card(canvas, view, card, open, group.at == card.index);
            }
        }
        if !layout.foot.overlap(changed).is_empty() {
            self.footer(canvas, view, visit);
        }
    }

    fn card(&self, canvas: &mut Canvas, view: &View, card: &Card, open: &Open, chosen: bool) {
        let (desk, area) = (view.desk, card.area);
        let ink = if chosen { desk.chosen_ink } else { desk.ink };
        canvas.round(area, ROW_RADIUS, if chosen { desk.chosen } else { desk.fill });
        if !chosen {
            canvas.outline(area, ROW_RADIUS, 1.0, desk.line);
        }
        let index = Rect::new(area.x + 8.0, area.y + 6.0, 20.0, 18.0);
        if card.index < 9 {
            canvas.round(index, 4.0, if chosen { ink.fade(0.18) } else { desk.fill_strong });
            canvas.text(&(card.index + 1).to_string(), index, bold(12.0).aligned(Align::Center), ink);
        }
        let map = Rect::new(index.right() + 6.0, index.y, 52.0, index.h);
        monitors(canvas, &view.state.tidying.monitors, open.monitor, map, if chosen { ink } else { desk.accent });
        let visit = view.state.switches.visit.as_ref();
        let button = |canvas: &mut Canvas, target: Hit, area: Rect, sign_of: Icon| {
            if self.over == Some(target) {
                canvas.round(area, 6.0, ink.fade(if self.pressed.is_some() { 0.24 } else { 0.12 }));
            }
            sign(canvas, sign_of, area.centered(16.0, 16.0), ink);
        };
        if let Some(visit) = visit.filter(|v| open.monitor != v.monitor) {
            let arrow = toward(&view.state.tidying.monitors, open.monitor, visit.monitor);
            button(canvas, Hit::Bring(open.id), card.bring, arrow);
        }
        button(canvas, Hit::Close(open.id), card.close, Icon::Close);

        let picture = card.picture;
        canvas.round(picture, 5.0, desk.fill_strong);
        let app = visit.and_then(Visit::group).and_then(|g| view.state.app(&g.key));
        let first = app.and_then(|app| match app.key.as_str() {
            "edge" => Some(0),
            "chrome" => Some(4),
            _ => None,
        });
        let sample = first
            .filter(|_| view.window.0 == 0 && !open.minimized)
            .and_then(|first| view.state.switches.samples.get((first + card.index) % 11));
        if let Some(photo) = sample {
            canvas.picture(photo, picture, 5.0, 1.0);
        } else if !self.pictures.iter().any(|live| live.window == open.id)
            && let Some(app) = app
        {
            let size = 42.0f32.min(picture.h * 0.48);
            let lift = if open.minimized { -11.0 } else { 0.0 };
            let place = picture.centered(size, size).moved(0.0, lift);
            icon(canvas, view, app, place);
            if open.minimized {
                let line = Rect::new(picture.x, place.bottom() + 3.0, picture.w, 21.0);
                canvas.text(words::switch_minimized(), line, small(view.state.dark).aligned(Align::Center), ink);
            }
        }
        let title = if open.title.is_empty() { words::untitled() } else { &open.title };
        let line = Rect::new(area.x + 10.0, picture.bottom(), area.w - 20.0, 30.0);
        let style = if chosen { bold(12.5) } else { fact(view.state.dark) };
        canvas.text(title, line, style.keeping(Keep::Ends).aligned(Align::Center), ink);
    }

    fn footer(&self, canvas: &mut Canvas, view: &View, visit: &Visit) {
        let (desk, dark) = (view.desk, view.state.dark);
        let foot = self.layout.foot;
        let scope = self.layout.scope;
        let hint = match self.over {
            Some(Hit::Close(_)) => words::switch_close_key(),
            Some(Hit::Bring(_)) => words::switch_move_key(),
            _ => words::switch_keys(),
        };
        let hint_w = canvas.width(hint, small(dark)) + 6.0;
        let fits = foot.w > hint_w + 490.0;
        let title = Rect { w: (scope.x - foot.x - 5.0).clamp(0.0, 245.0), ..foot };
        if !fits && matches!(self.over, Some(Hit::Close(_) | Hit::Bring(_))) {
            canvas.text(hint, title, small(dark), desk.ink);
        } else if let Some(group) = visit.group()
            && let Some(app) = view.state.app(&group.key)
        {
            let label = format!("{}   {}/{}", app.name, group.at + 1, group.windows.len());
            canvas.text(&label, title, strong().keeping(Keep::Ends), desk.ink);
        }
        if fits {
            canvas.text(hint, foot.centered(hint_w, foot.h), small(dark).aligned(Align::Center), desk.ink_soft);
        }
        let over = self.over == Some(Hit::Scope);
        canvas.round(
            scope,
            BUTTON_RADIUS,
            if visit.local {
                desk.theme.open
            } else if over {
                desk.fill_strong
            } else {
                desk.fill
            },
        );
        sign(canvas, Icon::Monitor, Rect::new(scope.x + 9.0, scope.y + 7.0, 16.0, 16.0), desk.ink_soft);
        let text = if visit.local { words::switch_here() } else { words::switch_all() };
        canvas.text(text, Rect::new(scope.x + 31.0, scope.y, scope.w - 80.0, scope.h), fact(dark), desk.ink);
        let key = Rect::new(scope.right() - 46.0, scope.y + 6.0, 40.0, 18.0);
        canvas.outline(key, 4.0, 1.0, desk.line);
        canvas.text(words::switch_space(), key, bold(10.5).aligned(Align::Center), desk.ink_soft);
    }
}
