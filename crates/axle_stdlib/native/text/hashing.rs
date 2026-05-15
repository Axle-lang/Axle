//! `std/hashing` — non-cryptographic hash helpers.

use axle_runtime::marshal::AxleString;
use axle_stdlib_macros::axle_native;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

// FNV-1a 64-bit constants (RFC draft).
const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x00000100000001b3;

#[axle_native]
fn __axle_stdlib_hashing_fnv1aBytes(s: AxleString) -> i64 {
    let mut h: u64 = FNV_OFFSET;
    for &b in s.as_str().as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h as i64
}

#[axle_native]
fn __axle_stdlib_hashing_djb2Bytes(s: AxleString) -> i64 {
    // Classic Daniel J. Bernstein hash. Seed 5381, multiplier 33.
    let mut h: u64 = 5381;
    for &b in s.as_str().as_bytes() {
        h = h.wrapping_mul(33).wrapping_add(b as u64);
    }
    h as i64
}

#[axle_native]
fn __axle_stdlib_hashing_hashString(s: AxleString) -> i64 {
    let mut hasher = DefaultHasher::new();
    s.as_str().hash(&mut hasher);
    hasher.finish() as i64
}

#[axle_native]
fn __axle_stdlib_hashing_hashI64(v: i64) -> i64 {
    let mut hasher = DefaultHasher::new();
    v.hash(&mut hasher);
    hasher.finish() as i64
}

#[axle_native]
fn __axle_stdlib_hashing_hashCombine(a: i64, b: i64) -> i64 {
    // Boost's hash_combine: a ^= b + 0x9e3779b9 + (a << 6) + (a >> 2).
    // Wrapping so overflow doesn't panic in debug.
    let a = a as u64;
    let b = b as u64;
    let mixed = a ^ b
        .wrapping_add(0x9e3779b9)
        .wrapping_add(a << 6)
        .wrapping_add(a >> 2);
    mixed as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> AxleString {
        AxleString::from_rust(x.to_string())
    }

    #[test]
    fn fnv1a_known_vectors() {
        // Offset basis only, empty input.
        assert_eq!(__axle_stdlib_hashing_fnv1aBytes(s("")) as u64, FNV_OFFSET);
        // FNV-1a 64-bit of "a" is 0xaf63dc4c8601ec8c.
        assert_eq!(
            __axle_stdlib_hashing_fnv1aBytes(s("a")) as u64,
            0xaf63dc4c8601ec8c
        );
    }

    #[test]
    fn djb2_distinguishes_distinct_inputs() {
        let a = __axle_stdlib_hashing_djb2Bytes(s("foo"));
        let b = __axle_stdlib_hashing_djb2Bytes(s("bar"));
        assert_ne!(a, b);
    }

    #[test]
    fn hash_combine_is_deterministic() {
        let h = __axle_stdlib_hashing_hashCombine(1, 2);
        assert_eq!(h, __axle_stdlib_hashing_hashCombine(1, 2));
        assert_ne!(h, __axle_stdlib_hashing_hashCombine(2, 1));
    }

    #[test]
    fn hash_string_stable_within_process() {
        let a = __axle_stdlib_hashing_hashString(s("axle"));
        let b = __axle_stdlib_hashing_hashString(s("axle"));
        assert_eq!(a, b);
    }
}
