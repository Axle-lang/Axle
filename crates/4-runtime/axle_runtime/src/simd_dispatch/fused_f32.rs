//! `f32` fused multiply-add from `f64` arithmetic: the kernel of a host with
//! no FMA unit.
//!
//! Each lane is computed as [`through_f64`] describes; [`lanes`] runs four
//! lanes per step with SSE2, which every x86-64 host has, so the kernel is
//! vector code on every build of the runtime rather than a loop the optimiser
//! may or may not widen.
//!
//! Entry: three operands per lane. Exit: `a * b + c` rounded once per lane, the
//! bits a hardware fused multiply-add answers (NaN payloads aside).

/// `out[i] = a[i] * b[i] + c[i]` for `N` lanes, each rounded once: four at a
/// time on x86-64, lane by lane for the rest and on every other architecture.
///
/// # Safety
/// `a`, `b` and `c` point at `N` readable `f32`, `out` at `N` writable ones
/// that alias none of them.
pub(super) unsafe fn lanes<const N: usize>(
    a: *const f32,
    b: *const f32,
    c: *const f32,
    out: *mut f32,
) {
    let mut i = 0;
    // SAFETY: every offset stays below `N`, inside the four ranges the caller
    // vouches for, and `out` aliases none of the inputs.
    #[cfg(target_arch = "x86_64")]
    while i + sse2::LANES <= N {
        sse2::four(a.add(i), b.add(i), c.add(i), out.add(i));
        i += sse2::LANES;
    }

    while i < N {
        *out.add(i) = through_f64(*a.add(i), *b.add(i), *c.add(i));
        i += 1;
    }
}

/// `a * b + c` rounded once to `f32`, from `f64` arithmetic alone, one lane.
///
/// The product of two `f32` is exact in `f64` (48 significant bits of 53, an
/// exponent range `f64` holds), and the error of the `f64` sum is exact too
/// (Knuth's two-sum, which cannot overflow at these magnitudes). The sum is
/// then rounded to odd: kept when exact or already odd, otherwise moved one
/// unit toward the true value, onto its odd neighbour. A value rounded to odd
/// with two more bits than `f32` keeps the information a second rounding
/// needs, so converting it to `f32` rounds the true value once (Boldo and
/// Melquiond, *Emulation of FMA and correctly rounded sums*, 2008). Rounding
/// the `f64` sum to nearest instead would turn a true value just past an `f32`
/// midpoint into the midpoint itself, and the tie would go to even.
///
/// A sum that is not finite has no neighbour to move to and is the answer as
/// it stands: infinities and NaNs propagate as they do in hardware.
pub(super) fn through_f64(a: f32, b: f32, c: f32) -> f32 {
    let product = f64::from(a) * f64::from(b);
    let addend = f64::from(c);
    let sum = product + addend;
    let addend_part = sum - product;
    let error = (product - (sum - addend_part)) + (addend - addend_part);
    let bits = sum.to_bits();
    let inexact_even = error != 0.0 && sum.is_finite() && bits & 1 == 0;
    let odd = match (inexact_even, (error > 0.0) == (sum > 0.0)) {
        (false, _) => bits,
        (true, true) => bits + 1,
        (true, false) => bits - 1,
    };
    f64::from_bits(odd) as f32
}

/// [`through_f64`] on two `f64` lanes at a time, branch-free.
#[cfg(target_arch = "x86_64")]
mod sse2 {
    use core::arch::x86_64::{
        __m128d, __m128i, _mm_add_pd, _mm_and_pd, _mm_and_si128, _mm_andnot_si128,
        _mm_castpd_si128, _mm_castsi128_pd, _mm_cmplt_pd, _mm_cmpneq_pd, _mm_cmpord_pd,
        _mm_cvtpd_ps, _mm_cvtps_pd, _mm_loadu_ps, _mm_movehl_ps, _mm_movelh_ps, _mm_mul_pd,
        _mm_or_si128, _mm_set1_epi64x, _mm_setzero_pd, _mm_storeu_ps, _mm_sub_epi64, _mm_sub_pd,
        _mm_xor_pd,
    };

    /// Lanes per step.
    pub(super) const LANES: usize = 4;

    /// The last bit of an `f64`'s encoding: one unit in the last place, and
    /// the bit that makes an encoding odd.
    const LAST_BIT: i64 = 1;

    /// Four lanes of [`super::through_f64`].
    ///
    /// # Safety
    /// SSE2, which every x86-64 target has; `a`, `b`, `c` point at four
    /// readable `f32`, `out` at four writable ones.
    #[inline]
    pub(super) unsafe fn four(a: *const f32, b: *const f32, c: *const f32, out: *mut f32) {
        let (a, b, c) = (_mm_loadu_ps(a), _mm_loadu_ps(b), _mm_loadu_ps(c));
        let low = _mm_cvtpd_ps(pair(_mm_cvtps_pd(a), _mm_cvtps_pd(b), _mm_cvtps_pd(c)));
        let high = _mm_cvtpd_ps(pair(
            _mm_cvtps_pd(_mm_movehl_ps(a, a)),
            _mm_cvtps_pd(_mm_movehl_ps(b, b)),
            _mm_cvtps_pd(_mm_movehl_ps(c, c)),
        ));
        _mm_storeu_ps(out, _mm_movelh_ps(low, high));
    }

    /// Two lanes of the exact product, the two-sum and the rounding to odd,
    /// left in `f64` for the conversion to round once.
    ///
    /// The odd neighbour needs no test of the last bit: away from zero it is
    /// `bits | 1`, toward zero `(bits - 1) | 1`, each the sum itself when that
    /// is already odd.
    ///
    /// # Safety
    /// SSE2.
    #[inline]
    unsafe fn pair(a: __m128d, b: __m128d, c: __m128d) -> __m128d {
        let zero = _mm_setzero_pd();
        let product = _mm_mul_pd(a, b);
        let sum = _mm_add_pd(product, c);
        let addend_part = _mm_sub_pd(sum, product);
        let error = _mm_add_pd(
            _mm_sub_pd(product, _mm_sub_pd(sum, addend_part)),
            _mm_sub_pd(c, addend_part),
        );

        // `sum - sum` is a NaN exactly when `sum` is not finite.
        let finite = _mm_cmpord_pd(_mm_sub_pd(sum, sum), zero);
        let moved = _mm_castpd_si128(_mm_and_pd(_mm_cmpneq_pd(error, zero), finite));
        let toward_zero = _mm_castpd_si128(_mm_xor_pd(
            _mm_cmplt_pd(error, zero),
            _mm_cmplt_pd(sum, zero),
        ));
        let bits = _mm_castpd_si128(sum);
        let last = _mm_set1_epi64x(LAST_BIT);
        let away = _mm_or_si128(bits, last);
        let nearer = _mm_or_si128(_mm_sub_epi64(bits, last), last);
        let odd = select(toward_zero, nearer, away);
        _mm_castsi128_pd(select(moved, odd, bits))
    }

    /// `if_set` where `mask` is all ones, `if_clear` where it is all zeros.
    ///
    /// # Safety
    /// SSE2.
    #[inline]
    unsafe fn select(mask: __m128i, if_set: __m128i, if_clear: __m128i) -> __m128i {
        _mm_or_si128(
            _mm_and_si128(mask, if_set),
            _mm_andnot_si128(mask, if_clear),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd_dispatch::operands_tests::f32_operands;

    /// The `f64` route rounded to nearest lands on an `f32` midpoint the true
    /// value lies just past, and the tie goes to even: `(1 + 2⁻¹²)²` is the
    /// midpoint between `1 + 2⁻¹¹` and its successor, and a `c` below the `f64`
    /// unit decides the side. Rounding to odd keeps it.
    #[test]
    fn test_through_f64_rounds_once_past_an_f32_midpoint() {
        let a = 1.0 + 2f32.powi(-12);
        let tiny = 2f32.powi(-80);
        let below = 1.0 + 2f32.powi(-11);
        let above = f32::from_bits(below.to_bits() + 1);
        assert_eq!(through_f64(a, a, tiny).to_bits(), above.to_bits());
        assert_eq!(through_f64(a, a, -tiny).to_bits(), below.to_bits());
        assert_eq!(a.mul_add(a, tiny).to_bits(), above.to_bits());
    }

    /// The `f32` route agrees with the platform's fused `mul_add` to the bit,
    /// zeros' signs, subnormals and overflow included, over every triple the
    /// adversarial operands make.
    #[test]
    fn test_through_f64_agrees_with_mul_add_to_the_bit() {
        let operands = f32_operands();
        let scaled: Vec<f32> = operands
            .iter()
            .map(|x| x * 2f32.powi(-100))
            .chain(operands.iter().copied())
            .collect();
        /// Strides over the operand list for `a`, `b` and `c`, and the moduli that
        /// offset the later two by the position of `a`: distinct primes, so the
        /// sampled triples do not fall into a short repeating pattern.
        const A_STRIDE: usize = 3;
        const B_STRIDE: usize = 5;
        const C_STRIDE: usize = 13;
        const B_OFFSET_MODULUS: usize = 7;
        const C_OFFSET_MODULUS: usize = 11;
        for (i, a) in scaled.iter().enumerate().step_by(A_STRIDE) {
            for b in scaled.iter().skip(i % B_OFFSET_MODULUS).step_by(B_STRIDE) {
                for c in scaled.iter().skip(i % C_OFFSET_MODULUS).step_by(C_STRIDE) {
                    let fused = through_f64(*a, *b, *c);
                    let reference = a.mul_add(*b, *c);
                    assert!(
                        fused.to_bits() == reference.to_bits()
                            || (fused.is_nan() && reference.is_nan()),
                        "{a:?} * {b:?} + {c:?}: {fused:?} against {reference:?}"
                    );
                }
            }
        }
        let infinite = through_f64(f32::MAX, 2.0, 0.0);
        assert_eq!(infinite, f32::INFINITY);
        assert!(through_f64(f32::INFINITY, 0.0, 1.0).is_nan());
        assert_eq!(through_f64(0.0, -1.0, -0.0).to_bits(), (-0.0f32).to_bits());
    }

    /// The four-lane step and the lane-by-lane tail answer what `mul_add`
    /// answers, lane by lane, on blocks of the adversarial operands: a block
    /// of eight runs two SSE2 steps, a block of six one step and a tail.
    #[test]
    fn test_lanes_agree_with_mul_add_to_the_bit() {
        /// A block the SSE2 steps cover whole.
        const WHOLE: usize = 8;
        /// A block that leaves a tail after one step.
        const WITH_TAIL: usize = 6;
        let operands = f32_operands();
        /// The three operands a block holds, and the distance between blocks.
        const OPERANDS_PER_BLOCK: usize = 3;
        const BLOCK_STRIDE: usize = 7;
        for window in operands
            .windows(OPERANDS_PER_BLOCK * WHOLE)
            .step_by(BLOCK_STRIDE)
        {
            let (a, rest) = window.split_at(WHOLE);
            let (b, c) = rest.split_at(WHOLE);
            let mut whole = [0.0f32; WHOLE];
            let mut tail = [0.0f32; WITH_TAIL];
            unsafe {
                lanes::<WHOLE>(a.as_ptr(), b.as_ptr(), c.as_ptr(), whole.as_mut_ptr());
                lanes::<WITH_TAIL>(a.as_ptr(), b.as_ptr(), c.as_ptr(), tail.as_mut_ptr());
            }
            for lane in 0..WHOLE {
                let reference = a[lane].mul_add(b[lane], c[lane]);
                let got = whole[lane];
                assert!(
                    got.to_bits() == reference.to_bits() || (got.is_nan() && reference.is_nan()),
                    "lane {lane}: {:?} * {:?} + {:?}: {got:?} against {reference:?}",
                    a[lane],
                    b[lane],
                    c[lane]
                );
                if lane < WITH_TAIL {
                    assert_eq!(tail[lane].to_bits(), got.to_bits(), "lane {lane}");
                }
            }
        }
    }

    /// Every `(1 + k·2⁻¹²)²` with `k` odd is an `f32` midpoint: `1 + k·2⁻¹¹`
    /// fits in `f32`, and `k²·2⁻²⁴` sets the half-unit bit and nothing below.
    /// A `c` below the `f64` unit, of either sign, decides the side, and a zero
    /// leaves the tie to even. Random operands almost never land on a
    /// midpoint, so this family is what holds the rounding to odd.
    #[test]
    fn test_midpoint_family_agrees_with_mul_add_to_the_bit() {
        /// The odd multipliers whose square's cross term still fits in `f32`.
        const ODD_LIMIT: u32 = 1 << 11;
        let step = 2f32.powi(-12);
        let tiny = 2f32.powi(-80);
        for k in (1..ODD_LIMIT).step_by(2) {
            let a = 1.0 + k as f32 * step;
            let xs = [a, a, a, -a];
            let ys = [a, a, a, a];
            let zs = [tiny, -tiny, 0.0, tiny];
            let mut out = [0.0f32; 4];
            unsafe { lanes::<4>(xs.as_ptr(), ys.as_ptr(), zs.as_ptr(), out.as_mut_ptr()) };
            for lane in 0..4 {
                let reference = xs[lane].mul_add(ys[lane], zs[lane]);
                assert_eq!(
                    out[lane].to_bits(),
                    reference.to_bits(),
                    "k {k}, lane {lane}"
                );
                let one = through_f64(xs[lane], ys[lane], zs[lane]);
                assert_eq!(one.to_bits(), reference.to_bits(), "k {k}, lane {lane}");
            }
        }
    }

    /// The four-lane step keeps the midpoint case the rounding to odd exists
    /// for, and lets an infinity and a NaN through.
    #[test]
    fn test_lanes_round_once_past_a_midpoint_and_propagate_the_rest() {
        let a = 1.0 + 2f32.powi(-12);
        let tiny = 2f32.powi(-80);
        let xs = [a, a, f32::MAX, f32::INFINITY];
        let ys = [a, a, 2.0, 0.0];
        let zs = [tiny, -tiny, 0.0, 1.0];
        let mut out = [0.0f32; 4];
        unsafe { lanes::<4>(xs.as_ptr(), ys.as_ptr(), zs.as_ptr(), out.as_mut_ptr()) };
        let below = 1.0 + 2f32.powi(-11);
        assert_eq!(
            out[0].to_bits(),
            f32::from_bits(below.to_bits() + 1).to_bits()
        );
        assert_eq!(out[1].to_bits(), below.to_bits());
        assert_eq!(out[2], f32::INFINITY);
        assert!(out[3].is_nan());
    }
}
