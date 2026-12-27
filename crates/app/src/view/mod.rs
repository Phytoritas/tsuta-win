//! Draws the window and notes what reacts to the mouse. Everything is drawn anew for each picture.

mod choice;
mod columns;
mod computer;
mod header;
mod map;
mod moments;
mod overlay;
mod preview;
mod properties;
pub mod reading;
mod sidebar;
mod status;

use crate::app::*;
use crate::canvas::{Canvas, Style, Weight};
use crate::geometry::{Color, Point, Rect};
use crate::icons::Icon;
use trellis_words::words;

pub const HEADER: f32 = 58.0;
const TABS: f32 = 36.0;
const STATUS: f32 = 38.0;
const LOWER_BAR: f32 = 46.0;
/// The bar with the folder that is chosen for another program.
const CHOICE: f32 = 66.0;
/// The window corners Windows draws.
const CORNER: f32 = 8.0;

const BODY: Style = Style::new(14.0, Weight::Medium);
/// Bright letters on a dark ground look bolder than they are.
const BODY_ON_DARK: Style = Style::new(14.0, Weight::Regular);
const BODY_BOLD: Style = Style::new(14.0, Weight::Bold);
const SMALL: Style = Style::new(12.5, Weight::Medium);
const SMALL_BOLD: Style = Style::new(12.5, Weight::Bold);

/// Where the parts of the window are.
struct Frame {
    header: Rect,
    tabs: Option<Rect>,
    sidebar: Rect,
    panes: [Rect; 2],
    lower_bar: Option<Rect>,
    preview: Option<Rect>,
    status: Rect,
}

impl App {
    /// Draws one picture. Returns true while something still moves.
    pub fn paint(&mut self, canvas: &mut Canvas) -> bool {
        let seconds = self.now.duration_since(self.painted).as_secs_f64().clamp(0.001, 0.05);
        self.painted = self.now;
        self.frame += 1;
        self.areas.clear();
        if let Some(parts) = &mut self.spoken {
            parts.clear();
        }
        self.names.clear();
        self.wanted.clear();
        self.tip = None;
        self.moving = false;
        if self.detached.is_some() {
            self.covered = false;
            canvas.fill(Rect::new(0.0, 0.0, self.width, self.height), self.theme.popup);
            self.paint_properties(canvas);
            if self.notice.is_some() || self.is_busy() {
                self.paint_status(canvas, Rect::new(0.0, self.height - STATUS, self.width, STATUS));
            }
            self.paint_dialog(canvas);
            self.speak_controls();
            self.paint_tip(canvas);
            self.keep_thumbnails();
            self.ask_colours();
            if self.title != words().properties {
                self.title = words().properties.to_owned();
                self.requests.push(Request::Title(self.title.clone()));
            }
            self.dirty = false;
            return self.moving;
        }
        self.glide(seconds);

        let frame = self.arrange();
        let dialog = !self.dialogs.is_empty();
        let menu = self.menu.is_some();
        let settings = self.settings_open.is_some();
        let card = matches!(self.editing, Some(Editing { purpose: Purpose::Tag { .. }, .. }));
        self.covered = self.properties.is_some()
            || self.batch.is_some()
            || dialog
            || menu
            || settings
            || card
            || self.large.is_some()
            || self.drop.is_some();
        self.paint_glass(canvas, &frame);
        self.paint_header(canvas, &frame);
        if let Some(area) = frame.tabs {
            self.paint_tabs(canvas, area);
        }
        self.paint_sidebar(canvas, frame.sidebar);
        self.paint_panes(canvas, &frame);
        self.preview_area = frame.preview.unwrap_or_default();
        if let Some(area) = frame.preview {
            self.paint_preview(canvas, area);
        }
        if self.choosing.is_some() {
            self.paint_choice(canvas, frame.status);
        } else {
            self.paint_status(canvas, frame.status);
        }
        self.paint_rim(canvas);

        self.covered = dialog || menu || settings;
        self.paint_large(canvas);
        self.covered = dialog || menu;
        self.paint_settings(canvas);
        self.paint_tag_card(canvas);
        self.covered = dialog;
        self.paint_menu(canvas);
        self.covered = false;
        if !dialog {
            self.paint_names(canvas);
            self.paint_properties(canvas);
        }
        self.paint_dialog(canvas);
        self.speak_controls();
        self.paint_tip(canvas);

        self.keep_thumbnails();
        self.ask_colours();
        self.tell_title();
        self.dirty = false;
        self.moving
    }

    fn glide(&mut self, seconds: f64) {
        let mut moving = self.sidebar_scroll.step(seconds, 22.0, 0.25);
        moving |= self.scroll_for_files(seconds);
        let subject = &mut self.subject;
        moving |= subject.scroll.step(seconds, 22.0, 0.25);
        moving |= subject.aside.step(seconds, 22.0, 0.25);
        moving |= subject.names.step(seconds, 22.0, 0.25);
        if subject.zoom.at == subject.zoom.to {
            subject.hold = None;
        }
        moving |= subject.zoom.step(seconds, 18.0, 0.02);
        moving |= subject.weighing.as_mut().is_some_and(|weighing| weighing.step(seconds));
        if let Some(find) = &mut self.find {
            moving |= find.scroll.step(seconds, 22.0, 0.25);
        }
        for pane in &mut self.tabs[self.tab].panes {
            moving |= pane.scroll.step(seconds, 20.0, 0.25);
            if let Some(computer) = &mut pane.computer {
                moving |= computer.scroll.step(seconds, 22.0, 0.25);
            }
            for column in &mut pane.columns {
                moving |= column.scroll.step(seconds, 22.0, 0.25);
                moving |= column.mark.step(seconds, 24.0, 0.01);
                moving |= column.width.step(seconds, 24.0, 0.5);
            }
        }
        moving |= self.scroll_band(seconds);
        self.moving = moving;
    }

    /// Two panes leave room for the preview only in a wide window.
    pub fn shows_preview(&self) -> bool {
        if self.pane().computer.is_some() {
            return false;
        }
        let lists = self.width - self.settings.sidebar_width.min(self.width * 0.4) - self.settings.preview_width;
        self.settings.preview && lists > if self.tab().split { 900.0 } else { 340.0 }
    }

    fn arrange(&self) -> Frame {
        let (width, height) = (self.width, self.height);
        let split = self.tab().split;
        let header = Rect::new(0.0, 0.0, width, HEADER);
        let side = self.settings.sidebar_width.min(width * 0.4);
        if self.choosing.is_some() {
            let foot = match self.browser_mode() {
                Some(crate::choosing::browser::Mode::Save) => 100.0,
                Some(_) => 78.0,
                None => CHOICE,
            };
            let status = Rect::new(0.0, height - foot, width, foot);
            let lists = Rect::new(side, HEADER, width - side, status.y - HEADER);
            let sidebar = Rect { x: 0.0, w: side, ..lists };
            let panes = [lists, Rect::default()];
            return Frame { header, tabs: None, sidebar, panes, lower_bar: None, preview: None, status };
        }
        let sidebar = Rect::new(0.0, HEADER, side, height - HEADER);
        let tabs = (self.tabs.len() > 1).then(|| Rect::new(side, HEADER - 4.0, width - side, TABS));
        let top = HEADER + if tabs.is_some() { TABS - 2.0 } else { 0.0 };
        let lines = self.shown_jobs().count().min(3) + usize::from(self.notice.is_some());
        let lines = lines.max(1) as f32;
        let status = Rect::new(side, height - STATUS * lines, width - side, STATUS * lines);
        let body = Rect::new(side, top, width - side, status.y - top);

        let preview_width = self.settings.preview_width;
        let fits = self.shows_preview();
        let preview = fits.then(|| Rect::new(width - preview_width, top, preview_width, height - top));
        let lists = Rect { w: body.w - if fits { preview_width } else { 0.0 }, ..body };
        let status = Rect { w: lists.w, ..status };
        if !split {
            return Frame { header, tabs, sidebar, panes: [lists, Rect::default()], lower_bar: None, preview, status };
        }
        let half = ((lists.h - LOWER_BAR) / 2.0).round();
        let upper = Rect { h: half, ..lists };
        let bar = Rect::new(lists.x, upper.bottom(), lists.w, LOWER_BAR);
        let lower = Rect::new(lists.x, bar.bottom(), lists.w, lists.bottom() - bar.bottom());
        Frame { header, tabs, sidebar, panes: [upper, lower], lower_bar: Some(bar), preview, status }
    }

    fn paint_glass(&mut self, canvas: &mut Canvas, frame: &Frame) {
        let theme = self.theme;
        let all = Rect::new(0.0, 0.0, self.width, self.height);
        if !self.see_through {
            canvas.fill(all, theme.ground);
        }
        let side = frame.sidebar.right();
        canvas.blend(
            all,
            0.0,
            Point { x: side - 70.0, y: 0.0 },
            Point { x: side + 90.0, y: 40.0 },
            &[(0.0, theme.glass_side), (1.0, theme.glass_list)],
        );
        let light = if theme.dark { 0.16 } else { 0.2 };
        canvas.glow(
            all,
            Point { x: self.width * 0.55, y: -self.height * 0.08 },
            Point { x: self.width * 0.55, y: self.height * 0.5 },
            theme.sky.alpha(light),
        );
        canvas.glow(
            all,
            Point { x: self.width * 0.9, y: self.height * 1.06 },
            Point { x: self.width * 0.5, y: self.height * 0.55 },
            theme.sun.alpha(light),
        );
        canvas.grain(all, 0.014);
        self.areas.push((frame.header, Target::Title));
    }

    /// The edge of the pane of glass, on top of everything else. The light comes from the upper left.
    fn paint_rim(&self, canvas: &mut Canvas) {
        if self.maximized {
            return;
        }
        let rim = self.theme.rim;
        let all = Rect::new(0.0, 0.0, self.width, self.height);
        let (from, to) = (Point { x: 0.0, y: 0.0 }, Point { x: self.width, y: self.height });
        let (middle, far) = if self.theme.dark { (0.55, 0.35) } else { (0.85, 0.7) };
        let lit =
            |strength: f32| [(0.0, rim.fade(strength)), (0.45, rim.fade(strength * middle)), (1.0, rim.fade(strength * far))];
        // The thickness of the glass between its outer and its inner edge.
        canvas.blend_outline(all, CORNER, 3.5, from, to, &lit(0.3));
        canvas.blend_outline(all, CORNER, 1.0, from, to, &lit(1.0));
        canvas.blend_outline(all.inset(3.0, 3.0), CORNER - 3.0, 0.5, from, to, &lit(0.6));
    }

    fn tell_title(&mut self) {
        let pane = self.pane();
        let name = pane
            .folder()
            .map(|folder| self.label(folder, pane.from_drive && pane.columns.len() == 1))
            .or_else(|| pane.computer.as_ref().map(|_| words().computer.to_owned()));
        let name = self.choosing.as_ref().map(|choosing| choosing.title.clone()).or(name);
        let title = name.map_or_else(|| "Tsuta Trellis".to_owned(), |name| format!("{name} - Tsuta Trellis"));
        if self.title != title {
            self.title.clone_from(&title);
            self.requests.push(Request::Title(title));
        }
    }

    /// Keep a windowful of pixels, rather than a fixed number of pictures at any DPI.
    fn keep_thumbnails(&mut self) {
        use trellis_files::api::Thumbnail;
        if self.wanted == self.asked_thumbnails {
            return;
        }
        let room = (self.width * self.height * self.scale * self.scale * 4.0) as usize;
        let bytes: usize = self
            .thumbnails
            .iter()
            .map(|(key, (thumbnail, _))| {
                let pixels = match thumbnail {
                    Thumbnail::Picture(pic) | Thumbnail::Icon(pic) => pic.pixels.len(),
                    Thumbnail::None => 0,
                };
                pixels + size_of_val(key) + key.path.as_os_str().len() + size_of_val(thumbnail)
            })
            .sum();
        if bytes > room {
            let oldest = self.frame.saturating_sub(1);
            self.thumbnails.retain(|_, (_, used)| *used >= oldest);
        }
        std::mem::swap(&mut self.asked_thumbnails, &mut self.wanted);
        self.engine.files.show_thumbnails(self.asked_thumbnails.clone());
    }
}

/// Small helpers for all parts.
impl App {
    fn react(&mut self, area: Rect, target: Target) {
        if !area.is_empty() {
            self.areas.push((area, target));
        }
    }

    /// Names of files and places.
    fn body(&self) -> Style {
        if self.theme.dark { BODY_ON_DARK } else { BODY }
    }

    /// The mouse is over the area and nothing else holds or covers it.
    fn hot(&self, area: Rect) -> bool {
        !self.covered
            && self.mouse.is_some_and(|mouse| area.contains(mouse))
            && self.press.is_none_or(|press| area.contains(press.at) && press.grab.is_none())
    }

    fn pressed(&self, area: Rect) -> bool {
        self.hot(area) && self.press.is_some_and(|press| press.button == Button::Left)
    }

    fn hint(&mut self, area: Rect, text: &str) {
        if self.hot(area) && !text.is_empty() {
            self.tip = Some((text.to_owned(), area));
        }
    }

    /// Opacity of something that opened a moment ago.
    fn arrival(&mut self, opened: std::time::Instant) -> f32 {
        const TIME: f32 = 0.11;
        let part = self.now.duration_since(opened).as_secs_f32() / TIME;
        if part < 1.0 {
            self.moving = true;
        }
        1.0 - (1.0 - part.min(1.0)).powi(3)
    }

    /// A pill shaped piece of thicker glass.
    fn capsule(&self, canvas: &Canvas, area: Rect) {
        let radius = area.h / 2.0;
        canvas.round(area, radius, self.theme.capsule);
        canvas.outline(area, radius, 1.0, self.theme.capsule_edge);
    }

    fn icon_button(&mut self, canvas: &mut Canvas, area: Rect, icon: Icon, size: f32, color: Color, target: Target, hint: &str) {
        self.react(area, target);
        if self.hot(area) {
            let back = if self.pressed(area) { self.theme.press } else { self.theme.hover };
            canvas.round(area.inset(1.0, 1.0), 8.0, back);
        }
        canvas.icon(icon, area.centered(size, size), 1.5, color);
        self.hint(area, hint);
    }

    /// The text being edited, with selection, unfinished syllable and caret.
    fn paint_field(&mut self, canvas: &mut Canvas, area: Rect, style: Style, color: Color) {
        let now = self.now;
        let accent = self.theme.accent;
        let Some(editing) = &mut self.editing else {
            return;
        };
        let since = now.duration_since(editing.since);
        let field = &mut editing.field;
        field.area = area;
        field.stops = canvas.stops_of(field.text(), style);
        field.follow_caret();
        let start = area.x - field.scroll;
        let line = Rect::new(0.0, area.center().y - style.size * 0.72, 0.0, style.size * 1.44);
        let clip = area.inset(-1.0, 0.0);
        canvas.clipped(clip, |canvas| {
            let selection = field.selection();
            if !selection.is_empty() {
                let (left, right) = (field.x_of(selection.start), field.x_of(selection.end));
                canvas.round(Rect { x: start + left, w: right - left, ..line }, 3.0, accent.alpha(0.28));
            }
            let end = field.stops.last().map_or(0.0, |(_, x)| *x);
            canvas.text(field.text(), Rect::new(start, area.y, end + 4.0, area.h), style, color);
            if let Some(range) = field.composing() {
                let (left, right) = (field.x_of(range.start), field.x_of(range.end));
                canvas.fill(Rect::new(start + left, line.bottom() - 1.5, right - left, 1.5), accent);
            }
            if (since.as_millis() as u64 / BLINK).is_multiple_of(2) {
                let x = canvas.snap(start + field.caret_x());
                canvas.fill(Rect { x: x - 0.5, w: 1.5, ..line }, color);
            }
        });
        self.react(area.inset(-6.0, 0.0), Target::Field);
    }

    /// Turning part of a circle for waits longer than a moment.
    fn spinner(&mut self, canvas: &Canvas, center: Point, radius: f32, since: std::time::Instant) {
        let waited = self.now.duration_since(since);
        if waited < QUIET {
            return;
        }
        let turn = (waited - QUIET).as_secs_f32() / 0.9;
        canvas.arc(center, radius, 0.0, 0.999, 2.0, self.theme.line);
        canvas.arc(center, radius, turn.fract(), 0.28, 2.0, self.theme.accent);
        self.moving = true;
    }

    fn paint_tip(&mut self, canvas: &mut Canvas) {
        let ready = self.now.duration_since(self.mouse_moved) >= TIP && self.press.is_none() && !self.no_tip;
        self.tip_visible = false;
        let (Some((text, area)), Some(mouse), true) = (self.tip.clone(), self.mouse, ready) else {
            return;
        };
        self.tip_visible = true;
        let width = (canvas.width(&text, SMALL) + 1.0).min(420.0);
        let height = canvas.paragraph_height(&text, width, SMALL);
        let mut place = Rect::new(mouse.x + 10.0, area.bottom() + 5.0, width + 20.0, height + 12.0);
        place.x = place.x.min(self.width - place.w - 8.0).max(8.0);
        if place.bottom() > self.height - 6.0 {
            place.y = area.y - place.h - 5.0;
        }
        let theme = self.theme;
        canvas.shadow(place, 8.0, 14.0, theme.shadow.alpha(0.22));
        canvas.round(place, 8.0, theme.popup);
        canvas.outline(place, 8.0, 1.0, theme.popup_edge);
        canvas.paragraph(&text, Rect::new(place.x + 10.0, place.y + 6.0, width + 1.0, height), SMALL, theme.ink);
    }

    /// Running work worth showing. Quick work ends before anybody could read it.
    fn shown_jobs(&self) -> impl Iterator<Item = &Job> {
        self.jobs.iter().filter(|job| self.now.duration_since(job.since) >= QUIET)
    }
}
