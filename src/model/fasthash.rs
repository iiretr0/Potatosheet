//! A fast hasher for the maps keyed by cells (the algorithm the Rust
//! compiler uses for its own tables). The standard hasher resists
//! deliberate collisions, which cell coordinates never need, at several
//! times the cost; cell lookups are most of what recalculation does.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

#[derive(Default, Clone, Copy)]
pub struct FxHasher {
    hash: u64,
}

impl FxHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for c in chunks {
            self.add(u64::from_le_bytes(*c));
        }
        for &b in rest {
            self.add(u64::from(b));
        }
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add(u64::from(i));
    }

    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.add(u64::from(i));
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add(u64::from(i));
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

/// Hashes one packed `u64` (a cell's sheet, column and row in one word).
/// The low bits of a plain multiplicative hash only depend on the low bits
/// of the key, and a table picks its slot from them, so cells in the same
/// row of different columns would all collide: the finaliser folds the
/// high bits down first.
#[derive(Default, Clone, Copy)]
pub struct WordHasher {
    hash: u64,
}

impl Hasher for WordHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.hash = (self.hash.rotate_left(5) ^ u64::from(b)).wrapping_mul(SEED);
        }
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.hash = i;
    }

    #[inline]
    fn finish(&self) -> u64 {
        let mut h = self.hash;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        h ^ (h >> 33)
    }
}

/// A map keyed by a packed cell (`u64`).
pub type WordMap<V> = HashMap<u64, V, BuildHasherDefault<WordHasher>>;

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;
pub type FastSet<K> = HashSet<K, BuildHasherDefault<FxHasher>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_keys_spread_over_low_bits() {
        use std::hash::BuildHasher;
        let b = BuildHasherDefault::<WordHasher>::default();
        // Same row, different columns: the low bits (a table's slot) differ.
        let slots: std::collections::HashSet<u64> = (0..64u64).map(|c| b.hash_one((c << 20) | 7) & 0xFF).collect();
        assert!(slots.len() > 40, "{}", slots.len());
    }

    #[test]
    fn spreads_neighbouring_cells() {
        let mut m: FastMap<(u32, u32), u32> = FastMap::default();
        for r in 0..1000 {
            for c in 0..10 {
                m.insert((c, r), c + r);
            }
        }
        assert_eq!(m.len(), 10_000);
        assert_eq!(m[&(7, 999)], 1006);
        let hash = |k: (u32, u32)| {
            use std::hash::BuildHasher;
            BuildHasherDefault::<FxHasher>::default().hash_one(k)
        };
        assert_ne!(hash((0, 1)), hash((1, 0)));
    }
}

