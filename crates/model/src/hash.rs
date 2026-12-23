//! A fast hash for ids and names, seeded per table. Interning looks up
//! one key per frame of every sample, so the default hasher's cost shows.
//! The seed keeps a crafted file from choosing its collisions.

use std::hash::{BuildHasher, Hasher, RandomState};

#[derive(Clone)]
pub(crate) struct Seeded {
    add: u64,
    mul: u64,
}

impl Seeded {
    pub fn new() -> Self {
        let random = RandomState::new();
        Self {
            add: random.hash_one(0u8),
            mul: random.hash_one(1u8) | 1,
        }
    }
}

impl BuildHasher for Seeded {
    type Hasher = Fold;

    fn build_hasher(&self) -> Fold {
        Fold {
            add: self.add,
            mul: self.mul,
            value: 0,
        }
    }
}

pub(crate) struct Fold {
    add: u64,
    mul: u64,
    value: u64,
}

impl Hasher for Fold {
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks();
        for word in words {
            self.write_u64(u64::from_le_bytes(*word));
        }
        // the last word is at most seven bytes and, above them, how
        // many: the zeros that fill it are not in the name.
        let tail = rest
            .iter()
            .rfold(rest.len() as u64, |tail, &byte| tail << 8 | u64::from(byte));
        self.write_u64(tail);
    }

    fn write_u8(&mut self, n: u8) {
        self.write_u64(n.into());
    }

    fn write_u64(&mut self, n: u64) {
        self.value = self.finish() ^ n;
    }

    // the high half of the product carries the mixing. fold it down.
    #[allow(clippy::cast_possible_truncation)]
    fn finish(&self) -> u64 {
        let product = u128::from(self.value ^ self.add) * u128::from(self.mul);
        (product as u64) ^ ((product >> 64) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_differ_in_the_zeros_at_their_end_differ() {
        let seeded = Seeded::new();
        let mut hashes: Vec<u64> = (0..=24)
            .map(|zeros| seeded.hash_one(format!("name{}", "\0".repeat(zeros))))
            .collect();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), 25);
    }
}
