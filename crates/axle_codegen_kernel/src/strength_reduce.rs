//! Integer division strength-reduction constants — Layer 0 (L0 KERNEL).
//!
//! Pure arithmetic mechanism: given a constant divisor, compute the
//! magic-multiply constants a back-end substitutes for a hardware
//! `idiv`. References no IR value and no Axle type — it manipulates
//! plain machine integers only, so the back-end (`axle_codegen`) owns
//! the *decision* to strength-reduce and the IR *emission*, while this
//! crate owns the number theory.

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
}
