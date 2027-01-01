use super::*;
use layout::Face;
use tsuta_ui::{
    canvas::{Align, Keep},
    desk::BUTTON_RADIUS,
};

impl Connections {
    pub(super) fn draw(&mut self, c: &mut Canvas, v: &View) {
        parts::floating(c, v);
        let p = self.pane;
        let d = v.desk;
        let dark = d.theme.dark;
        let head = Rect::new(p.x + 16., p.y, p.w - 32., HEAD);
        c.text(either("빠른 설정", "Quick settings"), head, parts::bold(16.), d.ink);
        let close = self.close_button();
        self.touch(c, v, &Act::Close, close);
        parts::sign(c, Icon::Close, close.centered(14., 14.), d.ink_soft);
        for (act, sign, label, area) in self.foot() {
            self.touch(c, v, &act, area);
            if act == Act::Settings {
                parts::sign(c, sign, area.centered(17., 17.), d.ink_soft);
            } else {
                parts::sign(c, sign, Rect::new(area.x + 8., area.center().y - 8., 16., 16.), d.ink_soft);
                c.text(label, Rect { x: area.x + 30., w: area.w - 32., ..area }, parts::fact(dark), d.ink_soft);
            }
        }
        let body = self.body();
        for y in [body.y - 1., body.bottom()] {
            c.fill(Rect::new(head.x, y, head.w, 1.), d.line);
        }
        c.clipped(body, |c| {
            for item in &self.layout.items {
                let r = self.at(item.rect);
                if r.overlap(body).is_empty() {
                    continue;
                }
                let a = item.a.as_ref();
                let hover = a.is_some() && a == self.hover.as_ref();
                let down = hover && a == self.pressed.as_ref();
                let focus = a.is_some() && a == self.focus.as_ref();
                let label = &item.label;
                let inner = r.inset(8., 0.);
                let right = Rect::new(inner.right() - 34., r.center().y - 9., 34., 18.);
                let icon = Rect::new(inner.x, r.center().y - 14., 28., 28.);
                let sign = |c: &mut Canvas, i| parts::sign(c, i, icon.centered(17., 17.), d.ink);
                let box_area = r.inset(0., 1.);
                match &item.face {
                    Face::Quick(i, on) => {
                        let disk = Rect::new(r.center().x - 20., r.y + 2., 40., 40.);
                        c.round(disk, 20., if *on { d.chosen } else { d.fill });
                        if !on {
                            c.outline(disk, 20., 0.9, d.line);
                        }
                        parts::touch(c, disk, 20., hover, down, v);
                        parts::sign(c, *i, disk.centered(20., 20.), if *on { d.chosen_ink } else { d.ink_soft });
                        let caption = Rect::new(r.x, r.y + 44., r.w, 20.);
                        c.text(label, caption, parts::small(dark).aligned(Align::Center), d.ink);
                        if *i == Icon::Vpn {
                            let arrow = if self.profiles { Icon::Up } else { Icon::Down };
                            parts::sign(c, arrow, caption.centered(10., 10.).moved(19., 0.), d.ink_soft);
                        }
                    }
                    Face::Monitors(open) => {
                        parts::touch(c, box_area, 8., hover, down, v);
                        parts::sign(c, if *open { Icon::Up } else { Icon::Down }, r.centered(15., 15.), d.ink_soft);
                    }
                    Face::Tab(selected) => {
                        c.round(r, BUTTON_RADIUS, if *selected { d.band } else { d.fill });
                        parts::touch(c, r, BUTTON_RADIUS, hover, down, v);
                        c.text(label, r, parts::bold(12.5).aligned(Align::Center), if *selected { d.accent } else { d.ink_soft });
                    }
                    Face::Brightness(id, value) => {
                        if let Some(id) = id {
                            let map = Rect::new(inner.x, r.center().y - 9., 52., 18.);
                            crate::screens::switcher::monitors(c, &v.state.tidying.monitors, id.handle, map, d.accent);
                        } else {
                            parts::sign(c, Icon::Sun, icon.centered(20., 20.), d.ink);
                        }
                        c.slider(quick::track(r, *id), f32::from(*value) / 100., d);
                        c.text(&format!("{value}%"), inner, parts::bold(12.5).aligned(Align::Right), d.ink);
                    }
                    Face::Outputs => {
                        c.round(box_area, BUTTON_RADIUS, d.fill);
                        parts::touch(c, box_area, BUTTON_RADIUS, hover, down, v);
                        sign(c, Icon::Headphones);
                        let name = Rect::new(icon.right() + 8., r.y, inner.w - 62., r.h);
                        c.text(label, name, parts::strong().keeping(Keep::Ends), d.ink);
                        parts::sign(c, Icon::Down, right.centered(15., 15.), d.ink_soft);
                    }
                    Face::Volume(value, muted) => {
                        c.slider(quick::track(r, None), if *muted { 0. } else { f32::from(*value) / 100. }, d);
                        let ink = if *muted { d.ink_faint } else { d.ink };
                        c.text(&format!("{value}%"), inner, parts::bold(12.5).aligned(Align::Right), ink);
                    }
                    Face::Speaker(muted) => {
                        parts::touch(c, r, 8., hover, down, v);
                        let icon = if *muted { Icon::SpeakerOff } else { Icon::Speaker };
                        parts::sign(c, icon, r.centered(20., 20.), if *muted { d.ink_soft } else { d.ink });
                    }
                    Face::More => {
                        parts::touch(c, box_area, 8., hover, down, v);
                        parts::sign(c, Icon::Right, r.centered(15., 15.), d.ink_soft);
                    }
                    Face::Vpn(connected, status) => {
                        parts::touch(c, box_area, 8., hover, down, v);
                        sign(c, Icon::Vpn);
                        c.text(
                            label,
                            Rect::new(icon.right() + 8., r.y, inner.w - 138., r.h),
                            parts::strong().keeping(Keep::Ends),
                            d.ink,
                        );
                        c.text(
                            status,
                            inner,
                            parts::fact(dark).aligned(Align::Right),
                            if *connected { d.accent } else { d.ink_soft },
                        );
                    }
                    Face::Password => {
                        if self.reveal_for.is_some()
                            && let Some(key) = v.state.links.hotspot.as_ref().and_then(|spot| spot.password.as_deref())
                        {
                            c.paragraph(key, r, parts::text(13.5).fixed(), d.ink);
                        }
                    }
                    Face::Action(i) => {
                        parts::touch(c, box_area, 8., hover, down, v);
                        sign(c, *i);
                        c.text(label, r.inset(46., 0.), parts::strong(), d.ink_soft);
                    }
                    Face::Row(i, info, battery, connected, expanded) => {
                        if *expanded || *connected {
                            c.round(box_area, 8., d.band_soft);
                        }
                        parts::touch(c, box_area, 8., hover, down, v);
                        c.round(icon, 7., d.band);
                        sign(c, *i);
                        let line =
                            Rect::new(icon.right() + 10., r.y + 3., inner.w - if battery.is_some() { 105. } else { 64. }, 20.);
                        c.text(label, line, parts::strong().keeping(Keep::Ends), d.ink);
                        c.text(info, line.moved(0., 17.), parts::small(dark), d.ink_soft);
                        if let Some(n) = battery {
                            c.text(
                                &format!("{n}%"),
                                Rect { w: inner.w - 24., ..inner },
                                parts::small(dark).aligned(Align::Right),
                                d.ink_soft,
                            );
                        }
                        parts::sign(
                            c,
                            if *expanded { Icon::Up } else { Icon::Down },
                            right.centered(14., 14.).moved(10., 0.),
                            d.ink_soft,
                        );
                    }
                    Face::Note(alert) => {
                        c.text(label, r, parts::fact(dark), if *alert { d.warm } else { d.ink_soft });
                    }
                    Face::Tick(on) => {
                        parts::touch(c, box_area, 8., hover, down, v);
                        c.tick(icon.centered(16., 16.), *on, d);
                        c.text(label, r.inset(46., 0.), parts::fact(dark), d.ink);
                    }
                    Face::Button(primary) => {
                        let bg = if *primary {
                            d.chosen.mix(
                                d.chosen_ink,
                                if down {
                                    0.22
                                } else if hover {
                                    0.11
                                } else {
                                    0.
                                },
                            )
                        } else if down {
                            d.band
                        } else if hover {
                            d.fill_strong
                        } else {
                            d.fill
                        };
                        c.round(r, BUTTON_RADIUS, bg);
                        if !primary {
                            c.outline(r, BUTTON_RADIUS, 0.8, d.line);
                        }
                        c.text(label, r, parts::bold(12.5).aligned(Align::Center), if *primary { d.chosen_ink } else { d.ink });
                    }
                    Face::Field => {
                        c.round(r, BUTTON_RADIUS, d.fill);
                        c.outline(r, BUTTON_RADIUS, 1., d.line);
                        parts::credential(c, &mut self.secret, r.inset(8., 0.), label, self.show, focus, v);
                    }
                    Face::Eye => {
                        if self.show {
                            c.round(r, 7., d.band);
                        }
                        parts::touch(c, r, 7., hover, down, v);
                        parts::sign(c, Icon::Eye, r.centered(18., 18.), d.ink);
                    }
                }
                if focus && (self.by_keys || matches!(item.face, Face::Field)) {
                    c.outline(r.inset(1., 2.), BUTTON_RADIUS, 1.4, d.accent);
                }
            }
            if self.limit() > 0. {
                let h = (body.h * body.h / self.layout.y).max(12.);
                let y = body.y + (body.h - h) * self.scroll / self.limit();
                c.round(Rect::new(p.right() - 6., y, 2.5, h), 1.25, d.ink_faint.fade(0.7));
            }
        });
    }
    fn touch(&self, c: &Canvas, v: &View, a: &Act, r: Rect) {
        let over = self.hover.as_ref() == Some(a);
        parts::touch(c, r, 7., over, over && self.pressed.as_ref() == Some(a), v);
        if self.by_keys && self.focus.as_ref() == Some(a) {
            c.outline(r, 7., 1.4, v.desk.accent);
        }
    }
}
