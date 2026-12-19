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

/// Bits in the machine word the magic constants are computed for.
const WORD_BITS: u32 = 64;

/// The word's top bit, 2⁶³: the magnitude of `i64::MIN`, and the bound the
/// recurrence keeps both quotients under.
const SIGN_BIT: u64 = 1 << (WORD_BITS - 1);

/// The magic multiplier and shift that turn a division by a constant into
/// `(mulhiₛ(dividend, multiplier) [± dividend]) >>ₛ shift` plus a sign-bit add.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedMagic {
    /// The constant the dividend is multiplied by (high half of the product).
    pub multiplier: i64,
    /// The arithmetic right shift applied to the corrected high product;
    /// always below [`WORD_BITS`].
    pub shift: u32,
}

/// Hacker's-Delight signed magic number + shift for division by `d`
/// (`|d| ≥ 2`), 64-bit. The pair drives `l / d` as
/// `(mulhiₛ(l, M) [± l]) >>ₛ s` plus a sign-bit add. Every intermediate is
/// unsigned 64-bit (mod 2⁶⁴) — the reference algorithm's wrapping domain,
/// so `wrapping_*` is used where a step relies on the modular truncation.
///
/// The caller guarantees `d ∉ {−1, 0, 1}`; those divisors have a
/// dedicated lowering (identity / negate / shift) and are never passed
/// here.
pub fn signed_magic_64(d: i64) -> SignedMagic {
    let abs_divisor: u64 = d.unsigned_abs();
    let threshold: u64 = SIGN_BIT + u64::from(d < 0);
    // The reference algorithm's `anc`: the largest magnitude whose quotient the
    // multiplier must still get exactly right.
    let abs_critical_numerator: u64 = threshold - 1 - (threshold % abs_divisor);
    let mut exponent: u32 = WORD_BITS - 1;
    // `critical_*` track 2^exponent divided by the critical numerator,
    // `divisor_*` track it divided by the divisor, as quotient and remainder.
    let mut critical_quotient: u64 = SIGN_BIT / abs_critical_numerator;
    let mut critical_remainder: u64 = SIGN_BIT - critical_quotient * abs_critical_numerator;
    let mut divisor_quotient: u64 = SIGN_BIT / abs_divisor;
    let mut divisor_remainder: u64 = SIGN_BIT - divisor_quotient * abs_divisor;
    loop {
        exponent += 1;
        critical_quotient = critical_quotient.wrapping_mul(2);
        critical_remainder = critical_remainder.wrapping_mul(2);
        if critical_remainder >= abs_critical_numerator {
            critical_quotient = critical_quotient.wrapping_add(1);
            critical_remainder = critical_remainder.wrapping_sub(abs_critical_numerator);
        }
        divisor_quotient = divisor_quotient.wrapping_mul(2);
        divisor_remainder = divisor_remainder.wrapping_mul(2);
        if divisor_remainder >= abs_divisor {
            divisor_quotient = divisor_quotient.wrapping_add(1);
            divisor_remainder = divisor_remainder.wrapping_sub(abs_divisor);
        }
        let remainder_gap = abs_divisor - divisor_remainder;
        if critical_quotient >= remainder_gap
            && (critical_quotient != remainder_gap || critical_remainder != 0)
        {
            break;
        }
    }
    let mut multiplier = divisor_quotient.wrapping_add(1) as i64;
    if d < 0 {
        multiplier = multiplier.wrapping_neg();
    }
    SignedMagic {
        multiplier,
        shift: exponent - WORD_BITS,
    }
}

#[cfg(test)]
mod tests {
    use crate::strength_reduce::{signed_magic_64, SignedMagic};

    /// The magic pair reproduces exact truncating division for a spread
    /// of dividends, matching hardware `/` on every probe. Guards the
    /// number-theory against a regression independent of any IR backend.
    fn check_divisor(d: i64) {
        let probes = [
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
        ];
        check_divisor_with(d, &probes);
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
        let SignedMagic {
            multiplier: magic,
            shift: s,
        } = signed_magic_64(d);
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
        assert_eq!(
            signed_magic_64(i64::MIN),
            SignedMagic {
                multiplier: i64::MAX,
                shift: 62,
            }
        );
    }

    #[test]
    fn test_signed_magic_64_shift_stays_below_the_word_width() {
        // `p` starts at 63 and the loop must settle before it runs past 127:
        // the back-end feeds `s` to a 64-bit `>>`, where a shift of ≥ 64 is
        // undefined — poison, silently, with no verifier to say so.
        for d in [2i64, 3, 7, -7, 1 << 40, i64::MIN, i64::MAX, -(1 << 62)] {
            let s = signed_magic_64(d).shift;
            assert!(s < 64, "d={d} produced an out-of-range shift {s}");
        }
    }
}
