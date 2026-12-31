//! What a command changes in the state at once. The engines carry the command out as well, and the example pictures
//! need nothing more than this.

use crate::settings::ThemeChoice;
use crate::state::{Command, State, What};
use crate::updates::Wish;
use trellis_words::Language;

impl State {
    /// Returns what changed. None when only an engine can tell.
    pub fn apply(&mut self, command: &Command) -> Option<What> {
        let notes = matches!(
            command,
            Command::AddTodo(_)
                | Command::AddTask { .. }
                | Command::ChangeTask { .. }
                | Command::ChangeTodo(..)
                | Command::TickTodo(..)
                | Command::RemoveTodo(_)
                | Command::AddPlan { .. }
                | Command::AddAppointment { .. }
                | Command::ChangePlan(_)
                | Command::RemovePlan(_)
                | Command::AddMemo { .. }
                | Command::ChangeMemo { .. }
                | Command::RemoveMemo(_)
        )
        .then(|| self.notes.clone());
        match command {
            Command::DismissMoment => {
                self.moments.queue.pop_front()?;
                return Some(What::Moments);
            }
            Command::ShowMoment(m) => {
                self.moments.show(m.clone());
                return Some(What::Moments);
            }
            Command::Menu(menu) => {
                self.menu = menu.clone();
                return Some(What::Screens);
            }
            Command::Say(words) => {
                self.notice = words.clone();
                return Some(What::Screens);
            }
            Command::Hint(hint) => {
                self.hint = hint.clone();
                self.hint_held = false;
                return Some(What::Screens);
            }
            Command::HoldHint => {
                self.hint_held = true;
                return None;
            }

            Command::WriteTo(destination) => {
                if &self.settings.calendar == destination {
                    return None;
                }
                self.settings.calendar = destination.clone();
                return Some(What::Settings);
            }
            Command::Theme(choice) => {
                self.settings.theme = *choice;
                match choice {
                    ThemeChoice::Light => self.dark = false,
                    ThemeChoice::Dark => self.dark = true,
                    ThemeChoice::Follow => {}
                }
                return Some(What::Settings);
            }
            Command::WindowsColours(on) => {
                self.settings.windows_colours = *on;
                return Some(What::Settings);
            }
            Command::FolderIcons(tone) => {
                self.settings.folder_icons = *tone;
                return Some(What::Settings);
            }
            Command::Gauges(on) => {
                self.settings.gauges = *on;
                return Some(What::Settings);
            }
            Command::PinTray { key, pin } => {
                let (mut show, mut hide) = (&mut self.settings.tray_pins, &mut self.settings.tray_hidden);
                if !pin {
                    std::mem::swap(&mut show, &mut hide);
                }
                hide.retain(|known| known != key);
                if !show.contains(key) {
                    show.push(key.clone());
                }
                return Some(What::Settings);
            }
            Command::Instead(on) => {
                self.settings.instead = *on || tsuta_shell::desktop::active();
                return Some(What::Settings);
            }
            Command::NotificationShortcuts(on) => {
                self.settings.notification_shortcuts = *on;
                return Some(What::Settings);
            }
            Command::GroupAltTab(on) => {
                self.settings.group_alt_tab = *on;
                return Some(What::Settings);
            }
            Command::Snap(on) => {
                self.settings.snap = *on;
                return Some(What::Settings);
            }
            Command::UseDesktopMenu(on) => {
                self.settings.desktop_menu = *on;
                return Some(What::Settings);
            }
            Command::SwitchThisMonitor(on) => {
                self.settings.switch_this_monitor = *on;
                return Some(What::Settings);
            }
            Command::UpdateNews(on) => {
                self.settings.update_news = *on;
                return Some(What::Settings);
            }
            Command::Updates(Wish::Skip) => return self.updates.skip().then_some(What::Updates),
            // Whoever opens the notifications sees the news of a version there.
            Command::VisitAlerts(true) => {
                return (self.new_version().is_some() && self.updates.see()).then_some(What::Updates);
            }
            Command::VisitAlerts(false) => {
                self.updates.leave();
                return None;
            }
            Command::Speak(code) => {
                let known = code.as_deref().and_then(Language::from_code);
                known.unwrap_or_else(Language::windows).select();
                self.calendars.translate();
                self.settings.language = known.map(|known| known.code().to_owned());
                if let Some(city) = &mut self.settings.city {
                    city.translate();
                    self.weather.iter_mut().for_each(|weather| weather.city = city.name.clone());
                }
                return Some(What::Language);
            }
            Command::City(city) => {
                self.settings.city = city.clone();
                self.weather = None;
                return Some(What::Weather);
            }

            Command::AddMemo { title, text } => {
                self.notes.add_memo(title, text, crate::when::seconds(self.now));
            }
            Command::ChangeMemo { id, title, text } => {
                let index = self.notes.memos.iter().position(|memo| memo.id == *id)?;
                let old = &self.notes.memos[index];
                if (title.trim().is_empty() && text.trim().is_empty()) || (old.title == title.trim() && old.text == *text) {
                    return None;
                }
                let mut memo = self.notes.memos.remove(index);
                memo.title = title.trim().into();
                memo.text = text.clone();
                memo.changed = crate::when::seconds(self.now);
                self.notes.memos.insert(0, memo);
            }
            Command::RemoveMemo(id) => self.notes.memos.retain(|memo| memo.id != *id),
            Command::AddTask { text, date, minute } | Command::ChangeTask { text, date, minute, .. } => {
                if text.trim().is_empty() || minute.is_some_and(|n| n >= 1440) {
                    return None;
                }
                let now = crate::when::seconds(self.now);
                let id = if let Command::ChangeTask { id, .. } = command { *id } else { self.notes.add_todo(text, now)? };
                let todo = self.notes.todo(id)?;
                (todo.text, todo.date, todo.minute) = (text.trim().into(), *date, *minute);
            }
            Command::AddAppointment { date, begin, length, title, memo } => {
                if title.trim().is_empty() || begin.is_some_and(|n| n >= 1440) {
                    return None;
                }
                let id = self.notes.add_plan(*date, *begin, *length, title);
                self.notes.plans.iter_mut().find(|p| p.id == id)?.memo = memo.clone();
            }
            Command::ChangePlan(plan) => {
                if plan.title.trim().is_empty() || plan.begin.is_some_and(|n| n >= 1440) {
                    return None;
                }
                *self.notes.plans.iter_mut().find(|p| p.id == plan.id)? = plan.clone();
                self.notes.plans.sort_by_key(|p| (p.date, p.begin));
            }
            Command::AddTodo(text) => {
                self.notes.add_todo(text, crate::when::seconds(self.now));
            }
            Command::ChangeTodo(id, text) => {
                if let Some(todo) = self.notes.todo(*id).filter(|_| !text.trim().is_empty()) {
                    todo.text = text.trim().to_owned();
                }
            }
            Command::TickTodo(id, done) => {
                if let Some(todo) = self.notes.todo(*id) {
                    todo.done = *done;
                }
            }
            Command::RemoveTodo(id) => self.notes.remove_todo(*id),
            Command::AddPlan { date, begin, length, title } => {
                self.notes.add_plan(*date, *begin, *length, title);
            }
            Command::RemovePlan(id) => self.notes.remove_plan(*id),

            Command::Volume(volume) => {
                self.sounds.volume = volume.clamp(0.0, 1.0);
                return Some(What::Sounds);
            }
            Command::VolumeBy(step) => {
                // Whole percent stay whole percent.
                self.sounds.volume = ((self.sounds.volume + step) * 100.0).round().clamp(0.0, 100.0) / 100.0;
                self.sounds.muted &= *step <= 0.0;
                return Some(What::Sounds);
            }
            Command::Mute(muted) => {
                self.sounds.muted = *muted;
                return Some(What::Sounds);
            }
            Command::VoiceVolume { id, volume } => {
                let voice = self.sounds.voices.iter_mut().find(|voice| voice.id == *id)?;
                voice.volume = volume.clamp(0.0, 1.0);
                return Some(What::Sounds);
            }
            Command::VoiceMute { id, muted } => {
                self.sounds.voices.iter_mut().find(|voice| voice.id == *id)?.muted = *muted;
                return Some(What::Sounds);
            }

            Command::Wallpaper(on) => {
                self.settings.wallpaper = *on;
                self.apply_scenery(command);
                return Some(What::Scenery);
            }
            Command::PlayScenery(_)
            | Command::Scene(_)
            | Command::SceneryVolume(_)
            | Command::SpotVolume(..)
            | Command::SpotOn(..)
            | Command::Sleep(_)
            | Command::Duck(_) => {
                self.apply_scenery(command);
                return Some(What::Scenery);
            }

            Command::PinClip(id, pinned) => {
                self.clips.iter_mut().find(|clip| clip.id == *id)?.pinned = *pinned;
                self.clips.sort_by_key(|clip| !clip.pinned);
                return Some(What::Clips);
            }
            Command::RemoveClip(id) => {
                self.clips.retain(|clip| clip.id != *id);
                return Some(What::Clips);
            }
            Command::ClearClips => {
                self.clips.retain(|clip| clip.pinned);
                return Some(What::Clips);
            }

            Command::Share(on) => {
                self.tidying.sharing = *on;
                return Some(What::Tidying);
            }
            Command::MainRight(right) => {
                self.tidying.main_right = *right;
                return Some(What::Tidying);
            }
            Command::MainShare(share) => {
                self.tidying.main_share = *share;
                return Some(What::Tidying);
            }
            Command::Arrange(layout) | Command::ArrangeOn(layout, _) => {
                let first = self.first_screen();
                let screens = match command {
                    Command::ArrangeOn(_, screens) => screens.as_slice(),
                    _ => std::slice::from_ref(&first),
                };
                for screen in &self.tidying.monitors {
                    if screens.contains(&screen.handle) && !self.order_on(*layout, screen.handle).windows.is_empty() {
                        self.tidying.layouts.insert(screen.name.clone(), *layout);
                    }
                }
                self.tidying.layout = Some(*layout);
                return Some(What::Tidying);
            }
            Command::Record(on) => {
                (self.settings.record_day, self.day.recording) = (*on, *on);
                return Some(What::Day);
            }
            Command::SaveDesk(desk) => {
                *self.desks.iter_mut().find(|known| known.id == desk.id)? = desk.clone();
                return Some(What::Desks);
            }
            Command::RemoveDesk(id) => {
                self.desks.retain(|desk| desk.id != *id);
                return Some(What::Desks);
            }
            Command::StopFinding => {
                self.find.answer = None;
                return Some(What::Find);
            }
            _ => return None,
        }
        (self.notes != notes?).then_some(What::Notes)
    }

    fn apply_scenery(&mut self, command: &Command) {
        let now = self.now.minute;
        let scenery = &mut self.scenery;
        let before = scenery.playing;
        match command {
            Command::PlayScenery(playing) => (scenery.playing, scenery.quiet) = (*playing, !*playing),
            // A landscape brings its sounds along, and they go with it.
            Command::Scene(scene) => {
                scenery.scene = *scene;
                scenery.playing |= !scenery.quiet;
            }
            Command::Wallpaper(on) => scenery.playing = *on && (scenery.playing || !scenery.quiet),
            Command::SceneryVolume(volume) => scenery.volume = (*volume).min(100),
            Command::SpotVolume(index, volume) => {
                if let Some(spot) = scenery.spot(*index) {
                    (spot.volume, spot.on) = ((*volume).min(100), true);
                }
            }
            Command::SpotOn(index, on) => {
                if let Some(spot) = scenery.spot(*index) {
                    spot.on = *on;
                    // Something that is switched on should be heard.
                    if *on && spot.volume == 0 {
                        spot.volume = 30;
                    }
                }
            }
            Command::Sleep(on) => scenery.sleep = *on,
            Command::Duck(on) => scenery.duck = *on,
            _ => {}
        }
        if scenery.playing != before || matches!(command, Command::PlayScenery(_) | Command::Sleep(_)) {
            scenery.sleeps_at = (scenery.playing && scenery.sleep).then_some((now + 60) % 1440);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::Notes;
    use crate::scenery::Scene;
    use crate::settings::Settings;
    use tsuta_index::{Date, Moment};

    fn state() -> State {
        let now = Moment { date: Date { year: 2026, month: 12, day: 24 }, minute: 1430 };
        State::new(now, Settings::default(), Notes::default())
    }

    #[test]
    fn notes_tell_whether_they_changed() {
        let mut state = state();
        assert_eq!(state.apply(&Command::AddTodo("종이 두께 묻기".into())), Some(What::Notes));
        let id = state.notes.todos[0].id;
        assert_eq!(state.apply(&Command::TickTodo(id, true)), Some(What::Notes));
        assert_eq!(state.apply(&Command::TickTodo(id, true)), None);
        assert_eq!(state.apply(&Command::AddTodo(" ".into())), None);
    }

    #[test]
    fn scenery_repeats_and_sleeps_after_an_hour_only_on_request() {
        let mut state = state();
        state.apply(&Command::PlayScenery(true));
        assert_eq!(state.scenery.sleeps_at, None);
        state.apply(&Command::Sleep(true));
        assert_eq!(state.scenery.sleeps_at, Some(50));
        state.apply(&Command::Sleep(false));
        assert_eq!(state.scenery.sleeps_at, None);
        state.apply(&Command::Scene(Scene::Greenhouse));
        state.apply(&Command::SpotVolume(2, 0));
        state.apply(&Command::SpotOn(2, false));
        state.apply(&Command::SpotOn(2, true));
        assert_eq!((state.scenery.spots()[2].volume, state.scenery.spots()[2].on), (30, true));
    }

    #[test]
    fn the_wheel_moves_the_volume_by_whole_percent() {
        let mut state = state();
        state.sounds.volume = 0.31;
        for _ in 0..3 {
            state.apply(&Command::VolumeBy(0.02));
        }
        assert_eq!(state.sounds.volume, 0.37);
        state.sounds.muted = true;
        state.apply(&Command::VolumeBy(-0.02));
        assert!(state.sounds.muted);
        state.apply(&Command::VolumeBy(2.0));
        assert_eq!((state.sounds.volume, state.sounds.muted), (1.0, false));
    }
}
