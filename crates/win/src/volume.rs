//! Output selection and the small display that appears while the wheel changes the volume.

use crate::menu::{Item, Menu};
use crate::panel::*;
use crate::parts;
use crate::screens::Screen;
use crate::state::{Command, Part, Sounds, State, What};
use crate::words::{self, either};
use std::time::{Duration, Instant};
use tsuta_ui::canvas::{Align, Canvas, Style, Weight};
use tsuta_ui::desk::BELOW_BAR;
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::icons::Icon;
use tsuta_ui::layers::Motion;
use tsuta_ui::motion::Curve;

const STAYS: Duration = Duration::from_millis(1_300);

pub fn no_output() -> &'static str {
    either("소리를 낼 장치가 없어요", "There is no sound device")
}

impl Sounds {
    pub fn output_name(&self) -> Option<&str> {
        let id = self.output.as_ref()?;
        let known = self.outputs.iter().find(|device| device.id == *id && !device.name.is_empty());
        Some(known.map_or(either("출력 장치", "Output device"), |device| &device.name))
    }

    pub fn output_label(&self) -> String {
        let title = either("출력 장치", "Output device");
        match self.output_name() {
            Some(name) if name != title => format!("{title}  ·  {name}"),
            None if self.outputs.is_empty() => format!("{title}  ·  {}", either("없음", "None")),
            _ => title.to_owned(),
        }
    }

    pub fn outputs_menu(&self) -> Menu {
        let mut items = Vec::new();
        for (index, output) in self.outputs.iter().enumerate() {
            let name = if output.name.is_empty() {
                format!("{} {}", either("출력 장치", "Output device"), index + 1)
            } else {
                output.name.clone()
            };
            let ticked = self.output.as_ref() == Some(&output.id);
            items.push(Item::new(name, Some(Icon::Speaker), Command::Output(output.id.clone())).ticked(ticked));
        }
        if items.is_empty() {
            items.push(Item::note(no_output()));
        }
        let settings = either("소리 설정 열기", "Open the sound settings");
        items.push(Item::new(settings, Some(Icon::Gear), Command::SoundSettings).apart());
        items.push(Item::new(words::sound(), Some(Icon::Waves), Command::Open(Screen::Sound, Part::Usual)));
        Menu { items }
    }
}

#[derive(Default)]
pub struct Display {
    until: Option<Instant>,
}

impl Display {
    fn stay(&mut self, cx: &mut Cx) {
        self.until = Some(cx.now + STAYS);
        cx.wake_in(STAYS);
        cx.orders.repaint();
    }
}

impl Panel for Display {
    fn place(&mut self, room: &Room, _: &State, _: &mut Canvas) -> Rect {
        parts::around(room.beside_bar(220.0, 44.0, BELOW_BAR))
    }

    fn manners(&self) -> Manners {
        Manners { through: true, ..Manners::QUIET }
    }

    fn backdrop(&self, view: &View) -> Backdrop {
        parts::pane_backdrop(view)
    }

    fn opened(&mut self, cx: &mut Cx) {
        if self.until.is_none() {
            cx.stage.all.move_to(Point::default(), Motion::AT_ONCE);
            cx.stage.all.fade_to(0.0, Motion::AT_ONCE);
        }
        cx.stage.all.fade_to(1.0, Motion::new(100, Curve::EVEN));
        self.stay(cx);
    }

    fn closing(&mut self, cx: &mut Cx) -> Duration {
        self.until = None;
        cx.stage.all.fade_to(0.0, Motion::new(180, Curve::EVEN));
        Duration::from_millis(180)
    }

    fn changed(&mut self, what: What, cx: &mut Cx) {
        if what == What::Sounds {
            cx.orders.repaint();
        }
    }

    fn woke(&mut self, cx: &mut Cx) {
        match self.until {
            Some(until) if until > cx.now => cx.orders.wake_at(until),
            _ => cx.orders.close(),
        }
    }

    fn paint(&mut self, canvas: &mut Canvas, _: Rect, view: &View) {
        parts::floating(canvas, view);
        let (sounds, desk) = (&view.state.sounds, view.desk);
        let pane = parts::inner(view.area);
        let icon = if sounds.muted { Icon::SpeakerOff } else { Icon::Speaker };
        parts::sign(canvas, icon, Rect::new(pane.x + 14.0, pane.y + 13.0, 18.0, 18.0), desk.ink);
        let track = Rect::new(pane.x + 42.0, pane.center().y - 2.0, 128.0, 4.0);
        canvas.round(track, 2.0, desk.fill_strong);
        let color = if sounds.muted { desk.ink_faint } else { desk.accent };
        canvas.round(Rect { w: track.w * sounds.volume.clamp(0.0, 1.0), ..track }, 2.0, color);
        let number = Rect::new(pane.right() - 48.0, pane.y, 34.0, pane.h);
        let style = Style::new(12.5, Weight::Bold).tabular().aligned(Align::Right);
        canvas.text(&words::percent(sounds.volume).to_string(), number, style, desk.ink);
    }

    fn names(&self, view: &View) -> Vec<Named> {
        let sounds = &view.state.sounds;
        let name = words::volume(sounds.volume, sounds.muted);
        vec![Named { area: parts::inner(view.area), name, role: Role::Slider(sounds.volume) }]
    }
}
