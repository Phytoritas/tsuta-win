//! Two bits next to the search rows keep Trellis' directory rules intact.

use crate::{
    index::Index,
    sieve::{AWAY, BLOCK, HIDDEN},
};

impl Index {
    fn flag(&self, id: usize, flag: usize) -> (usize, u64) {
        let block = crate::sieve::size(id / BLOCK * BLOCK);
        (
            block + flag * (BLOCK / 64) + (id % BLOCK) / 64,
            1 << (id % 64),
        )
    }

    pub fn hidden(&self, id: usize) -> bool {
        let (row, bit) = self.flag(id, HIDDEN);
        self.rows[row] & bit != 0
    }

    pub fn away(&self, id: usize) -> bool {
        let (row, bit) = self.flag(id, AWAY);
        self.rows[row] & bit != 0
    }

    pub fn visibility(&mut self, id: usize, hidden: bool, away: bool) {
        for (flag, value) in [(HIDDEN, hidden), (AWAY, away)] {
            let (row, bit) = self.flag(id, flag);
            let was = self.rows[row];
            let now = if value { was | bit } else { was & !bit };
            self.rows.set(row, now);
            self.altered += u64::from(was != now);
        }
    }
}
