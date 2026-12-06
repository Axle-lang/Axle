//! The hasher every `HashMap` in this runtime is built on — one for the
//! crate, and not `std`'s default. `RandomState` costs an OS entropy read and
//! a `Once` at the first map, then SipHash per probe; and `RandomState::new`
//! reaches `std::sys::random::hashmap_random_keys`, a **link edge** followed
//! in every program.
//!
//! **What that forfeits, and the condition on using it.** A per-process seed
//! is what stops an adversary choosing keys that all land in one bucket.
//! [`FxBuildHasher`] has none, which is sound here **only because no map is
//! keyed on data an adversary supplies**: the keys are a dense monotonic
//! handle, a heap address this process minted, and a class name fixed at
//! compile time. A map keyed on anything a program's *input* reaches must not
//! use it — check before adding one, not after.
//!
//! The compiled language's own `HashMap` is separate: `hash_key` seeds from
//! `emit_hash_seed_init`, held by `check_hash_seed_before_use.sh`.

use core::hash::{BuildHasherDefault, Hasher};

/// FxHash-style hasher: one rotate-xor-multiply round per word.
///
/// The byte fallback folds one byte per round, so it suits short byte slices;
/// the word paths above take every integer key the crate hashes.
#[derive(Default)]
pub(crate) struct FxI64Hasher {
    accumulator: u64,
}

/// Odd 64-bit multiplier spreading a word's low bits across the whole word —
/// `rustc`'s own `FxHasher` constant.
const K: u64 = 0x51_7c_c1_b7_27_22_0a_95;

/// How far [`Hasher::finish`] folds the accumulator's high half down.
///
/// A hash table picks a bucket with the hash's **low** bits and its control
/// byte with the top ones. Multiplying by an odd constant carries entropy
/// upwards only: `k * 2^n` stays a multiple of `2^n`, so a key that is an
/// aligned address keeps its zero low bits all the way to the bucket index,
/// and every monitor in the `synchronized` registry would start its probe at
/// the same bucket — a scan, at the cap the module header sets. Folding the
/// half the multiply did fill onto the half it did not is what gives the low
/// bits something to say. The top half is left as it was, so the control
/// byte keeps the entropy it already had.
const FINISH_FOLD: u32 = 32;

impl Hasher for FxI64Hasher {
    fn finish(&self) -> u64 {
        self.accumulator ^ (self.accumulator >> FINISH_FOLD)
    }

    fn write_u64(&mut self, i: u64) {
        self.accumulator = (self.accumulator.rotate_left(5) ^ i).wrapping_mul(K);
    }

    fn write_i64(&mut self, i: i64) {
        self.write_u64(i as u64);
    }

    /// A pointer-sized key — a lock address — in one round, not the eight
    /// the byte fallback would take.
    fn write_usize(&mut self, i: usize) {
        self.write_u64(i as u64);
    }

    fn write_u32(&mut self, i: u32) {
        self.write_u64(u64::from(i));
    }

    fn write_i32(&mut self, i: i32) {
        self.write_u64(i as u64);
    }

    fn write_u16(&mut self, i: u16) {
        self.write_u64(u64::from(i));
    }

    fn write_u8(&mut self, i: u8) {
        self.write_u64(u64::from(i));
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }
}

/// The `BuildHasher` every map here is constructed with. Stateless, so a map
/// is `HashMap::default()` — no seeding, no `Once`.
pub(crate) type FxBuildHasher = BuildHasherDefault<FxI64Hasher>;

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::hash::Hash;

    use super::*;

    /// A small integer key takes the one-round path a `u64` takes, not the byte
    /// fallback: the same value hashes the same at every width.
    #[test]
    fn test_small_unsigned_keys_hash_like_the_same_u64() {
        assert_eq!(hash_of(&7u8), hash_of(&7u64));
        assert_eq!(hash_of(&7u16), hash_of(&7u64));
        assert_eq!(hash_of(&7u32), hash_of(&7u64));
        assert_eq!(hash_of(&0xDEAD_BEEFu32), hash_of(&0xDEAD_BEEFu64));
    }

    fn hash_of<T: Hash>(value: &T) -> u64 {
        let mut hasher = FxI64Hasher::default();
        value.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn test_distinct_keys_of_each_shape_hash_apart() {
        assert_ne!(hash_of(&1i64), hash_of(&2i64));
        assert_ne!(hash_of(&1usize), hash_of(&2usize));
        assert_ne!(hash_of(&"IOException"), hash_of(&"IllegalStateException"));
    }

    /// The seedless property, stated so its removal is deliberate — it is
    /// what makes the map cheap and what the header warns about.
    #[test]
    fn test_the_hasher_carries_no_per_process_seed() {
        assert_eq!(hash_of(&7i64), hash_of(&7i64));
        assert_eq!(hash_of(&"Exception"), hash_of(&"Exception"));
    }

    /// A pointer-sized key takes one round, not the byte fallback — a silent
    /// switch to the fallback is a regression nothing else would notice.
    #[test]
    fn test_a_word_key_does_not_take_the_byte_fallback() {
        let mut word = FxI64Hasher::default();
        word.write_usize(0x0102_0304_0506_0708);
        let mut bytes = FxI64Hasher::default();
        bytes.write(&0x0102_0304_0506_0708u64.to_ne_bytes());
        assert_ne!(word.finish(), bytes.finish());
    }

    /// Aligned pointer keys must reach different buckets. A hash table picks
    /// the bucket with the hash's low bits, and a heap address has zeros
    /// there; a hasher that only multiplies keeps them, so the whole
    /// `synchronized` registry would probe from one bucket.
    #[test]
    fn test_aligned_address_keys_spread_across_the_low_bits() {
        /// Buckets a table holding this many keys would have.
        const BUCKETS: u64 = 64;

        // Every alignment an allocator here hands back, including the wide
        // ones a cache-line-padded object gets.
        for align in [8usize, 16, 32, 64] {
            let occupied: HashSet<u64> = (0..BUCKETS)
                .map(|i| hash_of(&(0x1_0000 + (i as usize) * align)) % BUCKETS)
                .collect();
            assert!(
                occupied.len() * 2 > BUCKETS as usize,
                "{align}-aligned keys reached only {} of {BUCKETS} buckets",
                occupied.len()
            );
        }
    }

    #[test]
    fn test_a_map_on_this_hasher_stores_and_finds() {
        let mut map: HashMap<i64, &str, FxBuildHasher> = HashMap::default();
        for key in 0..512i64 {
            map.insert(key, "value");
        }
        assert_eq!(map.len(), 512);
        assert_eq!(map.get(&511), Some(&"value"));
        assert_eq!(map.get(&512), None);
    }
}
