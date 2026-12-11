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
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            self.add(u64::from_le_bytes(c.try_into().expect("8 bytes")));
        }
        for &b in chunks.remainder() {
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

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;
pub type FastSet<K> = HashSet<K, BuildHasherDefault<FxHasher>>;

#[cfg(test)]
mod tests {
    use super::*;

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
            use std::hash::{BuildHasher, Hash};
            let mut h = BuildHasherDefault::<FxHasher>::default().build_hasher();
            k.hash(&mut h);
            h.finish()
        };
        assert_ne!(hash((0, 1)), hash((1, 0)));
    }
}

