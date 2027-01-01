//! What plays and how loud everything is, large at a glance and in one line below the columns.

use super::Sheet;
use super::layout::*;
use super::pen::{self, Look};
use super::places::{Section, Spot, Zone};
use crate::panel::View;
use crate::parts;
use crate::state::{Look as Sign, Song};
use crate::volume::no_output;
use crate::words::{self, either};
use std::time::Duration;
use tsuta_ui::canvas::{Canvas, Style};
use tsuta_ui::desk::ROW_HEIGHT;
use tsuta_ui::geometry::{Point, Rect};
use tsuta_ui::icons::Icon;

/// Where the names of programs begin, right of their signs, and how wide they are at least.
const NAME: f32 = 28.0;
const NAME_WIDE: f32 = 60.0;

/// 1:42, or 1:02:42.
fn length(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, rest) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{rest:02}") } else { format!("{minutes}:{rest:02}") }
}

/// The parts of a row with a volume.
struct Row {
    /// Switches the sound off and on.
    name: Rect,
    track: Rect,
    line: Rect,
}

fn row(column: Rect, y: f32, name: f32) -> Row {
    let line = Rect::new(column.x, y, column.w, ROW_HEIGHT);
    let left = NAME + name - 2.0;
    Row {
        name: Rect::new(line.x - 7.0, line.y + INSET, left + 1.0, line.h - INSET * 2.0),
        track: Rect::new(line.x + left, line.y, line.w - left - 36.0, line.h),
        line,
    }
}

/// The line below the columns, from left to right.
struct Foot {
    cover: Rect,
    words: Rect,
    play: Point,
    seek: Rect,
    sign: Point,
    volume: Rect,
    percent: Rect,
}

fn foot(line: Rect) -> Foot {
    let middle = line.center().y;
    // A narrower pane takes a little from each part.
    let less = 870.0 - line.w;
    let cover = Rect::new(line.x, middle - FOOT_COVER / 2.0, FOOT_COVER, FOOT_COVER);
    let words = Rect::new(line.x + 40.0, middle - 15.0, (132.0 - less * 0.2).max(40.0), 30.0);
    let play = Point { x: words.right() + 57.0, y: middle };
    let seek = Rect::new(play.x + 65.0, middle - 10.0, 270.0 - less * 0.5, 20.0);
    let sign = Point { x: seek.right() + 24.0, y: middle };
    let volume = Rect::new(sign.x + 20.0, middle - 10.0, line.right() - 40.0 - sign.x - 20.0, 20.0);
    let percent = Rect::new(line.right() - 36.0, middle - 10.0, 34.0, 20.0);
    Foot { cover, words, play, seek, sign, volume, percent }
}

impl Sheet {
    fn song_cover(&self) -> Rect {
        let column = self.frame.glance[0];
        let side = COVER.min((column.w * COVER_PART).round());
        Rect::new(column.x, column.y + COVER_TOP, side, side)
    }

    /// The middle of the button that plays.
    fn play_place(&self) -> Point {
        let cover = self.song_cover();
        Point { x: cover.right() + 24.0 + PLAY_APART, y: cover.bottom() - 16.0 }
    }

    /// The line with both times and the slider between them.
    pub(super) fn seek_line(&self) -> Rect {
        if self.section == Section::Glance {
            let column = self.frame.glance[0];
            Rect::new(column.x, column.y + SEEK, column.w, 20.0)
        } else {
            foot(self.frame.foot).seek
        }
    }

    fn seek_track(&self, canvas: &mut Canvas, view: &View, song: &Song) -> Rect {
        let (line, style) = (self.seek_line(), pen::small(view));
        let whole = canvas.width(&length(song.length), style).max(24.0) + 12.0;
        let gone = canvas.width(&length(self.song_place(song, view.now)), style).max(24.0) + 12.0;
        Rect { x: line.x + gone, w: (line.w - gone - whole).max(10.0), ..line }
    }

    /// Where the song is, or where the user holds it.
    pub(super) fn song_place(&self, song: &Song, now: std::time::Instant) -> Duration {
        self.seeking.map_or_else(|| song.position(now), |(part, _)| song.length.mul_f32(part.clamp(0.0, 1.0)))
    }

    fn lay_song(&mut self, canvas: &mut Canvas, view: &View, zone: Zone, center: Point, (side, apart): (f32, f32)) {
        let Some(song) = &view.state.song else { return };
        let round = |place: f32, size: f32| Rect::new(center.x + apart * place, center.y, 0.0, 0.0).centered(size, size);
        for (can, spot, area) in [
            (song.can.previous, Spot::Previous, round(-1.0, side - 2.0)),
            (song.can.play_pause, Spot::Play, round(0.0, side)),
            (song.can.next, Spot::Next, round(1.0, side - 2.0)),
        ] {
            if can {
                self.put(zone, spot, area);
            }
        }
        if song.can.seek && !song.length.is_zero() {
            let track = self.seek_track(canvas, view, song);
            self.put(zone, Spot::Seek, track);
        }
    }

    pub(super) fn lay_player(&mut self, canvas: &mut Canvas, view: &View) {
        self.lay_song(canvas, view, Zone::Song, self.play_place(), (PLAY, PLAY_APART));

        let column = self.frame.glance[0];
        let sounds = &view.state.sounds;
        let head = Rect { y: self.frame.second(), h: HEAD, ..column };
        let Some(name) = sounds.output_name() else { return };
        let width = (canvas.width(name, pen::small(view)) + 32.0).min(column.w - 96.0);
        self.put(Zone::Voices, Spot::Outputs, Rect::new(column.right() - width + 6.0, head.y + 2.0, width, HEAD - 4.0));
        // Longer names take a little from the sliders.
        let names = sounds.voices.iter().map(|voice| canvas.width(&voice.name, pen::body(view)) + 12.0);
        self.voice_name = names.fold(NAME_WIDE, f32::max).min(column.w * 0.34).max(NAME_WIDE).round();
        let top = head.y + UNDER;
        let whole = row(column, top, self.voice_name);
        self.put(Zone::Voices, Spot::Mute, whole.name);
        self.put(Zone::Voices, Spot::Volume, whole.track);
        let rows = self.frame.rows_below(ROW_HEIGHT).saturating_sub(1).max(1) as f32;
        let room = Rect::new(column.x - 10.0, top + ROW_HEIGHT, column.w + 20.0, rows * ROW_HEIGHT);
        self.voices.fit(room, sounds.voices.len() as f32 * ROW_HEIGHT);
        for (index, voice) in sounds.voices.iter().enumerate() {
            let row = row(column, room.y + index as f32 * ROW_HEIGHT - self.voices.at, self.voice_name);
            self.put_in(Zone::Voices, Spot::VoiceMute(voice.id.clone()), row.name, room);
            self.put_in(Zone::Voices, Spot::Voice(voice.id.clone()), row.track, room);
        }
    }

    pub(super) fn paint_player(&self, canvas: &mut Canvas, view: &View, area: Rect) {
        let desk = view.desk;
        let column = self.frame.glance[0];
        let head = Rect { y: column.y + FIRST, h: HEAD, ..column };
        if area.y < self.seek_line().y {
            pen::heading(canvas, view, head, words::music(), "");
            let cover = canvas.snapped(self.song_cover());
            let left = cover.right() + 16.0;
            let title = Rect::new(left, cover.y + 1.0, column.right() - left, 22.0);
            let Some(song) = &view.state.song else {
                pen::blank(canvas, view, cover, 8.0, Some(Icon::Note));
                let title = title.moved(0.0, 24.0);
                canvas.text(either("지금은 조용해요", "It is quiet now"), title, parts::strong(), desk.ink);
                let hint = either("음악을 틀면 여기에 보여요", "Music you play appears here");
                canvas.paragraph(hint, Rect { y: title.bottom() + 1.0, h: 44.0, ..title }, pen::fact(view), desk.ink_soft);
                return;
            };
            canvas.shadow(cover, 8.0, 7.0, desk.theme.shadow.alpha(0.26));
            self.paint_cover(canvas, view, song, cover, 8.0);
            let name = if song.title.is_empty() { &song.app } else { &song.title };
            canvas.text(name, title, Style { size: 15.0, ..parts::strong() }, desk.ink);
            canvas.text(&song.artist, Rect { y: title.bottom(), h: 19.0, ..title }, pen::fact(view), desk.ink_soft);
            self.paint_buttons(canvas, view, song, self.play_place(), (PLAY, PLAY_APART));
        }
        if let Some(song) = &view.state.song {
            self.paint_seek(canvas, view, song);
        }
    }

    fn paint_cover(&self, canvas: &mut Canvas, view: &View, song: &Song, area: Rect, radius: f32) {
        match &song.cover {
            Some(picture) => pen::photo(canvas, picture, area, radius, view.desk.ink),
            None => pen::blank(canvas, view, area, radius, Some(Icon::Note)),
        }
    }

    fn paint_buttons(&self, canvas: &mut Canvas, view: &View, song: &Song, center: Point, (side, apart): (f32, f32)) {
        let desk = view.desk;
        let can = self.place_of(&Spot::Play).is_some();
        let (hovered, held) = self.state_of(&Spot::Play);
        let ground = if hovered { desk.chosen.mix(desk.accent, 0.3) } else { desk.chosen };
        canvas.circle(center, side / 2.0 - if held { 1.0 } else { 0.0 }, if can { ground } else { desk.fill_strong });
        let icon = if song.playing { Icon::Pause } else { Icon::Play };
        pen::sign(canvas, icon, center, side * 0.5, if can { desk.chosen_ink } else { desk.ink_faint });
        for (spot, icon, place) in [(Spot::Previous, Icon::Previous, -1.0), (Spot::Next, Icon::Next, 1.0)] {
            let color = if self.place_of(&spot).is_some() { desk.ink } else { desk.ink_faint.fade(0.55) };
            pen::sign(canvas, icon, Point { x: center.x + apart * place, ..center }, 17.0, color);
        }
    }

    fn paint_seek(&self, canvas: &mut Canvas, view: &View, song: &Song) {
        let (place, line, style) = (self.song_place(song, view.now), self.seek_line(), pen::small(view));
        pen::label(canvas, &length(place), line, style, view.desk.ink_soft);
        if song.length.is_zero() {
            return;
        }
        pen::ending(canvas, &length(song.length), line, style, view.desk.ink_soft);
        let track = self.seek_track(canvas, view, song);
        pen::slider(canvas, view, track, place.as_secs_f32() / song.length.as_secs_f32(), Look::usual(view.desk));
    }

    pub(super) fn paint_voices(&self, canvas: &mut Canvas, view: &View, area: Rect) {
        let desk = view.desk;
        let sounds = &view.state.sounds;
        let column = self.frame.glance[0];
        let head = Rect { y: self.frame.second(), h: HEAD, ..column };
        pen::heading(canvas, view, head, either("앱별 음량", "Volume by app"), "");
        let Some(name) = sounds.output_name() else {
            canvas.text(no_output(), Rect { y: head.y + UNDER, h: ROW_HEIGHT, ..head }, pen::body(view), desk.ink_soft);
            return;
        };
        if let Some(place) = self.area_of(&Spot::Outputs) {
            let ink = if self.is_hovered(&Spot::Outputs) { desk.ink } else { desk.ink_soft };
            pen::label(canvas, name, Rect::new(place.x + 8.0, place.y, place.w - 31.0, place.h), pen::small(view), ink);
            pen::sign(canvas, Icon::Down, Point { x: place.right() - 14.0, y: place.center().y }, 12.0, ink);
        }
        let whole = row(column, head.y + UNDER, self.voice_name);
        let icon = if sounds.muted { Icon::SpeakerOff } else { Icon::Speaker };
        self.paint_voice(canvas, view, &whole, &Sign::Icon(icon), either("전체", "All"), (sounds.volume, sounds.muted));
        let list = self.voices;
        if sounds.voices.is_empty() {
            let none = either("소리 내는 앱이 없어요", "No app makes a sound");
            canvas.text(none, Rect { x: column.x, w: column.w, h: ROW_HEIGHT, ..list.room }, pen::body(view), desk.ink_faint);
        }
        if list.room.overlap(area).is_empty() {
            return;
        }
        canvas.soft_ends(list.room, list.at, list.most - list.at, |canvas| {
            for index in list.rows(ROW_HEIGHT, sounds.voices.len()) {
                let voice = &sounds.voices[index];
                let row = row(column, list.room.y + index as f32 * ROW_HEIGHT - list.at, self.voice_name);
                self.paint_voice(canvas, view, &row, &voice.look, &voice.name, (voice.volume, voice.muted));
            }
        });
    }

    fn paint_voice(&self, canvas: &mut Canvas, view: &View, row: &Row, look: &Sign, name: &str, (volume, muted): (f32, bool)) {
        let desk = view.desk;
        let (line, ink) = (row.line, if muted { desk.ink_faint } else { desk.ink });
        let center = Point { x: line.x + 9.0, y: line.center().y };
        match look {
            Sign::Picture(_) if muted => pen::sign(canvas, Icon::SpeakerOff, center, 17.0, ink),
            Sign::Icon(icon) => pen::sign(canvas, if muted { Icon::SpeakerOff } else { *icon }, center, 17.0, ink),
            Sign::Picture(picture) => {
                canvas.app_icon(picture, Rect::new(line.x, center.y - 9.0, 18.0, 18.0));
            }
        }
        pen::label(canvas, name, Rect::new(line.x + NAME, line.y, self.voice_name - 6.0, line.h), pen::body(view), ink);
        pen::volume(canvas, view, row.track, volume, muted);
        pen::ending(canvas, &words::percent(volume).to_string(), line, pen::fact(view), desk.ink_soft);
    }

    pub(super) fn lay_foot(&mut self, canvas: &mut Canvas, view: &View) {
        let foot = foot(self.frame.foot);
        self.lay_song(canvas, view, Zone::Foot, foot.play, (FOOT_PLAY, FOOT_APART));
        if view.state.sounds.output.is_some() {
            self.put(Zone::Foot, Spot::Mute, Rect::new(foot.sign.x, foot.sign.y, 0.0, 0.0).centered(26.0, 26.0));
            self.put(Zone::Foot, Spot::Volume, foot.volume);
        }
    }

    pub(super) fn paint_foot(&self, canvas: &mut Canvas, view: &View, area: Rect) {
        let (desk, line) = (view.desk, self.frame.foot);
        pen::hairline(canvas, view, line.x, self.frame.pane.bottom() - FOOT_LINE, line.w);
        let foot = foot(line);
        match &view.state.song {
            Some(song) => {
                if area.x < foot.seek.x - ROOM_OF_KNOB - 1.0 {
                    self.paint_cover(canvas, view, song, foot.cover, 6.0);
                    let title = if song.title.is_empty() { &song.app } else { &song.title };
                    let wide = pen::label(canvas, title, foot.words, parts::strong(), desk.ink) + 8.0;
                    if wide + 24.0 < foot.words.w {
                        let artist = Rect { x: foot.words.x + wide, w: foot.words.w - wide, ..foot.words };
                        canvas.text(&song.artist, artist, pen::small(view), desk.ink_soft);
                    }
                    self.paint_buttons(canvas, view, song, foot.play, (FOOT_PLAY, FOOT_APART));
                }
                self.paint_seek(canvas, view, song);
            }
            None => {
                let words = Rect { w: foot.seek.right() - line.x, ..line };
                canvas.text(&super::plans::until_next(view.state), words, pen::fact(view), desk.ink_soft);
            }
        }
        let sounds = &view.state.sounds;
        if sounds.output.is_none() {
            return;
        }
        let icon = if sounds.muted { Icon::SpeakerOff } else { Icon::Speaker };
        pen::sign(canvas, icon, foot.sign, 16.0, desk.ink);
        pen::volume(canvas, view, foot.volume, sounds.volume, sounds.muted);
        pen::ending(canvas, &words::percent(sounds.volume).to_string(), foot.percent, pen::small(view), desk.ink_soft);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_songs_show_their_hours() {
        assert_eq!(length(Duration::from_secs(102)), "1:42");
        assert_eq!(length(Duration::from_secs(3762)), "1:02:42");
    }

    #[test]
    fn the_last_line_is_as_in_the_picture_and_fits_a_small_pane() {
        let wide = foot(Rect::new(196.0, 413.0, 870.0, 30.0));
        assert_eq!((wide.play.x, wide.seek.x, wide.seek.w, wide.sign.x), (425.0, 490.0, 270.0, 784.0));
        assert_eq!((wide.volume.x, wide.volume.w), (804.0, 222.0));
        let small = foot(Rect::new(168.0, 413.0, 538.0, 30.0));
        assert!(small.seek.w > 90.0 && small.volume.w > 90.0 && small.words.w > 60.0);
    }
}
