//! Transposed name signatures. One load of a row tests 64 names.
//! A collision costs a comparison, never an answer.

use crate::{
    column::Column,
    index::Index,
    keys::{NEXT_NAME, is_gap, is_lead, is_vowel},
    kind::Kind,
    matching::{Word, starts_unit},
};
use std::ops::Range;

pub(crate) const BLOCK: usize = 1024;
const LANES: usize = BLOCK / 64;
const ALIVE: usize = 0;
const FOLDER: usize = 1;
const ORIGINAL: usize = 2;
pub(crate) const HIDDEN: usize = 18;
pub(crate) const AWAY: usize = 19;
const PAIRS: usize = 128;
const PLANES: usize = PAIRS + 256;
const STRIDE: usize = LANES * PLANES;

pub(crate) fn size(count: usize) -> usize {
    count.div_ceil(BLOCK) * STRIDE
}

// Upper case bytes stand for Korean initials. The ending of a syllable is
// never an initial and is only tested through its pairs.
pub(crate) fn single(key: u8) -> Option<usize> {
    match key {
        1..=14 => Some(2 + usize::from(key)),
        32..=126 => Some(usize::from(key)),
        _ => None,
    }
}

fn pair(first: u8, second: u8, initial: bool) -> usize {
    let both = u32::from(initial) << 16 | u32::from(first) << 8 | u32::from(second);
    PAIRS + (both.wrapping_mul(0x9e37_79b1) >> 24) as usize
}

fn features(keys: &[u8], mut mark: impl FnMut(usize)) {
    let (mut previous, mut lead) = (0, 0);
    for (at, &key) in keys.iter().enumerate() {
        if key == NEXT_NAME {
            (previous, lead) = (0, 0);
            continue;
        }
        let begins = starts_unit(keys, at);
        if (!is_lead(key) || begins)
            && let Some(row) = single(key)
        {
            mark(row);
        }
        if is_gap(key) {
            continue;
        }
        if previous != 0 {
            mark(pair(previous, key, false));
        }
        previous = key;
        if begins {
            if lead != 0 {
                mark(pair(lead, key, true));
            }
            lead = key;
        } else if !is_lead(key) && !is_vowel(key) {
            lead = 0;
        }
    }
}

pub(crate) fn enter(rows: &mut Column<u64>, id: usize, keys: &[u8], kind: Kind, original: bool) {
    let base = id / BLOCK * STRIDE + id % BLOCK / 64;
    if rows.len() < size(id + 1) {
        // Keep an empty block on the stack small even on the helper threads.
        for _ in 0..PLANES {
            rows.extend(&[0; LANES]);
        }
    }
    let bit = 1 << (id % 64);
    let mut mark = |row| {
        let at = base + row * LANES;
        rows.set(at, rows[at] | bit);
    };
    mark(ALIVE);
    if original && keys.len() <= usize::from(u16::MAX) {
        mark(ORIGINAL);
    }
    if kind == Kind::Folder {
        mark(FOLDER);
    }
    features(keys, mark);
}

pub(crate) fn leave(rows: &mut Column<u64>, id: usize) {
    let base = id / BLOCK * STRIDE + id % BLOCK / 64;
    let keep = !(1 << (id % 64));
    // A rename can leave the old keys as harmless false positives.
    // Touch only the first page rather than privatizing the whole block.
    for row in [ALIVE, FOLDER, ORIGINAL, HIDDEN, AWAY] {
        let at = base + row * LANES;
        rows.set(at, rows[at] & keep);
    }
}

#[derive(Default)]
pub(crate) struct Need {
    ways: Vec<Vec<usize>>,
}

impl Need {
    pub fn plain(keys: &[u8]) -> Self {
        let mut need = Self::default();
        need.spelling(keys);
        need
    }

    pub fn spelling(&mut self, keys: &[u8]) {
        let mut rows = Vec::new();
        let mut previous = 0;
        for &key in keys {
            if is_gap(key) {
                continue;
            }
            if previous != 0 {
                rows.push(pair(previous, key, false));
            }
            // A literal Korean consonant can also be a syllable ending.
            if !is_lead(key)
                && let Some(row) = single(key)
            {
                rows.push(row);
            }
            previous = key;
        }
        if keys.len() == 1 && is_gap(keys[0]) {
            rows.extend(single(keys[0]));
        }
        self.add(rows);
    }

    pub fn initials(&mut self, groups: impl Iterator<Item = Option<u8>>) {
        let mut rows = Vec::new();
        let mut previous = None;
        for current in groups {
            if let Some(key) = current {
                rows.extend(single(key));
                if let Some(before) = previous {
                    rows.push(pair(before, key, true));
                }
            }
            previous = current;
        }
        self.add(rows);
    }

    fn add(&mut self, mut rows: Vec<usize>) {
        rows.sort_unstable();
        rows.dedup();
        // The first few distinct pairs usually settle the matter.
        rows.reverse();
        rows.truncate(6);
        self.ways.push(rows);
    }

    fn include(&self, block: &[u64], mask: &mut [u64; LANES]) {
        for way in &self.ways {
            let mut covered = [u64::MAX; LANES];
            for &row in way {
                let start = row * LANES;
                for (bits, &names) in covered.iter_mut().zip(&block[start..start + LANES]) {
                    *bits &= names;
                }
            }
            for (bits, some) in mask.iter_mut().zip(covered) {
                *bits |= some;
            }
        }
    }
}

impl Index {
    /// Single-key rows are exact until this name changes. Older snapshots
    /// leave this bit clear and take the full comparison path.
    #[inline]
    pub fn original(&self, id: usize) -> bool {
        let lane = id / BLOCK * STRIDE + ORIGINAL * LANES + id % BLOCK / 64;
        self.rows[lane] & (1 << (id % 64)) != 0
    }

    /// The caller takes whole blocks, except for the last one.
    pub fn candidates(
        &self,
        range: Range<usize>,
        words: &[Word],
        extra: Option<&Need>,
        folders: bool,
        mut show: impl FnMut(usize),
    ) {
        debug_assert!(range.start.is_multiple_of(BLOCK));
        debug_assert!(range.end == self.len() || range.end.is_multiple_of(BLOCK));
        let which = if folders { FOLDER } else { ALIVE };
        for first in range.step_by(BLOCK) {
            let base = first / BLOCK * STRIDE;
            let block = &self.rows[base..base + STRIDE];
            let mut mask = [0u64; LANES];
            if words.is_empty() && extra.is_none() {
                mask.fill(u64::MAX);
            } else {
                for word in words {
                    word.need.include(block, &mut mask);
                }
                if let Some(extra) = extra {
                    extra.include(block, &mut mask);
                }
            }
            for (lane, bits) in mask.into_iter().enumerate() {
                let mut bits = bits & block[which * LANES + lane];
                while bits != 0 {
                    let id = first + lane * 64 + bits.trailing_zeros() as usize;
                    if id < self.len() {
                        show(id);
                    }
                    bits &= bits - 1;
                }
            }
        }
    }
}
