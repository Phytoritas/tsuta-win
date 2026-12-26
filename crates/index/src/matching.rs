//! Whether and how well one word of a question fits one name.

use crate::keys::{self, GAPS, NEXT_NAME, is_gap, is_lead, is_vowel};

/// Zero bytes behind the last name, so that sixteen bytes can be read from
/// every place of a name and from the one behind it.
pub(crate) const PAD: usize = 32;

/// The pairs of neighbouring keys in a name, thrown into 64 bits. A name whose bits do not cover
/// those of a word cannot contain it.
pub(crate) fn signature(keys: &[u8]) -> u64 {
    let mut bits = 0;
    let mut before = 0;
    let mut lead_before = 0;
    for (index, &key) in keys.iter().enumerate() {
        if key == NEXT_NAME {
            (before, lead_before) = (0, 0);
            continue;
        }
        if is_gap(key) {
            continue;
        }
        if before != 0 {
            bits |= pair(before, key);
        }
        before = key;
        if starts_unit(keys, index) {
            if lead_before != 0 {
                bits |= lead_pair(lead_before, key);
            }
            lead_before = key;
        } else if !is_lead(key) && !is_vowel(key) {
            lead_before = 0;
        }
    }
    bits
}

fn pair(first: u8, second: u8) -> u64 {
    1 << ((u32::from(first) << 8 | u32::from(second)).wrapping_mul(0x9e37_79b1) >> 26)
}

fn lead_pair(first: u8, second: u8) -> u64 {
    let both = 0x10000 | u32::from(first) << 8 | u32::from(second);
    1 << (both.wrapping_mul(0x9e37_79b1) >> 26)
}

/// Whether a syllable, or a consonant that stands alone, begins here.
pub(crate) fn starts_unit(keys: &[u8], at: usize) -> bool {
    if !is_lead(keys[at]) {
        return false;
    }
    if keys.get(at + 1).is_some_and(|&key| is_vowel(key)) {
        return true;
    }
    let before = keys[..at].iter().rev().find(|&&key| !is_lead(key));
    !before.is_some_and(|&key| is_vowel(key))
}

/// How a word was found, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Inside,
    WordStart,
    Start,
    Whole,
}

enum Unit {
    /// Any syllable that begins with this consonant.
    Lead(u8),
    Keys(Vec<u8>),
}

struct Pattern {
    mask: u64,
    keys: Vec<u8>,
    /// Without gaps, for names that put a space where the question has none.
    tight: Vec<u8>,
    /// Set when consonants stand for whole syllables.
    units: Vec<Unit>,
    minus: u32,
}

/// One word of a question with every way it may be meant, at most two.
pub(crate) struct Word {
    patterns: Vec<Pattern>,
    /// What each way asks of a signature. A way that is not there asks for everything.
    masks: [u64; 2],
    pub(crate) need: crate::sieve::Need,
}

impl Word {
    pub fn new(text: &str) -> Word {
        let mut patterns = Vec::new();
        push_patterns(text, 0, &mut patterns);
        if let Some(other) = keys::other_layout(text) {
            let letters = other
                .chars()
                .filter(|letter| !letter.is_ascii_digit())
                .count();
            let korean = !other.is_ascii();
            // A few Latin letters always look like some Korean. Whole syllables are a good sign.
            let whole = other
                .chars()
                .filter(|letter| matches!(letter, '가'..='힣'))
                .count();
            let lone = letters - whole.min(letters);
            if korean && letters_typed(text) > 2 && whole > 0 && lone <= 1 {
                push_patterns(&other, 330, &mut patterns);
            } else if !korean && letters > 1 {
                push_patterns(
                    &other,
                    if text.chars().any(alone) { 60 } else { 330 },
                    &mut patterns,
                );
            }
        }
        Self::from_patterns(patterns)
    }

    /// The command reader already tries both keyboard layouts at equal weight.
    pub fn one_layout(text: &str) -> Word {
        let mut patterns = Vec::new();
        push_patterns(text, 0, &mut patterns);
        Self::from_patterns(patterns)
    }

    fn from_patterns(patterns: Vec<Pattern>) -> Word {
        let mask = |way: usize| patterns.get(way).map_or(u64::MAX, |pattern| pattern.mask);
        let mut need = crate::sieve::Need::default();
        for pattern in &patterns {
            if pattern.units.is_empty() {
                need.spelling(&pattern.keys);
            } else {
                need.initials(pattern.units.iter().map(|unit| match unit {
                    Unit::Lead(key) => Some(*key),
                    Unit::Keys(_) => None,
                }));
            }
        }
        Word {
            need,
            masks: [mask(0), mask(1)],
            patterns,
        }
    }

    /// A single literal has no pair mask, alternative spelling or gap to try.
    pub fn literal(&self) -> Option<u8> {
        let [pattern] = self.patterns.as_slice() else {
            return None;
        };
        let [key] = pattern.keys.as_slice() else {
            return None;
        };
        (pattern.minus == 0 && pattern.units.is_empty()).then_some(*key)
    }

    /// Largest score away from the beginning for a key whose row proves
    /// the match. A single literal can cover at most half of such a name.
    pub fn inside_bound(&self) -> Option<(u8, u32)> {
        let [pattern] = &self.patterns[..] else {
            return None;
        };
        let (key, fraction) = match (&pattern.keys[..], &pattern.units[..]) {
            ([key], []) if !is_lead(*key) => (*key, 50),
            ([], [Unit::Lead(key)]) => (*key, 100),
            _ => return None,
        };
        crate::sieve::single(key)?;
        Some((
            key,
            (WORD_START + END_BONUS + fraction)
                .saturating_sub(pattern.minus)
                .max(1),
        ))
    }

    /// Whether the name can contain the word at all.
    #[inline]
    pub fn possible(&self, signature: u64) -> bool {
        let [one, other] = self.masks;
        (signature & one == one) | (signature & other == other)
    }

    /// How well the word fits a name, 0 for not at all and about 1,100 for the same.
    #[inline]
    pub fn score(&self, signature: u64, name: Name) -> u32 {
        let mut best = 0;
        for pattern in &self.patterns {
            if signature & pattern.mask == pattern.mask {
                best = pattern.score(name).max(best);
            }
        }
        best
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }
}

fn alone(letter: char) -> bool {
    matches!(letter, 'ㄱ'..='ㅣ')
}

fn letters_typed(text: &str) -> usize {
    text.bytes().filter(u8::is_ascii_alphabetic).count()
}

fn push_patterns(text: &str, minus: u32, patterns: &mut Vec<Pattern>) {
    let keys = keys::keys_of(text);
    if keys.is_empty() {
        return;
    }
    let lead = |letter: char| matches!(letter, 'ㄱ'..='ㅎ');
    let leads = text.chars().filter(|&letter| lead(letter)).count();
    let tight: Vec<u8> = keys.iter().copied().filter(|&key| !is_gap(key)).collect();
    // A lone consonant behind a syllable is most likely the syllable that is being typed.
    let typing = leads == 1 && text.chars().last().is_some_and(lead) && text.chars().count() > 1;
    if leads == 0 || typing {
        let mut mask = 0;
        for two in tight.windows(2) {
            mask |= pair(two[0], two[1]);
        }
        patterns.push(Pattern {
            mask,
            keys,
            tight,
            units: Vec::new(),
            minus,
        });
    }
    if leads == 0 || typing {
        return;
    }
    let mut units: Vec<Unit> = Vec::new();
    for letter in text.chars() {
        let typed = keys::keys_of(letter.encode_utf8(&mut [0; 4]));
        if lead(letter) {
            units.extend(typed.into_iter().map(Unit::Lead));
        } else if typed.iter().any(|&key| is_gap(key)) {
            continue;
        } else if let Some(Unit::Keys(keys)) = units.last_mut() {
            keys.extend(typed);
        } else {
            units.push(Unit::Keys(typed));
        }
    }
    let mut mask = 0;
    let mut before = 0;
    for unit in &units {
        match unit {
            &Unit::Lead(key) => {
                if before != 0 {
                    mask |= lead_pair(before, key);
                }
                before = key;
            }
            Unit::Keys(keys) => {
                for two in keys.windows(2) {
                    mask |= pair(two[0], two[1]);
                }
                before = 0;
            }
        }
    }
    patterns.push(Pattern {
        mask,
        keys: Vec::new(),
        tight: Vec::new(),
        units,
        minus: minus + 110,
    });
}

/// The keys of one name inside the packed names.
#[derive(Clone, Copy)]
pub(crate) struct Name<'a> {
    names: &'a [u8],
    begin: usize,
    length: usize,
    several: bool,
}

impl<'a> Name<'a> {
    /// At least [`PAD`] bytes must follow the name.
    #[inline]
    pub fn new(names: &'a [u8], begin: usize, length: usize, several: bool) -> Name<'a> {
        assert!(begin + length + PAD <= names.len());
        Name {
            names,
            begin,
            length,
            several,
        }
    }

    pub fn keys(self) -> &'a [u8] {
        &self.names[self.begin..self.begin + self.length]
    }

    pub fn away_from_start(self, key: u8) -> bool {
        !self.several && self.keys().first() != Some(&key)
    }

    /// Whether this is the name, or one of several.
    pub fn is_called(self, name: &[u8]) -> bool {
        self.keys()
            .split(|&key| key == NEXT_NAME)
            .any(|own| own == name)
    }

    #[inline]
    fn sixteen(self, at: usize) -> Sixteen {
        Sixteen::read(self.names, self.begin + at)
    }

    /// Which of the sixteen places from here on hold the key.
    #[inline]
    fn places(self, from: usize, key: u8) -> u32 {
        let within = (1u32 << (self.length - from).min(16)) - 1;
        self.sixteen(from).places(key) & within
    }

    /// All occurrences in one mask per sixteen keys. The same early stop as plain.
    #[inline]
    pub fn literal_score(self, key: u8) -> u32 {
        let mut best = 0;
        for from in (0..self.length).step_by(16) {
            let mut places = self.places(from, key);
            while places != 0 {
                let at = from + places.trailing_zeros() as usize;
                best = best.max(points(self, at, at + 1));
                if best >= START {
                    return best;
                }
                places &= places - 1;
            }
        }
        best
    }

    /// The first place of the word at or behind a place.
    #[inline]
    fn find(self, word: &[u8], from: usize) -> Option<usize> {
        let last = self.length.checked_sub(word.len())?;
        let end = word.len() - 1;
        let mut at = from;
        while at <= last {
            // At most the padding is read behind the name, because the word is no longer than it.
            let mut hits =
                self.sixteen(at).places(word[0]) & self.sixteen(at + end).places(word[end]);
            while hits != 0 {
                let place = at + hits.trailing_zeros() as usize;
                if place > last {
                    return None;
                }
                if word.len() <= 2 || self.keys()[place..].starts_with(word) {
                    return Some(place);
                }
                hits &= hits - 1;
            }
            at += 16;
        }
        None
    }
}

/// Sixteen keys that are compared at once.
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
struct Sixteen(std::arch::x86_64::__m128i);

#[cfg(target_arch = "x86_64")]
impl Sixteen {
    #[inline]
    fn read(names: &[u8], at: usize) -> Sixteen {
        let keys = &names[at..at + 16];
        // SSE2 is part of every x86-64 processor.
        Sixteen(unsafe { std::arch::x86_64::_mm_loadu_si128(keys.as_ptr().cast()) })
    }

    /// A bit for each place that holds the key.
    #[inline]
    fn places(self, key: u8) -> u32 {
        use std::arch::x86_64::{_mm_cmpeq_epi8, _mm_movemask_epi8, _mm_set1_epi8};
        unsafe { _mm_movemask_epi8(_mm_cmpeq_epi8(self.0, _mm_set1_epi8(key as i8))) as u32 }
    }
}

#[cfg(not(target_arch = "x86_64"))]
#[derive(Clone, Copy)]
struct Sixteen([u8; 16]);

#[cfg(not(target_arch = "x86_64"))]
impl Sixteen {
    fn read(names: &[u8], at: usize) -> Sixteen {
        let mut keys = [0; 16];
        keys.copy_from_slice(&names[at..at + 16]);
        Sixteen(keys)
    }

    fn places(self, key: u8) -> u32 {
        self.0
            .iter()
            .rev()
            .fold(0, |places, &known| places << 1 | u32::from(known == key))
    }
}

impl Pattern {
    #[inline]
    fn score(&self, name: Name) -> u32 {
        let found = if self.units.is_empty() {
            self.plain(name).or_else(|| self.across_gaps(name))
        } else {
            self.by_leads(name)
        };
        found.map_or(0, |score| score.saturating_sub(self.minus).max(1))
    }

    #[inline]
    fn plain(&self, name: Name) -> Option<u32> {
        let mut best = 0;
        let mut from = 0;
        while let Some(at) = name.find(&self.keys, from) {
            best = points(name, at, at + self.keys.len()).max(best);
            if best >= START {
                break;
            }
            from = at + 1;
        }
        (best > 0).then_some(best)
    }

    /// Finds the word where the name has gaps and the question has none, or the other way round.
    fn across_gaps(&self, name: Name) -> Option<u32> {
        let keys = name.keys();
        let word = &self.tight;
        let (&first, rest) = word.split_first()?;
        if rest.is_empty() && self.keys.len() == 1 {
            return None;
        }
        let mut best = 0;
        for from in (0..keys.len()).step_by(16) {
            let mut places = name.places(from, first);
            if let Some(&second) = rest.first() {
                let next = name.sixteen(from + 1);
                places &= next.places(second)
                    | GAPS
                        .map(|gap| next.places(gap))
                        .iter()
                        .fold(0, |a, b| a | b);
            }
            while places != 0 {
                let begin = from + places.trailing_zeros() as usize;
                places &= places - 1;
                if let Some(end) = follow(keys, begin, rest) {
                    best = points(name, begin, end).saturating_sub(40).max(best);
                }
            }
        }
        (best > 0).then_some(best)
    }

    fn by_leads(&self, name: Name) -> Option<u32> {
        let keys = name.keys();
        let first = match self.units.first()? {
            Unit::Lead(lead) => *lead,
            Unit::Keys(word) => word[0],
        };
        let mut best = 0;
        for from in (0..keys.len()).step_by(16) {
            let mut places = name.places(from, first);
            while places != 0 {
                let begin = from + places.trailing_zeros() as usize;
                places &= places - 1;
                if let Some(end) = self.units_from(keys, begin) {
                    best = points(name, begin, end).max(best);
                }
            }
        }
        (best > 0).then_some(best)
    }

    /// Follows the units from a place on and returns where the last one ends.
    fn units_from(&self, keys: &[u8], begin: usize) -> Option<usize> {
        let mut at = begin;
        for (index, unit) in self.units.iter().enumerate() {
            if index > 0 {
                while keys.get(at).is_some_and(|&key| is_gap(key)) {
                    at += 1;
                }
            }
            match unit {
                &Unit::Lead(lead) => {
                    if keys.get(at) != Some(&lead) || !starts_unit(keys, at) {
                        return None;
                    }
                    at = end_of_unit(keys, at);
                }
                Unit::Keys(word) => {
                    if !keys.get(at..)?.starts_with(word) {
                        return None;
                    }
                    at += word.len();
                }
            }
        }
        Some(at)
    }
}

/// Follows the rest of a word from its first key over gaps and returns where it ends.
#[inline]
fn follow(keys: &[u8], begin: usize, rest: &[u8]) -> Option<usize> {
    let mut at = begin + 1;
    for &wanted in rest {
        loop {
            let key = *keys.get(at)?;
            at += 1;
            if key == wanted {
                break;
            }
            if !is_gap(key) {
                return None;
            }
        }
    }
    Some(at)
}

/// Behind the syllable that begins here.
fn end_of_unit(keys: &[u8], begin: usize) -> usize {
    let vowel = |at: usize| keys.get(at).is_some_and(|&key| is_vowel(key));
    let mut at = begin + 1;
    if !vowel(at) {
        return at;
    }
    while vowel(at) {
        at += 1;
    }
    while keys.get(at).is_some_and(|&key| is_lead(key)) && !vowel(at + 1) {
        at += 1;
    }
    at
}

const START: u32 = 700;
const WORD_START: u32 = 500;
const END_BONUS: u32 = 60;

/// Points for a word that was found from one place to another.
#[inline]
fn points(name: Name, at: usize, end: usize) -> u32 {
    let keys = name.keys();
    let (mut begin, mut length) = (0, keys.len());
    if name.several {
        // Each counts as a name of its own.
        let gap = |key: &u8| *key == NEXT_NAME;
        begin = keys[..at].iter().rposition(gap).map_or(0, |gap| gap + 1);
        length = keys[end..]
            .iter()
            .position(gap)
            .map_or(length, |gap| end + gap);
    }
    let whole = end == length
        || at == begin
            && keys[end] == b'.'
            && !keys[end + 1..length]
                .iter()
                .any(|&key| matches!(key, b'.' | b' '));
    let place = if at == begin {
        if whole { Place::Whole } else { Place::Start }
    } else if class(keys[at - 1]) != class(keys[at]) || class(keys[at]) == 0 {
        Place::WordStart
    } else {
        Place::Inside
    };
    let base = match place {
        Place::Whole => 1000,
        Place::Start => START,
        Place::WordStart => WORD_START,
        Place::Inside => 250,
    };
    // The word ends where a word of the name ends, or at least with its syllable.
    let ends = match keys.get(end) {
        None => END_BONUS,
        Some(&next) if class(next) != class(keys[end - 1]) => END_BONUS,
        Some(&next) if is_lead(next) && starts_unit(keys, end) => 30,
        Some(_) => 0,
    };
    base + ends + (100 * (end - at) / (length - begin).max(1)) as u32
}

/// Letters of one class form a word. Marks belong to none.
fn class(key: u8) -> u8 {
    match key {
        b'a'..=b'z' => 1,
        b'0'..=b'9' => 2,
        1..=14 | b'A'..=b'S' => 3,
        0x80.. => 4,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(word: &str, name: &str) -> u32 {
        let keys = keys::keys_of(name);
        let mut names = keys.clone();
        names.extend([0; PAD]);
        let word = Word::new(word);
        let bits = signature(&keys);
        let name = Name::new(&names, 0, keys.len(), false);
        let score = word.score(bits, name);
        assert_eq!(word.score(!0, name), score, "the bits hide a match");
        score
    }

    #[test]
    fn words_are_found_in_every_way_they_are_typed() {
        for word in [
            "온실",
            "온시",
            "온ㅅ",
            "오",
            "ㅇ",
            "ㅇㅅ",
            "ㅇㅅㅅㅈ",
            "온ㅅㅅㅈ",
            "ㅇ실",
            "ㅇㅅ사진",
            "온실사진",
            "온실 사진",
            "실사",
            "사진",
            "dhstlf",
            "DHSTLF",
            "dhs",
            "tkwls",
            "jpg",
            ".jpg",
            "2024",
            "ㅅㅈ",
            "ㄳ",
        ] {
            let name = if word == "ㄳ" {
                "감사.jpg"
            } else {
                "온실 사진 2024.jpg"
            };
            assert!(score(word, name) > 0, "{word} in {name}");
        }
        for word in [
            "tomato",
            "TOMATO",
            "ㅅㅐㅡㅁ새",
            "sheet",
            "tomatosheet",
            "to-mato",
            "mato sh",
        ] {
            assert!(score(word, "Tomato_Sheet-3.xlsx") > 0, "{word}");
        }
        for word in ["온심", "ㅅㅇ", "사진기", "2025", "ㄴ", "실온", "ㅣ사", "zz"] {
            assert_eq!(score(word, "온실 사진 2024.jpg"), 0, "{word}");
        }
    }

    #[test]
    fn better_places_have_more_points() {
        let order = [
            score("온실", "온실.jpg"),
            score("온실", "온실 사진.jpg"),
            score("온실", "여름 온실.jpg"),
            score("온실", "새온실창.jpg"),
            score("dhstlf", "새온실창.jpg").max(1),
        ];
        assert!(order.is_sorted_by(|a, b| a > b), "{order:?}");
        assert!(score("시", "시.txt") > score("시", "실.txt"));
        assert!(score("온", "온실") > score("dhs", "온실"));
        assert_eq!(score("to", "새 폴더"), 0);
        assert!(score("온실", "온실 a.txt") > score("ㅇㅅ", "온실 a.txt"));
    }

    #[test]
    fn long_names_are_searched_to_the_end() {
        let long = format!("{}온실", "가나다라 abc ".repeat(20));
        assert!(score("온실", &long) > 0);
        assert!(score("ㅇㅅ", &long) > 0);
        for length in 0..70 {
            assert!(score("xyz", &format!("{}xyz", "x".repeat(length))) > 0);
            assert_eq!(score("xyzw", &format!("{}xyz", "x".repeat(length))), 0);
        }
    }
}
