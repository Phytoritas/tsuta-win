//! What everything on the sheet is called by programs that read the screen aloud.

use super::places::{Line, Section, Spot};
use super::{Sheet, clips, notes};
use crate::panel::{Role, View};
use crate::words::{self, either};

impl Sheet {
    pub(super) fn name(&self, spot: &Spot, view: &View) -> Option<(String, Role)> {
        let state = view.state;
        let sounds = &state.sounds;
        let voice = |id: &String| sounds.voices.iter().find(|voice| voice.id == *id);
        let clip = |id: &u64| state.clips.iter().find(|clip| clip.id == *id);
        let todo = |id: &u64| state.notes.todos.iter().find(|todo| todo.id == *id);
        let plan = |id: &u64| state.plan(*id);
        let appointment = |plan: &crate::notes::Plan| {
            if !state.calendars.connected() {
                return plan.title.clone();
            }
            let owner = state.calendars.label(plan.id);
            let note = state.calendars.explanation(plan.id).unwrap_or_default();
            format!("{}  {owner}  {note}", plan.title)
        };
        let button = |name: &str| Some((name.to_owned(), Role::Button));
        let slider = |name: &str| Some((name.to_owned(), Role::Slider(self.slider_part(spot, view))));
        let remove = |name: &str| Some((format!("{} {name}", either("지우기", "Remove")), Role::Button));
        let sound = either("소리", "Sound");
        match spot {
            Spot::Rail(section) => Some((section.name().to_owned(), Role::Entry(*section == self.section))),
            Spot::Gear => button(words::hub()),
            Spot::Power => button(either("전원", "Power")),
            Spot::Head(section) if words::is_korean() => button(&format!("{} 열기", section.name())),
            Spot::Head(section) => button(&format!("Open {}", section.name())),
            Spot::Previous => button(either("이전 곡", "Previous track")),
            Spot::Play => {
                let playing = state.song.as_ref().is_some_and(|song| song.playing);
                button(if playing { words::pause() } else { words::play() })
            }
            Spot::Next => button(either("다음 곡", "Next track")),
            Spot::Seek => slider(either("재생 위치", "Position")),
            Spot::Outputs => button(either("출력 장치 고르기", "Choose the output device")),
            Spot::Mute => Some((sound.to_owned(), Role::Switch(!sounds.muted))),
            Spot::Volume => slider(&words::volume(sounds.volume, sounds.muted)),
            Spot::VoiceMute(id) => {
                let voice = voice(id)?;
                Some((format!("{} {sound}", voice.name), Role::Switch(!voice.muted)))
            }
            Spot::Voice(id) => {
                let voice = voice(id)?;
                slider(&format!("{} {}", voice.name, words::volume(voice.volume, voice.muted)))
            }
            Spot::Clip(id) => {
                let clip = clip(id)?;
                Some((format!("{} {}", clips::kind_name(clip), clip.title), Role::Button))
            }
            Spot::PinClip(id) => {
                let clip = clip(id)?;
                Some((format!("{} {}", words::pin(), clip.title), Role::Switch(clip.pinned)))
            }
            Spot::RemoveClip(id) => remove(&clip(id)?.title),
            Spot::ClearClips => button(either("클립보드 비우기", "Clear the clipboard history")),
            Spot::Todo(id) | Spot::Tick(id) => {
                let todo = todo(id)?;
                Some((todo.text.clone(), Role::Switch(todo.done)))
            }
            Spot::RemoveTodo(id) => remove(&todo(id)?.text),
            Spot::WriteMemo => button(either("새 메모 쓰기", "Write a new memo")),
            Spot::WriteTodo => button(notes::write_words()),
            Spot::Month(step) => {
                button(if *step < 0 { either("지난달", "Previous month") } else { either("다음 달", "Next month") })
            }
            Spot::Day(date) => Some((words::day_long(*date), Role::Entry(Some(*date) == self.picked.or(self.today)))),
            Spot::Calendars => button(words::calendars()),
            Spot::Destination => button(&state.destination_label()),
            Spot::Plan(id) => {
                let plan = plan(id)?;
                let time = plan.begin.map_or(words::all_day().to_owned(), words::clock);
                Some((format!("{time} {}", appointment(plan)), Role::Button))
            }
            Spot::Branch(index) => {
                let branch = self.branches.get(*index)?;
                let on = *index == self.branch() && self.has_branch(view);
                Some((format!("{} {}", branch.name, branch.note).trim_end().to_owned(), Role::Entry(on)))
            }
            Spot::Entry(key) => {
                let on = Role::Entry(self.chosen() == Some(*key));
                let name = match self.section {
                    Section::Clips => clip(key)?.title.clone(),
                    Section::Notes if self.memos() => {
                        let memo = state.notes.memos.iter().find(|memo| memo.id == *key)?;
                        if memo.title.is_empty() { memo.text.clone() } else { memo.title.clone() }
                    }
                    Section::Notes => todo(key)?.text.clone(),
                    Section::Plans => appointment(plan(key)?),
                    Section::Sky => {
                        let hour = state.weather.as_ref()?.hours.get(*key as usize)?;
                        format!("{} {}° {}", super::sky::hour_name(*key as usize, hour), hour.degrees, hour.sky.name())
                    }
                    _ if self.branch() == 0 => state.desks.iter().find(|desk| desk.id == *key)?.name.clone(),
                    _ => state.day.view.works.get(*key as usize)?.label.clone(),
                };
                Some((name, on))
            }
            Spot::Line(line) => {
                let (name, field) = match line {
                    Line::NewTodo => (notes::write_words(), &self.new_todo),
                    Line::NewPlan => (either("일정 적기", "Write an appointment"), &self.new_plan),
                    Line::Todo => (either("할 일 고치기", "Change the task"), &self.todo),
                    Line::Date => (either("날짜", "Date"), &self.date),
                    Line::Minute => (either("시간", "Time"), &self.minute),
                    Line::Memo => (either("메모 내용", "Memo text"), &self.memo),
                    Line::Title => (either("제목", "Title"), &self.title),
                    Line::When => (either("때", "When"), &self.when),
                };
                Some((name.to_owned(), Role::Field(field.text().to_owned())))
            }
            Spot::Deed(deed) => button(self.deeds(view).into_iter().find(|(known, _)| known == deed)?.1.words),
            Spot::PutAway => button(either("지금 책상 저장", "Save the present desk")),
            Spot::Record => Some((either("오늘 한 일 기록하기", "Record the day").to_owned(), Role::Switch(state.day.recording))),
            Spot::PlayScenery => button(if state.scenery.playing { words::pause() } else { words::play() }),
            Spot::SceneryVolume => slider(either("풍경 소리 음량", "Scenery volume")),
            Spot::SoundOn(index) => {
                let on = state.scenery.spots().get(*index)?.on;
                Some((state.scenery.scene.places().get(*index)?.name().to_owned(), Role::Switch(on)))
            }
            Spot::Sound(index) => slider(&format!("{} {sound}", state.scenery.scene.places().get(*index)?.name())),
            Spot::Sleep => {
                let name = either("한 시간 뒤 천천히 끄기", "Fade out after an hour");
                Some((name.to_owned(), Role::Switch(state.scenery.sleep)))
            }
            Spot::Duck => {
                let name = either("노래가 나오면 작게", "Softer while music plays");
                Some((name.to_owned(), Role::Switch(state.scenery.duck)))
            }
        }
    }
}
