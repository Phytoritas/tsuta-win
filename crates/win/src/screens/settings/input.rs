use super::*;

pub(super) const NAV_STEP: f32 = 33.;

impl Pane {
    pub(super) fn rail(&self) -> Rect {
        let width = match self.area.w {
            w if w <= 860. => 52.,
            w if w <= 1100. => 200.,
            _ => 248.,
        };
        Rect::new(self.area.x, self.area.y + 54., width, (self.area.h - 72.).max(1.))
    }

    pub(super) fn details(&self) -> Rect {
        let rail = self.rail();
        Rect { x: self.area.right() - rail.w, ..rail }
    }

    pub(super) fn narrow(&self) -> bool {
        self.area.w < 560.
    }

    pub(super) fn has_theme_buttons(&self) -> bool {
        self.area.w >= 356. && !self.modal()
    }

    pub(super) fn body(&self) -> Rect {
        let rail = self.rail();
        let inset = rail.w + if self.narrow() { 5. } else { 15. };
        let top = if self.narrow() { 119. } else { 99. };
        let width = (self.area.w - inset * 2.).clamp(1., 820.);
        Rect::new(self.area.center().x - width / 2., self.area.y + top, width, (self.area.h - top - 18.).max(1.))
    }

    pub(super) fn layout(&mut self) {
        let body = self.body();
        let mut y = 0.;
        let mut start = 0;
        while start < self.rows.len() {
            let row = &self.rows[start];
            if row.face == Face::Group {
                start += control::arrange(&mut self.rows[start..], body.w, &mut y);
                continue;
            }
            let radio = row.radio();
            // The least width, the most columns and the height of what stands side by side.
            let cell = match row.face {
                _ if radio => Some((138., 4, 124.)),
                Face::Tile => Some((193., 3, 98.)),
                Face::Chip(_) => Some((100., 4, 34.)),
                Face::Fact => Some((112., 4, 56.)),
                Face::Button(_) => Some((112., 3, 42.)),
                _ => None,
            };
            let Some((min_width, cap, h)) = cell else {
                let step = match row.face {
                    Face::Caption => 38.,
                    _ if row.note.is_empty() => 45.,
                    _ => 55.,
                };
                self.rows[start].area = Rect::new(0., y, body.w, step - 4.);
                y += step;
                start += 1;
                continue;
            };
            let kind = std::mem::discriminant(&row.face);
            let same = |r: &&Row| if radio { r.radio() } else { std::mem::discriminant(&r.face) == kind };
            let count = self.rows[start..].iter().take_while(same).count();
            let capacity = ((body.w / min_width) as usize).clamp(1, cap);
            let columns = count.div_ceil(count.div_ceil(capacity));
            let gap = 10.;
            let w = (body.w + gap) / columns as f32 - gap;
            for line in self.rows[start..start + count].chunks_mut(columns) {
                let offset = (columns - line.len()) as f32 * (w + gap) * 0.5;
                for (i, row) in line.iter_mut().enumerate() {
                    row.area = Rect::new(offset + i as f32 * (w + gap), y, w, h);
                }
                y += h + gap;
            }
            start += count;
        }
        self.height = y;
        self.scroll = self.scroll.clamp(0., self.limit());
        self.rail_scroll = self.rail_scroll.clamp(0., self.rail_limit());
    }

    pub(super) fn limit(&self) -> f32 {
        (self.height - self.body().h).max(0.)
    }
    pub(super) fn rail_limit(&self) -> f32 {
        (NAV_STEP * Page::NAV.len() as f32 - self.rail().h).max(0.)
    }

    pub(super) fn rect(&self, spot: Spot) -> Rect {
        let pane = self.area;
        let rail = self.rail();
        let body = self.body();
        let y = pane.y + 55.;
        match spot {
            Spot::Back => Rect::new(body.x + 2., y, 36., 30.),
            Spot::Parent => Rect::new(body.x + 40., y, 36., 30.),
            Spot::Forward => Rect::new(body.x + 78., y, 36., 30.),
            Spot::Search => {
                let pad = if rail.w > 80. { rail.w } else { 86. };
                let w = (pane.w - pad * 2.).clamp(1., 380.);
                Rect::new(pane.center().x - w / 2., pane.y + 9., w, 30.)
            }
            Spot::Clear => {
                let field = self.rect(Spot::Search);
                Rect::new(field.right() - 31., field.y + 1., 28., 28.)
            }
            Spot::Refresh => Rect::new(pane.right() - 84., pane.y + 7., 38., 34.),
            Spot::Close => Rect::new(pane.right() - 46., pane.y + 7., 38., 34.),
            Spot::Theme(choice) => {
                let right = match choice {
                    ThemeChoice::Light => 114.,
                    ThemeChoice::Follow => 76.,
                    ThemeChoice::Dark => 38.,
                };
                Rect::new(body.right() - right, y, 36., 30.)
            }
            Spot::Nav(page) => {
                let i = Page::NAV.iter().position(|&p| p == page).unwrap_or_default();
                let inset = if rail.w < 80. { 8. } else { 10. };
                Rect::new(rail.x + inset, rail.y + NAV_STEP * i as f32 - self.rail_scroll, rail.w - 2. * inset, NAV_STEP - 2.)
            }
            Spot::Row(i) => {
                self.rows.get(i).map_or(Rect::default(), |row| row.area.moved(self.body().x, self.body().y - self.scroll))
            }
        }
    }

    pub(super) fn visible(&self, spot: Spot) -> Rect {
        let area = self.rect(spot);
        match spot {
            Spot::Row(i) => {
                let visible =
                    if self.rows.get(i).is_some_and(|row| row.face == Face::Group) { Rect { h: 40., ..area } } else { area };
                visible.overlap(self.body())
            }
            Spot::Nav(_) => area.overlap(self.rail()),
            _ => area,
        }
    }

    pub(super) fn track(area: Rect) -> Rect {
        let width = (area.w * 0.43).clamp(48., 260.);
        Rect::new(area.right() - width - 62., area.center().y - 2., width, 4.)
    }

    pub(super) fn can_back(&self) -> bool {
        !self.field.text().is_empty() || !self.history.is_empty() || self.page != Page::Home
    }

    /// The list of apps is read apart from the devices.
    pub(super) fn can_refresh(&self) -> bool {
        let reading = if self.page == Page::Software { self.software.reading() } else { self.loading };
        !reading && !self.modal()
    }

    fn spots(&self) -> Vec<Spot> {
        let mut spots = vec![];
        if !self.modal() {
            spots.push(Spot::Search);
            if !self.field.text().is_empty() {
                spots.push(Spot::Clear)
            }
            if self.can_back() {
                spots.push(Spot::Back)
            }
            if self.page != Page::Home {
                spots.push(Spot::Parent);
            }
            if !self.future.is_empty() {
                spots.push(Spot::Forward);
            }
            if self.has_theme_buttons() {
                spots.extend([ThemeChoice::Light, ThemeChoice::Follow, ThemeChoice::Dark].map(Spot::Theme));
            }
            spots.extend(Page::NAV.into_iter().map(Spot::Nav));
        }
        spots.extend(self.rows.iter().enumerate().filter(|(_, row)| row.enabled()).map(|(i, _)| Spot::Row(i)));
        if self.can_refresh() {
            spots.push(Spot::Refresh);
        }
        spots.push(Spot::Close);
        spots
    }

    pub(super) fn first(&self) -> Option<Spot> {
        let app = self.rows.iter().position(|row| row.app().is_some());
        app.or_else(|| self.rows.iter().position(Row::enabled)).map(Spot::Row)
    }

    /// The next choice or button on the same line.
    fn beside(&self, back: bool) -> Option<Spot> {
        let Spot::Row(i) = self.focus else { return None };
        let next = if back { i.checked_sub(1)? } else { i + 1 };
        let faces = (self.rows.get(i)?.face, self.rows.get(next)?.face);
        matches!(faces, (Face::Chip(_), Face::Chip(_)) | (Face::Button(_), Face::Button(_))).then_some(Spot::Row(next))
    }

    pub(super) fn show_nav(&mut self, page: Page) {
        let item = self.rect(Spot::Nav(page));
        let rail = self.rail();
        self.rail_scroll =
            (self.rail_scroll + (item.bottom() - rail.bottom()).max(0.) + (item.y - rail.y).min(0.)).clamp(0., self.rail_limit());
    }

    pub(super) fn select(&mut self, spot: Spot) {
        self.focus = spot;
        if let Spot::Row(i) = spot
            && let Some(row) = self.rows.get(i)
        {
            self.scroll = self.scroll.max(row.area.bottom() - self.body().h).min(row.area.y).clamp(0., self.limit());
        } else if let Spot::Nav(page) = spot {
            self.show_nav(page)
        }
    }

    fn step(&mut self, back: bool, loop_all: bool) {
        let spots = self.spots();
        let mut line: Vec<_> = spots
            .into_iter()
            .filter(|spot| {
                loop_all
                    || if matches!(self.focus, Spot::Nav(_)) {
                        matches!(spot, Spot::Nav(_))
                    } else {
                        matches!(spot, Spot::Row(_))
                    }
            })
            .collect();
        if back {
            line.reverse()
        }
        if line.is_empty() {
            return;
        }
        let i = match line.iter().position(|&spot| spot == self.focus) {
            Some(at) => (at + 1) % line.len(),
            None if loop_all || back => 0,
            None => line.iter().position(|&spot| Some(spot) == self.first()).unwrap_or(0),
        };
        self.select(line[i]);
    }

    pub(super) fn back(&mut self, cx: &mut Cx) {
        if !self.field.text().is_empty() {
            self.reset(cx);
        } else if self.can_back() {
            let mut step = self.history.pop().unwrap_or_else(|| Step {
                from: self.page.parent(),
                to: self.page,
                panel_item: false,
                from_scroll: 0.,
                to_scroll: 0.,
            });
            step.to_scroll = self.scroll;
            self.future.push(step);
            self.page = step.from;
            self.reset(cx);
            self.scroll = step.from_scroll.clamp(0., self.limit());
        } else {
            cx.orders.close()
        }
    }

    fn slide(&mut self, slider: Slider, value: u8, cx: &mut Cx) {
        let volume = f32::from(value) / 100.;
        match slider {
            Slider::Master => {
                if value > 0 && cx.state.sounds.muted {
                    cx.send(Command::Mute(false));
                }
                cx.send(Command::Volume(volume));
            }
            Slider::Voice(id) => {
                if value > 0 && cx.state.sounds.voices.iter().any(|v| v.id == id && v.muted) {
                    cx.send(Command::VoiceMute { id: id.clone(), muted: false });
                }
                cx.send(Command::VoiceVolume { id, volume });
            }
            Slider::Light(id) => cx.send(Command::Link(Wish::Brightness(id, value))),
        }
    }

    fn activate(&mut self, spot: Spot, cx: &mut Cx) {
        match spot {
            Spot::Close => cx.orders.close(),
            Spot::Back => self.back(cx),
            Spot::Theme(choice) => cx.send(Command::Theme(choice)),
            // A deep link may have no history. Make its natural parent a
            // back step so that Escape continues up instead of revisiting it.
            Spot::Parent if self.history.is_empty() && self.page != Page::Home => {
                self.field = TextField::default();
                self.back(cx);
            }
            Spot::Parent => self.navigate(self.parent(), false, cx),
            Spot::Forward => {
                if let Some(mut step) = self.future.pop() {
                    step.from_scroll = self.scroll;
                    self.history.push(step);
                    self.page = step.to;
                    self.reset(cx);
                    self.scroll = step.to_scroll.clamp(0., self.limit());
                }
            }
            Spot::Search => {
                if let Some(first) = self.first() {
                    self.select(first);
                    let open = matches!(first, Spot::Row(i) if self.rows[i].face == Face::Entry(true));
                    if !self.field.text().trim().is_empty() && !open {
                        self.activate(first, cx)
                    }
                }
            }
            Spot::Clear => self.reset(cx),
            Spot::Nav(page) => self.navigate(page, false, cx),
            Spot::Refresh => {
                self.error = false;
                if self.page == Page::Software {
                    self.load_software(true, cx);
                } else {
                    self.inspection.reset();
                    self.inspection.visit(self.page, cx);
                    self.read(cx);
                }
                self.rebuild(cx);
            }
            Spot::Row(i) => {
                let Some(row) = self.rows.get(i) else { return };
                match row.act.clone() {
                    Act::None | Act::Slide(_) => {}
                    Act::Go(page) => self.navigate(page, self.page == Page::Control && row.face == Face::Item, cx),
                    Act::Send(command) => {
                        if let Some(page) = destination(&command) {
                            self.navigate(page, false, cx);
                            return;
                        }
                        if matches!(*command, Command::Link(_)) && cx.state.links.waiting.is_some() {
                            return;
                        }
                        if matches!(*command, Command::System(_)) && !cx.state.session.real && cx.window.0 != 0 {
                            cx.send(Command::Say(
                                either("체험 중에는 Windows 설정을 열 수 없어요", "Windows settings are unavailable in a trial")
                                    .into(),
                            ));
                            return;
                        }
                        if matches!(
                            *command,
                            Command::System(_) | Command::Capture | Command::OpenTrellis | Command::Open(Screen::Connections, _)
                        ) {
                            cx.orders.close();
                        }
                        cx.send(*command);
                    }
                    Act::Confirm(keep) => self.confirm(keep, cx),
                    Act::App(app) => self.choose(*app, cx),
                    Act::Sort(order) => self.sort(order, cx),
                    Act::Ask(task) => self.ask(task, cx),
                    Act::Answer(go) => self.answer(go, cx),
                    Act::Plan(_) | Act::TryMode(_) | Act::Set(..) if self.loading || self.busy => {}
                    Act::Plan(_) | Act::TryMode(_) | Act::Set(..) if !cx.state.session.real || cx.window.0 == 0 => {
                        cx.send(Command::Say(
                            either("체험 중에는 설정을 바꿀 수 없어요", "Settings stay unchanged in a trial").into(),
                        ));
                    }
                    Act::Set(setting, from, to) => {
                        self.busy = true;
                        self.work(cx, move || ResultOf::Applied(setting.change(from, to)));
                        self.rebuild(cx);
                    }
                    Act::Plan(index) => {
                        let Some(plan) = self.snapshot.plans.get(index).cloned() else { return };
                        self.busy = true;
                        self.work(cx, move || ResultOf::Applied(plan.activate().is_ok()));
                        self.rebuild(cx);
                    }
                    Act::TryMode(index) => {
                        let Page::Modes(id) = self.page else { return };
                        let Some(display) = self.snapshot.displays.get(id).cloned() else { return };
                        let Some(&mode) = display.modes.get(index) else { return };
                        self.busy = true;
                        self.work(cx, move || ResultOf::Preview(display.try_mode(mode).ok()));
                        self.rebuild(cx);
                    }
                }
            }
        }
    }

    pub(super) fn press(&mut self, key: Key, mods: Mods, cx: &mut Cx) -> bool {
        self.by_keys = true;
        self.hovered = None;
        if self.modal() {
            match key {
                Key::Escape if self.preview.is_some() => self.confirm(false, cx),
                Key::Escape if self.software.can_dismiss() => self.answer(false, cx),
                Key::Escape => cx.orders.close(),
                Key::Left | Key::Right => {
                    if let Some(next) = self.beside(key == Key::Left) {
                        self.select(next)
                    }
                }
                Key::Tab | Key::Down | Key::Up => self.step(key == Key::Up || mods.shift, true),
                Key::Enter | Key::Space if self.focus != Spot::Search => self.activate(self.focus, cx),
                _ => {}
            }
            cx.orders.repaint();
            return true;
        }
        match key {
            Key::Escape if self.field.composing().is_some() => {
                self.field.compose("");
                self.edited(cx);
            }
            Key::Escape if self.software.chosen().is_some() => self.fold(cx),
            Key::Escape => self.back(cx),
            Key::Left if mods.alt => self.back(cx),
            Key::Right if mods.alt => self.activate(Spot::Forward, cx),
            Key::Up if mods.alt => self.activate(Spot::Parent, cx),
            Key::Letter('F') if mods.ctrl => {
                self.focus = Spot::Search;
                self.field.select_all();
            }
            Key::Function(5) if self.can_refresh() => self.activate(Spot::Refresh, cx),
            Key::Function(6) => {
                let next = match self.focus {
                    Spot::Search => Spot::Nav(self.category()),
                    Spot::Nav(_) => self.first().unwrap_or_default(),
                    _ => Spot::Search,
                };
                self.select(next);
            }
            Key::Tab => self.step(mods.shift, true),
            Key::Down | Key::Up => self.step(key == Key::Up, false),
            Key::PageDown | Key::PageUp => {
                let dir = if key == Key::PageDown { 1. } else { -1. };
                self.scroll = (self.scroll + dir * (self.body().h - 45.).max(45.)).clamp(0., self.limit());
                if let Some(i) = self.rows.iter().position(|row| row.enabled() && row.area.y >= self.scroll) {
                    self.focus = Spot::Row(i);
                }
            }
            Key::Enter if self.field.composing().is_some() => return false,
            Key::Enter => self.activate(self.focus, cx),
            _ if self.focus == Spot::Search => return false,
            Key::Space => self.activate(self.focus, cx),
            Key::Backspace => self.back(cx),
            Key::Left | Key::Right | Key::Home | Key::End => {
                if matches!(key, Key::Left | Key::Right)
                    && let Some(next) = self.beside(key == Key::Left)
                {
                    self.select(next);
                } else if let Spot::Row(i) = self.focus
                    && let Some(row) = self.rows.get(i)
                    && let (Some(slider), Face::Level(now)) = (row.slider(), row.face)
                {
                    let step = if mods.shift { 1 } else { 5 };
                    let target = match key {
                        Key::Left => now.saturating_sub(step),
                        Key::Right => (now + step).min(100),
                        Key::Home => 0,
                        _ => 100,
                    };
                    self.slide(slider.clone(), target, cx);
                } else if key == Key::Home || key == Key::End {
                    let rail = matches!(self.focus, Spot::Nav(_));
                    let mut choices = self
                        .spots()
                        .into_iter()
                        .filter(|spot| if rail { matches!(spot, Spot::Nav(_)) } else { matches!(spot, Spot::Row(_)) });
                    if let Some(next) = if key == Key::Home { choices.next() } else { choices.next_back() } {
                        self.select(next);
                    }
                } else if key == Key::Left {
                    self.select(Spot::Nav(self.category()));
                } else if let Some(first) = self.first() {
                    self.select(first);
                }
            }
            _ => return false,
        }
        cx.orders.repaint();
        true
    }

    fn hit(&self, at: Point) -> Option<Spot> {
        if !self.modal() && !self.field.text().is_empty() && self.rect(Spot::Clear).contains(at) {
            return Some(Spot::Clear);
        }
        self.spots().into_iter().find(|&spot| {
            let r = self.visible(spot);
            !r.is_empty() && r.contains(at)
        })
    }

    fn drag(&mut self, at: Point, cx: &mut Cx) {
        if let Some(Spot::Row(i)) = self.pressed
            && let Some(row) = self.rows.get(i)
            && let Some(slider) = row.slider()
        {
            let track = Self::track(self.rect(Spot::Row(i)));
            let value = (((at.x - track.x) / track.w).clamp(0., 1.) * 100.).round() as u8;
            self.slide(slider.clone(), value, cx);
        }
    }

    pub(super) fn point(&mut self, p: Pointer, _mods: Mods, cx: &mut Cx) {
        match p {
            Pointer::Leave => {
                self.hovered = None;
                self.pressed = None;
            }
            Pointer::Wheel(at, n) => {
                if self.rail().contains(at) {
                    self.rail_scroll = (self.rail_scroll - 64. * n).clamp(0., self.rail_limit());
                } else {
                    self.scroll = (self.scroll - 88. * n).clamp(0., self.limit());
                }
                self.hovered = self.hit(at);
            }
            Pointer::Move(at) => {
                let next = self.hit(at);
                cx.orders.cursor(match next {
                    Some(Spot::Search) => Cursor::Text,
                    Some(_) => Cursor::Hand,
                    None => Cursor::Arrow,
                });
                if self.pressed.is_some() {
                    self.drag(at, cx);
                } else if next == self.hovered {
                    return;
                }
                self.hovered = next;
            }
            Pointer::Down(at, Button::Left, _) => {
                self.by_keys = false;
                self.pressed = self.hit(at);
                if let Some(spot) = self.pressed {
                    self.focus = spot;
                    if let Spot::Row(i) = spot
                        && self.rows[i].slider().is_some()
                    {
                        if Self::track(self.rect(spot)).inset(-9., -16.).contains(at) {
                            self.drag(at, cx)
                        } else {
                            self.pressed = None;
                        }
                    }
                }
            }
            Pointer::Up(at, Button::Left) => {
                if let Some(spot) = self.pressed.take()
                    && spot != Spot::Search
                    && self.hit(at) == Some(spot)
                {
                    self.activate(spot, cx);
                }
            }
            _ => return,
        }
        cx.orders.repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_apps_stay_centered_reachable_and_apart_at_every_width() {
        let state = crate::demo::state(false);
        for width in [356., 490., 820., 861., 1101., 1360.] {
            let mut pane = Pane { area: Rect::new(9., 20., width, 686.), page: Page::Software, ..Pane::default() };
            pane.software.accept(software::samples());
            for app in software::samples() {
                pane.software.unfold(app);
                pane.rows = pane.contents(&state);
                pane.layout();
                let body = pane.body();
                for (i, row) in pane.rows.iter().enumerate() {
                    let line = pane.rows.iter().filter(|other| other.area.y == row.area.y);
                    let (left, right) =
                        line.fold((f32::MAX, 0f32), |(l, r), other| (l.min(other.area.x), r.max(other.area.right())));
                    assert!((left + right - body.w).abs() < 0.1, "{width} {}", row.name);
                    assert!(
                        pane.rows[i + 1..].iter().all(|other| row.area.overlap(other.area).is_empty()),
                        "{width} {}",
                        row.name
                    );
                }
                for i in (0..pane.rows.len()).filter(|&i| pane.rows[i].enabled()).collect::<Vec<_>>() {
                    let spot = Spot::Row(i);
                    pane.select(spot);
                    assert_eq!(pane.hit(pane.visible(spot).center()), Some(spot));
                }
            }
        }
    }

    #[test]
    fn settings_keep_the_two_sides_aligned_and_hit_only_visible_controls() {
        for width in [356., 490., 820., 861., 1004., 1101., 1360.] {
            let mut pane = Pane { area: Rect::new(9., 20., width, 686.), page: Page::Control, ..Pane::default() };
            control::append(&mut pane.rows);
            pane.layout();
            let center = pane.area.center().x;
            assert_eq!(center, pane.body().center().x);
            assert_eq!(center, pane.rect(Spot::Search).center().x);
            assert_eq!(center * 2., pane.rail().right() + pane.details().x);
            assert_eq!(center * 2., pane.rect(Spot::Back).x + pane.rect(Spot::Theme(ThemeChoice::Dark)).right());
            assert!(pane.rect(Spot::Forward).right() <= pane.rect(Spot::Theme(ThemeChoice::Light)).x);
            assert_eq!(pane.rows.iter().filter(|row| row.face == Face::Group).count(), 8);
            for mode in [ThemeChoice::Light, ThemeChoice::Follow, ThemeChoice::Dark] {
                let theme = Spot::Theme(mode);
                assert_eq!(pane.hit(pane.rect(theme).center()), Some(theme));
            }
            for i in 0..pane.rows.len() {
                if !pane.rows[i].enabled() {
                    continue;
                }
                let spot = Spot::Row(i);
                pane.select(spot);
                let rect = pane.visible(spot);
                assert!(!rect.is_empty());
                assert_eq!(pane.hit(rect.center()), Some(spot));
            }
        }
    }
}
