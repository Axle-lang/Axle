//! `std/random` — global pseudorandom number generator.
//!
//! Backed by xoshiro256** (Blackman & Vigna). Seeded at first use
//! from the OS CSPRNG (`getrandom`), falling back to the wall clock
//! only if the OS entropy source is unavailable. Lock-protected so
//! the global state stays sound across threads.
//!
//! The seed quality is load-bearing beyond `std/random`: the same
//! global feeds `@axle_hash_seed_lo/_hi`, the per-process key for the
//! HashMap/HashSet hashing. A guessable seed there is a HashDoS hole,
//! so the OS CSPRNG path is the security-relevant default and the
//! clock is a last-resort fallback, never the primary source.

use axle_runtime::os_time::{monotonic_nanos, wall_clock_millis};
use axle_runtime::sync::Mutex;
use axle_stdlib_macros::axle_native;

/// 256-bit state for xoshiro256**.
struct Xoshiro256 {
    s: [u64; 4],
}

impl Xoshiro256 {
    fn from_seed(seed: u64) -> Self {
        // SplitMix64 to expand a 64-bit seed into 4×64.
        let mut z = seed.wrapping_add(0x9E3779B97F4A7C15);
        let mut next = || {
            z = z.wrapping_add(0x9E3779B97F4A7C15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
            x ^ (x >> 31)
        };
        Self {
            s: [next(), next(), next(), next()],
        }
    }

    /// Seed the full 256-bit state from the OS CSPRNG, falling back
    /// to clock-expanded SplitMix64 if `getrandom` fails. xoshiro256**
    /// requires a non-zero state; OS entropy supplies that with
    /// overwhelming probability, and the fallback's SplitMix64 output
    /// is non-zero by construction.
    fn from_os_entropy() -> Self {
        let mut bytes = [0u8; 32];
        if getrandom::fill(&mut bytes).is_ok() {
            let mut s = [0u64; 4];
            for (slot, chunk) in s.iter_mut().zip(bytes.chunks_exact(8)) {
                let mut word = [0u8; 8];
                word.copy_from_slice(chunk);
                *slot = u64::from_le_bytes(word);
            }
            if s != [0; 4] {
                return Self { s };
            }
        }
        // The OS entropy source above is the seed; this is what is left when
        // it refuses. Neither clock alone carries enough on its own: the wall
        // clock differs between runs and between machines but only to the
        // millisecond, while the monotonic one has nanosecond resolution and
        // counts from boot, so two machines up for the same time agree. Mixed,
        // they differ in both directions.
        let nanos = (wall_clock_millis() as u64)
            .wrapping_mul(1_000_000)
            .wrapping_add(monotonic_nanos() as u64);
        Self::from_seed(nanos)
    }

    fn next_u64(&mut self) -> u64 {
        let result = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }
}

/// The process-wide generator, empty until the first draw seeds it.
///
/// `Mutex<Option<_>>` rather than a lazily-initialised cell: the runtime's
/// mutex is `const`-constructible, so the `static` needs no first-use gate at
/// all, and the one lock that already guards the state against concurrent
/// draws also serialises the seeding. A `OnceLock` here would be a second
/// synchronisation primitive layered over the first — and one whose
/// initialisation path is an undefined `std` symbol in the object every
/// compiled program links.
static GLOBAL: Mutex<Option<Xoshiro256>> = Mutex::new(None);

/// The next 64 bits from the shared generator, seeding it from OS entropy on
/// the first draw.
fn next_global_u64() -> u64 {
    GLOBAL
        .lock()
        .get_or_insert_with(Xoshiro256::from_os_entropy)
        .next_u64()
}

/// Replace the shared generator's state with one expanded from `seed`.
fn reseed_global(seed: u64) {
    *GLOBAL.lock() = Some(Xoshiro256::from_seed(seed));
}

#[axle_native]
fn __axle_stdlib_random_seed(s: i64) {
    reseed_global(s as u64);
}

#[axle_native]
fn __axle_stdlib_random_nextI32() -> i32 {
    next_global_u64() as i32
}

#[axle_native]
fn __axle_stdlib_random_nextI64() -> i64 {
    next_global_u64() as i64
}

#[axle_native]
fn __axle_stdlib_random_nextF64() -> f64 {
    // 53-bit mantissa: drop the low 11 bits and scale to [0, 1).
    let bits = next_global_u64() >> 11;
    bits as f64 * (1.0 / ((1u64 << 53) as f64))
}

#[axle_native]
fn __axle_stdlib_random_nextBool() -> bool {
    (next_global_u64() & 1) != 0
}

#[axle_native]
fn __axle_stdlib_random_nextRangeI32(min: i32, max: i32) -> i32 {
    if max <= min {
        return min;
    }
    let span = (max as i64 - min as i64) as u64;
    let r = next_global_u64() % span;
    min + r as i32
}

#[axle_native]
fn __axle_stdlib_random_nextRangeI64(min: i64, max: i64) -> i64 {
    if max <= min {
        return min;
    }
    let span = (max as i128 - min as i128) as u128;
    let r = next_global_u64() as u128 % span;
    min + r as i64
}

// ─── Random static-utility class — conventional facade ────────

#[axle_native]
fn __axle_stdlib_random_Random_new() -> i64 {
    0
}

#[axle_native]
fn __axle_stdlib_random_Random_seed(_self: i64, s: i64) {
    __axle_stdlib_random_seed(s);
}

#[axle_native]
fn __axle_stdlib_random_Random_nextI32(_self: i64) -> i32 {
    __axle_stdlib_random_nextI32()
}

#[axle_native]
fn __axle_stdlib_random_Random_nextI64(_self: i64) -> i64 {
    __axle_stdlib_random_nextI64()
}

#[axle_native]
fn __axle_stdlib_random_Random_nextF64(_self: i64) -> f64 {
    __axle_stdlib_random_nextF64()
}

#[axle_native]
fn __axle_stdlib_random_Random_nextBool(_self: i64) -> bool {
    __axle_stdlib_random_nextBool()
}

#[axle_native]
fn __axle_stdlib_random_Random_nextRangeI32(_self: i64, min: i32, max: i32) -> i32 {
    __axle_stdlib_random_nextRangeI32(min, max)
}

#[axle_native]
fn __axle_stdlib_random_Random_nextRangeI64(_self: i64, min: i64, max: i64) -> i64 {
    __axle_stdlib_random_nextRangeI64(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The generator state is process-global and the test harness runs
    /// tests on parallel threads, so two tests drawing from it interleave
    /// their draws. Every test in this module serialises on this lock so
    /// a seeded sequence is observed without foreign draws in between.
    static TEST_SERIAL: Mutex<()> = Mutex::new(());

    #[test]
    fn next_f64_in_unit_interval() {
        let _serial = TEST_SERIAL.lock();
        for _ in 0..100 {
            let x = __axle_stdlib_random_nextF64();
            assert!((0.0..1.0).contains(&x), "out of [0,1): {}", x);
        }
    }

    #[test]
    fn range_respects_bounds() {
        let _serial = TEST_SERIAL.lock();
        for _ in 0..200 {
            let x = __axle_stdlib_random_nextRangeI32(10, 20);
            assert!((10..20).contains(&x));
        }
    }

    #[test]
    fn seed_makes_sequence_reproducible() {
        let _serial = TEST_SERIAL.lock();
        __axle_stdlib_random_seed(42);
        let a1 = __axle_stdlib_random_nextI64();
        let a2 = __axle_stdlib_random_nextI64();
        __axle_stdlib_random_seed(42);
        let b1 = __axle_stdlib_random_nextI64();
        let b2 = __axle_stdlib_random_nextI64();
        assert_eq!(a1, b1);
        assert_eq!(a2, b2);
    }
}
