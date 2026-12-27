//! What the pointer does. Rows of the rail and the columns answer when they are pressed, everything else when it is
//! let go.

use super::Sheet;
use super::places::{Deed, Line, Section, Spot, Zone};
use super::time::{COPIED, SOUGHT};
use super::{player, sky};
use crate::panel::{Cx, View};
use crate::screens::Screen;
use crate::state::{Command, Part};
use crate::words;
use std::time::Duration;
use tsuta_shell::system::media::MediaWish;
use tsuta_ui::geometry::Point;

/// A list moves this far with one notch of the wheel.
const NOTCH: f32 = 58.0;

impl Sheet {
    pub(super) fn push(&mut self, at: Point, clicks: u32, cx: &mut Cx) {
        self.point_to(Some(at), cx);
        let spot = self.spot_at(at);
        self.leave_focus(spot.as_ref(), cx);
        self.pressed = spot.clone();
        match spot {
            Some(Spot::Line(line)) => {
                self.pressed = None;
                self.write_in(line, cx);
            }
            Some(slider) if slider.is_slider() => {
                self.pressed = None;
                self.grab = Some(slider.clone());
                self.slide_to(&slider, at, cx);
            }
            Some(row @ Spot::Rail(section)) => {
                self.focus = Some(row);
                self.open(section, cx);
            }
            Some(row @ Spot::Branch(branch)) => {
                self.focus = Some(row);
                self.open_branch(branch, cx);
            }
            Some(row @ Spot::Entry(key)) => {
                self.focus = Some(row);
                self.choose(key, cx);
                if clicks == 2 {
                    self.pressed = None;
                    self.do_main(cx);
                }
            }
            _ => self.repaint_spot(&spot, cx),
        }
        self.show_touch();
    }

    /// The keys leave where they are, because something else was pressed.
    fn leave_focus(&mut self, next: Option<&Spot>, cx: &mut Cx) {
        let before = self.focus.take();
        if self.editing && !matches!(next, Some(Spot::Line(Line::Todo | Line::Date | Line::Minute) | Spot::Deed(_))) {
            self.keep_todo(cx);
        }
        let zone = before.as_ref().and_then(|spot| self.place_of(spot)).map(|place| place.zone);
        let was_shown = std::mem::take(&mut self.by_keys) || matches!(before, Some(Spot::Line(_)));
        zone.filter(|_| was_shown).into_iter().for_each(|zone| self.repaint(zone, cx));
        // The buttons are others while something is written.
        if matches!(before, Some(Spot::Line(_))) && !matches!(next, Some(Spot::Deed(_))) {
            self.lay(cx.canvas, &cx.view);
            self.repaint(Zone::Details, cx);
        }
    }

    pub(super) fn press(&mut self, spot: &Spot, cx: &mut Cx) {
        let state = cx.view.state;
        let area = self.place_of(spot).map(|place| place.seen).unwrap_or_default();
        match spot {
            // These answered when they were pressed, or are written in and dragged.
            Spot::Line(line) => self.write_in(*line, cx),
            Spot::Rail(section) => self.open(*section, cx),
            Spot::Branch(branch) => self.open_branch(*branch, cx),
            Spot::Entry(key) => self.choose(*key, cx),
            Spot::Seek | Spot::Volume | Spot::Voice(_) | Spot::SceneryVolume | Spot::Sound(_) => {}

            Spot::Calendars => cx.send(Command::Open(Screen::Calendars, Part::Usual)),
            Spot::Destination => {
                cx.orders.from(area);
                cx.send(Command::Menu(super::plans::destinations(state)));
            }
            Spot::Gear => cx.send(Command::Open(Screen::Settings, Part::Usual)),
            Spot::Power => {
                cx.orders.from(area);
                cx.send(Command::Menu(crate::session::power(state)));
            }
            Spot::Head(section) => self.open(*section, cx),
            Spot::Previous => cx.send(Command::Media(MediaWish::Previous)),
            Spot::Play => cx.send(Command::Media(MediaWish::PlayPause)),
            Spot::Next => cx.send(Command::Media(MediaWish::Next)),
            Spot::Outputs => {
                cx.orders.from(area);
                cx.send(Command::Menu(player::outputs_menu(state)));
            }
            Spot::Mute => cx.send(Command::Mute(!state.sounds.muted)),
            Spot::VoiceMute(id) => {
                if let Some(voice) = state.sounds.voices.iter().find(|voice| voice.id == *id) {
                    cx.send(Command::VoiceMute { id: id.clone(), muted: !voice.muted });
                }
            }

            Spot::Clip(id) => cx.send(Command::PasteClip(*id)),
            Spot::PinClip(id) => {
                let pinned = state.clips.iter().any(|clip| clip.id == *id && clip.pinned);
                cx.send(Command::PinClip(*id, !pinned));
            }
            Spot::RemoveClip(id) => cx.send(Command::RemoveClip(*id)),
            Spot::ClearClips => cx.send(Command::ClearClips),

            Spot::Todo(id) | Spot::Tick(id) => {
                let done = state.notes.todos.iter().any(|todo| todo.id == *id && todo.done);
                cx.send(Command::TickTodo(*id, !done));
            }
            Spot::RemoveTodo(id) => cx.send(Command::RemoveTodo(*id)),
            Spot::WriteMemo => self.edit_memo(None, cx),
            Spot::WriteTodo => {
                self.open(Section::Notes, cx);
                self.open_branch(0, cx);
                self.write_in(Line::NewTodo, cx);
            }

            Spot::Month(step) => self.turn_month(i64::from(*step), cx),
            Spot::Day(date) => self.pick_day(*date, cx),
            Spot::Plan(id) => self.open_plan(*id, cx),

            Spot::Deed(deed) => self.do_deed(*deed, cx),
            Spot::PutAway => cx.send(Command::PutAway { name: super::desks::new_name(state.now), note: String::new() }),
            Spot::Record => {
                cx.send(Command::Record(!state.day.recording));
            }
            Spot::PlayScenery => cx.send(Command::PlayScenery(!state.scenery.playing)),
            Spot::SoundOn(index) => {
                if let Some(sound) = state.scenery.spots().get(*index) {
                    cx.send(Command::SpotOn(*index, !sound.on));
                }
            }
            Spot::Sleep => cx.send(Command::Sleep(!state.scenery.sleep)),
            Spot::Duck => cx.send(Command::Duck(!state.scenery.duck)),
        }
    }

    pub(super) fn copy_again(&mut self, id: u64, cx: &mut Cx) {
        self.copied = Some((id, cx.view.now + COPIED));
        cx.wake_in(COPIED);
        cx.send(Command::CopyAgain(id));
        cx.send(Command::Say(words::copied().to_owned()));
        let zones = if self.section == Section::Glance { [Zone::Clips; 2] } else { [Zone::List, Zone::Details] };
        self.renew(&zones, cx);
    }

    /// What Enter and a double click do with the chosen entry, as the first button beside it says.
    pub(super) fn do_main(&mut self, cx: &mut Cx) {
        let main = self.deeds(&cx.view).into_iter().find(|(_, button)| button.main);
        if let Some((deed, _)) = main {
            self.do_deed(deed, cx);
        }
    }

    pub(super) fn do_deed(&mut self, deed: Deed, cx: &mut Cx) {
        let state = cx.view.state;
        let chosen = self.chosen();
        match (self.section, deed, chosen) {
            (Section::Clips, Deed::Paste, Some(id)) => cx.send(Command::PasteClip(id)),
            (Section::Clips, Deed::Copy, Some(id)) => self.copy_again(id, cx),
            (Section::Clips, Deed::Pin, Some(id)) => self.press(&Spot::PinClip(id), cx),
            (Section::Clips, Deed::Remove, Some(id)) => cx.send(Command::RemoveClip(id)),

            (Section::Notes, Deed::Edit, Some(id)) if self.memos() => self.edit_memo(Some(id), cx),
            (Section::Notes, Deed::Edit, Some(_)) => self.write_in(Line::Todo, cx),
            (Section::Notes, Deed::Save, _) => self.save_note(cx),
            (Section::Notes, Deed::Cancel, _) => self.go_to_choice(cx),
            (Section::Notes, Deed::Remove, Some(id)) if self.memos() => cx.send(Command::RemoveMemo(id)),
            (Section::Notes, Deed::Done, Some(id)) => {
                self.keep_todo(cx);
                self.press(&Spot::Tick(id), cx);
            }
            (Section::Notes, Deed::Remove, Some(id)) => cx.send(Command::RemoveTodo(id)),

            (Section::Plans, Deed::Edit, Some(id)) => self.change_plan(id, cx),
            (Section::Plans, Deed::Save, Some(id)) => self.keep_plan(id, cx),
            (Section::Plans, Deed::Cancel, _) => self.go_to_choice(cx),
            (Section::Plans, Deed::Remove, Some(id)) if state.calendars.editable(id) => cx.send(Command::RemovePlan(id)),

            (Section::Sky, Deed::Again, _) => {
                cx.send(Command::City(state.settings.city.clone()));
                self.weather_until = None;
            }
            (Section::Sky, Deed::Remove, _) => {
                self.city_at = None;
                cx.send(Command::City(None));
            }

            (Section::Desks, Deed::LayOut, Some(id)) => {
                if let Some(desk) = state.desks.iter().find(|desk| desk.id == id) {
                    cx.send(Command::LayOut(id, (0..desk.windows.len()).collect()));
                    cx.orders.close();
                }
            }
            (Section::Desks, Deed::Enlarge, _) => {
                let part = if self.branch() == 0 { Part::Desks } else { Part::Day };
                cx.send(Command::Open(Screen::Resume, part));
            }
            (Section::Scenery, Deed::Enlarge, _) => cx.send(Command::Open(Screen::Sound, Part::Usual)),
            _ => {}
        }
    }

    pub(super) fn roll(&mut self, at: Point, notches: f32, cx: &mut Cx) {
        // A list of programs that has more below scrolls, so that no volume changes by accident.
        let turns = |spot: &Spot| match spot {
            Spot::Volume | Spot::SceneryVolume | Spot::Sound(_) => true,
            Spot::Voice(_) => self.voices.most == 0.0,
            _ => false,
        };
        if let Some(slider) = self.hover.clone().filter(turns) {
            return self.nudge(&slider, notches, cx);
        }
        let length = -notches * NOTCH;
        let pitch = self.row_high();
        let list = if self.section == Section::Glance { &mut self.voices } else { &mut self.branch_scroll };
        if list.most > 0.0 && list.room.contains(at) {
            if list.by(length) {
                cx.wake_in(Duration::ZERO);
            }
        } else if self.section != Section::Glance && self.list.most > 0.0 && self.list.room.contains(at) {
            if self.list.by_rows(length, pitch) {
                cx.wake_in(Duration::ZERO);
            }
        } else if self.near == Some(Zone::Month) || self.section == Section::Plans && self.near == Some(Zone::Branches) {
            self.wheel += notches;
            let months = self.wheel.trunc();
            if months != 0.0 {
                self.wheel -= months;
                self.turn_month(-months as i64, cx);
            }
        }
    }

    // Sliders.

    pub(super) fn slide_to(&mut self, spot: &Spot, at: Point, cx: &mut Cx) {
        let Some(place) = self.place_of(spot) else { return };
        let part = ((at.x - place.area.x) / place.area.w.max(1.0)).clamp(0.0, 1.0);
        self.slide(spot, part, cx);
    }

    fn slide(&mut self, spot: &Spot, part: f32, cx: &mut Cx) {
        let sounds = &cx.view.state.sounds;
        // Whole percent, as they are shown.
        let percent = (part.clamp(0.0, 1.0) * 100.0).round();
        let volume = percent / 100.0;
        match spot {
            Spot::Seek => {
                self.seeking = Some((part.clamp(0.0, 1.0), None));
                let line = self.seek_line();
                cx.orders.repaint_area(line.inset(-super::layout::ROOM_OF_KNOB, 0.0));
            }
            Spot::Volume => {
                if sounds.muted && volume > 0.0 {
                    cx.send(Command::Mute(false));
                }
                cx.send(Command::Volume(volume));
            }
            Spot::Voice(id) => {
                if volume > 0.0 && sounds.voices.iter().any(|voice| voice.id == *id && voice.muted) {
                    cx.send(Command::VoiceMute { id: id.clone(), muted: false });
                }
                cx.send(Command::VoiceVolume { id: id.clone(), volume });
            }
            Spot::SceneryVolume => cx.send(Command::SceneryVolume(percent as u8)),
            Spot::Sound(index) => cx.send(Command::SpotVolume(*index, percent as u8)),
            _ => {}
        }
    }

    /// Tells the player where to go on.
    pub(super) fn seek(&mut self, cx: &mut Cx) {
        if let (Some((part, None)), Some(song)) = (self.seeking, &cx.view.state.song) {
            self.seeking = Some((part, Some(cx.view.now + SOUGHT)));
            cx.wake_in(SOUGHT);
            cx.send(Command::Media(MediaWish::Seek(song.length.mul_f32(part))));
        }
    }

    pub(super) fn slider_part(&self, spot: &Spot, view: &View) -> f32 {
        let (sounds, scenery) = (&view.state.sounds, &view.state.scenery);
        match spot {
            Spot::Volume => sounds.volume,
            Spot::Voice(id) => sounds.voices.iter().find(|voice| voice.id == *id).map_or(0.0, |voice| voice.volume),
            Spot::SceneryVolume => f32::from(scenery.volume) / 100.0,
            Spot::Sound(index) => scenery.spots().get(*index).map_or(0.0, |sound| f32::from(sound.volume) / 100.0),
            Spot::Seek => view
                .state
                .song
                .as_ref()
                .filter(|song| !song.length.is_zero())
                .map_or(0.0, |song| self.song_place(song, view.now).as_secs_f32() / song.length.as_secs_f32()),
            _ => 0.0,
        }
    }

    /// One step with the keys or the wheel, five seconds or two percent.
    pub(super) fn nudge(&mut self, spot: &Spot, steps: f32, cx: &mut Cx) {
        let length = cx.view.state.song.as_ref().map_or(1.0, |song| song.length.as_secs_f32().max(1.0));
        let step = if *spot == Spot::Seek { 5.0 / length } else { 0.02 };
        let part = self.slider_part(spot, &cx.view) + step * steps;
        self.slide(spot, part, cx);
        self.seek(cx);
    }

    /// The city of a branch is asked for at once, or when the keys rest.
    pub(super) fn want_city(&mut self, cx: &mut Cx) {
        let wait = if self.by_keys { sky::REST } else { Duration::ZERO };
        self.city_at = Some(cx.view.now + wait);
        cx.wake_in(wait);
    }
}
