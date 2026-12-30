//! Fuzz target for the back end's pure L0 mechanism: the strength-reduction
//! number theory (`axle_common`) and the `DenseMap` the per-function caches are
//! keyed on (`axle_codegen_kernel`).
//!
//! # Why the oracle is a differential and not "it did not crash"
//!
//! Both surfaces are total functions that always return *something plausible*.
//! `strength_reduce::signed_magic_64` hands back a `(magic, shift)` pair the back-end substitutes
//! for a hardware `idiv`, so a wrong pair is a **silent miscompile of every
//! division by that constant** — the program computes a wrong quotient and exits
//! 0. `DenseMap` backs the codegen caches, so a lost or aliased entry hands a
//! lowering the wrong LLVM value for a slot.
//!
//! Neither failure is a crash, and neither is visible in a corpus that checks
//! exit codes. So each is checked against a reference that cannot be wrong the
//! same way: the magic pair against Rust's own `/`, the map against `BTreeMap`.
//!
//! # Why the kernel and not the lowering
//!
//! The IR-emitting half of the kernel needs an `inkwell::Context`, and
//! `fuzz_codegen` already drives it end to end through a real program. What that
//! target cannot reach is the arithmetic *behind* the IR: it checks that a
//! module verifies, not that the constants inside it compute the right number.
//! A magic pair that is off by one still verifies.

#![no_main]

use std::collections::BTreeMap;

use libfuzzer_sys::fuzz_target;

use axle_common::strength_reduce;

use axle_codegen_kernel::caches::DenseMap;

fuzz_target!(|data: &[u8]| {
    let mut f = Feed::new(data);
    magic_division(&mut f);
    dense_map_matches_btreemap(&mut f);
});

/// The magic pair must reproduce truncating division exactly.
///
/// `|d| >= 2` is the caller's documented precondition — `-1`, `0` and `1` have
/// dedicated lowerings (negate / trap / identity) and are never handed here, so
/// feeding them would be testing a contract nobody offers.
fn magic_division(f: &mut Feed<'_>) {
    let d = f.divisor();
    let strength_reduce::SignedMagic {
        multiplier: magic,
        shift,
    } = strength_reduce::signed_magic_64(d);

    for n in f.dividends() {
        let got = magic_divide(n, d, magic, shift);
        // `i64::MIN / -1` overflows and is trapped upstream, never lowered
        // through a magic multiply.
        if n == i64::MIN && d == -1 {
            continue;
        }
        assert_eq!(
            got,
            n / d,
            "strength_reduce::signed_magic_64({d}) = ({magic}, {shift}) computes {n} / {d} as \
             {got} instead of {} — every division by this constant is \
             miscompiled, and the program still exits 0",
            n / d
        );
    }
}

/// The sequence the back-end emits for `n / d`: a high-multiply, the sign
/// correction the algorithm's `[± l]` term names, an arithmetic shift, and the
/// sign-bit add.
///
/// Written out here rather than imported because it *is* the thing under test:
/// the kernel hands back constants, and this is the only place that says what
/// they mean. A shared helper would let a wrong pair and a wrong reading of it
/// agree with each other.
fn magic_divide(n: i64, d: i64, magic: i64, shift: u32) -> i64 {
    let hi = ((i128::from(n) * i128::from(magic)) >> 64) as i64;
    let hi = if d > 0 && magic < 0 {
        hi.wrapping_add(n)
    } else if d < 0 && magic > 0 {
        hi.wrapping_sub(n)
    } else {
        hi
    };
    let q = hi >> shift;
    q.wrapping_add(((q as u64) >> 63) as i64)
}

/// `DenseMap` must behave exactly like the `BTreeMap` it replaces for speed.
///
/// The map is a codegen cache keyed by slot id, so a divergence is a lowering
/// reading another slot's LLVM value — which type-checks, verifies, and returns
/// the wrong pointer.
fn dense_map_matches_btreemap(f: &mut Feed<'_>) {

    let mut dense: DenseMap<u32, u32> = DenseMap::default();
    let mut reference: BTreeMap<u32, u32> = BTreeMap::new();

    for _ in 0..f.remaining().min(64) {
        let key = u32::from(f.byte());
        match f.byte() % 4 {
            0 => {
                let value = u32::from(f.byte());
                assert_eq!(
                    dense.insert(key, value),
                    reference.insert(key, value),
                    "insert must report the same displaced value"
                );
            }
            1 => assert_eq!(
                dense.remove(&key),
                reference.remove(&key),
                "remove must report the same value"
            ),
            2 => {
                dense.clear();
                reference.clear();
            }
            _ => {}
        }
        assert_eq!(
            dense.get(&key),
            reference.get(&key),
            "the two maps disagree on key {key} — a codegen cache handing a \
             lowering another slot's value"
        );
        assert_eq!(dense.len(), reference.len(), "the two maps differ in size");
        assert_eq!(dense.is_empty(), reference.is_empty());
    }

    for key in 0..=u32::from(u8::MAX) {
        assert_eq!(
            dense.get(&key),
            reference.get(&key),
            "the two maps disagree on key {key} after the whole sequence"
        );
    }
}

/// A little byte reader that never runs out — past the end it yields zeros, so
/// a short input exercises the boundary divisors rather than aborting.
struct Feed<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Feed<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.at)
    }

    fn byte(&mut self) -> u8 {
        let b = self.bytes.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        b
    }

    fn i64(&mut self) -> i64 {
        let mut v: u64 = 0;
        for _ in 0..8 {
            v = (v << 8) | u64::from(self.byte());
        }
        v as i64
    }

    /// A divisor honouring the `|d| >= 2` precondition.
    fn divisor(&mut self) -> i64 {
        let raw = self.i64();
        match raw {
            -1 | 0 | 1 => 2,
            // `i64::MIN.unsigned_abs()` is representable, and the algorithm is
            // defined there, so it is deliberately reachable.
            d => d,
        }
    }

    /// Dividends: the extremes, the divisor's own neighbourhood — where an
    /// off-by-one magic pair first shows — and a fuzzer-chosen value.
    fn dividends(&mut self) -> Vec<i64> {
        let d = self.i64();
        vec![
            0,
            1,
            -1,
            i64::MAX,
            i64::MIN,
            d,
            d.wrapping_neg(),
            d.wrapping_add(1),
            d.wrapping_sub(1),
            self.i64(),
        ]
    }
}
