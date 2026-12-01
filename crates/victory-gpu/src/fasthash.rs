//! A hasher for the maps the recording threads look up for every draw
//! (`VICTORY_FAST_HASH=1`): the multiply-and-rotate step of rustc's hasher,
//! with its last rotation (rustc-hash 2) so that the bucket bits are not
//! the low bits of aligned addresses, instead of the standard map's
//! SipHash (8 ms a frame of the recording threads in `core::hash::sip`,
//! profile of 29/11). The keys are addresses and counts the layer chooses,
//! not a stranger's. The maps' answers do not depend on their hasher; only
//! their order of iteration does, which the standard hasher already makes
//! different in every process.
//!
//! The switch is read when a map is made: a map keeps the hasher it was
//! made with.

use std::collections::hash_map::{DefaultHasher, RandomState};
use std::hash::BuildHasher;

/// Whether maps made from now on take the fast hasher.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("VICTORY_FAST_HASH").is_ok_and(|v| v == "1");
        if on {
            tracing::info!("the recording threads' per-draw maps hash with a multiply-and-rotate (VICTORY_FAST_HASH=1)");
        }
        on
    })
}

/// The hasher a map is made with: the standard one, or the fast one.
#[derive(Clone)]
pub(crate) enum Build {
    Sip(RandomState),
    Fast,
}

impl Default for Build {
    fn default() -> Self {
        if on() { Build::Fast } else { Build::Sip(RandomState::new()) }
    }
}

impl BuildHasher for Build {
    type Hasher = Hasher;
    fn build_hasher(&self) -> Hasher {
        match self {
            Build::Sip(state) => Hasher::Sip(state.build_hasher()),
            Build::Fast => Hasher::Fast(0),
        }
    }
}

pub(crate) enum Hasher {
    Sip(DefaultHasher),
    Fast(u64),
}

const K: u64 = 0xf135_7aea_2e62_a9c5;

impl Hasher {
    #[inline]
    fn word(&mut self, v: u64) {
        match self {
            Hasher::Sip(h) => std::hash::Hasher::write_u64(h, v),
            Hasher::Fast(h) => *h = h.wrapping_add(v).wrapping_mul(K),
        }
    }
}

impl std::hash::Hasher for Hasher {
    fn write(&mut self, bytes: &[u8]) {
        if let Hasher::Sip(h) = self {
            h.write(bytes);
            return;
        }
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.word(u64::from_le_bytes(word));
        }
    }
    #[inline]
    fn write_u8(&mut self, v: u8) {
        match self {
            Hasher::Sip(h) => h.write_u8(v),
            _ => self.word(u64::from(v)),
        }
    }
    #[inline]
    fn write_u16(&mut self, v: u16) {
        match self {
            Hasher::Sip(h) => h.write_u16(v),
            _ => self.word(u64::from(v)),
        }
    }
    #[inline]
    fn write_u32(&mut self, v: u32) {
        match self {
            Hasher::Sip(h) => h.write_u32(v),
            _ => self.word(u64::from(v)),
        }
    }
    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.word(v);
    }
    #[inline]
    fn write_usize(&mut self, v: usize) {
        match self {
            Hasher::Sip(h) => h.write_usize(v),
            _ => self.word(v as u64),
        }
    }
    #[inline]
    fn finish(&self) -> u64 {
        match self {
            Hasher::Sip(h) => h.finish(),
            // (rustc-hash 2: the product's well-mixed high bits brought
            // down to where the map takes its bucket.)
            Hasher::Fast(h) => h.rotate_left(26),
        }
    }
}

/// A map hashed as [`on`] said when it was made.
pub(crate) type Map<K, V> = std::collections::HashMap<K, V, Build>;
/// A set hashed as [`on`] said when it was made.
pub(crate) type Set<K> = std::collections::HashSet<K, Build>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, Hash, Hasher as _};

    /// Aligned addresses spread over the low bits the map buckets by.
    #[test]
    fn aligned_keys_spread_over_low_bits() {
        let mut seen = std::collections::HashSet::new();
        for i in 0..4096u64 {
            let mut h = Build::Fast.build_hasher();
            (0x7ff0_0000_0000usize + (i as usize) * 4096, 256usize, 64usize).hash(&mut h);
            seen.insert(h.finish() & 0xfff);
        }
        assert!(seen.len() > 2400, "{} distinct low-bit buckets of 4096", seen.len());
    }

    /// Both hashers make maps with the same answers.
    #[test]
    fn maps_answer_alike() {
        let mut fast: Map<(usize, usize), u64> = Map::with_hasher(Build::Fast);
        let mut sip: Map<(usize, usize), u64> = Map::with_hasher(Build::Sip(RandomState::new()));
        for i in 0..1000usize {
            fast.insert((i * 256, i), i as u64);
            sip.insert((i * 256, i), i as u64);
        }
        for i in 0..1100usize {
            assert_eq!(fast.get(&(i * 256, i)), sip.get(&(i * 256, i)));
        }
    }
}
