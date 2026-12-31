//! Folders waiting for permission. Keep them with the journal position so
//! advancing past a failed listing never cancels the debt.

use crate::{
    folders::Plan,
    index::Wide,
    journal::{self, Mark},
};
use std::collections::BTreeSet;

const PREFIX: &[u8] = b"RetryV1\0";
const LIMIT: usize = 1024;
const UNITS: usize = 256 * 1024;

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(crate) struct Owed {
    paths: BTreeSet<Wide>,
    units: usize,
    /// On overflow remember the containing root. Sharing a bit only adds work.
    roots: u64,
}

fn bit(number: usize) -> u64 {
    1 << (number % 64)
}

impl Owed {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.roots == 0
    }

    pub fn len(&self) -> usize {
        self.paths.len() + self.roots.count_ones() as usize
    }

    pub fn contains(&self, plan: &Plan, path: &[u16]) -> bool {
        self.paths.contains(path)
            || self.roots != 0 && plan.root_of(path).is_some_and(|n| self.roots & bit(n) != 0)
    }

    pub fn add(&mut self, plan: &Plan, path: Wide) {
        if self.contains(plan, &path) {
            return;
        }
        if self.paths.len() < LIMIT && self.units + path.len() <= UNITS {
            self.units += path.len();
            self.paths.insert(path);
        } else if let Some(root) = plan.root_of(&path) {
            self.roots |= bit(root);
            self.paths.retain(|path| plan.root_of(path) != Some(root));
            self.units = self.paths.iter().map(Vec::len).sum();
        }
    }

    pub fn into_paths(self, plan: &Plan) -> BTreeSet<Wide> {
        let mut paths = self.paths;
        for (n, root) in plan.roots.iter().enumerate() {
            if self.roots & bit(n) != 0 {
                paths.insert(root.clone());
            }
        }
        paths
    }

    pub fn write(&self, plan: &Plan, lost: u64, marks: &[Mark]) -> Vec<u8> {
        let mut bytes = Vec::new();
        if !self.is_empty() {
            bytes.extend(PREFIX);
            bytes.extend(self.roots.to_le_bytes());
            bytes.extend((self.paths.len() as u32).to_le_bytes());
            for path in &self.paths {
                bytes.extend((path.len() as u32).to_le_bytes());
                bytes.extend(path.iter().flat_map(|unit| unit.to_le_bytes()));
            }
        }
        bytes.extend(journal::write(plan.number(), lost, marks));
        bytes
    }

    pub fn read(plan: &Plan, bytes: &[u8]) -> Option<(u64, Vec<Mark>, Self)> {
        fn take<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
            rest.split_off(..N)?.try_into().ok()
        }
        let mut owed = Self::default();
        let mut rest = bytes;
        if let Some(after) = rest.strip_prefix(PREFIX) {
            rest = after;
            owed.roots = u64::from_le_bytes(take(&mut rest)?);
            let count = u32::from_le_bytes(take(&mut rest)?) as usize;
            if count > LIMIT {
                return None;
            }
            for _ in 0..count {
                let length = u32::from_le_bytes(take(&mut rest)?) as usize;
                owed.units += length;
                if owed.units > UNITS {
                    return None;
                }
                let path: Wide = rest
                    .split_off(..length * 2)?
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&two| u16::from_le_bytes(two))
                    .collect();
                if !plan.holds(&path)
                    || path.contains(&0)
                    || path.contains(&47)
                    || path
                        .split(|&unit| unit == 92)
                        .any(|part| part == [46] || part == [46, 46])
                {
                    return None;
                }
                owed.paths.insert(path);
            }
        }
        if !rest.starts_with(&plan.number().to_le_bytes()) {
            return None;
        }
        let (lost, marks) = journal::read(plan.number(), rest);
        Some((lost, marks, owed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rules;

    #[test]
    fn overflow_revisits_only_the_affected_root() {
        let wide = |name: &str| name.encode_utf16().collect::<Wide>();
        let plan = Plan {
            profiles: None,
            roots: vec![wide("C:\\field"), wide("C:\\other")],
            rules: Rules::default(),
        };
        let mut owed = Owed::default();
        owed.add(&plan, wide("C:\\other\\saved"));
        for n in 0..=LIMIT {
            owed.add(&plan, wide(&format!("C:\\field\\{n}")));
        }
        let bytes = owed.write(&plan, 1, &[]);
        assert!(Owed::read(&plan, &bytes[..12]).is_none());
        let (lost, _, restored) = Owed::read(&plan, &bytes).unwrap();
        assert_eq!(lost, 1);
        assert_eq!(
            restored.into_paths(&plan),
            BTreeSet::from([wide("C:\\field"), wide("C:\\other\\saved")])
        );
    }
}
