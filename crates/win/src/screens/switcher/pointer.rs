use super::*;
use crate::words;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

pub(in crate::screens) fn position(view: &View) -> Option<Point> {
    let mut at = POINT::default();
    if view.window.0 == 0 || unsafe { GetCursorPos(&mut at) }.is_err() {
        return None;
    }
    Some(Point { x: at.x as f32, y: at.y as f32 })
}

impl Switcher {
    fn hit(&self, at: Point, visit: &Visit) -> Option<Hit> {
        if self.layout.scope.contains(at) {
            return Some(Hit::Scope);
        }
        for &(index, area) in &self.layout.apps {
            if area.contains(at) {
                let group = visit.groups.get(index)?;
                return Some(Hit::App(group.windows[group.at].id));
            }
        }
        let card = self.layout.cards.iter().find(|card| card.area.contains(at))?;
        let window = visit.group()?.windows.get(card.index)?;
        Some(if card.close.contains(at) {
            Hit::Close(window.id)
        } else if card.bring.contains(at) && window.monitor != visit.monitor {
            Hit::Bring(window.id)
        } else {
            Hit::Window(window.id)
        })
    }

    fn hover(&mut self, target: Option<Hit>, cx: &mut Cx) {
        if self.over != target {
            for hit in [self.over, target] {
                self.touch(hit, cx);
            }
            self.over = target;
        }
        cx.orders.cursor(if target.is_some() { Cursor::Hand } else { Cursor::Arrow });
    }

    fn touch(&self, hit: Option<Hit>, cx: &mut Cx) {
        match hit {
            Some(Hit::Scope) => cx.orders.repaint_area(self.layout.scope),
            Some(Hit::Close(id) | Hit::Bring(id)) => {
                cx.orders.repaint_area(self.layout.foot);
                let group = cx.state.switches.visit.as_ref().and_then(Visit::group);
                if let Some(card) = self
                    .layout
                    .cards
                    .iter()
                    .find(|card| group.and_then(|g| g.windows.get(card.index)).is_some_and(|open| open.id == id))
                {
                    cx.orders.repaint_area(if hit == Some(Hit::Close(id)) { card.close } else { card.bring });
                }
            }
            _ => {}
        }
    }

    pub(super) fn respond(&mut self, pointer: Pointer, mods: Mods, cx: &mut Cx) {
        let Some(visit) = cx.view.state.switches.visit.as_ref() else { return };
        match pointer {
            Pointer::Move(at) => {
                // Showing or resizing the window itself can produce a WM_MOUSEMOVE.
                let now = position(cx).unwrap_or(at);
                if self.pointer.replace(now) == Some(now) {
                    return;
                }
                let hit = self.hit(at, visit);
                self.hover(hit, cx);
                if self.pressed.is_none()
                    && let Some(Hit::App(id) | Hit::Window(id) | Hit::Close(id) | Hit::Bring(id)) = hit
                {
                    self.send(Action::Point(id), cx);
                }
            }
            Pointer::Down(at, button @ (Button::Left | Button::Middle), _) => {
                let hit = self.hit(at, visit);
                self.pressed = hit.map(|target| (target, button));
                self.hover(hit, cx);
                self.touch(hit, cx);
            }
            Pointer::Down(..) => {}
            Pointer::Up(at, button) => {
                let Some((hit, held)) = self.pressed.take() else { return };
                self.touch(Some(hit), cx);
                if held != button || self.hit(at, visit) != Some(hit) {
                    return;
                }
                let id = match hit {
                    Hit::App(id) | Hit::Window(id) | Hit::Bring(id) | Hit::Close(id) => id,
                    Hit::Scope => {
                        if button == Button::Left {
                            self.send(Action::Scope, cx);
                        }
                        return;
                    }
                };
                self.send(Action::Point(id), cx);
                if button == Button::Middle || matches!(hit, Hit::Close(_)) {
                    self.send(Action::Close, cx);
                } else {
                    self.send(Action::Choose { bring_here: mods.shift || matches!(hit, Hit::Bring(_)) }, cx);
                }
            }
            Pointer::Leave => {
                self.pressed = None;
                self.hover(None, cx);
            }
            Pointer::Wheel(at, notches) => {
                self.wheel += notches;
                let count = self.wheel.trunc().clamp(-12.0, 12.0) as i32;
                self.wheel = self.wheel.fract();
                let ribbon = self.layout.apps.first().is_some_and(|(_, area)| at.y < area.bottom() + 10.0);
                for _ in 0..count.unsigned_abs() {
                    self.send(if ribbon { Action::App(count > 0) } else { Action::Window(count > 0) }, cx);
                }
            }
        }
    }

    pub(super) fn labels(&self, view: &View) -> Vec<Named> {
        let Some(visit) = &view.state.switches.visit else { return Vec::new() };
        let mut names = Vec::new();
        for &(index, area) in &self.layout.apps {
            let Some(group) = visit.groups.get(index) else { continue };
            let Some(app) = view.state.app(&group.key) else { continue };
            let mut name = app.name.clone();
            if group.windows.len() > 1 {
                name.push_str(&format!(", {}", words::windows(group.windows.len())));
            }
            if group.windows.iter().any(|open| open.attention) {
                name.push_str(&format!(", {}", words::switch_attention()));
            }
            names.push(Named { area, name, role: Role::Entry(index == visit.app) });
        }
        if let Some(group) = visit.group() {
            for card in &self.layout.cards {
                let Some(open) = group.windows.get(card.index) else { continue };
                let title = open.caption(view.state.app(&group.key).map(|app| app.name.as_str()));
                let mut name = format!("{}. {title}", card.index + 1);
                if open.minimized {
                    name.push_str(&format!(", {}", words::switch_minimized()));
                }
                if let Some(index) = view.state.tidying.monitors.iter().position(|m| m.handle == open.monitor) {
                    name.push_str(&format!(", {} {}", words::switch_monitor(), index + 1));
                }
                names.push(Named { area: card.area, name, role: Role::Entry(card.index == group.at) });
                names.push(Named { area: card.close, name: format!("{title} · {}", words::close()), role: Role::Button });
                if open.monitor != visit.monitor {
                    names.push(Named {
                        area: card.bring,
                        name: format!("{title} · {}", words::switch_bring()),
                        role: Role::Button,
                    });
                }
            }
        }
        names.push(Named { area: self.layout.scope, name: words::switch_here().into(), role: Role::Switch(visit.local) });
        names
    }
}
