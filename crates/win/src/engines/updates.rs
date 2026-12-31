use super::*;
use crate::updates::{AGAIN, Version, Wish, ask};

/// Sign-in and the first look at the bar come before a question to the network.
pub(super) const FIRST: Duration = Duration::from_secs(5 * 60);

impl Engines {
    /// Comes with every minute in which somebody could see the bar.
    pub(super) fn follow_updates(&mut self, state: &mut State, reply: &mut Reply) {
        let now = weather::seconds();
        // A program that is only tried asks nobody.
        if self.updates_due(state, now) && personal::allowed(self.keeps_room) {
            self.ask_updates(state, now, false, reply);
        }
    }

    fn updates_due(&self, state: &State, now: u64) -> bool {
        self.screen_on && state.settings.update_news && Instant::now() >= self.updates_at && state.updates.is_due(now)
    }

    fn ask_updates(&mut self, state: &mut State, now: u64, wanted: bool, reply: &mut Reply) {
        reply.change(What::Updates);
        if !state.updates.ask(now, wanted) {
            return;
        }
        // Whatever happens to the clock, this run asks by itself only after hours again.
        self.updates_at = Instant::now() + AGAIN;
        self.kept.keep_updates(&state.updates);
        let post = self.post.clone();
        if !ask(move |latest| post.put(News::Updates(latest))) {
            self.updates_answer(state, None, reply);
        }
    }

    /// The news wait in the notifications. Only somebody who asked gets a message.
    pub(super) fn updates_answer(&mut self, state: &mut State, latest: Option<Version>, reply: &mut Reply) {
        if state.updates.answer(latest) {
            reply.say(&match (latest, state.updates.newer()) {
                (None, _) => words::update_failed().to_owned(),
                (_, None) => words::up_to_date().to_owned(),
                (_, Some(newer)) => words::version_out(newer),
            });
            state.updates.see();
        }
        if state.is_open(Screen::Alerts) && state.new_version().is_some() {
            state.updates.see();
        }
        self.kept.keep_updates(&state.updates);
        reply.change(What::Updates);
    }

    pub(super) fn update_wish(&mut self, state: &mut State, wish: Wish, reply: &mut Reply) {
        match wish {
            Wish::Check if personal::allowed(self.keeps_room) => {
                self.ask_updates(state, weather::seconds(), true, reply);
            }
            Wish::Check => reply.say(words::either("체험 중에는 사용할 수 없어요", "Unavailable in the trial")),
            Wish::Open => {
                if let Some(newer) = state.updates.newer() {
                    self.open_address(PCWSTR(HSTRING::from(newer.page()).as_ptr()));
                    reply.commands.push(Command::Close(Screen::Alerts));
                }
            }
            // The state has done it.
            Wish::Skip => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{away, quiet};
    use super::*;
    use crate::updates::Updates;
    use trellis_words::Language;

    const HOUR: u64 = 60 * 60;

    fn said(reply: &Reply) -> Vec<&str> {
        reply.commands.iter().map(|command| if let Command::Say(words) = command { words } else { "" }).collect()
    }

    #[test]
    fn a_trial_asks_nobody_even_when_told_to() {
        let _turn = words::speak(Language::Korean);
        let (mut engines, mut state, home) = quiet();
        engines.updates_at = Instant::now();
        assert!(engines.updates_due(&state, weather::seconds()));
        engines.minute(&mut state);
        let reply = engines.carry_out(&mut state, Command::Updates(Wish::Check));
        assert_eq!(said(&reply), ["체험 중에는 사용할 수 없어요"]);
        assert_eq!(state.updates, Updates::default());
        drop(engines);
        away(&home);
    }

    #[test]
    fn the_news_come_once_a_day_and_once_for_each_version() {
        let (mut engines, mut state, home) = quiet();
        let now = weather::seconds();
        let newer = Updates::sample(now).newer().unwrap();
        assert!(!engines.updates_due(&state, now), "the first minutes belong to the sign-in");
        engines.updates_at = Instant::now();
        for (on, screen) in [(false, true), (true, false), (true, true)] {
            (state.settings.update_news, engines.screen_on) = (on, screen);
            assert_eq!(engines.updates_due(&state, now), on && screen);
        }

        // An answer nobody waited for says nothing, opens nothing and leaves a mark.
        assert!(state.updates.ask(now, false));
        let mut reply = Reply::default();
        engines.other_news(&mut state, News::Updates(Some(newer)), &mut reply);
        assert!(reply.commands.is_empty() && reply.changed == [What::Updates]);
        assert!(state.new_version() == Some(newer) && state.updates.is_fresh());

        // Whoever opens the notifications has seen it, and that is still known after a restart.
        let reply = engines.carry_out(&mut state, Command::VisitAlerts(true));
        assert!(reply.changed.contains(&What::Updates) && !state.updates.is_fresh());
        engines.finish(&state);
        drop(engines);
        let (mut engines, mut state) = Engines::start(HWND::default(), 0, &home, Options::default(), false).unwrap();
        engines.updates_at = Instant::now();
        assert!(state.new_version() == Some(newer) && !state.updates.is_fresh());
        assert!(!engines.updates_due(&state, now + 23 * HOUR) && engines.updates_due(&state, now + 24 * HOUR));

        engines.carry_out(&mut state, Command::Updates(Wish::Skip));
        engines.finish(&state);
        drop(engines);
        let (engines, mut state) = Engines::start(HWND::default(), 0, &home, Options::default(), false).unwrap();
        assert_eq!((state.new_version(), state.updates.newer()), (None, Some(newer)));

        // Without the switch and while the screen is shared nothing is shown.
        state.updates = Updates::sample(now);
        for (on, sharing) in [(false, false), (true, true), (true, false)] {
            (state.settings.update_news, state.tidying.sharing) = (on, sharing);
            assert_eq!(state.new_version().is_some(), on && !sharing);
        }
        drop(engines);
        away(&home);
    }

    #[test]
    fn somebody_who_asked_hears_how_it_went() {
        let _turn = words::speak(Language::English);
        let (mut engines, mut state, home) = quiet();
        let newer = Updates::sample(0).newer().unwrap();
        let title = format!("Tsuta Win {newer} is available");
        for (latest, words) in [
            (None, "Couldn’t check for a new version"),
            (Some(Version::own()), "You have the latest version"),
            (Some(newer), &title),
        ] {
            assert!(state.updates.ask(1, true));
            let mut reply = Reply::default();
            engines.other_news(&mut state, News::Updates(latest), &mut reply);
            assert_eq!(said(&reply), [words]);
        }
        assert!(!state.updates.is_fresh(), "the message has told it");
        drop(engines);
        away(&home);
    }
}
