//! A single quiet pane. DWM draws the live windows independently of the glass.
mod choice;
mod layout;
mod paint;
mod pointer;
pub(super) use paint::{icon, monitors};
pub(super) use pointer::position;

use crate::panel::*;
use crate::parts;
use crate::state::{Command, State, What};
pub(crate) use choice::{Switches, Visit};
use layout::Layout;
use std::sync::Arc;
use std::time::Duration;
use trellis_files::api::Picture;
use tsuta_shell::windows::Thumbnail;
use tsuta_shell::{Monitor, Rect as Pixels, Switch, SwitchAction as Action, WindowId};
use tsuta_ui::canvas::Canvas;
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::layers::Motion;
use tsuta_ui::motion::Curve;

#[derive(Default)]
pub(crate) struct Switcher {
    layout: Layout,
    session: u32,
    pointer: Option<Point>,
    over: Option<Hit>,
    pressed: Option<(Hit, Button)>,
    wheel: f32,
    pictures: Vec<Live>,
    shown: Option<Selection>,
    ribbon: Vec<(String, Option<Arc<Picture>>)>,
    monitors: Vec<Monitor>,
}

#[derive(Clone, Copy)]
struct Selection {
    revision: u32,
    app: usize,
    at: usize,
}

fn selected(visit: &Visit) -> Option<Selection> {
    Some(Selection { revision: visit.revision, app: visit.app, at: visit.group()?.at })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    App(WindowId),
    Window(WindowId),
    Close(WindowId),
    Bring(WindowId),
    Scope,
}

pub(super) struct Live {
    pub window: WindowId,
    _picture: Thumbnail,
    area: Pixels,
}

impl Switcher {
    fn send(&self, action: Action, cx: &mut Cx) {
        cx.send(Command::Switch(Switch { session: self.session, action }));
    }

    fn icons_changed(&mut self, state: &State) -> bool {
        let Some(visit) = &state.switches.visit else { return false };
        let apps = self.layout.apps.iter().filter_map(|(i, _)| state.app(&visit.groups.get(*i)?.key));
        if self.ribbon.len() == self.layout.apps.len()
            && self.ribbon.iter().zip(apps.clone()).all(|((name, icon), app)| {
                *name == app.name
                    && match (icon, &app.icon) {
                        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                        (None, None) => true,
                        _ => false,
                    }
            })
        {
            return false;
        }
        self.ribbon = apps.map(|app| (app.name.clone(), app.icon.clone())).collect();
        true
    }

    fn previews(&mut self, view: &View) {
        let Some(group) = view.state.switches.visit.as_ref().and_then(Visit::group) else {
            self.pictures.clear();
            return;
        };
        if view.window.0 == 0 || view.state.switches.keys.is_none() {
            return;
        }
        let cards = self.layout.cards.iter().filter_map(|card| {
            let open = group.windows.get(card.index).filter(|open| !open.minimized)?;
            Some((open.id, card.picture))
        });
        Live::show(&mut self.pictures, view, cards);
    }
}

impl Live {
    pub fn show(pictures: &mut Vec<Self>, view: &View, cards: impl Iterator<Item = (WindowId, Rect)>) {
        let mut previous = std::mem::take(pictures);
        for (window, area) in cards {
            let pixel = |length: f32| (length * view.scale).round() as i32;
            let area = Pixels::new(pixel(area.x), pixel(area.y), pixel(area.w), pixel(area.h));
            if let Some(index) = previous.iter().position(|live| live.window == window && live.area == area) {
                pictures.push(previous.swap_remove(index));
            } else if let Ok(picture) = Thumbnail::new(view.window, window)
                && let Ok(size) = picture.size()
                && size.0 >= 64
                && size.1 >= 48
                && picture.place(Thumbnail::fitted(size, area), 1.0).is_ok()
            {
                pictures.push(Live { window, _picture: picture, area });
            }
        }
    }
}

impl Panel for Switcher {
    fn place(&mut self, room: &Room, state: &State, _: &mut Canvas) -> Rect {
        self.layout = Layout::new(room, state.switches.visit.as_ref().unwrap_or(&Visit::default()));
        self.layout.bounds
    }

    fn manners(&self) -> Manners {
        Manners::QUIET
    }

    fn holds(&self, at: Point) -> bool {
        self.layout.pane.contains(at)
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        parts::pane_backdrop(view)
    }

    fn layers(&mut self, cx: &mut Cx) {
        self.previews(cx);
    }

    fn opened(&mut self, cx: &mut Cx) {
        self.session = cx.state.switches.visit.as_ref().map_or(0, |v| v.session);
        self.shown = cx.state.switches.visit.as_ref().and_then(selected);
        self.monitors.clone_from(&cx.state.tidying.monitors);
        self.icons_changed(cx.state);
        self.pointer = pointer::position(cx);
        self.over = None;
        self.pressed = None;
        self.wheel = 0.0;
        self.previews(cx);
        // DWM thumbnails cannot follow a moving layer. Keep their first frame in register.
        cx.stage.all.fade_to(1.0, Motion::AT_ONCE);
        if self.pictures.is_empty() {
            cx.stage.all.fade_to(0.86, Motion::AT_ONCE);
            cx.stage.all.fade_to(1.0, Motion::new(90, Curve::EVEN));
        }
        cx.orders.repaint();
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        if cx.state.switches.visit.is_some() {
            self.send(Action::Cancel, cx);
        }
        self.pictures.clear();
        self.ribbon.clear();
        self.monitors.clear();
        Duration::ZERO
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        match what {
            What::Switcher => {
                let Some(visit) = &cx.state.switches.visit else { return };
                let current = selected(visit);
                let previous = std::mem::replace(&mut self.shown, current);
                // Inside a page the thumbnails and the ribbon stay where they are.
                if let (Some(old), Some(new)) = (previous, current)
                    && old.app == new.app
                    && old.revision == new.revision
                    && self.layout.cards.iter().any(|card| card.index == new.at)
                {
                    for card in self.layout.cards.iter().filter(|card| card.index == old.at || card.index == new.at) {
                        cx.orders.repaint_area(card.area.inset(-1.0, -1.0));
                    }
                    cx.orders.repaint_area(self.layout.foot);
                    return;
                }
                let layout = Layout::new(&cx.room, visit);
                if self.layout.bounds != layout.bounds {
                    cx.orders.place_again();
                }
                self.layout = layout;
                self.icons_changed(cx.state);
                self.previews(cx);
                cx.orders.repaint();
            }
            What::Icons if self.icons_changed(cx.state) => cx.orders.repaint(),
            What::Tidying if self.monitors != cx.state.tidying.monitors => {
                self.monitors.clone_from(&cx.state.tidying.monitors);
                cx.orders.repaint();
            }
            _ => {}
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, area: Rect, view: &View) {
        parts::floating(canvas, view);
        if let Some(visit) = &view.state.switches.visit {
            self.draw(canvas, view, visit, area);
        }
    }

    fn pointer(&mut self, pointer: Pointer, mods: Mods, cx: &mut Cx) {
        self.respond(pointer, mods, cx);
    }

    fn names(&self, view: &View) -> Vec<Named> {
        self.labels(view)
    }
}

#[cfg(test)]
mod tests;
