//! Integer division strength-reduction constants — Layer 0 (axle_common).
//!
//! Pure arithmetic mechanism: given a constant divisor, compute the
//! magic-multiply constants a back-end substitutes for a hardware
//! `idiv`. References no IR value and no Axle type — it manipulates
//! plain machine integers only, so the back-end (`axle_codegen`) owns
//! the *decision* to strength-reduce and the IR *emission*, while this
//! crate owns the number theory.

/// Width in bits of each field `axle_sdiv_magic` packs into its `aux` word: the
/// shift in the lowest field, the `add + 1` selector in the next.
///
/// `axle_runtime::strength_reduce` keeps a local copy because its native-IR
/// leaf compiles standalone and may reference no crate; a test there pins the
/// copy to this value.
pub const SDIV_AUX_FIELD_BITS: u32 = 8;

/// Bit offset of the `add + 1` selector inside `aux`.
pub const SDIV_AUX_ADD_OFFSET_BITS: u32 = SDIV_AUX_FIELD_BITS;

/// Bias stored with `add` so `add ∈ {−1, 0, 1}` survives as an unsigned field.
pub const SDIV_AUX_ADD_BIAS: i128 = 1;

/// Hacker's-Delight signed magic number + shift for division by `d`
/// (`|d| ≥ 2`), 64-bit. `(M, s)` drive `l / d` as
/// `(mulhiₛ(l, M) [± l]) >>ₛ s` plus a sign-bit add. Every intermediate is
/// unsigned 64-bit (mod 2⁶⁴) — the reference algorithm's wrapping domain,
/// so `wrapping_*` is used where a step relies on the modular truncation.
///
/// The caller guarantees `d ∉ {−1, 0, 1}`; those divisors have a
/// dedicated lowering (identity / negate / shift) and are never passed
/// here.
pub fn signed_magic_64(d: i64) -> (i64, u32) {
    let ad: u64 = d.unsigned_abs();
    let two63: u64 = 1u64 << 63;
    let t: u64 = two63 + u64::from(d < 0);
    let anc: u64 = t - 1 - (t % ad);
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
    use crate::strength_reduce::signed_magic_64;

    /// The magic pair reproduces exact truncating division for a spread
    /// of dividends, matching hardware `/` on every probe. Guards the
    /// number-theory against a regression independent of any IR backend.
    fn check_divisor(d: i64) {
        let (magic, s) = signed_magic_64(d);
        for &l in &[
            0i64,
            1,
            -1,
            2,
            -2,
            d,
            -d,
            d * 3 + 1,
            i64::MAX,
            i64::MIN,
            123_456_789,
            -987_654_321,
        ] {
            // Reproduce (mulhiₛ(l, M) [± l]) >>ₛ s + signbit.
            let hi = ((l as i128 * magic as i128) >> 64) as i64;
            let mut q = hi;
            if d > 0 && magic < 0 {
                q = q.wrapping_add(l);
            } else if d < 0 && magic > 0 {
                q = q.wrapping_sub(l);
            }
            if s > 0 {
                q >>= s;
            }
            let q = q.wrapping_add(((q as u64) >> 63) as i64);
            assert_eq!(q, l.wrapping_div(d), "d={d} l={l}");
        }
    }

    #[test]
    fn test_signed_magic_64_small_positive_divisors_match_hardware() {
        for d in [3i64, 5, 6, 7, 10, 100, 1000] {
            check_divisor(d);
        }
    }

    #[test]
    fn test_signed_magic_64_negative_divisors_match_hardware() {
        for d in [-3i64, -5, -7, -100, -1_000_000] {
            check_divisor(d);
        }
    }

    /// `check_divisor` derives its probes from `d` (`-d`, `d * 3 + 1`), which
    /// overflows at the extremes and so cannot reach them at all. This takes
    /// the probe set as data instead, leaving the divisor free.
    fn check_divisor_with(d: i64, probes: &[i64]) {
        let (magic, s) = signed_magic_64(d);
        for &l in probes {
            let hi = ((l as i128 * magic as i128) >> 64) as i64;
            let mut q = hi;
            if d > 0 && magic < 0 {
                q = q.wrapping_add(l);
            } else if d < 0 && magic > 0 {
                q = q.wrapping_sub(l);
            }
            if s > 0 {
                q >>= s;
            }
            let q = q.wrapping_add(((q as u64) >> 63) as i64);
            assert_eq!(q, l.wrapping_div(d), "d={d} l={l} magic={magic} s={s}");
        }
    }

    /// Dividends chosen for the boundaries the recurrence can trip on: the
    /// signed extremes, the sign-bit neighbours, and both signs of a
    /// half-range value.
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
    fn test_signed_magic_64_power_of_two_divisors_match_hardware() {
        // A power of two is where a `sdiv` → shift lowering is most tempting
        // and most wrong: `l >> k` floors, `l / d` truncates toward zero, so
        // the sign-bit add is the whole correctness of the negative half.
        for d in [2i64, 4, 8, 1024, 1 << 40, -2, -4, -1024] {
            check_divisor_with(d, PROBES);
        }
    }

    #[test]
    fn test_signed_magic_64_extreme_divisors_match_hardware() {
        for d in [i64::MIN, i64::MAX, i64::MIN + 1, i64::MAX - 1] {
            check_divisor_with(d, PROBES);
        }
    }

    #[test]
    fn test_signed_magic_64_min_divisor_yields_the_known_pair() {
        // i64::MIN is the algorithm's hardest input: |d| = 2^63 does not fit a
        // positive i64, so every step runs on the `wrapping_*` modular path.
        // Pinning the exact pair means a regression there cannot hide behind a
        // probe set that happens to agree anyway.
        assert_eq!(signed_magic_64(i64::MIN), (i64::MAX, 62));
    }

    #[test]
    fn test_signed_magic_64_shift_stays_below_the_word_width() {
        // `p` starts at 63 and the loop must settle before it runs past 127:
        // the back-end feeds `s` to a 64-bit `>>`, where a shift of ≥ 64 is
        // undefined — poison, silently, with no verifier to say so.
        for d in [2i64, 3, 7, -7, 1 << 40, i64::MIN, i64::MAX, -(1 << 62)] {
            let (_, s) = signed_magic_64(d);
            assert!(s < 64, "d={d} produced an out-of-range shift {s}");
        }
    }
}
