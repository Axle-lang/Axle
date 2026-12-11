//! SplitMix64 finaliser constants (Steele/Lea/Vigna 2014).
//!
//! Lives in L1 so every SplitMix64 site pins the *same* published
//! avalanche constants without re-typing the magic hex. The finaliser
//! is `x ^= x >> S1; x *= M1; x ^= x >> S2; x *= M2; x ^= x >> S3`.
//!
//! Consumers that must agree bit-for-bit:
//! - `axle_codegen` — the inline double-keyed mix emitted for integer /
//!   user-class `hash_key` (`axle_codegen_lowering::builtins::hash`).
//! - `axle_stdlib` native RNG seed expansion (`native/numeric/random.rs`)
//!   and UUID v4 state advance (`native/text/uuid.rs`).
//!
//! A divergence between these sites is a silent hash-quality / RNG-stream
//! change with no diagnostic, so the multipliers and shift amplitudes are
//! named once here.

/// First odd multiplier of the SplitMix64 finaliser.
pub const SPLITMIX64_MUL1: u64 = 0xbf58476d1ce4e5b9;

/// Second odd multiplier of the SplitMix64 finaliser.
pub const SPLITMIX64_MUL2: u64 = 0x94d049bb133111eb;

/// First xor-shift amplitude (pre first multiply).
pub const SPLITMIX64_SHIFT1: u64 = 30;

/// Second xor-shift amplitude (between the two multiplies).
pub const SPLITMIX64_SHIFT2: u64 = 27;

/// Third xor-shift amplitude (finalising avalanche).
pub const SPLITMIX64_SHIFT3: u64 = 31;

// Both multipliers are odd (a SplitMix64 multiply must be invertible over
// the 64-bit ring for the mix to be a bijection); the shift amplitudes sit
// strictly inside the word width. Break the build at the edit site if a
// mistyped constant ever violates that.
#[allow(clippy::manual_is_multiple_of)]
const _: () = assert!(SPLITMIX64_MUL1 % 2 == 1);
#[allow(clippy::manual_is_multiple_of)]
const _: () = assert!(SPLITMIX64_MUL2 % 2 == 1);
const _: () = assert!(SPLITMIX64_SHIFT1 < 64);
const _: () = assert!(SPLITMIX64_SHIFT2 < 64);
const _: () = assert!(SPLITMIX64_SHIFT3 < 64);
