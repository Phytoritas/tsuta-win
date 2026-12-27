//! What the chosen entry looks like, with the buttons for it.

use super::*;
use crate::settings::ThemeChoice;
use trellis_files::api::{Facts, Picture, Preview, PreviewBody, Table};
use tsuta_index::Appointment;
use tsuta_shell::Rect as Pixels;
use tsuta_shell::WindowId;
use tsuta_ui::desk::Ground;
use tsuta_ui::theme::{DESK_DARK, DESK_LIGHT};

/// The buttons with the room above them.
const FOOT: f32 = L.button + L.button_above;
/// Name and facts below the picture, with the room above them.
const ABOUT: f32 = L.name_above + L.name_line + L.fact_line;
/// Between a button and its key.
const KEY_GAP: f32 = 9.0;
/// Between two facts.
const APART: f32 = 16.0;

/// The area of the picture above the name.
fn see(side: Rect) -> Rect {
    Rect { h: (side.h - FOOT - ABOUT).max(0.0), ..side }
}

/// What is known of the content of the chosen file, the sharp one and the small picture.
#[derive(Default)]
pub struct Content {
    subject: Option<Subject>,
    preview: Option<Arc<Preview>>,
    small: Option<Arc<Picture>>,
    icon: Option<Arc<Picture>>,
    emblem: Option<Emblem>,
}

#[derive(PartialEq)]
enum Subject {
    File(Hit),
    Window(tsuta_shell::WindowId, Face, bool, bool),
    Plan(Appointment, Vec<(crate::notes::Plan, Option<Color>)>, Option<(String, Color)>),
    Result(Reading, String),
    Action(Row),
}

impl PartialEq for Content {
    fn eq(&self, other: &Content) -> bool {
        fn same<T>(one: &Option<Arc<T>>, other: &Option<Arc<T>>) -> bool {
            one.as_ref().map(Arc::as_ptr) == other.as_ref().map(Arc::as_ptr)
        }
        self.subject == other.subject
            && same(&self.preview, &other.preview)
            && same(&self.small, &other.small)
            && same(&self.icon, &other.icon)
            && self.emblem == other.emblem
    }
}

/// Lets Windows draw a window into the picture.
pub fn living(id: WindowId, side: Rect, cx: &Cx) -> Option<Thumbnail> {
    let area = see(side);
    let pixel = |length: f32| (length * cx.scale).round() as i32;
    let place = Pixels::new(pixel(area.x), pixel(area.y), pixel(area.w), pixel(area.h));
    let picture = Thumbnail::new(cx.window, id).ok()?;
    let size = picture.size().ok()?;
    picture.place(Thumbnail::fitted(size, place), 1.0).ok()?;
    Some(picture)
}

impl Find {
    fn content(&self, view: &View) -> Content {
        let state = view.state;
        let mut content = Content::default();
        let subject = match self.row() {
            Some(Row::Hit(_)) => {
                let Some(hit) = self.hit() else { return content };
                if hit.kind != Kind::App {
                    content.preview = state.preview.as_ref().filter(|preview| preview.path == hit.path).cloned();
                    let body = content.preview.as_ref().map(|preview| &preview.body);
                    if matches!(body, None | Some(PreviewBody::Loading | PreviewBody::Pages(_))) {
                        content.small = state.thumbnails.get(&rows::photo_key(hit, view.scale)).cloned().flatten();
                    }
                }
                let paints_body = content.preview.as_ref().is_some_and(|preview| match &preview.body {
                    PreviewBody::Picture(_) | PreviewBody::Text { .. } => true,
                    PreviewBody::Tables(tables) => !tables.is_empty(),
                    _ => false,
                });
                if !paints_body && content.small.is_none() && hit.kind != Kind::Folder {
                    content.icon = self.icons.of(hit, state);
                }
                if !paints_body && content.small.is_none() && content.icon.is_none() {
                    content.emblem = self.icons.emblem(hit, state);
                }
                // The same file can rank differently for two questions.
                Subject::File(Hit { points: 0, ..hit.clone() })
            }
            Some(Row::Window { app, id }) => {
                let minimized = state
                    .app(app)
                    .and_then(|app| app.windows.iter().find(|open| open.id == *id))
                    .is_some_and(|open| open.minimized);
                Subject::Window(*id, self.face(self.at, view), minimized, self.live.is_some())
            }
            Some(Row::Plan) => {
                let Some(plan) = self.answer.as_deref().and_then(rows::appointment) else { return content };
                let existing = state
                    .day_plans(plan.date)
                    .into_iter()
                    .map(|p| {
                        let mark = state.calendars.connected().then(|| state.calendars.mark(p.id, view.desk));
                        (p, mark)
                    })
                    .collect();
                Subject::Plan(plan.clone(), existing, target(view))
            }
            Some(row @ (Row::Deed(_) | Row::End(_) | Row::Todo(_) | Row::Words { .. } | Row::Web(_))) => {
                Subject::Action(row.clone())
            }
            _ => {
                let Some(reading) = self.answer.as_deref().map(rows::meant) else { return content };
                Subject::Result(reading.clone(), self.answered.clone())
            }
        };
        content.subject = Some(subject);
        content
    }

    pub(super) fn update_side(&self, cx: &mut Cx) {
        let next = self.content(&cx.view);
        if next == self.seen {
            return;
        }
        let side = self.places.side;
        let mut area = side.inset(-4.0, -4.0);
        if let (Some(Subject::File(before)), Some(Subject::File(after))) = (&self.seen.subject, &next.subject)
            && (before.kind == Kind::App) == (after.kind == Kind::App)
        {
            // Keep the controls. A pair of files with the same empty preview needs
            // only its name and facts replaced.
            area.h = side.h - FOOT + 8.0;
            if before.kind == after.kind
                && before.kind != Kind::Folder
                && self.seen.preview.is_none()
                && next.preview.is_none()
                && self.seen.small.is_none()
                && next.small.is_none()
                && self.seen.icon.as_ref().map(Arc::as_ptr) == next.icon.as_ref().map(Arc::as_ptr)
                && self.seen.emblem == next.emblem
            {
                area.y += see(side).h + 4.0;
                area.h -= see(side).h + 4.0;
            }
        }
        cx.orders.repaint_area(area);
    }

    pub(super) fn paint_side(&mut self, canvas: &mut Canvas, places: &Places, dirty: Rect, view: &View) {
        let side = places.side;
        let above = Rect { h: (side.h - FOOT).max(0.0), ..side };
        if dirty.bottom() > side.bottom() - L.button - 4.0 {
            self.buttons.clear();
            self.paint_buttons(canvas, side, view);
        }
        if dirty.y >= above.bottom() {
            return;
        }
        self.seen = self.content(view);
        let reading = self.answer.as_ref().filter(|_| !self.sent.is_empty()).map(|answer| rows::meant(answer));
        match (self.row(), reading) {
            (Some(Row::Hit(_)), _) => self.paint_hit(canvas, side, dirty, view),
            (Some(Row::Window { app, id }), _) => self.paint_window(canvas, side, app, *id, view),
            (Some(Row::End(program)), _) => {
                let about = self.review.about().unwrap_or_else(|| program.count());
                paint_large(canvas, side, Icon::Close, &program.title(), &about, view);
            }
            (Some(Row::Deed(id)), _) => {
                if let Some(about) = self.review.about()
                    && let Some(deed) = deeds::deed(*id)
                {
                    paint_large(canvas, side, deed.icon, deed.name(), &about, view);
                } else {
                    paint_deed(canvas, side, *id, view);
                }
            }
            (Some(Row::Plan), Some(Reading::When(plan))) => paint_day(canvas, above, plan, view),
            (Some(Row::Todo(text)), _) => paint_note(canvas, above, text, view),
            (Some(Row::Words { name, icon, .. }), _) => paint_large(canvas, side, *icon, name, "", view),
            (Some(Row::Web(text)), _) => {
                paint_large(canvas, side, Icon::Share, text, either("Google에서 찾아요", "Searches with Google"), view);
            }
            (_, Some(Reading::Sum(sum))) => {
                let (result, whole) = match (sum.value, sum.waiting) {
                    (Some(value), _) => (value.grouped(), true),
                    (None, true) => (either("이어서 적어 주세요", "Go on writing").to_owned(), false),
                    (None, false) => (either("0으로 나눌 수 없어요", "Nothing can be divided by 0").to_owned(), false),
                };
                paint_result(canvas, above, &rows::asked(&self.answered), &result, whole, view);
            }
            (_, Some(Reading::Units(units))) => {
                let question = format!("{} {}", units.from.grouped(), units.from_unit);
                paint_result(canvas, above, &question, &format!("{} {}", units.to.grouped(), units.to_unit), true, view);
            }
            (_, Some(Reading::Day(counted))) => {
                paint_result(canvas, above, &words::day_long(counted.date), &rows::days(counted.days), true, view);
            }
            _ => {}
        }
    }

    fn paint_buttons(&mut self, canvas: &mut Canvas, side: Rect, view: &View) {
        let desk = view.desk;
        let (text, keys) = (Style::new(L.button_text, Weight::Semibold).tabular(), parts::small(desk.theme.dark));
        let actions = self.acts();
        let count = actions.len().max(1) as f32;
        let room = side.w - (count - 1.0) * 8.0;
        let widths: Vec<_> = actions
            .iter()
            .map(|(_, name, key)| {
                let tail = if key.is_empty() { 0.0 } else { KEY_GAP + canvas.width(key, keys) };
                (canvas.width(name, text), tail)
            })
            .collect();
        let labels: f32 = widths.iter().map(|(label, _)| label).sum();
        let shortcuts: f32 = widths.iter().map(|(_, tail)| tail).sum();
        let show_keys = labels + shortcuts + 2.0 * count * L.button_pad <= room;
        let pad = ((room - labels) / (2.0 * count)).clamp(4.0, L.button_pad);
        let share = ((room - 2.0 * pad * count) / labels.max(1.0)).clamp(0.0, 1.0);
        let mut x = side.x;
        for (index, ((act, name, key), (label, tail))) in actions.into_iter().zip(widths).enumerate() {
            let first = index == 0;
            let length = label * share;
            let tail = if show_keys { tail } else { 0.0 };
            let area = Rect::new(x, side.bottom() - L.button, 2.0 * pad + length + tail, L.button);
            x = area.right() + 8.0;
            let over = self.over == Some(Spot::Act(act));
            let quiet = desk.ink.alpha(if desk.theme.dark { 0.1 } else { 0.075 });
            let ground = match (first, over) {
                (true, false) => desk.chosen,
                (true, true) => desk.chosen.mix(desk.chosen_ink, 0.1),
                (false, false) => quiet,
                (false, true) => quiet.fade(1.7),
            };
            let (ink, soft) = if first { (desk.chosen_ink, desk.chosen_ink.fade(0.94)) } else { (desk.ink, desk.ink_soft) };
            canvas.round(area, L.button_radius, ground);
            let words = Rect::new(area.x + pad, area.y, length + 2.0, area.h);
            canvas.text(name, words, text, ink);
            if tail > 0.0 {
                canvas.text(key, Rect { x: words.x + length + KEY_GAP, w: tail - KEY_GAP + 2.0, ..words }, keys, soft);
            }
            self.paint_focus(canvas, Spot::Act(act), area, L.button_radius, view);
            self.buttons.push((act, area));
        }
        if matches!(self.row(), Some(Row::Plan))
            && let Some((name, mark)) = target(view)
            && side.right() - x >= 50.
        {
            let room = Rect::new(x + 15., side.bottom() - L.button, side.right() - x - 15., L.button);
            canvas.circle(Point { x: x + 5., y: room.center().y }, 3.3, mark);
            canvas.text(&name, room, parts::small(desk.theme.dark), desk.ink_soft);
        }
    }

    fn paint_hit(&self, canvas: &mut Canvas, side: Rect, dirty: Rect, view: &View) {
        let Some(hit) = self.hit() else { return };
        let (desk, area) = (view.desk, see(side));
        let preview = self.seen.preview.as_deref();
        if overlap(dirty, area) && !self.paint_content(canvas, area, hit, preview, view) {
            if hit.kind == Kind::Folder {
                paint_folder(canvas, area, preview, view, self.seen.emblem.unwrap_or(FOLDER));
            } else if let Some(icon) = &self.seen.icon {
                canvas.app_icon(icon, area.centered(L.see_icon, L.see_icon));
            } else if let Some(emblem) = self.seen.emblem {
                canvas.emblem(emblem, area.centered(L.see_icon, L.see_icon), 1.);
            } else {
                parts::sign(canvas, rows::line_icon(hit.kind), area.centered(L.see_sign, L.see_sign), desk.ink_soft);
            }
        }
        let mut facts = vec![rows::about(hit, view.state.now)];
        if !matches!(hit.kind, Kind::App | Kind::Folder) {
            facts.push(rows::size(hit.size));
        }
        facts.extend(preview.into_iter().flat_map(|preview| told(&preview.facts)));
        let way = if hit.path.is_absolute() { rows::way(&hit.path) } else { Vec::new() };
        paint_about(canvas, side, &rows::name(hit), &facts, &way, view);
    }

    /// The content of the file. Returns false when there is none to be shown.
    fn paint_content(&self, canvas: &mut Canvas, area: Rect, hit: &Hit, preview: Option<&Preview>, view: &View) -> bool {
        let desk = view.desk;
        let body = preview.map(|preview| &preview.body);
        match (body, &self.seen.small) {
            (Some(PreviewBody::Picture(picture)), _) => paint_picture(canvas, area, picture, is_page(hit.kind), view),
            (Some(PreviewBody::Text { text, .. }), _) => {
                canvas.round(area, L.see_radius, desk.sheet);
                paint_text(canvas, area, text, hit.kind == Kind::Code, view);
            }
            (Some(PreviewBody::Tables(tables)), _) if !tables.is_empty() => {
                canvas.round(area, L.see_radius, desk.sheet);
                canvas.clipped_round(area, L.see_radius, |canvas| paint_table(canvas, area, &tables[0], view));
            }
            // The small picture is there at once and the sharp one takes its place.
            (None | Some(PreviewBody::Loading | PreviewBody::Pages(_)), Some(small)) => {
                paint_picture(canvas, area, small, is_page(hit.kind), view);
            }
            _ => return false,
        }
        true
    }

    fn paint_window(&self, canvas: &mut Canvas, side: Rect, app: &str, id: WindowId, view: &View) {
        let (state, area) = (view.state, see(side));
        let known = state.app(app);
        if self.live.is_none() {
            match known.and_then(|app| app.icon.as_ref().filter(|_| !app.is_trellis())) {
                Some(icon) => canvas.app_icon(icon, area.centered(L.see_icon, L.see_icon)),
                None if known.is_some_and(|app| app.is_trellis()) => {
                    canvas.emblem(FOLDER, area.centered(L.see_icon, L.see_icon), 1.0)
                }
                None => parts::sign(canvas, Icon::App, area.centered(L.see_sign, L.see_sign), view.desk.ink_soft),
            }
        }
        let mut facts = vec![known.map(|app| app.name.clone()).unwrap_or_default()];
        if known.and_then(|app| app.windows.iter().find(|open| open.id == id)).is_some_and(|open| open.minimized) {
            facts.push(either("작업 표시줄로 내려가 있어요", "Minimized").to_owned());
        }
        paint_about(canvas, side, state.title(id), &facts, &[], view);
    }
}

/// Kinds that begin at the upper end of their first page.
fn is_page(kind: Kind) -> bool {
    matches!(kind, Kind::Word | Kind::Pdf | Kind::Hangul | Kind::Text | Kind::Code)
}

/// 3600 × 2400, 12쪽, 3:05.
fn told(facts: &Facts) -> Vec<String> {
    let mut told = Vec::new();
    if let Some((width, height)) = facts.pixels {
        told.push(format!("{width} × {height}"));
    }
    if let Some(pages) = facts.pages {
        told.push(match (words::is_korean(), pages) {
            (true, _) => format!("{pages}쪽"),
            (false, 1) => "1 page".to_owned(),
            (false, _) => format!("{pages} pages"),
        });
    }
    if let Some(length) = facts.duration {
        let seconds = length.as_secs();
        let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        let whole = if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") };
        told.push(whole);
    }
    told
}

fn paint_about(canvas: &mut Canvas, side: Rect, name: &str, facts: &[String], way: &[String], view: &View) {
    let desk = view.desk;
    let area = Rect::new(side.x + 2.0, side.bottom() - FOOT - ABOUT + L.name_above, side.w - 4.0, L.name_line);
    let title = flat(Style { size: L.name, ..parts::strong() }).keeping(Keep::Ends);
    let length = canvas.width(name, title).ceil() + 1.0;
    let taken = if way.is_empty() { 0.0 } else { paint_way(canvas, area, length, way, view) };
    canvas.text(name, Rect { w: area.w - taken, ..area }, title, desk.ink);
    let small = flat(parts::fact(desk.theme.dark));
    let mut x = area.x;
    for fact in facts.iter().filter(|fact| !fact.is_empty()) {
        let width = canvas.width(fact, small).ceil() + 1.0;
        let place = Rect::new(x, area.bottom(), width.min(area.right() - x), L.fact_line);
        if place.w > 0.0 {
            canvas.text(fact, place, small, desk.ink_soft);
        }
        x += width + APART;
    }
}

/// The folders that lead to a file, at the right end of the line with its name. The first ones are left out when
/// they do not fit. Gives the width that is taken from the name.
fn paint_way(canvas: &mut Canvas, line: Rect, name: f32, way: &[String], view: &View) -> f32 {
    const SIGN: f32 = 18.0;
    const GAP: f32 = 6.0;
    let style = flat(parts::fact(view.desk.theme.dark)).keeping(Keep::Ends);
    let room = (line.w - name - APART).max(line.w * 0.4) - SIGN - GAP;
    let mut begin = 0;
    let (words, width) = loop {
        let left_out = if begin > 0 { "… › " } else { "" };
        let words = format!("{left_out}{}", way[begin..].join(" › "));
        let width = canvas.width(&words, style).ceil() + 1.0;
        if width <= room || begin + 1 >= way.len() {
            break (words, width.min(room));
        }
        begin += 1;
    };
    let place = Rect::new(line.right() - width, line.y, width, line.h);
    canvas.text(&words, place, style, view.desk.ink_soft);
    canvas.emblem(FOLDER, Rect::new(place.x - GAP - SIGN, line.y, SIGN, line.h).centered(SIGN, SIGN), 1.0);
    width + SIGN + GAP + APART
}

/// Fills the area. A picture that would lose too much of itself is shown whole, and a page from its upper end.
fn paint_picture(canvas: &mut Canvas, area: Rect, picture: &Arc<Picture>, page: bool, view: &View) {
    let (width, height) = (picture.width.max(1) as f32, picture.height.max(1) as f32);
    let grow = (area.w / width).max(area.h / height);
    let (w, h) = (width * grow, height * grow);
    if !page && area.w * area.h < w * h * 0.5 {
        return canvas.picture(picture, area.fitted(width, height), 4.0, 1.0);
    }
    let above = if page { 0.0 } else { (h - area.h) / 2.0 };
    let place = Rect::new(area.x - (w - area.w) / 2.0, area.y - above, w, h);
    canvas.clipped_round(area, L.see_radius, |canvas| canvas.picture(picture, place, 0.0, 1.0));
    canvas.outline(area, L.see_radius, 0.5, view.desk.ink.alpha(0.18));
}

fn paint_text(canvas: &mut Canvas, area: Rect, text: &str, code: bool, view: &View) {
    const LINE: f32 = 18.0;
    let inside = Rect { y: area.y + 13.0, h: area.h - 13.0, ..area.inset(16.0, 0.0) };
    let ink = view.desk.ink;
    if code {
        let style = Style::new(12.0, Weight::Regular).fixed();
        let hidden = text.lines().take(100).count() as f32 * LINE - inside.h;
        canvas.soft_ends(inside, 0.0, hidden, |canvas| {
            for (index, line) in text.lines().take((inside.h / LINE).ceil() as usize).enumerate() {
                let line: String = line.replace('\t', "    ").chars().take(140).collect();
                canvas.text(&line, Rect { y: inside.y + index as f32 * LINE, h: LINE, ..inside }, style, ink);
            }
        });
    } else {
        let (begin, style) = (text.chars().take(1200).collect::<String>(), flat(parts::body(view.desk.theme.dark)));
        let hidden = canvas.paragraph_height(&begin, inside.w, style) - inside.h;
        canvas.soft_ends(inside, 0.0, hidden, |canvas| canvas.paragraph(&begin, inside, style, ink));
    }
}

fn paint_table(canvas: &mut Canvas, area: Rect, table: &Table, view: &View) {
    let desk = view.desk;
    let count = table.rows.iter().take(12).map(Vec::len).max().unwrap_or(1).clamp(1, 6);
    let width = area.w / count as f32;
    // Whole lines fill the area.
    let lines = (area.h / 26.0).round().max(1.0);
    let height = area.h / lines;
    for (index, row) in table.rows.iter().take(lines as usize).enumerate() {
        let line = Rect { y: area.y + index as f32 * height, h: height, ..area };
        let heading = index == 0 && table.heading;
        if heading {
            canvas.fill(line, desk.band_soft);
        } else if index > 0 {
            canvas.fill(Rect { y: canvas.snap(line.y), h: 1.0, ..line }, desk.line);
        }
        let style = if heading { Style { size: 12.5, ..parts::strong() } } else { parts::fact(desk.theme.dark) };
        for (column, words) in row.iter().take(count).enumerate() {
            let cell = Rect { x: area.x + column as f32 * width + 11.0, w: width - 16.0, ..line };
            canvas.text(words, cell, style, desk.ink);
        }
    }
}

fn paint_folder(canvas: &mut Canvas, area: Rect, preview: Option<&Preview>, view: &View, emblem: Emblem) {
    canvas.emblem(emblem, area.centered(L.see_icon, L.see_icon).moved(0.0, -12.0), 1.0);
    let Some(PreviewBody::Folder(all)) = preview.map(|preview| &preview.body) else { return };
    let (files, folders) = (rows::grouped(all.files as usize), rows::grouped(all.folders as usize));
    let size = rows::size(all.bytes);
    let words = if words::is_korean() {
        format!("파일 {files}개, 폴더 {folders}개, {size}")
    } else {
        format!("{files} files, {folders} folders, {size}")
    };
    let line = Rect::new(area.x + 20.0, area.center().y + L.see_icon / 2.0 - 4.0, area.w - 40.0, 22.0);
    canvas.text(&words, line, parts::fact(view.desk.theme.dark).aligned(Align::Center), view.desk.ink_soft);
}

fn paint_large(canvas: &mut Canvas, side: Rect, icon: Icon, name: &str, about: &str, view: &View) {
    let area = see(side);
    parts::sign(canvas, icon, area.centered(L.see_sign, L.see_sign), view.desk.accent);
    paint_about(canvas, side, name, &[about.to_owned()], &[], view);
}

fn paint_deed(canvas: &mut Canvas, side: Rect, id: u32, view: &View) {
    let Some(deed) = deeds::deed(id) else { return };
    if let Some(picture) = crate::session::tool_picture(&deed.command, view.state) {
        canvas.emblem(picture, see(side).centered(L.see_icon, L.see_icon), 1.);
        return paint_about(canvas, side, deed.name(), &[rows::deed_about(&deed.command)], &[], view);
    }
    let desk = match &deed.command {
        Command::Theme(ThemeChoice::Light) => &DESK_LIGHT,
        Command::Theme(ThemeChoice::Dark) => &DESK_DARK,
        command => return paint_large(canvas, side, deed.icon, deed.name(), &rows::deed_about(command), view),
    };
    // A small screen in the other colours.
    let area = see(side);
    canvas.clipped_round(area, L.see_radius, |canvas| {
        canvas.pane_ground(area, 0.0, desk, Ground::Solid);
        let bar = Rect { h: 16.0, ..area };
        canvas.fill(bar, desk.glass_bar);
        for index in 0..5 {
            let dot = Rect::new(bar.center().x - 37.0 + index as f32 * 16.0, bar.y + 3.5, 9.0, 9.0);
            canvas.round(dot, 2.5, if index == 0 { desk.accent } else { desk.ink_faint.fade(0.5) });
        }
        let pane = Rect::new(area.x + area.w * 0.2, area.y + 34.0, area.w * 0.6, area.h);
        canvas.pane(pane, desk, view.state.ground);
        for index in 0..6 {
            let row = Rect::new(pane.x + 10.0, pane.y + 11.0 + index as f32 * 26.0, pane.w - 20.0, 25.0);
            let chosen = index == 1;
            if chosen {
                canvas.round(row, 6.0, desk.chosen);
            }
            canvas.emblem(FOLDER, Rect::new(row.x + 9.0, row.y, 16.0, row.h).centered(16.0, 16.0), 1.0);
            let line = Rect::new(row.x + 35.0, row.y + 9.5, row.w * [0.5, 0.36, 0.44, 0.3, 0.4, 0.34][index], 6.0);
            canvas.round(line, 3.0, if chosen { desk.chosen_ink } else { desk.ink.fade(0.55) });
        }
    });
    let name = if desk.theme.dark { either("어두운 테마", "Dark theme") } else { either("밝은 테마", "Light theme") };
    let about = either("배경 그림과 창 색이 함께 바뀌어요", "The background and the windows change together");
    paint_about(canvas, side, name, &[about.to_owned()], &[], view);
}

fn paint_note(canvas: &mut Canvas, area: Rect, text: &str, view: &View) {
    let (desk, style) = (view.desk, Style { size: 17.0, ..parts::strong() });
    let width = (area.w * 0.62).min(290.0);
    let height = canvas.paragraph_height(text, width - 36.0, style).clamp(24.0, (area.h - 60.0).max(24.0));
    let card = area.centered(width, height + 54.0);
    canvas.round(card, 8.0, desk.note);
    let inside = Rect::new(card.x + 18.0, card.y + 36.0, width - 36.0, height);
    let heading = Rect { y: card.y + 12.0, h: 20.0, ..inside };
    canvas.text(either("할 일", "To do"), heading, Style { size: 12.5, ..parts::strong() }, desk.note_soft);
    canvas.clipped(inside, |canvas| canvas.paragraph(text, inside, style, desk.note_ink));
}

/// A question with its answer, which is as large as there is room for.
fn paint_result(canvas: &mut Canvas, area: Rect, question: &str, result: &str, whole: bool, view: &View) {
    let desk = view.desk;
    let room = area.w - 20.0;
    let letters = result.chars().count().max(5) as f32;
    let style = |size: f32| Style::new(size, Weight::Bold).tracked(if whole { -0.03 } else { 0.0 });
    let mut size = if whole { (L.result * 7.8 / letters).min(L.result) } else { 17.0 };
    let width = canvas.width(result, style(size));
    if width > room {
        size = (size * room / width).max(17.0);
    }
    let above = 25.0;
    let height = above + size * 1.1;
    let top = area.y + ((area.h - 20.0 - height) / 2.0).max(0.0);
    let line = |y: f32, h: f32| Rect::new(area.x + 2.0, y, room, h);
    canvas.text(question, line(top, above), flat(parts::plain(16.0, desk.theme.dark)).keeping(Keep::Ends), desk.ink_soft);
    let place = Rect { x: area.x + if whole { -1.0 } else { 2.0 }, w: room + 6.0, ..line(top + above, size * 1.1) };
    canvas.text(result, place, style(size).keeping(Keep::Ends), desk.ink);
}

fn target(view: &View) -> Option<(String, Color)> {
    let state = view.state;
    if !state.calendars.connected() {
        return None;
    }
    let mark = state.destination().map_or(view.desk.ink_faint, |(_, c)| crate::calendars::colour(view.desk, c.colour));
    Some((state.destination_label(), mark))
}

// Use the exact end for collisions. Two five-minute appointments may be back to back.
fn span(begin: u16, length: u16) -> (f32, f32) {
    let start = f32::from(begin);
    (start / 60., (start + f32::from(length.max(1))) / 60.)
}

/// The day of an appointment with what is in it already.
fn paint_day(canvas: &mut Canvas, area: Rect, plan: &Appointment, view: &View) {
    let desk = view.desk;
    let new = plan.begin.map(|begin| span(begin, plan.length));
    let touches = |(from, to): (f32, f32)| new.is_some_and(|new| from < new.1 && to > new.0);
    let (mut others, mut whole) = (Vec::new(), Vec::new());
    let existing = view.state.day_plans(plan.date);
    for known in &existing {
        match known.begin {
            Some(begin) => others.push((span(begin, known.length), known)),
            None => whole.push(known),
        }
    }
    let busy = others.iter().any(|(span, _)| touches(*span));

    // The texts beside the large number go with its size.
    let (wide, letters) = (L.day * 1.46, 13.5);
    let (line, below) = (letters * 1.48, letters * 1.68 + L.day * 1.02);
    let column = |y: f32, h: f32| Rect::new(area.x + 3.0, area.y + y, wide - 5.0, h);
    let small = Style { size: letters, ..parts::strong() };
    canvas.text(&words::month(plan.date.month), column(4.0, line), small, desk.ink);
    let day = Rect { x: area.x, w: wide, ..column(letters * 1.68, L.day * 1.02) };
    canvas.text(&plan.date.day.to_string(), day, Style::new(L.day, Weight::Bold).tracked(-0.04), desk.ink);
    let weekday = words::weekday(plan.date);
    let weekday = if words::is_korean() { format!("{weekday}요일") } else { weekday.to_owned() };
    canvas.text(&weekday, column(below, line), small, desk.ink);
    let mut y = below + letters * 1.68;
    for known in whole.into_iter().take(3) {
        let mut place = column(y, line);
        if view.state.calendars.connected() {
            canvas.circle(
                tsuta_ui::geometry::Point { x: place.x + 3., y: place.center().y },
                3.,
                view.state.calendars.mark(known.id, desk),
            );
            place.x += 11.;
            place.w -= 11.;
        }
        canvas.text(&known.title, place, Style { size: 12.0, ..parts::strong() }, desk.ink_soft);
        y += letters * 1.26;
    }
    if busy {
        let words = either("시간이 겹쳐요", "Overlaps with another plan");
        canvas.paragraph(words, column(y, 3.0 * line), Style { size: 12.0, ..parts::strong() }, desk.warm);
    }

    let mut hours = Rect::new(area.x + L.day * 1.66, area.y, area.w - L.day * 1.66, area.h);
    if new.is_none() {
        let band = Rect::new(hours.x, hours.y, hours.w, 40.0);
        paint_plan(canvas, band, rows::title(plan), words::all_day(), true, view);
        hours = Rect { y: hours.y + 46.0, h: (hours.h - 46.0).max(0.0), ..hours };
    }
    let first = others.iter().map(|(span, _)| span.0.floor()).fold(9.0, f32::min);
    let begin = new.map_or(first, |new| new.0.floor() - 1.0).clamp(0.0, 18.0);
    let place = |hour: f32| hours.y + 8.0 + (hour - begin) * L.hour;
    canvas.clipped(hours, |canvas| {
        for hour in begin as u16..=24 {
            let y = place(f32::from(hour));
            if y > hours.bottom() {
                break;
            }
            canvas.fill(Rect::new(hours.x, canvas.snap(y), hours.w, 1.0), desk.line);
            let label = if words::is_korean() { words::clock_words(hour % 24 * 60) } else { words::hour(hour) };
            let words = Rect::new(hours.x, y + 2.0, L.hour_left - 4.0, 18.0);
            // Half a name says nothing.
            if words.bottom() <= hours.bottom() {
                canvas.text(&label, words, flat(parts::small(desk.theme.dark)), desk.ink_soft);
            }
        }
        let (left, room) = (hours.x + L.hour_left, hours.w - L.hour_left);
        let middle = left + room / 2.0;
        for (index, (time, known)) in others.iter().enumerate() {
            if time.1 <= begin || place(time.0) >= hours.bottom() {
                continue;
            }
            // Plans at the same time stand side by side.
            let meets = |other: &((f32, f32), &crate::notes::Plan)| other.0.0 < time.1 && other.0.1 > time.0;
            let before = others[..index].iter().filter(|other| meets(other)).count() as f32;
            let all = others.iter().filter(|other| meets(other)).count().max(1) as f32;
            let room = if touches(*time) { room / 2.0 - 2.0 } else { room };
            let column = room / all;
            let tall = ((time.1 - time.0) * L.hour - 4.).max(3.);
            let width = if all > 1. { (column - 4.).max(1.) } else { column };
            let block = Rect::new(left + before * column, place(time.0) + 2., width, tall).overlap(hours);
            if block.is_empty() {
                continue;
            }
            paint_plan(canvas, block, &known.title, "", false, view);
            if view.state.calendars.connected() && block.w >= 12. {
                let bar = if block.h < 10. {
                    Rect { w: block.w.min(18.), ..block }
                } else {
                    Rect::new(block.x + 3., block.y + 3., 3., block.h - 6.)
                };
                canvas.round(bar, 1.5, view.state.calendars.mark(known.id, desk));
            }
        }
        if let (Some(time), Some(start)) = (new, plan.begin) {
            let left = if busy { middle + 2.0 } else { left };
            let tall = ((time.1 - time.0) * L.hour - 4.0).max(28.0);
            let block = Rect::new(left, place(time.0) + 2.0, hours.right() - left, tall);
            paint_plan(canvas, block, rows::title(plan), &from_to(start, plan.length, busy), true, view);
        }
    });
}

fn paint_plan(canvas: &mut Canvas, area: Rect, title: &str, time: &str, new: bool, view: &View) {
    let desk = view.desk;
    canvas.round(area, 6.0, if new { desk.theme.open } else { desk.fill_strong });
    let line = |y: f32, h: f32| Rect::new(area.x + 10.0, area.y + y, area.w - 15.0, h);
    if !new {
        if area.h >= 14. && area.w > 18. {
            canvas.text(title, line(0., area.h.min(26.)), parts::fact(desk.theme.dark), desk.ink);
        }
        return;
    }
    let both = area.h >= 34.0 && !time.is_empty();
    let place = if both { line(area.h.min(40.0) / 2.0 - 18.0, 19.0) } else { line(0.0, area.h) };
    canvas.text(title, place, parts::strong(), desk.ink);
    if both {
        canvas.text(time, place.moved(0.0, 17.0), parts::small(desk.theme.dark), desk.ink_soft);
    }
}

/// 오전 9:00부터 10:00까지, or the begin alone where there is little room.
fn from_to(begin: u16, length: u16, short: bool) -> String {
    let end = begin + length;
    let (from, mut to) = (words::clock(begin), words::clock(end));
    match (words::is_korean(), short) {
        (true, true) => format!("{from}부터"),
        (false, true) => format!("from {from}"),
        (true, false) => {
            if begin / 720 == end / 720
                && let Some((_, time)) = to.split_once(' ')
            {
                to = time.to_owned();
            }
            format!("{from}부터 {to}까지")
        }
        (false, false) => format!("{from} to {to}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trellis_words::Language;

    #[test]
    fn the_end_of_one_five_minute_slot_is_the_start_of_the_next() {
        for start in (0..1440).step_by(5) {
            assert_eq!(span(start, 5).1, span(start + 5, 5).0);
        }
    }

    #[test]
    fn times_name_the_half_of_the_day_once() {
        let _turn = words::speak(Language::Korean);
        assert_eq!(from_to(540, 60, false), "오전 9:00부터 10:00까지");
        assert_eq!(from_to(690, 60, false), "오전 11:30부터 오후 12:30까지");
        assert_eq!(from_to(690, 60, true), "오전 11:30부터");
    }

    #[test]
    fn facts_are_short() {
        let _turn = words::speak(Language::Korean);
        let facts = Facts { pixels: Some((3600, 2400)), duration: Some(Duration::from_secs(185)), ..Facts::default() };
        assert_eq!(told(&facts), ["3600 × 2400", "3:05"]);
    }
}
