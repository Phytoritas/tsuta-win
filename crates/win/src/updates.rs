//! News of a newer Tsuta Win. Once a day GitHub is asked which release is the latest. Nothing is downloaded or
//! installed, the question says nothing about the user or this PC, and the page that opens has a fixed address.

use crate::web;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;
use windows::core::w;

/// So long after an answer the next question comes, and so long after a question without one.
const DAILY: Duration = Duration::from_secs(24 * 60 * 60);
pub const AGAIN: Duration = Duration::from_secs(4 * 60 * 60);
/// The notes of a release may be long, but not longer than this.
const MOST: usize = 1024 * 1024;
/// A release without it is not ready for anybody yet.
const SETUP: &str = "Tsuta-Win-Setup.exe";

/// Three numbers, compared as numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Version(u32, u32, u32);

impl Version {
    /// The version of this program.
    pub fn own() -> Version {
        let number = |text: &str| text.parse().unwrap_or_default();
        Version(
            number(env!("CARGO_PKG_VERSION_MAJOR")),
            number(env!("CARGO_PKG_VERSION_MINOR")),
            number(env!("CARGO_PKG_VERSION_PATCH")),
        )
    }

    /// From a tag such as v0.3.15 and from nothing else, because the tag becomes a part of the address.
    fn of_tag(tag: &str) -> Option<Version> {
        let mut parts = tag.strip_prefix('v')?.split('.').map(|part| {
            let plain = part.bytes().all(|letter| letter.is_ascii_digit()) && (part == "0" || !part.starts_with('0'));
            part.parse().ok().filter(|_| plain)
        });
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    /// Where the release tells what is new.
    pub fn page(self) -> String {
        format!("https://github.com/Phytoritas/tsuta-win/releases/tag/v{self}")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, to: &mut fmt::Formatter) -> fmt::Result {
        write!(to, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// What a screen can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    /// Asks now, even when the user does not want to hear about new versions otherwise.
    Check,
    /// Opens the page of the newer version.
    Open,
    /// Says no more about this one.
    Skip,
}

/// What is known, as it is kept on the disk.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Updates {
    /// Seconds since 1970 at the last question.
    pub asked: Option<u64>,
    /// It had an answer.
    pub answered: bool,
    latest: Option<Version>,
    /// The user has seen the news of this version.
    seen: Option<Version>,
    skipped: Option<Version>,
    /// An answer is on its way. True when the user waits for it.
    #[serde(skip)]
    pub asking: Option<bool>,
    /// Skipped during this visit to the notifications.
    #[serde(skip)]
    just: Option<Version>,
}

impl Updates {
    /// Whether it is time to ask by itself. A clock that was set back must not put the question off.
    pub fn is_due(&self, now: u64) -> bool {
        let wait = if self.answered { DAILY } else { AGAIN };
        let waits = |asked| now.checked_sub(asked).is_some_and(|passed| passed < wait.as_secs());
        self.asking.is_none() && !self.asked.is_some_and(waits)
    }

    /// A question goes out. Until the answer comes it counts as one without, so that a program that ends in between
    /// does not ask again at once. False when one is on its way already.
    pub fn ask(&mut self, now: u64, wanted: bool) -> bool {
        if let Some(waits) = &mut self.asking {
            *waits |= wanted;
            return false;
        }
        (self.asked, self.answered, self.asking) = (Some(now), false, Some(wanted));
        true
    }

    /// Takes over the latest release. Without an answer the old news stay. Returns whether the user waited for it.
    pub fn answer(&mut self, latest: Option<Version>) -> bool {
        self.answered = latest.is_some();
        self.latest = latest.or(self.latest);
        self.asking.take().unwrap_or_default()
    }

    /// The newer version, even a skipped one.
    pub fn newer(&self) -> Option<Version> {
        self.newer_than(Version::own())
    }

    fn newer_than(&self, own: Version) -> Option<Version> {
        self.latest.filter(|latest| *latest > own)
    }

    /// The newer version unless the user has skipped it.
    pub fn news(&self) -> Option<Version> {
        self.news_for(Version::own())
    }

    fn news_for(&self, own: Version) -> Option<Version> {
        self.newer_than(own).filter(|newer| self.skipped.is_none_or(|skipped| *newer > skipped))
    }

    /// The user has not seen the news yet.
    pub fn is_fresh(&self) -> bool {
        self.news().is_some_and(|news| self.seen.is_none_or(|seen| news > seen))
    }

    /// Returns whether that changed anything.
    pub fn see(&mut self) -> bool {
        let fresh = self.is_fresh();
        if fresh {
            self.seen = self.news();
        }
        fresh
    }

    pub fn skip(&mut self) -> bool {
        let news = self.news();
        if news.is_some() {
            (self.skipped, self.just) = (news, news);
        }
        news.is_some()
    }

    /// Keeps the place of the news in the notifications, so that a second click there does not meet something else.
    pub fn just_skipped(&self) -> Option<Version> {
        self.just
    }

    /// The notifications closed.
    pub fn leave(&mut self) {
        self.just = None;
    }

    /// The next version, as if it were out, for the examples and tests.
    pub fn sample(asked: u64) -> Updates {
        let Version(major, minor, patch) = Version::own();
        let latest = Some(Version(major, minor, patch + 1));
        Updates { asked: Some(asked), answered: true, latest, ..Updates::default() }
    }
}

/// Asks on a thread of its own, which ends with the answer. False when there is no thread to be had.
pub fn ask(answer: impl FnOnce(Option<Version>) + Send + 'static) -> bool {
    let work = move || answer(fetch().and_then(|text| read(&text)));
    std::thread::Builder::new().name("updates".to_owned()).stack_size(512 * 1024).spawn(work).is_ok()
}

fn fetch() -> Option<Vec<u8>> {
    web::get(w!("api.github.com"), "/repos/Phytoritas/tsuta-win/releases/latest", MOST)
}

/// The version of a finished release that has its installer. Nothing else of the answer is used.
fn read(answer: &[u8]) -> Option<Version> {
    let release: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let finished = ["draft", "prerelease"].iter().all(|flag| release[flag].as_bool() == Some(false));
    let ready = release["assets"].as_array()?.iter().any(|asset| asset["name"].as_str() == Some(SETUP));
    Version::of_tag(release["tag_name"].as_str()?).filter(|_| finished && ready)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 60 * 60;
    const NOW: u64 = 1_798_000_000;

    fn answer(tag: &str, draft: bool, prerelease: bool, asset: &str) -> Vec<u8> {
        format!(
            r#"{{"tag_name":"{tag}","draft":{draft},"prerelease":{prerelease},"html_url":"https://example.com/",
            "assets":[{{"name":"SHA256SUMS.txt"}},{{"name":"{asset}"}}]}}"#
        )
        .into_bytes()
    }

    /// Asked and answered at this time.
    fn answered(at: u64, latest: Version) -> Updates {
        let mut updates = Updates::default();
        assert!(updates.ask(at, false));
        updates.answer(Some(latest));
        updates
    }

    #[test]
    fn versions_are_compared_by_number() {
        let of = |tag| Version::of_tag(tag).unwrap();
        assert!(of("v0.3.9") < of("v0.3.15") && of("v0.3.15") < of("v0.4.0") && of("v0.10.0") < of("v1.0.0"));
        let news = |latest| answered(NOW, of(latest)).news_for(of("v0.3.14"));
        assert_eq!(news("v0.3.15"), Some(Version(0, 3, 15)));
        for old in ["v0.3.14", "v0.3.13", "v0.3.9", "v0.2.99"] {
            assert_eq!(news(old), None, "{old}");
        }
        // Once it is installed there is nothing to say any more.
        assert_eq!(answered(NOW, of("v0.3.15")).news_for(of("v0.3.15")), None);
        assert_eq!(Version::own().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn only_a_plain_tag_becomes_a_version_and_an_address() {
        assert_eq!(Version(0, 3, 15).page(), "https://github.com/Phytoritas/tsuta-win/releases/tag/v0.3.15");
        for tag in [
            "",
            "v",
            "0.3.15",
            "V0.3.15",
            "v0.3",
            "v0.3.15.1",
            "v0.3.15-beta.1",
            "v0.3.15+1",
            "v0.3.+15",
            "v0.3.-1",
            "v0.03.15",
            "v0..15",
            "v0.3.15 ",
            " v0.3.15",
            "v0.3.15/../../x",
            "v0.3.99999999999",
            "v０.3.15",
            "latest",
        ] {
            assert_eq!(Version::of_tag(tag), None, "{tag:?}");
        }
    }

    #[test]
    fn only_a_finished_release_with_its_installer_counts() {
        assert_eq!(read(&answer("v0.3.15", false, false, SETUP)), Some(Version(0, 3, 15)));
        for (what, other) in [
            ("draft", answer("v0.3.15", true, false, SETUP)),
            ("prerelease", answer("v0.3.15", false, true, SETUP)),
            ("no installer", answer("v0.3.15", false, false, "Tsuta-Win-Portable.zip")),
            ("another tag", answer("nightly", false, false, SETUP)),
            ("no flags", br#"{"tag_name":"v0.3.15","assets":[{"name":"Tsuta-Win-Setup.exe"}]}"#.to_vec()),
            ("no assets", br#"{"tag_name":"v0.3.15","draft":false,"prerelease":false}"#.to_vec()),
            ("an error", br#"{"message":"API rate limit exceeded"}"#.to_vec()),
            ("a list", b"[]".to_vec()),
            ("no JSON", b"<html>".to_vec()),
            ("nothing", Vec::new()),
        ] {
            assert_eq!(read(&other), None, "{what}");
        }
    }

    #[test]
    fn a_question_a_day_even_after_a_restart_and_another_clock() {
        assert!(Updates::default().is_due(NOW));
        let updates = answered(NOW, Version(0, 0, 1));
        let restarted: Updates = serde_json::from_slice(&serde_json::to_vec(&updates).unwrap()).unwrap();
        assert_eq!(restarted, updates);
        for (passed, due) in [(0, false), (23 * HOUR, false), (24 * HOUR, true), (90 * 24 * HOUR, true)] {
            assert_eq!(restarted.is_due(NOW + passed), due, "{passed}");
        }
        // The clock was wrong by years when the last question went out.
        assert!(answered(NOW + 9_000 * 24 * HOUR, Version(0, 0, 1)).is_due(NOW));
        assert!(!answered(u64::MAX, Version(0, 0, 1)).is_due(u64::MAX));
    }

    #[test]
    fn no_answer_waits_for_hours_and_keeps_the_old_news() {
        let mut updates = answered(NOW, Version(u32::MAX, 0, 0));
        assert!(updates.ask(NOW + 24 * HOUR, false));
        // The program ended before the answer came.
        let restarted: Updates = serde_json::from_slice(&serde_json::to_vec(&updates).unwrap()).unwrap();
        assert!(!restarted.is_due(NOW + 25 * HOUR) && restarted.is_due(NOW + 28 * HOUR));
        assert!(!updates.is_due(NOW + 90 * HOUR), "one is on its way");
        // Somebody who asks in the meantime waits for the same answer.
        assert!(!updates.ask(NOW + 24 * HOUR, true));
        assert!(updates.answer(None));
        assert!(!updates.is_due(NOW + 27 * HOUR) && updates.is_due(NOW + 28 * HOUR));
        assert_eq!(updates.news(), Some(Version(u32::MAX, 0, 0)));
    }

    #[test]
    fn a_skipped_version_is_quiet_until_a_newer_one_comes() {
        let mut updates = answered(NOW, Version(u32::MAX, 0, 0));
        assert!(updates.is_fresh() && updates.see() && !updates.is_fresh() && !updates.see());
        assert!(updates.skip() && !updates.skip());
        assert_eq!((updates.news(), updates.newer()), (None, Some(Version(u32::MAX, 0, 0))));
        updates.ask(NOW + 24 * HOUR, false);
        updates.answer(Some(Version(u32::MAX, 0, 0)));
        assert!(!updates.is_fresh());
        updates.answer(Some(Version(u32::MAX, 0, 1)));
        assert_eq!(updates.news(), Some(Version(u32::MAX, 0, 1)));
        assert!(updates.is_fresh());
        // The newer one was taken back, and the skipped one is the latest again.
        updates.answer(Some(Version(u32::MAX, 0, 0)));
        assert_eq!(updates.news(), None);
    }

    #[test]
    fn a_file_of_another_version_is_read_as_far_as_it_goes() {
        let older: Updates = serde_json::from_str("{}").unwrap();
        assert_eq!(older, Updates::default());
        let newer: Updates = serde_json::from_str(r#"{"asked":5,"answered":true,"channel":"stable"}"#).unwrap();
        assert_eq!((newer.asked, newer.answered), (Some(5), true));
    }
}
