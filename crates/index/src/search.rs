//! Looks through the whole index for a question and keeps the best answers.

use crate::{
    crew::Crew,
    index::{Index, NONE, unpack_size},
    keys,
    kind::{Kind, Kinds},
    matching::{self, Word},
};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, VecDeque},
    ffi::OsString,
    ops::Range,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Bits left for words after the two flags and an optional time word.
const WORDS: usize = 13;
/// Entries that one thread takes at a time.
const STEP: usize = 4096;
/// Smaller indexes are searched faster than a helper wakes up.
const SHARED: usize = 30_000;
const IN_FOLDER: u16 = 1 << 14;
const NEAR: u16 = 1 << 15;
/// Every kind, without the number of removed entries.
const ALL: u32 = (1 << Kind::ALL.len()) - 1;

/// What to look for. Every part that is set has to hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    /// Parts of names in any order. A folder on the way to an entry may hold some of them, but at
    /// least one belongs to the entry itself.
    pub words: Vec<String>,
    pub kinds: Kinds,
    /// The word the kinds were read from. Programs and folders of that name are found as well.
    pub kind_word: Option<String>,
    /// Seconds since 1970, by the last change.
    pub time: Option<Range<i64>>,
    /// The words the time was read from. Names that hold them are found at any time.
    pub time_word: Option<String>,
    /// Name of a folder that everything has to lie in.
    pub folder: Option<String>,
    pub limit: usize,
}

/// One answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// The name as it is shown.
    pub name: OsString,
    /// What opens it. For an app this is a shortcut or a name in the folder of apps.
    pub path: PathBuf,
    pub kind: Kind,
    pub size: u64,
    /// Last change in seconds since 1970, 0 for apps.
    pub modified: i64,
    pub points: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Found {
    /// Entries with their points, best first.
    pub best: Vec<(u32, u32)>,
    pub total: usize,
    pub kinds: Kinds,
}

/// A backspace or an IME edit often asks for the preceding line again.
/// Keep numbers, not paths. The shelf invalidates them on every write.
struct Previous {
    question: Question,
    near: Option<u32>,
    from: u32,
    until: u32,
    found: Found,
}

/// Points and when they next decrease. Only a change among the winners
/// can change their order or let an omitted result overtake them.
fn freshness(now: u32, time: u32) -> (u32, u32) {
    match now.saturating_sub(time) {
        _ if time == 0 => (0, u32::MAX),
        0..86_400 => (60, time.saturating_add(86_400)),
        86_400..604_800 => (45, time.saturating_add(604_800)),
        604_800..2_592_000 => (30, time.saturating_add(2_592_000)),
        2_592_000..31_536_000 => (10, time.saturating_add(31_536_000)),
        _ => (0, u32::MAX),
    }
}

/// Shows the numbers of a range that pass a quick test. Taking every number down and moving on only
/// when it fits needs no branch, which would be guessed wrong most of the time.
#[inline]
fn sift(range: Range<usize>, test: impl Fn(usize) -> bool, mut show: impl FnMut(usize)) {
    const BLOCK: usize = 256;
    let mut likely = [0u32; BLOCK];
    for begin in range.clone().step_by(BLOCK) {
        let mut count = 0;
        for id in begin..(begin + BLOCK).min(range.end) {
            likely[count % BLOCK] = id as u32;
            count += usize::from(test(id));
        }
        likely[..count].iter().for_each(|&id| show(id as usize));
    }
}

/// Does work alone or with the helpers.
fn share(crew: &Option<Crew>, work: &(dyn Fn() + Sync)) {
    match crew {
        Some(crew) => crew.run(work),
        None => work(),
    }
}

/// Points, time and number. The smaller number wins when all else is equal.
type Key = (u32, u32, Reverse<u32>);

#[derive(Default)]
struct Part {
    best: BinaryHeap<Reverse<Key>>,
    visited: usize,
    total: usize,
    kinds: u32,
    /// Consecutive candidates are usually siblings.
    previous_folder: Option<(u32, u16)>,
    previous_above: Option<(u32, u16)>,
}

impl Part {
    #[inline]
    fn count(&mut self, kind: u8) {
        self.total += 1;
        self.kinds |= 1 << kind;
    }

    #[inline]
    fn add(&mut self, limit: usize, key: Key, kind: u8) {
        self.count(kind);
        if self.best.len() < limit {
            self.best.push(Reverse(key));
        } else if let Some(mut worst) = self.best.peek_mut()
            && key > worst.0
        {
            *worst = Reverse(key);
        }
    }
}

/// A question made ready, with memory that is used again.
#[derive(Default)]
pub(crate) struct Search {
    words: Vec<Word>,
    /// Rare long questions follow the parent links for the rest.
    extra: Vec<Word>,
    all: u16,
    kinds: u32,
    /// With those that a namesake may have.
    kinds_shown: u32,
    kind_word: Option<Word>,
    time: Option<Range<u32>>,
    /// Bit of the word that the time can stand for.
    time_bit: u16,
    in_folder: bool,
    limit: usize,
    now: u32,
    version: Option<usize>,
    previous: VecDeque<Previous>,
    /// A run of longer queries need not evict the first keystrokes.
    initials: VecDeque<Previous>,
    folders: Mutex<VecDeque<(String, Option<String>)>>,
    /// What each folder holds of the question, before following parents.
    carried: Vec<u16>,
    /// Comes with the first index that is large enough to share.
    crew: Option<Crew>,
    #[cfg(test)]
    reference: bool,
}

impl Search {
    /// Release the scratch space. The helpers sleep on a condition variable
    /// and can answer the first key without creating threads again.
    pub fn rest(&mut self) {
        *self = Self {
            crew: self.crew.take(),
            ..Self::default()
        };
    }

    pub fn on_version(&mut self, version: usize) {
        if self.version != Some(version) {
            self.previous.clear();
            self.initials.clear();
            self.folders
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            self.version = Some(version);
        }
    }

    /// None when it was called off.
    pub fn run(
        &mut self,
        index: &Index,
        near: Option<u32>,
        question: &Question,
        now: i64,
        live: &(dyn Fn() -> bool + Sync),
    ) -> Option<Found> {
        if self.crew.is_none() && index.len() > SHARED {
            let cores = std::thread::available_parallelism().map_or(1, usize::from);
            self.crew = Some(Crew::new(cores.saturating_sub(1)));
        }
        self.prepare(question, now);
        let initial = matches!(&question.words[..], [word] if word.chars().count() == 1);
        let history = if initial {
            &self.initials
        } else {
            &self.previous
        };
        if let Some(previous) = history.iter().rev().find(|past| {
            (past.from..past.until).contains(&self.now)
                && past.near == near
                && past.question == *question
        }) {
            return live().then(|| previous.found.clone());
        }
        self.carry(index, near, question, live);
        if !live() {
            return None;
        }
        let count = index.len();
        let crew = if count > SHARED { &self.crew } else { &None };
        let next = AtomicUsize::new(0);
        let parts = Mutex::new(Vec::new());
        share(crew, &|| {
            let mut part = Part::default();
            loop {
                let begin = next.fetch_add(STEP, Ordering::Relaxed);
                if begin >= count || !live() {
                    break;
                }
                let end = (begin + STEP).min(count);
                self.look(index, begin..end, &mut part);
                part.visited += end - begin;
            }
            parts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(part);
        });
        let parts = parts.into_inner().unwrap_or_else(PoisonError::into_inner);
        if parts.iter().map(|part| part.visited).sum::<usize>() < count {
            return None;
        }
        let mut found = Found::default();
        let mut best = Vec::with_capacity(parts.iter().map(|part| part.best.len()).sum());
        for part in parts {
            found.total += part.total;
            found.kinds = found.kinds.union(Kinds::from_bits(part.kinds));
            best.extend(part.best.into_iter().map(|Reverse(key)| key));
        }
        // Each helper brings a full list. Order only those that will be shown.
        if best.len() > self.limit {
            best.select_nth_unstable_by(self.limit, |a, b| b.cmp(a));
            best.truncate(self.limit);
        }
        best.sort_unstable_by(|a, b| b.cmp(a));
        found.best = best
            .into_iter()
            .map(|(points, _, Reverse(id))| (id, points))
            .collect();
        if self.version.is_some()
            && found.best.len() <= 256
            && question.words.len() <= WORDS
            && question.words.iter().all(|word| word.len() <= 256)
        {
            let until = found
                .best
                .iter()
                .map(|&(id, _)| freshness(self.now, index.time[id as usize]).1)
                .min()
                .unwrap_or(u32::MAX);
            let history = if initial {
                &mut self.initials
            } else {
                &mut self.previous
            };
            if history.len() == 128 {
                history.pop_front();
            }
            history.push_back(Previous {
                question: question.clone(),
                near,
                from: self.now,
                until,
                found: found.clone(),
            });
        }
        Some(found)
    }

    fn prepare(&mut self, question: &Question, now: i64) {
        self.words = question.words.iter().map(|word| Word::new(word)).collect();
        self.words.retain(|word| !word.is_empty());
        self.extra.clear();
        if self.words.len() > WORDS {
            self.extra.extend(self.words.drain(WORDS..));
        }
        self.time_bit = 0;
        let seconds = |time: i64| time.clamp(0, i64::from(u32::MAX)) as u32;
        self.time = question
            .time
            .as_ref()
            .map(|time| seconds(time.start)..seconds(time.end));
        if let Some(word) = &question.time_word
            && self.time.is_some()
        {
            self.time_bit = 1 << self.words.len();
            self.words.push(Word::new(word));
        }
        self.all = (1 << self.words.len()) - 1;
        self.kinds = if question.kinds.is_empty() {
            ALL
        } else {
            question.kinds.bits()
        };
        self.kind_word = question.kind_word.as_deref().map(Word::new);
        let namesakes = Kinds::of(&[Kind::App, Kind::Folder]).bits();
        self.kinds_shown = self.kinds
            | if self.kind_word.is_some() {
                namesakes
            } else {
                0
            };
        self.in_folder = question.folder.is_some();
        self.limit = question.limit.max(1);
        self.now = seconds(now);
    }

    fn carry(
        &mut self,
        index: &Index,
        near: Option<u32>,
        question: &Question,
        live: &(dyn Fn() -> bool + Sync),
    ) {
        if self.words.len() < 2 && !self.in_folder && near.is_none() {
            self.carried.clear();
            return;
        }
        let folder = question.folder.as_deref().map(|folder| {
            let keys = keys::keys_of(folder);
            (matching::signature(&keys), keys)
        });
        self.carried.resize(index.len(), 0);
        let need = folder
            .as_ref()
            .map(|(_, keys)| crate::sieve::Need::plain(keys));
        #[cfg(test)]
        let reference = self.reference;
        #[cfg(not(test))]
        let reference = false;
        // At least one word belongs to the entry. With only one word,
        // only the explicit folder and distance can come from ancestors.
        let words = if !reference && self.words.len() < 2 {
            &[][..]
        } else {
            &self.words[..]
        };
        if !reference && words.is_empty() && folder.is_none() {
            self.carried.fill(0);
            if let Some(id) = near {
                self.carried[id as usize] = NEAR;
            }
            return;
        }
        let own = |id: usize| {
            let bits = index.bits[id];
            let mut holds = if near == Some(id as u32) { NEAR } else { 0 };
            for (number, word) in words.iter().enumerate() {
                if word.possible(bits) && word.score(bits, index.name(id)) > 0 {
                    holds |= 1 << number;
                }
            }
            if let Some((mask, folder)) = &folder
                && bits & mask == *mask
                && index.name(id).is_called(folder)
            {
                holds |= IN_FOLDER;
            }
            holds
        };
        let crew = if index.len() > SHARED {
            &self.crew
        } else {
            &None
        };
        // A folder pass is sparser than a name pass. Take more rows at
        // once and spend fewer turns handing them to the other helpers.
        const FOLDER_STEP: usize = 4 * STEP;
        let steps = Mutex::new(self.carried.chunks_mut(FOLDER_STEP).enumerate());
        share(crew, &|| {
            while live() {
                let step = steps.lock().unwrap_or_else(PoisonError::into_inner).next();
                let Some((number, carried)) = step else {
                    return;
                };
                let first = number * FOLDER_STEP;
                carried.fill(0);
                #[cfg(test)]
                if reference {
                    for (offset, holds) in carried.iter_mut().enumerate() {
                        let id = first + offset;
                        if index.kind_number(id) == Kind::Folder as u8 {
                            *holds = own(id);
                        }
                    }
                    continue;
                }
                index.candidates(
                    first..first + carried.len(),
                    words,
                    need.as_ref(),
                    true,
                    |id| carried[id - first] = own(id),
                );
            }
        });
        if let Some(id) = near {
            self.carried[id as usize] |= NEAR;
        }
        #[cfg(test)]
        if self.reference {
            // Independent parent-first pass for comparison with the sparse walk.
            for id in 0..index.len() {
                if index.kind_number(id) == Kind::Folder as u8
                    && let Some(&around) = self.carried.get(index.parent[id] as usize)
                {
                    self.carried[id] |= around;
                }
            }
        }
    }

    /// Follow the ancestors of candidates only. A serial pass through every
    /// folder costs more than the rest of a rare multi-word search.
    #[inline]
    fn around(&self, index: &Index, parent: u32, part: &mut Part) -> u16 {
        if self.carried.is_empty() || parent == NONE {
            return 0;
        }
        #[cfg(test)]
        if self.reference {
            return self.carried[parent as usize];
        }
        if let Some((previous, known)) = part.previous_folder
            && previous == parent
        {
            return known;
        }
        let above = index.parent[parent as usize];
        let mut holds = self.carried[parent as usize];
        if let Some((previous, known)) = part.previous_above
            && previous == above
        {
            holds |= known;
        } else {
            let mut id = above;
            let mut higher = 0;
            while id != NONE {
                higher |= self.carried[id as usize];
                id = index.parent[id as usize];
            }
            part.previous_above = Some((above, higher));
            holds |= higher;
        }
        part.previous_folder = Some((parent, holds));
        holds
    }

    fn look(&self, index: &Index, range: Range<usize>, part: &mut Part) {
        // Each word may be satisfied by an ancestor except for the last
        // remaining word. Take the union here and score exact matches below.
        #[cfg(test)]
        let original = self.reference;
        #[cfg(not(test))]
        let original = false;
        if !original
            && self.carried.is_empty()
            && self.kinds == ALL
            && self.time.is_none()
            && let [word] = &self.words[..]
            && self.extra.is_empty()
        {
            let literal = word.literal();
            let bound = word.inside_bound();
            index.candidates(range, &self.words, None, false, |id| {
                let name = index.name(id);
                let kind = index.kind_number(id);
                // Most names for a single key match, but only names that
                // can still win a place in the list need an exact score.
                if let Some((key, ceiling)) = bound
                    && part.best.len() == self.limit
                    && name.away_from_start(key)
                    && index.original(id)
                    && let Some(Reverse((worst, _, _))) = part.best.peek()
                    && self.weigh(index, id, kind, index.parent[id], 0, ceiling) < *worst
                {
                    part.count(kind);
                    return;
                }
                let fit = match literal {
                    Some(key) => name.literal_score(key),
                    None => word.score(index.bits[id], name),
                };
                if fit != 0 {
                    let points = self.weigh(index, id, kind, index.parent[id], 0, fit);
                    part.add(
                        self.limit,
                        (points, index.time[id], Reverse(id as u32)),
                        kind,
                    );
                }
            });
            return;
        }
        let fits = |id: usize| self.kinds_shown >> index.kind_number(id) & 1 == 1;
        let bits = &index.bits[..];
        let judge = |id: usize| self.judge(index, id, part);
        if !original && !self.words.is_empty() && self.time_bit == 0 && self.extra.is_empty() {
            index.candidates(range, &self.words, None, false, |id| {
                if fits(id) {
                    self.judge(index, id, part);
                }
            });
            return;
        }
        match &self.words[..] {
            [] => match &self.time {
                Some(time) => sift(range, |id| time.contains(&index.time[id]) & fits(id), judge),
                None => sift(range, fits, judge),
            },
            [word] if self.time_bit == 0 => {
                sift(range, |id| word.possible(bits[id]) & fits(id), judge);
            }
            // One word at least has to be in the name itself.
            [one, other] if self.time_bit == 0 => {
                let possible = |bits: u64| one.possible(bits) | other.possible(bits);
                sift(range, |id| possible(bits[id]) & fits(id), judge);
            }
            _ => sift(range, fits, judge),
        }
    }

    /// Looks closely at one entry and keeps it when it fits.
    fn judge(&self, index: &Index, id: usize, part: &mut Part) {
        let kind = index.kind_number(id);
        let bits = index.bits[id];
        let mut points = 0;
        if self.kinds >> kind & 1 == 0 {
            points = self.namesake(index, id, kind, bits);
            if points == 0 {
                return;
            }
        }
        let in_time = self
            .time
            .as_ref()
            .is_none_or(|time| time.contains(&index.time[id]));
        if !in_time && self.time_bit == 0 {
            return;
        }
        let parent = index.parent[id];
        let holds = self.around(index, parent, part);
        if self.in_folder && holds & IN_FOLDER == 0 {
            return;
        }
        if !self.words.is_empty() {
            let Some(fit) = self.fit(index, id, bits, holds, in_time) else {
                return;
            };
            points = self.weigh(index, id, kind, parent, holds, fit);
        }
        part.add(
            self.limit,
            (points, index.time[id], Reverse(id as u32)),
            kind,
        );
    }

    /// Asking for "excel" alone means the program as well as its files.
    fn namesake(&self, index: &Index, id: usize, kind: u8, bits: u64) -> u32 {
        let least = match Kind::from_number(kind) {
            Some(Kind::App) => 500,
            Some(Kind::Folder) => 1000,
            _ => return 0,
        };
        match &self.kind_word {
            Some(word) if self.words.is_empty() && self.time.is_none() => {
                let points = word.score(bits, index.name(id));
                if points < least { 0 } else { points }
            }
            _ => 0,
        }
    }

    /// Mean points of the words, or None when one is missing.
    #[inline]
    fn fit(&self, index: &Index, id: usize, bits: u64, holds: u16, in_time: bool) -> Option<u32> {
        let mut possible = 0;
        for (number, word) in self.words.iter().enumerate() {
            if word.possible(bits) {
                possible |= 1 << number;
            }
        }
        let timely = if in_time { self.time_bit } else { 0 };
        let given = holds | timely;
        if (given | possible) & self.all != self.all {
            return None;
        }
        let name = index.name(id);
        let mut own = timely != 0;
        let mut sum = 0;
        for (number, word) in self.words.iter().enumerate() {
            let bit = 1 << number;
            let score = if possible & bit != 0 {
                word.score(bits, name)
            } else {
                0
            };
            if score > 0 {
                own = true;
                sum += score;
            } else if given & bit != 0 {
                sum += 150;
            } else {
                return None;
            }
        }
        if self.extra.is_empty() {
            return own.then(|| sum / self.words.len() as u32);
        }
        let mut sum = u64::from(sum);
        for word in &self.extra {
            let score = word.score(bits, name);
            if score != 0 {
                own = true;
                sum += u64::from(score);
                continue;
            }
            let mut parent = index.parent[id];
            loop {
                if parent == NONE {
                    return None;
                }
                let at = parent as usize;
                if word.score(index.bits[at], index.name(at)) != 0 {
                    sum += 150;
                    break;
                }
                parent = index.parent[at];
            }
        }
        own.then(|| (sum / (self.words.len() + self.extra.len()) as u64) as u32)
    }

    #[inline]
    fn weigh(&self, index: &Index, id: usize, kind: u8, parent: u32, holds: u16, fit: u32) -> u32 {
        // In the order of the kinds.
        const KINDS: [u32; Kind::ALL.len()] = [
            0, 90, 350, 25, 25, 15, 45, 45, 30, 45, 45, 45, 15, 5, 15, 20, 25, 0,
        ];
        let time = index.time[id];
        let fresh = freshness(self.now, time).0;
        let is_app = kind == Kind::App as u8;
        let far = if parent == NONE || is_app {
            0
        } else {
            index.distance(parent).min(12) * 12
        };
        let near = if holds & NEAR != 0 { 80 } else { 0 };
        let used = (index.used(id) * 120.0).min(400.0) as u32;
        // 200 keeps the distance from pushing a weak match below zero.
        200 + fit + KINDS[usize::from(kind)] + fresh + near + used - far
    }

    /// The name of the folder that a word calls, whole or up to a gap in it.
    pub(crate) fn folder_called(
        &self,
        index: &Index,
        word: &str,
        live: &(dyn Fn() -> bool + Sync),
    ) -> Option<String> {
        let mut recent = self.folders.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, known)) = recent.iter().rev().find(|(key, _)| key == word) {
            return known.clone();
        }
        let called = keys::keys_of(word);
        if called.len() < 2 {
            return None;
        }
        let mask = matching::signature(&called);
        let need = crate::sieve::Need::plain(&called);
        let next = AtomicUsize::new(0);
        let best = Mutex::new(None);
        share(&self.crew, &|| {
            let mut local = None;
            while live() {
                let begin = next.fetch_add(STEP, Ordering::Relaxed);
                if begin >= index.len() {
                    break;
                }
                let range = begin..(begin + STEP).min(index.len());
                index.candidates(range, &[], Some(&need), true, |id| {
                    if index.bits[id] & mask != mask {
                        return;
                    }
                    let name = index.name(id);
                    let whole = name.is_called(&called);
                    let rest = name
                        .keys()
                        .strip_prefix(&called[..])
                        .and_then(<[u8]>::first);
                    // Half a word would jump from folder to folder while it is typed.
                    if whole || rest.is_some_and(|&key| keys::is_gap(key)) {
                        let far = Reverse(index.distance(id as u32));
                        local = local.max(Some((whole, far, Reverse(id as u32))));
                    }
                });
            }
            if local.is_some() {
                let mut best = best.lock().unwrap_or_else(PoisonError::into_inner);
                *best = (*best).max(local);
            }
        });
        if !live() {
            return None;
        }
        let folder = best
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
            .map(|(_, _, Reverse(id))| String::from_utf16_lossy(&index.shown(id)));
        if self.version.is_some() && word.len() <= 256 {
            if recent.len() == 128 {
                recent.pop_front();
            }
            recent.push_back((word.to_owned(), folder.clone()));
        }
        folder
    }
}

impl Index {
    pub(crate) fn hit(&self, id: u32, points: u32) -> Hit {
        let kind = self.kind(id);
        let at = id as usize;
        let has_size = !matches!(kind, Kind::Folder | Kind::App);
        Hit {
            name: OsString::from_wide(&self.shown(id)),
            path: PathBuf::from(OsString::from_wide(&self.path(id))),
            kind,
            size: if has_size {
                unpack_size(self.size[at])
            } else {
                0
            },
            modified: i64::from(self.time[at]),
            points,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Ask, Commands, finder::answer, local_now};

    #[test]
    fn repeated_questions_expire_when_rank_or_contents_change() {
        let mut index = Index::new();
        let wide = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        let root = index.put_root(&["docs"], &wide(r"C:\docs"), 0);
        let id = index.put(root, &wide("greenhouse.txt"), false, 1, 100).0;
        let question = Question {
            words: vec!["greenhouse".into()],
            limit: 1,
            ..Default::default()
        };
        let mut search = Search::default();
        search.on_version(1);
        let old = search
            .run(&index, None, &question, 86_499, &|| true)
            .unwrap();
        let new = search
            .run(&index, None, &question, 86_500, &|| true)
            .unwrap();
        assert_eq!(old.best[0].1 - new.best[0].1, 15);
        assert!(
            search
                .run(&index, None, &question, 86_500, &|| false)
                .is_none()
        );
        index.remove(id);
        search.on_version(2);
        assert_eq!(
            search
                .run(&index, None, &question, 86_500, &|| true)
                .unwrap()
                .total,
            0
        );
    }

    #[test]
    fn words_beyond_the_folder_mask_still_count() {
        let mut index = Index::new();
        let wide = |name: &str| name.encode_utf16().collect::<Vec<_>>();
        let root = index.put_root(&["samples"], &wide(r"C:\samples"), 0);
        index.put(root, &wide("온실.txt"), false, 1, 1);
        let mut search = Search::default();
        let mut question = Question {
            words: vec!["samples".into(); 25],
            ..Default::default()
        };
        question.words.push("온실".into());
        assert_eq!(
            search
                .run(&index, None, &question, 0, &|| true)
                .unwrap()
                .total,
            1
        );
        question.words.push("바닷가".into());
        assert_eq!(
            search
                .run(&index, None, &question, 0, &|| true)
                .unwrap()
                .total,
            0
        );
    }

    #[test]
    fn hundreds_of_lines_keep_the_same_answers_and_order() {
        let mut index = Index::new();
        let wide = |name: &str| name.encode_utf16().collect::<Vec<_>>();
        let root = index.put_root(&["문서", "Documents"], &wide(r"C:\Docs"), 0);
        let folders = [
            "온실", "실험 1", "Photos", "자료", "한글", "a", "archive", "x", "Report", "바다",
            "단풍", "사과", "장미", "열매", "종이", "봄",
        ];
        let names = [
            "가나다",
            "a",
            "A.b",
            "a-apple",
            "x",
            "zzA",
            "토마토",
            "ㅅㅈ",
            "열매 사진",
            "2026",
            "끝",
            "abc",
            "가을",
            "α",
        ];
        for folder in folders {
            let parent = index.put(root, &wide(folder), true, 0, 1).0;
            for name in names {
                for suffix in ["", ".jpg", ".docx", " 2026.txt", " A.b.c"] {
                    index.put(parent, &wide(&format!("{name}{suffix}")), false, 100, 1);
                }
            }
        }
        index.put_app(root, &["a", "알파", "app"], &wide("open"));
        let removed = index.put(root, &wide("deleted Apple"), false, 1, 1).0;
        index.remove(removed);
        let renamed = index.put(root, &wide("apple ㅅㅈ"), false, 1, 1).0;
        index.rename(renamed, &wide("orchid.txt"));
        let mut before = Search {
            reference: true,
            ..Search::default()
        };
        let mut after = Search::default();
        let commands = Commands::default();
        let mut samples = vec![
            "".to_owned(),
            "지난주 온실 사진".into(),
            "오늘".into(),
            "3840 / 2.4".into(),
        ];
        let letters = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789ㄱㄴㄷㅅㅈㅌㅎㅏㅑㅗㅜ.-_";
        for letter in letters.chars() {
            for other in ["", " 사진", " 온실", " 문서", "x", "ㅅ"] {
                samples.push(format!("{letter}{other}"));
            }
        }
        for (number, text) in samples.iter().enumerate() {
            let ask = Ask {
                text: text.clone(),
                now: local_now(),
                near: (number % 4 == 1).then(|| PathBuf::from(r"C:\Docs")),
                limit: [1, 7, 60][number % 3],
            };
            let old = answer(&index, &mut before, &commands, &ask, &|| true).unwrap();
            let new = answer(&index, &mut after, &commands, &ask, &|| true).unwrap();
            assert_eq!(
                (new.line, new.total, new.kinds, new.hits),
                (old.line, old.total, old.kinds, old.hits),
                "{text}"
            );
        }
        assert!(samples.len() > 400);
    }
}
