//! Runtime magic-multiply prep for **loop-invariant** signed division.
//!
//! When a `/` / `%` has a divisor that is constant across a loop but not a
//! compile-time constant, codegen replaces the per-iteration hardware `idiv`
//! — an order of magnitude above a multiply — with a multiply-shift sequence
//! driven by a magic pair
//! `(M, shift)` — the same Hacker's-Delight sequence
//! `axle_codegen_lowering::ops::const_div` emits for a *constant* divisor, but with the
//! magic computed **once** here in the loop preheader instead of at compile
//! time. `axle_sdiv_magic` is `nofree` / `willreturn` / `memory(none)` (see
//! `optimization::attrs::runtime_attrs`), so LLVM's LICM hoists the call out of
//! the loop; the loop body keeps only the cheap multiply.
//!
//! This module is compiled twice: once into `libaxle_runtime.a` (the fallback,
//! out-of-line definition) and once — **standalone**, by `build.rs`'s
//! native-IR-leaf step — into an inlinable `.ll` that `axle_codegen` folds into
//! the user module as `available_externally`, so at `-O ≥ 1` the whole
//! magic-prep inlines at the call site (and LICM then hoists the pure result).
//! The standalone compile sees this one file only, so it may reference **no
//! other crate** — hence [`signed_magic_64`] is a self-contained copy of
//! `axle_common::strength_reduce::signed_magic_64` rather than a call into it.
//! The copy is not a second source of truth: `magic_matches_axle_common` below
//! (compiled only in the normal crate build, which *does* depend on
//! `axle_common`) fails the moment the two diverge on any divisor.

use core::hint;

/// Width in bits of each field packed into [`SdivMagic::aux`]; the shift sits
/// in the lowest field and the `add + 1` selector in the next. A local copy of
/// `axle_common::strength_reduce::SDIV_AUX_FIELD_BITS`, pinned by
/// `test_aux_layout_matches_axle_common`.
const AUX_FIELD_BITS: u32 = 8;
/// Mask selecting one `aux` field.
const AUX_FIELD_MASK: i64 = (1 << AUX_FIELD_BITS) - 1;

/// Packed magic parameters for a signed 64-bit division, returned in the
/// SysV `rax:rdx` register pair (`{ i64, i64 }`).
///
/// - `magic` — the multiplier `M`.
/// - `aux` — the lowest field the shift amount `s` (`< 64`); the next the
///   numerator-correction selector `add + 1 ∈ {0, 1, 2}` (i.e. `add ∈
///   {−1, 0, 1}`), the copy of the numerator the sequence adds when the signs
///   of the divisor and `M` disagree. Codegen unpacks both.
#[repr(C)]
pub struct SdivMagic {
    pub magic: i64,
    pub aux: i64,
}

/// Compute the signed magic-multiply parameters for dividing by `d`.
///
/// **Pure and total** — no side effects, always returns — so LLVM hoists the
/// call out of any loop whose divisor `d` is loop-invariant. Safe for **every**
/// `d`: `signed_magic_64` is defined only for `|d| ≥ 2`, and for
/// `d ∈ {−1, 0, 1}` codegen never takes the magic path (its unswitch routes
/// those to the guarded hardware `idiv`, which owns the zero divisor and `±1`),
/// so this returns unused zeros there rather than calling `signed_magic_64` out
/// of its domain.
/// `#[inline(never)]` is load-bearing: the whole point of the out-of-line call
/// is that LLVM's LICM lifts this one pure, `memory(none)` call to the loop
/// preheader (its argument being the loop-invariant divisor). If the inliner
/// folded the body — which contains its own bounded loop — into the caller
/// *before* LICM runs, that loop would sit inside the hot loop, unhoistable,
/// and every division would be dramatically slower than the `idiv` it replaced.
#[inline(never)]
#[no_mangle]
pub extern "C" fn axle_sdiv_magic(d: i64) -> SdivMagic {
    if (-1..=1).contains(&d) {
        return SdivMagic { magic: 0, aux: 0 };
    }
    let (magic, shift) = signed_magic_64(d);
    // The `± numerator` correction the const-path applies when the divisor and
    // magic signs disagree, encoded as `add ∈ {−1, 0, 1}`.
    let add: i64 = if d > 0 && magic < 0 {
        1
    } else if d < 0 && magic > 0 {
        -1
    } else {
        0
    };
    let aux =
        (i64::from(shift) & AUX_FIELD_MASK) | (((add + 1) & AUX_FIELD_MASK) << AUX_FIELD_BITS);
    SdivMagic { magic, aux }
}

/// Hacker's-Delight signed magic number + shift for division by `d`
/// (`|d| ≥ 2`), 64-bit — a self-contained copy of
/// `axle_common::strength_reduce::signed_magic_64` (see the module note on why
/// this file cannot call across crates), plus the two `assert_unchecked`
/// domain hints that let it compile with no reference to `core::panicking`
/// (the reason it can be an inlinable native-IR leaf at all). The value
/// mapping is identical, pinned to the canonical version by
/// `magic_matches_axle_common`.
fn signed_magic_64(d: i64) -> (i64, u32) {
    let ad: u64 = d.unsigned_abs();
    // SAFETY: `axle_sdiv_magic` early-returns for `d ∈ {−1, 0, 1}`, so `ad ≥ 2`
    // here; stating it drops the div-by-zero branch on `t % ad` / `two63 / ad`,
    // keeping the leaf free of `core::panicking` for the standalone native-IR
    // compile.
    unsafe { hint::assert_unchecked(ad >= 2) }
    let two63: u64 = 1u64 << 63;
    let t: u64 = two63 + u64::from(d < 0);
    let anc: u64 = t - 1 - (t % ad);
    // SAFETY: for `ad ≥ 2`, `anc = t − 1 − (t mod ad) ≥ 1` (`t = 2⁶³ [+1]` and
    // `t mod ad ≤ ad − 1 < t − 1`), so the `two63 / anc` below never divides by
    // zero — the same panic-branch removal as the `ad` hint above.
    unsafe { hint::assert_unchecked(anc >= 1) }
    let mut p: u32 = 63;
    let mut q1: u64 = two63 / anc;
    let mut r1: u64 = two63 - q1 * anc;
    let mut q2: u64 = two63 / ad;
    let mut r2: u64 = two63 - q2 * ad;
    loop {
        p += 1;
        q1 = q1.wrapping_mul(2);
        r1 = r1.wrapping_mul(2);
        if r1 >= anc {
            q1 = q1.wrapping_add(1);
            r1 = r1.wrapping_sub(anc);
        }
        q2 = q2.wrapping_mul(2);
        r2 = r2.wrapping_mul(2);
        if r2 >= ad {
            q2 = q2.wrapping_add(1);
            r2 = r2.wrapping_sub(ad);
        }
        let delta = ad - r2;
        if q1 >= delta && (q1 != delta || r1 != 0) {
            break;
        }
    }
    let mut magic = q2.wrapping_add(1) as i64;
    if d < 0 {
        magic = magic.wrapping_neg();
    }
    (magic, p - 64)
}

#[cfg(test)]
mod tests {
    use axle_common::strength_reduce;

    use super::*;

    /// The standalone leaf must keep a local width; this pins it to the one
    /// codegen reads, so a bump on either side fails here rather than silently
    /// decoding `add` from the wrong byte.
    #[test]
    fn test_aux_layout_matches_axle_common() {
        assert_eq!(AUX_FIELD_BITS, strength_reduce::SDIV_AUX_FIELD_BITS);
        assert_eq!(
            i128::from(AUX_FIELD_MASK),
            (1i128 << strength_reduce::SDIV_AUX_ADD_OFFSET_BITS) - 1
        );
    }

    /// The self-contained [`signed_magic_64`] copy must agree bit-for-bit with
    /// the canonical `axle_common` original on every divisor kind — the pin
    /// that keeps duplicating the body (required by the standalone leaf
    /// compile) from becoming a second source of truth.
    #[test]
    fn magic_matches_axle_common() {
        for d in [
            2i64,
            -2,
            3,
            -3,
            7,
            100,
            1024,
            1_000_003,
            -1_000_003,
            1 << 40,
            -(1 << 40),
            i64::MAX,
            i64::MIN,
            i64::MIN + 1,
            i64::MAX - 1,
        ] {
            let canonical = strength_reduce::signed_magic_64(d);
            assert_eq!(
                signed_magic_64(d),
                (canonical.multiplier, canonical.shift),
                "local magic pair diverged from axle_common for d={d}"
            );
        }
    }

    /// The packed `(magic, shift, add)` drives the exact const-path sequence to
    /// reproduce hardware `/` and `%` for a spread of dividends and every kind
    /// of divisor (small, negative, power-of-two, extreme) — the same bit-exact
    /// contract `signed_magic_64`'s own tests hold, but through the packed
    /// runtime ABI codegen actually consumes.
    fn check(d: i64, probes: &[i64]) {
        let m = axle_sdiv_magic(d);
        let shift = (m.aux & AUX_FIELD_MASK) as u32;
        let add = ((m.aux >> AUX_FIELD_BITS) & AUX_FIELD_MASK) - 1; // {0,1,2} -> {-1,0,1}
        for &l in probes {
            let hi = ((l as i128 * m.magic as i128) >> 64) as i64;
            let q = hi.wrapping_add(add.wrapping_mul(l));
            let q = if shift > 0 { q >> shift } else { q };
            let q = q.wrapping_add(((q as u64) >> 63) as i64);
            assert_eq!(q, l.wrapping_div(d), "div d={d} l={l}");
            let r = l.wrapping_sub(q.wrapping_mul(d));
            assert_eq!(r, l.wrapping_rem(d), "rem d={d} l={l}");
        }
    }

    const PROBES: &[i64] = &[
        0,
        1,
        -1,
        2,
        -2,
        7,
        -7,
        i64::MAX,
        i64::MIN,
        i64::MAX - 1,
        i64::MIN + 1,
        1 << 62,
        -(1 << 62),
        123_456_789,
        -987_654_321,
    ];

    #[test]
    fn test_axle_sdiv_magic_reproduces_hardware_div_rem() {
        for d in [
            3i64,
            5,
            6,
            7,
            10,
            100,
            1000,
            -3,
            -7,
            -100,
            2,
            4,
            8,
            1024,
            1 << 40,
            -2,
            -1024,
            i64::MAX,
            i64::MIN,
            i64::MIN + 1,
            1_000_003,
        ] {
            check(d, PROBES);
        }
    }
}
