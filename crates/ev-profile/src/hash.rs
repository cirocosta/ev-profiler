//! A fast hash for integer keys, seeded per table. Interning looks up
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
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(word));
        }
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
