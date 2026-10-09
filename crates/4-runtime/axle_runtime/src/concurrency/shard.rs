//! The Fibonacci sharding both process-wide registries index by.
//!
//! Entry: a caller holds a `usize` key and a power-of-two shard count, and gets
//! the shard that key lives in. Exit: the answer depends on the key alone, so a
//! key that lands somewhere lands there for its whole life — which is what lets
//! a per-key fact be written by whoever holds that shard and read back by a
//! later, unrelated lookup.
//!
//! **Why not `key & mask`.** Keys here are heap addresses this process minted,
//! and an allocator packs same-size-class allocations at a constant stride, so
//! the low bits of an address are not a spread: masking them off sends a
//! program's whole working set into one or two shards and leaves the rest
//! untouched. Multiplying by the odd 64-bit golden-ratio constant (the
//! Fibonacci hash) mixes those low bits across the whole word, and the top
//! bits that the shift keeps are the mixed ones.
//!
//! The multiplier lives here once, so the two registries cannot drift onto
//! different spreads.

/// Odd 64-bit approximation of the golden ratio (2^64 / φ).
const FIBONACCI_HASH_MULTIPLIER: u64 = 0x9E37_79B9_7F4A_7C15;

/// The shard `key` belongs to, out of `shard_count`.
///
/// `shard_count` must be a power of two, which is what makes this a shift
/// rather than a division; a shard count of one collapses to shard zero, since
/// there is no bit to keep.
pub(crate) fn index(key: usize, shard_count: usize) -> usize {
    debug_assert!(
        shard_count.is_power_of_two(),
        "shard_count must be a power of two: the index is a shift"
    );
    let bits = shard_count.trailing_zeros();
    if bits == 0 {
        return 0;
    }
    let mixed = (key as u64).wrapping_mul(FIBONACCI_HASH_MULTIPLIER);
    (mixed >> (u64::BITS - bits)) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A single shard holds every key — the degenerate case a caller with one
    /// shard reaches, and the one a `u64::BITS - 0` shift would panic on.
    #[test]
    fn test_index_of_a_single_shard_is_zero_for_every_key() {
        for key in [0usize, 1, 4096, usize::MAX] {
            assert_eq!(index(key, 1), 0);
        }
    }

    /// Addresses at a constant stride — what an allocator hands out — spread
    /// across the shards instead of piling into one, which is the property the
    /// multiplier exists for.
    #[test]
    fn test_aligned_addresses_at_a_constant_stride_spread_across_shards() {
        const SHARDS: usize = 16;
        let mut seen = [0usize; SHARDS];
        for i in 0..(SHARDS * 64) {
            seen[index(0x1000 + i * 4096, SHARDS)] += 1;
        }
        let filled = seen.iter().filter(|n| **n > 0).count();
        assert!(
            filled >= SHARDS / 2,
            "a strided key sequence must not concentrate in one shard: {seen:?}"
        );
    }

    /// The same key always lands in the same shard, which is what makes a
    /// write and a later read meet.
    #[test]
    fn test_a_key_indexes_the_same_shard_every_time() {
        let first = index(0xdead_beef, 16);
        for _ in 0..8 {
            assert_eq!(index(0xdead_beef, 16), first);
        }
    }
}
