use super::*;
use tsuta_ui::canvas::Align;
use tsuta_ui::emblems::{Emblem, Location, Tone};

impl Pane {
    fn touch(&self, c: &Canvas, spot: Spot, v: &View) {
        let area = self.rect(spot);
        parts::touch(c, area, 8., self.hovered == Some(spot), self.pressed == Some(spot), v);
        if self.by_keys && self.focus == spot {
            c.outline(area.inset(1., 1.), 8., 1.5, v.desk.accent);
        }
    }

    fn row(&self, c: &mut Canvas, i: usize, row: &Row, v: &View) {
        let spot = Spot::Row(i);
        let area = self.rect(spot);
        let d = v.desk;
        let dark = v.state.dark;
        if row.face == Face::Group {
            c.round(area, 8., d.fill);
            let heading = Rect { h: 40., ..area };
            c.text(&row.name, heading.inset(4., 0.), parts::bold(13.).aligned(Align::Center), d.ink);
            return;
        }
        if row.face == Face::Item {
            let lit = self.hovered == Some(spot) || self.by_keys && self.focus == spot;
            if lit {
                c.round(area, 8., d.chosen);
            }
            self.touch(c, spot, v);
            let ink = if lit { d.theme.chosen_ink } else { d.ink };
            let icon = Rect::new(area.x + 7., area.center().y - 8., 16., 16.);
            parts::sign(c, row.icon, icon, ink);
            let mut w = if row.external() { 56. } else { 36. };
            if !row.note.is_empty() {
                let status = parts::fact(dark).aligned(Align::Right);
                let width = (c.width(&row.note, status) + 3.).min(area.w * 0.46);
                c.text(
                    &row.note,
                    Rect::new(area.right() - width - 10., area.y, width, area.h),
                    status,
                    if lit { ink } else { d.ink_soft },
                );
                w += width + 13.;
            }
            c.text(&row.name, Rect::new(area.x + 30., area.y, (area.w - w).max(1.), area.h), parts::body(dark), ink);
            if row.external() {
                let link = Rect::new(area.right() - 21., area.center().y - 6.5, 13., 13.);
                parts::sign(c, Icon::Sharing, link, if lit { ink } else { d.ink_soft });
            }
            return;
        }
        if row.face == Face::Caption {
            c.text(&row.name, area.inset(4., 0.), parts::bold(13.).aligned(Align::Center), d.ink_soft);
            return;
        }
        match row.face {
            Face::Chip(on) => {
                c.round(area, 8., if on { d.theme.side_chosen } else { d.fill });
                if on {
                    c.outline(area, 8., 1., d.accent);
                }
                self.touch(c, spot, v);
                let style = if on { parts::bold(13.) } else { parts::text(13.) };
                c.text(&row.name, area.inset(4., 0.), style.aligned(Align::Center), if on { d.ink } else { d.ink_soft });
                return;
            }
            Face::Fact => {
                c.round(area, 8., d.fill);
                let line = |dy, h| Rect::new(area.x + 6., area.y + dy, (area.w - 12.).max(1.), h);
                c.text(&row.name, line(8., 18.), parts::fact(dark).aligned(Align::Center), d.ink_soft);
                c.text(&row.note, line(27., 21.), parts::bold(13.).aligned(Align::Center), d.ink);
                return;
            }
            Face::Button(removes) => {
                let ink = if removes { d.theme.danger } else { d.ink };
                c.round(area, 8., d.fill_strong);
                c.outline(area, 8., 1., d.line);
                self.touch(c, spot, v);
                let style = parts::bold(13.5);
                let width = (c.width(&row.name, style) + 2.).min((area.w - 40.).max(1.));
                let left = area.center().x - (width + 24.) / 2.;
                parts::sign(c, row.icon, Rect::new(left, area.center().y - 8., 16., 16.), ink);
                c.text(&row.name, Rect::new(left + 24., area.y, width, area.h), style, ink);
                return;
            }
            _ => {}
        }
        let chosen = matches!(row.face, Face::Choice(true) | Face::Entry(true));
        c.round(area, 8., if chosen { d.band } else { d.fill });
        if chosen {
            c.outline(area, 8., 1., d.accent);
        }
        self.touch(c, spot, v);
        if row.face == Face::Tile || row.radio() {
            let x = area.x + 5.;
            let w = area.w - 10.;
            let line = |dy| Rect::new(x, area.y + dy, w, 20.);
            let centered = row.face == Face::Tile && row.note.is_empty();
            parts::sign(c, row.icon, line(if centered { 22. } else { 14. }).centered(23., 23.), d.accent);
            c.text(&row.name, line(if centered { 56. } else { 42. }), parts::bold(14.).aligned(Align::Center), d.ink);
            if row.external() {
                parts::sign(c, Icon::Sharing, Rect::new(area.right() - 24., area.y + 10., 13., 13.), d.ink_soft);
            }
            let note = if let Face::Switch(on) = row.face {
                c.switch(line(91.).centered(35., 19.), if on { 1. } else { 0. }, d);
                if !on {
                    either("꺼짐", "Off")
                } else if row.note.is_empty() {
                    either("켜짐", "On")
                } else {
                    &row.note
                }
            } else {
                &row.note
            };
            c.text(note, line(64.), parts::fact(dark).aligned(Align::Center), d.ink_soft);
            return;
        }
        let y = area.center().y;
        let mut end = area.right() - 14.;
        let left = area.x + 42.;
        let sign = Rect::new(area.x + 10., y - 11., 22., 22.);
        parts::sign(c, row.icon, sign.centered(18., 18.), d.accent);
        match row.face {
            Face::Level(value) => {
                let track = Self::track(area);
                end = track.x - 16.;
                c.slider(track, f32::from(value) / 100., d);
                c.text(
                    &format!("{value}%"),
                    Rect::new(track.right() + 9., area.y, 41., area.h),
                    parts::fact(dark).aligned(Align::Right),
                    d.ink,
                );
            }
            Face::Switch(on) => {
                let toggle = Rect::new(end - 34., y - 9., 34., 18.);
                end = toggle.x - 10.;
                c.switch(toggle, if on { 1. } else { 0. }, d);
            }
            Face::Choice(on) => {
                end -= 25.;
                if on {
                    parts::sign(c, Icon::Check, Rect::new(end + 6., y - 10., 20., 20.), d.accent);
                }
            }
            Face::Gauge(value) => {
                let width = (area.w * 0.3).max(30.);
                let bar = Rect::new(end - width, y - 2., width, 4.);
                end = bar.x - 10.;
                c.round(bar, 2., d.fill_strong);
                if value > 0. {
                    c.round(Rect { w: value * width, ..bar }, 2., if value >= 0.9 { d.warm } else { d.accent });
                }
            }
            Face::Entry(open) => {
                end -= 24.;
                let sign = if open { Icon::Up } else { Icon::Down };
                parts::sign(c, sign, Rect::new(end + 8., y - 8., 16., 16.), d.ink_soft);
            }
            _ if row.enabled() => {
                end -= 24.;
                let sign = if row.external() { Icon::Sharing } else { Icon::Right };
                parts::sign(c, sign, Rect::new(end + 8., y - 8., 16., 16.), d.ink_soft);
            }
            _ => {}
        }
        let width = (end - left).max(1.);
        let title = if chosen { parts::bold(13.5) } else { parts::body(dark) };
        if row.note.is_empty() {
            c.text(&row.name, Rect::new(left, area.y, width, area.h), title, d.ink);
        } else {
            c.text(&row.name, Rect::new(left, y - 20., width, 20.), title, d.ink);
            c.text(&row.note, Rect::new(left, y + 1., width, 18.), parts::fact(dark), d.ink_soft);
        }
    }

    fn search_hint(&self) -> &'static str {
        if self.page == Page::Software {
            either("앱 이름 또는 게시자로 찾기", "Search by app or publisher")
        } else {
            either("설정과 제어판에서 찾기", "Search settings and Control Panel")
        }
    }

    fn head(&mut self, c: &mut Canvas, v: &View) {
        let d = v.desk;
        let dark = v.state.dark;
        let rail = self.rail();
        let compact = rail.w < 80.;
        let logo = Rect::new(rail.x + 14., self.area.y + 12., 24., 24.);
        c.emblem(Emblem::Location(Location::Controls, Tone::Jade), logo, 1.);
        if !compact {
            c.text(
                if self.category() == Page::Control { Page::Control.name() } else { words::hub() },
                Rect::new(logo.right() + 9., logo.y, rail.w - 58., logo.h),
                parts::bold(15.),
                d.ink,
            );
        }
        let capsule = |c: &Canvas, area: Rect| {
            c.round(area, area.h / 2., d.theme.capsule);
            c.outline(area, area.h / 2., 1., d.theme.capsule_edge);
        };
        let back = self.rect(Spot::Back);
        capsule(c, Rect::new(back.x - 2., back.y, 116., back.h));
        if self.has_theme_buttons() {
            let light = self.rect(Spot::Theme(ThemeChoice::Light));
            capsule(c, Rect::new(light.x - 2., light.y, 116., light.h));
            for (choice, icon) in
                [(ThemeChoice::Light, Icon::Sunny), (ThemeChoice::Follow, Icon::Theme), (ThemeChoice::Dark, Icon::Moon)]
            {
                let active = v.state.settings.theme == choice;
                let spot = Spot::Theme(choice);
                let area = self.rect(spot);
                if active {
                    c.round(area.inset(1., 2.), 13., d.theme.side_chosen);
                }
                self.touch(c, spot, v);
                parts::sign(c, icon, area.centered(17., 17.), if active { d.accent } else { d.ink_soft });
            }
        }
        for (spot, icon, enabled) in [
            (Spot::Back, Icon::Back, self.can_back() && !self.modal()),
            (Spot::Parent, Icon::Up, self.page != Page::Home && !self.modal()),
            (Spot::Forward, Icon::Forward, !self.future.is_empty() && !self.modal()),
            (Spot::Refresh, Icon::Refresh, self.can_refresh()),
            (Spot::Close, Icon::Close, true),
        ] {
            if enabled {
                self.touch(c, spot, v);
            }
            parts::sign(c, icon, self.rect(spot).centered(17., 17.), if enabled { d.ink } else { d.ink_faint });
        }
        let search = self.rect(Spot::Search);
        let editing = self.focus == Spot::Search && !self.modal();
        c.round(search, search.h / 2., d.theme.capsule);
        c.outline(search, search.h / 2., 1., if editing { d.accent } else { d.theme.capsule_edge });
        parts::sign(c, Icon::Search, Rect::new(search.x + 10., search.y + 8., 16., 16.), d.ink_soft);
        let hint = self.search_hint();
        let field = Rect::new(search.x + 34., search.y, (search.w - 71.).max(1.), search.h);
        if editing {
            parts::edit(c, &mut self.field, field, parts::body(dark), hint, v);
        } else {
            self.field.area = field;
            self.field.stops = c.stops_of(self.field.text(), parts::body(dark));
            let empty = self.field.text().is_empty();
            c.text(
                if empty { hint } else { self.field.text() },
                field,
                parts::body(dark),
                if empty { d.ink_faint } else { d.ink },
            );
        }
        if !self.field.text().is_empty() {
            self.touch(c, Spot::Clear, v);
            parts::sign(c, Icon::Close, self.rect(Spot::Clear).centered(13., 13.), d.ink_soft);
        } else if search.w > 240. {
            c.text(
                "Ctrl+F",
                Rect::new(search.right() - 58., search.y, 48., search.h),
                parts::small(dark).aligned(Align::Right),
                d.ink_faint,
            );
        }
        let body = self.body();
        let heading = if self.preview.is_some() {
            either("이 화면을 유지할까요?", "Keep these display settings?")
        } else if let Some(title) = self.software.title() {
            title
        } else if !self.field.text().trim().is_empty() {
            either("검색 결과", "Search results")
        } else {
            self.page.name()
        };
        let title = if self.narrow() {
            Rect::new(body.x, body.y - 32., body.w, 29.)
        } else {
            Rect::new(body.x + 120., back.y - 2., (body.w - 240.).max(1.), 34.)
        };
        let size = if title.w < 340. { 16. } else { 19. };
        c.text(heading, title, parts::bold(size).aligned(Align::Center), d.ink);
    }

    // The right column is only a view of the same state as the controls.
    // No system queries, copies of device handles or extra settings here.
    fn inspector(&self, c: &mut Canvas, v: &View) {
        let rail = self.details();
        if rail.w < 80. || self.modal() {
            return;
        }
        let d = v.desk;
        let state = v.state;
        let area = rail.inset(12., 0.);
        let row = match self.hovered.unwrap_or(self.focus) {
            Spot::Row(i) => self.rows.get(i),
            _ => None,
        };
        // Parts of an unfolded app stand for the app itself.
        let row = row.filter(|row| !matches!(row.face, Face::Chip(_) | Face::Fact | Face::Button(_)));
        let app = match row {
            Some(row) => row.app(),
            None => self.software.chosen(),
        };
        let searching = !self.field.text().trim().is_empty();
        let selected = match row.map(|r| &r.act) {
            Some(Act::Go(page)) => *page,
            _ => self.page,
        };
        let (icon, title) = match (row, app) {
            (Some(row), _) => (row.icon, row.name.as_str()),
            (None, Some(app)) => (Icon::App, app.name.as_str()),
            _ if searching => (Icon::Search, either("검색 결과", "Search results")),
            _ if selected == Page::Home => (Icon::Computer, either("내 PC", "This PC")),
            _ => (selected.info().0, selected.name()),
        };
        let image = Rect::new(area.x, area.y + 4., area.w, (area.h * 0.25).clamp(68., 132.));
        c.clipped(area, |c| {
            c.round(image, 8., d.fill);
            if matches!(icon, Icon::Computer | Icon::Home) {
                c.emblem(Emblem::Location(Location::Computer, Tone::Jade), image.centered(76., 76.), 1.);
            } else {
                parts::sign(c, icon, image.centered(50., 50.), d.accent);
            }
            let title_area = Rect::new(area.x, image.bottom() + 10., area.w, 48.);
            c.paragraph(title, title_area, parts::bold(15.).aligned(Align::Center), d.ink);
            let mut y = title_area.bottom() + 6.;
            let mut pair = |key: &str, value: &str| {
                if value.is_empty() || y + 48. > area.bottom() {
                    return;
                }
                c.text(key, Rect::new(area.x + 5., y, area.w - 10., 18.), parts::fact(state.dark), d.ink_soft);
                c.text(value, Rect::new(area.x + 5., y + 18., area.w - 10., 24.), parts::bold(13.), d.ink);
                c.fill(Rect::new(area.x + 5., y + 45., area.w - 10., 1.), d.line);
                y += 53.;
            };
            let status = either("현재 상태", "Status");
            let on_off = |on| if on { either("켜짐", "On") } else { either("꺼짐", "Off") };
            let volume = || format!("{}%", words::percent(state.sounds.volume));
            if let Some(app) = app {
                for (name, value) in software::facts(app) {
                    pair(name, &value);
                }
                return;
            }
            if let Some(r) = row {
                if r.external() {
                    pair(either("열리는 위치", "Opens in"), "Windows");
                }
                if !r.note.is_empty() {
                    pair(either("세부 정보", "Details"), &r.note);
                }
                match r.face {
                    Face::Switch(on) => pair(status, on_off(on)),
                    Face::Choice(true) => pair(status, either("선택됨", "Selected")),
                    Face::Level(n) => pair(status, &format!("{n}%")),
                    _ => {}
                }
            } else if searching && self.page != Page::Software {
                pair(either("항목", "Items"), &self.rows.len().to_string());
                return;
            }
            let pc = &self.snapshot;
            match selected {
                Page::Control | Page::Home | Page::About | Page::System => {
                    for (name, value) in &pc.about {
                        pair(name, value);
                    }
                }
                Page::Display | Page::Modes(_) => {
                    for display in &pc.displays {
                        pair(&display.name, &display.current.label());
                    }
                }
                Page::Storage => {
                    for drive in &pc.drives {
                        let gb = drive.free as f64 / 1_073_741_824.;
                        let free = if words::is_korean() { format!("{gb:.1} GB 남음") } else { format!("{gb:.1} GB free") };
                        pair(&drive.name, &free);
                    }
                }
                Page::Power => {
                    if let Some(plan) = pc.plans.iter().find(|p| p.active) {
                        pair(either("전원 관리 옵션", "Power plan"), &plan.name);
                    }
                }
                Page::Network => {
                    if let Some(wifi) = state.links.wifi {
                        pair("Wi-Fi", on_off(wifi));
                    }
                    if let Some(net) = state.links.networks.iter().find(|n| n.connected) {
                        pair(either("연결된 네트워크", "Connected network"), &net.name);
                    }
                    if let Some(airplane) = state.links.airplane {
                        pair(either("비행기 모드", "Airplane mode"), on_off(airplane));
                    }
                }
                Page::Devices => {
                    if let Some(on) = state.links.bluetooth {
                        pair("Bluetooth", on_off(on));
                    }
                    for device in state.links.paired.iter().filter(|p| p.connected) {
                        pair(either("연결된 장치", "Connected device"), &device.name);
                    }
                }
                Page::Sound => {
                    if let Some(device) = state.sounds.outputs.iter().find(|o| Some(&o.id) == state.sounds.output.as_ref()) {
                        pair(either("출력", "Output"), &device.name);
                        pair(either("음량", "Volume"), &volume());
                        pair(either("음소거", "Mute"), on_off(state.sounds.muted));
                    }
                }
                Page::Appearance | Page::Tsuta => {
                    pair(either("테마", "Theme"), if state.dark { words::dark() } else { words::light() });
                    pair(words::windows_colours(), on_off(state.settings.windows_colours));
                    pair(words::wallpaper(), on_off(state.settings.wallpaper));
                }
                Page::Apps => {
                    if let Some(defaults) = &self.defaults {
                        pair(either("츠타 메모장", "Tsuta Notepad"), defaults);
                    }
                }
                Page::Software => {
                    let apps = self.software.list();
                    if !apps.is_empty() {
                        pair(either("데스크톱 앱", "Desktop apps"), &apps.len().to_string());
                        if searching {
                            let found = self.rows.iter().filter(|row| row.app().is_some()).count();
                            pair(either("검색 결과", "Matches"), &found.to_string());
                        }
                        pair(
                            either("확인된 크기 합계", "Total of known sizes"),
                            self.software.known_size().as_deref().unwrap_or_default(),
                        );
                    }
                }
                _ => {
                    for current in self.rows.iter().filter(|r| r.face == Face::Choice(true) || !r.note.is_empty()) {
                        if !current.external() && current.name != title {
                            pair(&current.name, &current.note);
                        }
                    }
                }
            }
        });
    }

    pub(super) fn draw(&mut self, c: &mut Canvas, v: &View) {
        let d = v.desk;
        let rail = self.rail();
        parts::floating(c, v);
        self.head(c, v);
        self.inspector(c, v);
        c.clipped(rail, |c| {
            for page in Page::NAV {
                let spot = Spot::Nav(page);
                let area = self.rect(spot);
                let selected = page == self.category() && self.field.text().trim().is_empty();
                if selected {
                    c.round(area, 8., d.theme.side_chosen);
                    c.outline(area, 8., 1., d.theme.side_edge);
                }
                self.touch(c, spot, v);
                let icon =
                    if rail.w < 80. { area.centered(17., 17.) } else { Rect::new(area.x + 10., area.center().y - 8., 16., 16.) };
                parts::sign(c, page.info().0, icon, if selected { d.accent } else { d.ink_soft });
                if rail.w > 80. {
                    c.text(
                        page.name(),
                        Rect::new(area.x + 37., area.y, area.w - 43., area.h),
                        if selected { parts::bold(13.) } else { parts::text(13.) },
                        if selected { d.ink } else { d.ink_soft },
                    );
                }
            }
        });
        let body = self.body();
        c.clipped(body, |c| {
            for (i, row) in self.rows.iter().enumerate() {
                if !self.rect(Spot::Row(i)).overlap(body).is_empty() {
                    self.row(c, i, row, v)
                }
            }
            if self.rows.is_empty() {
                let text =
                    either("일치하는 설정이 없어요. 다른 단어로 검색해 주세요.", "No settings found. Try a different word.");
                c.paragraph(text, body.inset(8., 14.), parts::body(v.state.dark), d.ink_soft);
            }
        });
        for (r, limit, scroll) in [(body, self.limit(), self.scroll), (rail, self.rail_limit(), self.rail_scroll)] {
            if limit > 0. {
                let h = (r.h * r.h / (r.h + limit)).max(12.).min(r.h);
                c.round(
                    Rect::new(r.right() + if r == body { 9. } else { -5. }, r.y + (r.h - h) * scroll / limit, 3., h),
                    1.5,
                    d.ink_faint,
                );
            }
        }
    }

    pub(super) fn controls(&self, choice: ThemeChoice) -> Vec<Named> {
        let mut named = Vec::new();
        let mut push = |spot: Spot, name: String, role| {
            let area = self.visible(spot);
            if !area.is_empty() {
                named.push(Named { area, name, role });
            }
        };
        if !self.modal() {
            push(Spot::Search, self.search_hint().into(), Role::Field(self.field.text().into()));
            if !self.field.text().is_empty() {
                push(Spot::Clear, either("검색 지우기", "Clear search").into(), Role::Button);
            }
            if self.can_back() {
                push(Spot::Back, either("뒤로", "Back").into(), Role::Button);
            }
            if self.can_refresh() {
                push(Spot::Refresh, either("새로 고침", "Refresh").into(), Role::Button);
            }
            if self.page != Page::Home {
                push(Spot::Parent, either("상위 설정", "Parent settings").into(), Role::Button);
            }
            if !self.future.is_empty() {
                push(Spot::Forward, either("앞으로", "Forward").into(), Role::Button);
            }
            if self.has_theme_buttons() {
                for (mode, name) in [
                    (ThemeChoice::Light, words::light()),
                    (ThemeChoice::Follow, words::follow()),
                    (ThemeChoice::Dark, words::dark()),
                ] {
                    push(Spot::Theme(mode), name.into(), Role::Entry(mode == choice));
                }
            }
            for page in Page::NAV {
                push(Spot::Nav(page), page.name().into(), Role::Entry(page == self.category()));
            }
        }
        push(Spot::Close, either("닫기", "Close").into(), Role::Button);
        for (i, row) in self.rows.iter().enumerate() {
            let role = match row.face {
                Face::Choice(on) | Face::Entry(on) | Face::Chip(on) => Role::Entry(on),
                Face::Switch(on) => Role::Switch(on),
                Face::Level(n) => Role::Slider(f32::from(n) / 100.),
                _ if !row.enabled() => Role::Text,
                _ => Role::Button,
            };
            let name = if row.note.is_empty() { row.name.clone() } else { format!("{} · {}", row.name, row.note) };
            push(Spot::Row(i), name, role);
        }
        named
    }
}
