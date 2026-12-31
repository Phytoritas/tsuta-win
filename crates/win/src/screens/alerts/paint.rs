use super::*;

impl Alerts {
    fn statement(&self, button: bool) -> Rect {
        let p = self.pane;
        Rect::new(p.x + 14., p.y + 58. + self.above(), p.w - if button { 116. } else { 28. }, 36.)
    }

    /// The two lines about a version, with their places. Without the buttons they stand in the middle.
    fn news_lines(&self, s: &State) -> Option<[(String, Rect); 2]> {
        let (new, skipped) = version(s).filter(|_| self.news.is_some())?;
        let (card, lower) = (self.card(), if skipped { 18. } else { 0. });
        let line = |y: f32, h: f32| Rect::new(card.x + 41., card.y + y + lower, card.w - 53., h);
        let title = if skipped { words::version_skipped(new) } else { words::version_out(new) };
        Some([(title, line(10., 20.)), (words::version_here(Version::own()), line(30., 18.))])
    }

    pub(super) fn draw(&self, c: &mut Canvas, v: &View) {
        parts::floating(c, v);
        let p = self.pane;
        let d = v.desk;
        let s = v.state;
        let buttons = self.buttons(s);
        c.text(words::alerts(), Rect::new(p.x + 14., p.y + 10., buttons[0].1.x - p.x - 18., 28.), parts::bold(15.), d.ink);
        if let Some([(title, first), (here, second)]) = self.news_lines(s) {
            let card = self.card();
            c.round(card, 10., d.fill);
            let chip = Rect::new(card.x + 7., first.y - 1., 26., 26.);
            c.round(chip, 7., d.band);
            parts::sign(c, Icon::LeafLine, chip.centered(16., 16.), d.accent);
            c.text(&title, first, parts::strong(), d.ink);
            c.text(&here, second, parts::fact(s.dark), d.ink_soft);
        }
        for (a, r) in buttons {
            let over = self.hover == Some(a);
            let down = over && self.pressed == Some(a);
            if a == Act::Quiet {
                parts::touch(c, r, BUTTON_RADIUS, over, down, v);
                let ink = if s.quiet == Quiet::Off { d.ink_soft } else { d.ink };
                parts::sign(c, Icon::Moon, Rect::new(r.x + 6., r.y + 6., 16., 16.), ink);
                c.text(a.label(s), Rect::new(r.x + 26., r.y, r.w - 28., r.h), parts::small(s.dark), ink);
            } else {
                c.round(
                    r,
                    BUTTON_RADIUS,
                    if down {
                        d.band
                    } else if over {
                        d.fill_strong
                    } else {
                        d.fill
                    },
                );
                c.outline(r, BUTTON_RADIUS, 0.8, d.line);
                c.text(a.label(s), r, parts::bold(12.5).aligned(Align::Center), d.ink);
            }
            if self.focus == Some(a) {
                c.outline(r.inset(-2., -2.), BUTTON_RADIUS + 1., 1.5, d.accent)
            }
        }
        c.fill(Rect::new(p.x + 14., p.y + 47., p.w - 28., 1.), d.line);
        let style = parts::fact(s.dark);
        if let Some((text, action)) = message(s) {
            let r = self.statement(action.is_some());
            let h = c.paragraph_height(text, r.w, style);
            c.clipped(r, |c| c.paragraph(text, r.moved(0., ((r.h - h) * 0.5).max(0.)), style, d.ink_soft));
            return;
        }
        let list = self.list();
        if let Some((words, width)) = &self.note {
            c.fill(Rect::new(p.x + 14., p.bottom() - FOOT - 1., p.w - 28., 1.), d.line);
            c.text(words, Rect::new(p.x + 14., p.bottom() - 38., *width + 1., 28.), style, d.ink_soft);
        }
        c.clipped(list, |c| {
            for (a, row) in s.alerts.rows.iter().zip(&self.rows) {
                let r = self.area(row);
                if r.bottom() < list.y {
                    continue;
                }
                if r.y - 37. > list.bottom() {
                    break;
                }
                if let Some(head) = &row.head {
                    let chip = self.chip(r);
                    c.round(chip, 7., d.band);
                    if let Some(pic) = s.icon(&a.app).or_else(|| s.alerts.icons.get(&a.app).and_then(Option::as_ref)) {
                        c.app_icon(pic, chip.centered(20., 20.));
                    } else {
                        let icon = s.alerts.symbols.get(&a.app).copied().unwrap_or(Icon::App);
                        parts::sign(c, icon, chip.centered(16., 16.), d.ink);
                    }
                    let name = Rect::new(chip.right() + 9., chip.y, head.name + 1., 28.);
                    c.text(app(a), name, parts::bold(13.), d.ink_soft);
                    if head.count > 1 {
                        let number = Rect::new(name.x + head.name + 7., chip.y, head.number, 28.);
                        c.text(&head.count.to_string(), number, parts::small(s.dark), d.ink_faint);
                    }
                    let sweep = self.sweep(r, head);
                    let act = Act::Group(a.key);
                    let over = self.hover == Some(act);
                    parts::touch(c, sweep, 6., over, over && self.pressed == Some(act), v);
                    if self.focus == Some(act) {
                        c.outline(sweep, 6., 1.5, d.accent)
                    }
                    parts::sign(c, Icon::Close, sweep.centered(12., 12.), if over { d.ink } else { d.ink_soft });
                }
                let active = [Act::Open(a.key), Act::Remove(a.key)]
                    .into_iter()
                    .any(|act| self.hover == Some(act) || self.focus == Some(act));
                let plate = Rect::new(r.x + 36., r.y, r.w - 39., r.h - 1.);
                if active {
                    c.round(plate, 8., d.theme.open)
                }
                if self.focus == Some(Act::Open(a.key)) {
                    c.outline(plate, 8., 1.5, d.accent)
                }
                let time = ago(a.seconds(), s);
                let width = c.width(&time, parts::small(s.dark)).ceil() + 2.;
                let end = p.right() - if active { 45. } else { 15. };
                let line = Rect::new(p.x + 51., r.y + 3., end - width - p.x - 59., 20.);
                c.text(title(a), line, parts::strong(), d.ink);
                c.text(&time, Rect::new(end - width, line.y, width, 20.), parts::small(s.dark).aligned(Align::Right), d.ink_soft);
                if !a.body.is_empty() {
                    let body = Rect::new(line.x, line.y + 20., p.w - 68., r.h - 32.);
                    c.clipped(body, |c| c.paragraph(&a.body, body, style, d.ink_soft));
                }
                if active {
                    let close = Self::dismiss(r);
                    let act = Act::Remove(a.key);
                    let over = self.hover == Some(act);
                    parts::touch(c, close, 6., over, over && self.pressed == Some(act), v);
                    if self.focus == Some(act) {
                        c.outline(close, 6., 1.5, d.accent)
                    }
                    parts::sign(c, Icon::Close, close.centered(14., 14.), d.ink);
                }
            }
        });
        if self.limit > 0. {
            let h = (list.h * list.h / (list.h + self.limit)).max(10.);
            let y = list.y + (list.h - h) * self.scroll / self.limit;
            c.round(Rect::new(p.right() - 8., y, 2.5, h), 1.25, d.ink_faint.fade(0.65));
        }
    }

    pub(super) fn descriptions(&self, v: &View) -> Vec<Named> {
        let s = v.state;
        let mut names: Vec<_> =
            self.buttons(s).into_iter().map(|(a, area)| Named { area, name: a.label(s).into(), role: Role::Button }).collect();
        let lines = self.news_lines(s).into_iter().flatten();
        names.extend(lines.map(|(name, area)| Named { area, name, role: Role::Text }));
        if let Some((text, action)) = message(s) {
            names.push(Named { area: self.statement(action.is_some()), name: text.into(), role: Role::Text });
            return names;
        }
        let list = self.list();
        if let Some((words, width)) = &self.note {
            let area = Rect::new(self.pane.x + 14., self.pane.bottom() - 38., *width, 28.);
            names.push(Named { area, name: words.clone(), role: Role::Text });
        }
        for (a, row) in s.alerts.rows.iter().zip(&self.rows) {
            let r = self.area(row);
            if let Some(head) = &row.head {
                let sweep = self.sweep(r, head).overlap(list);
                if !sweep.is_empty() {
                    let name = format!("{} · {}", app(a), Act::Group(a.key).label(s));
                    names.push(Named { area: sweep, name, role: Role::Button });
                }
            }
            let area = r.overlap(list);
            if area.is_empty() {
                continue;
            }
            let label = format!("{} · {} · {} · {}", app(a), title(a), a.body, ago(a.seconds(), s));
            names.push(Named { area, name: label, role: Role::Button });
            let close = Self::dismiss(r).overlap(list);
            if !close.is_empty() {
                names.push(Named {
                    area: close,
                    name: format!("{} · {}", Act::Remove(a.key).label(s), title(a)),
                    role: Role::Button,
                });
            }
        }
        names
    }
}
