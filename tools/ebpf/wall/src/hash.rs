//! A fast hash for numbers. Every event looks up its thread and its
//! stack, and the hash of the standard library took most of that time. It
//! protects from keys that are chosen to collide, and these are addresses
//! in programs that the user records.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

pub type Map<K, V> = HashMap<K, V, BuildHasherDefault<Fold>>;

#[derive(Default)]
pub struct Fold(u64);

impl Hasher for Fold {
    fn write(&mut self, bytes: &[u8]) {
        // a slice of numbers comes as its bytes.
        let (words, rest) = bytes.as_chunks();
        for word in words {
            self.write_u64(u64::from_ne_bytes(*word));
        }
        for &byte in rest {
            self.write_u64(byte.into());
        }
    }

    fn write_u32(&mut self, n: u32) {
        self.write_u64(n.into());
    }

    fn write_u64(&mut self, n: u64) {
        // both halves of the product, so that every bit of `n` has a part
        // in the low and the high ones, which the table uses.
        let wide = u128::from(self.0 ^ n ^ 0x243f_6a88_85a3_08d3) * 0x9e37_79b9_7f4a_7c15;
        self.0 = wide as u64 ^ (wide >> 64) as u64;
    }

    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, BuildHasherDefault};

    #[test]
    fn addresses_spread_over_the_ends_that_a_table_uses() {
        // stacks that differ in one frame by a few instructions.
        let hash = BuildHasherDefault::<Fold>::default();
        let hashes: Vec<u64> = (0..4096u64)
            .map(|i| hash.hash_one([0xffff_8000_8012_3450, 0xaaaa_0000_1000 + 4 * i, 0x40_0000]))
            .collect();
        for part in [|hash: u64| hash & 0xfff, |hash: u64| hash >> 52] {
            let mut seen = [0u32; 4096];
            for &hash in &hashes {
                seen[part(hash) as usize] += 1;
            }
            let (used, most) = (seen.iter().filter(|&&n| n > 0).count(), seen.iter().max());
            // by chance it would be 2,589 of them, and 6 or 7 in one.
            assert!(
                used > 2300 && most < Some(&12),
                "{used} used, {most:?} in one"
            );
        }
    }
}
