//! Vector math kernels: `sin` and `cos` over four `f32` lanes.
//!
//! The loop vectoriser widens a call to [`sinf`] into a call on a whole vector.
//! With no vector routine to name, the code generator undoes the vector, calls
//! the scalar routine once per lane and rebuilds it.
//!
//! These kernels are the routine it names instead: one call computes four lanes
//! with vector arithmetic.
//!
//! The method is Cephes' single-precision [`sinf`] / [`cosf`]: fold the
//! argument into `[0, pi/4]` by subtracting a multiple of `pi/4` held in three
//! parts (so the subtraction keeps its low bits), then evaluate one of two
//! short polynomials picked by the octant.
//!
//! The result is within a few units in the last place of the scalar routine,
//! not bit-identical to it, which is why the compiler only names these kernels
//! where the function asked for relaxed floating point.
//!
//! Entry: four `f32` lanes, by value. Exit: four results, each lane
//! independent.
//!
//! The file is self-contained on purpose: the build also compiles it alone to
//! LLVM IR, which the compiler folds into the program so the kernel is inlined
//! into the loop that calls it instead of being reached through the archive.
//!
//! The fold loses precision once the argument's magnitude passes
//! [`REDUCTION_LIMIT`], and a NaN or an infinity has no octant; such a lane is
//! handed to the scalar routine, so the kernel is total.

#![cfg(target_arch = "x86_64")]

use core::arch::x86_64::{
    __m128, __m128i, _mm_add_epi32, _mm_add_ps, _mm_and_ps, _mm_and_si128, _mm_andnot_ps,
    _mm_andnot_si128, _mm_castsi128_ps, _mm_cmpeq_epi32, _mm_cmple_ps, _mm_cvtepi32_ps,
    _mm_cvttps_epi32, _mm_loadu_ps, _mm_movemask_ps, _mm_mul_ps, _mm_or_ps, _mm_set1_epi32,
    _mm_set1_ps, _mm_setzero_si128, _mm_slli_epi32, _mm_storeu_ps, _mm_sub_epi32, _mm_sub_ps,
    _mm_xor_ps,
};

/// Lanes per kernel call.
const LANES: usize = 4;

/// Every lane in range: the low four bits of the comparison mask.
const ALL_LANES: i32 = (1 << LANES) - 1;

/// `4 / pi`: the argument in units of an octant.
const OCTANTS_PER_RADIAN: f32 = 1.273_239_5;

/// `pi / 4` split in three, most significant first. Subtracting the parts in
/// turn keeps bits a single constant would round away.
const OCTANT_HIGH: f32 = 0.785_156_25;
const OCTANT_MIDDLE: f32 = 2.418_756_5e-4;
const OCTANT_LOW: f32 = 3.774_895e-8;

/// Coefficients of the sine polynomial on `[0, pi/4]`, highest degree first.
const SINE: [f32; 3] = [-1.951_529_6e-4, 8.332_161e-3, -1.666_665_5e-1];

/// Coefficients of the cosine polynomial on `[0, pi/4]`, highest degree first.
const COSINE: [f32; 3] = [2.443_315_7e-5, -1.388_731_6e-3, 4.166_664_6e-2];

/// Beyond this magnitude the three-part fold no longer isolates the octant.
const REDUCTION_LIMIT: f32 = 8192.0;

/// The sign bit of an `f32`.
const SIGN_BIT: i32 = i32::MIN;

/// Octant bit that selects the cosine polynomial over the sine one.
const POLYNOMIAL_BIT: i32 = 2;

/// Octant bit that flips the sign of the result.
const SIGN_FLIP_BIT: i32 = 4;

/// Left shift that moves [`SIGN_FLIP_BIT`] onto the sign bit of an `f32`.
const SIGN_FLIP_SHIFT: i32 = 29;

extern "C" {
    fn sinf(x: f32) -> f32;
    fn cosf(x: f32) -> f32;
}

/// The argument folded into `[0, pi/4]`, with the octant it came from.
struct Folded {
    /// The remainder, in `[0, pi/4]`.
    remainder: __m128,
    /// The octant index rounded up to even, one per lane.
    octant: __m128i,
}

impl Folded {
    /// Fold `magnitude` (non-negative lanes) by the nearest even octant.
    ///
    /// # Safety
    /// SSE2, which every x86-64 target has.
    #[inline]
    unsafe fn of(magnitude: __m128) -> Self {
        let scaled = _mm_mul_ps(magnitude, _mm_set1_ps(OCTANTS_PER_RADIAN));
        let truncated = _mm_cvttps_epi32(scaled);
        let octant = _mm_andnot_si128(
            _mm_set1_epi32(1),
            _mm_add_epi32(truncated, _mm_set1_epi32(1)),
        );
        let steps = _mm_cvtepi32_ps(octant);
        let mut remainder = _mm_sub_ps(magnitude, _mm_mul_ps(steps, _mm_set1_ps(OCTANT_HIGH)));
        remainder = _mm_sub_ps(remainder, _mm_mul_ps(steps, _mm_set1_ps(OCTANT_MIDDLE)));
        remainder = _mm_sub_ps(remainder, _mm_mul_ps(steps, _mm_set1_ps(OCTANT_LOW)));
        Self { remainder, octant }
    }

    /// The sine polynomial at the remainder.
    #[inline]
    unsafe fn sine(&self) -> __m128 {
        let x = self.remainder;
        let square = _mm_mul_ps(x, x);
        let mut y = _mm_set1_ps(SINE[0]);
        y = _mm_add_ps(_mm_mul_ps(y, square), _mm_set1_ps(SINE[1]));
        y = _mm_add_ps(_mm_mul_ps(y, square), _mm_set1_ps(SINE[2]));
        _mm_add_ps(_mm_mul_ps(_mm_mul_ps(y, square), x), x)
    }

    /// The cosine polynomial at the remainder.
    #[inline]
    unsafe fn cosine(&self) -> __m128 {
        let x = self.remainder;
        let square = _mm_mul_ps(x, x);
        let mut y = _mm_set1_ps(COSINE[0]);
        y = _mm_add_ps(_mm_mul_ps(y, square), _mm_set1_ps(COSINE[1]));
        y = _mm_add_ps(_mm_mul_ps(y, square), _mm_set1_ps(COSINE[2]));
        y = _mm_mul_ps(_mm_mul_ps(y, square), square);
        y = _mm_sub_ps(y, _mm_mul_ps(square, _mm_set1_ps(0.5)));
        _mm_add_ps(y, _mm_set1_ps(1.0))
    }

    /// The polynomial `octant` selects: the cosine one where its
    /// [`POLYNOMIAL_BIT`] is set, the sine one elsewhere.
    #[inline]
    unsafe fn selected(&self, octant: __m128i) -> __m128 {
        let takes_sine = _mm_castsi128_ps(_mm_cmpeq_epi32(
            _mm_and_si128(octant, _mm_set1_epi32(POLYNOMIAL_BIT)),
            _mm_setzero_si128(),
        ));
        _mm_or_ps(
            _mm_and_ps(takes_sine, self.sine()),
            _mm_andnot_ps(takes_sine, self.cosine()),
        )
    }
}

/// The sign bit of each lane whose `octant` has [`SIGN_FLIP_BIT`] set.
#[inline]
unsafe fn sign_flip(octant: __m128i) -> __m128 {
    _mm_castsi128_ps(_mm_slli_epi32::<SIGN_FLIP_SHIFT>(_mm_and_si128(
        octant,
        _mm_set1_epi32(SIGN_FLIP_BIT),
    )))
}

/// The fold's answer beside the argument it was computed from.
struct Answer {
    /// The kernel's argument, sign included.
    argument: __m128,
    /// What the fold computed, right for every lane within
    /// [`REDUCTION_LIMIT`].
    fast: __m128,
}

impl Answer {
    /// The answer with the lanes the fold cannot serve (too large, NaN,
    /// infinite) recomputed by `scalar`.
    ///
    /// The common case is one comparison and one mask test; the recomputation
    /// stays out of line so a loop this is inlined into holds vector code only.
    #[inline(always)]
    unsafe fn with_scalar_lanes(
        self,
        magnitude: __m128,
        scalar: unsafe extern "C" fn(f32) -> f32,
    ) -> __m128 {
        let in_range = _mm_movemask_ps(_mm_cmple_ps(magnitude, _mm_set1_ps(REDUCTION_LIMIT)));
        match in_range {
            ALL_LANES => self.fast,
            _ => self.patched(in_range, scalar),
        }
    }

    /// The answer with each lane whose `in_range` bit is clear replaced by
    /// `scalar` of the argument.
    #[cold]
    #[inline(never)]
    unsafe fn patched(self, in_range: i32, scalar: unsafe extern "C" fn(f32) -> f32) -> __m128 {
        let mut input = [0.0_f32; LANES];
        let mut output = [0.0_f32; LANES];
        _mm_storeu_ps(input.as_mut_ptr(), self.argument);
        _mm_storeu_ps(output.as_mut_ptr(), self.fast);
        for lane in 0..LANES {
            if in_range & (1 << lane) == 0 {
                output[lane] = scalar(input[lane]);
            }
        }
        _mm_loadu_ps(output.as_ptr())
    }
}

/// `sin` of the four lanes of `x`.
#[inline(always)]
unsafe fn sin_lanes(x: __m128) -> __m128 {
    let sign_mask = _mm_castsi128_ps(_mm_set1_epi32(SIGN_BIT));
    let magnitude = _mm_andnot_ps(sign_mask, x);
    let folded = Folded::of(magnitude);
    // An odd function: the argument's sign carries to the result, and the
    // upper half turn flips it once more.
    let sign = _mm_xor_ps(_mm_and_ps(x, sign_mask), sign_flip(folded.octant));
    let fast = _mm_xor_ps(folded.selected(folded.octant), sign);
    Answer { argument: x, fast }.with_scalar_lanes(magnitude, sinf)
}

/// `cos` of the four lanes of `x`.
#[inline(always)]
unsafe fn cos_lanes(x: __m128) -> __m128 {
    let sign_mask = _mm_castsi128_ps(_mm_set1_epi32(SIGN_BIT));
    let magnitude = _mm_andnot_ps(sign_mask, x);
    let folded = Folded::of(magnitude);
    // Cosine is sine a quarter turn ahead: shift the octant by two before
    // reading its bits. The sign flips where the shifted octant lacks the bit.
    let shifted = _mm_sub_epi32(folded.octant, _mm_set1_epi32(POLYNOMIAL_BIT));
    let sign = sign_flip(_mm_andnot_si128(shifted, _mm_set1_epi32(SIGN_FLIP_BIT)));
    let fast = _mm_xor_ps(folded.selected(shifted), sign);
    Answer { argument: x, fast }.with_scalar_lanes(magnitude, cosf)
}

/// `sin` of four lanes.
///
/// The vector crosses by value. A vector is not a type the C ABI names, hence
/// the lint; the only caller is code LLVM generates for the same signature
/// (`<4 x float> (<4 x float>)`), which is what this declaration lowers to, so
/// both sides are the one convention LLVM applies to it.
///
/// # Safety
/// SSE2, which every x86-64 target has; the argument is a plain value.
#[no_mangle]
#[allow(improper_ctypes_definitions)]
pub unsafe extern "C" fn __axle_simd_sin_f32x4(x: __m128) -> __m128 {
    sin_lanes(x)
}

/// `cos` of four lanes; see [`__axle_simd_sin_f32x4`] for the convention.
///
/// # Safety
/// SSE2, which every x86-64 target has; the argument is a plain value.
#[no_mangle]
#[allow(improper_ctypes_definitions)]
pub unsafe extern "C" fn __axle_simd_cos_f32x4(x: __m128) -> __m128 {
    cos_lanes(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far a kernel lane may sit from the scalar routine.
    const TOLERANCE: f32 = 4.0e-7;

    #[allow(improper_ctypes_definitions)]
    type Kernel = unsafe extern "C" fn(__m128) -> __m128;

    fn apply(kernel: Kernel, input: [f32; LANES]) -> [f32; LANES] {
        let mut out = [0.0_f32; LANES];
        // SAFETY: both arrays hold four `f32`, the width of the vector loaded
        // and stored, and SSE2 is the x86-64 baseline.
        unsafe { _mm_storeu_ps(out.as_mut_ptr(), kernel(_mm_loadu_ps(input.as_ptr()))) };
        out
    }

    fn check(kernel: Kernel, reference: fn(f32) -> f32) {
        let mut x = -40.0_f32;
        while x < 40.0 {
            let input = [x, x + 0.013, -x * 3.7, x * 111.0];
            let got = apply(kernel, input);
            for lane in 0..LANES {
                let want = reference(input[lane]);
                assert!(
                    (got[lane] - want).abs() <= TOLERANCE,
                    "lane {lane}: x = {}, kernel {}, scalar {want}",
                    input[lane],
                    got[lane]
                );
            }
            x += 0.0371;
        }
    }

    #[test]
    fn test_sin_f32x4_matches_the_scalar_routine_within_tolerance() {
        check(__axle_simd_sin_f32x4, f32::sin);
    }

    #[test]
    fn test_cos_f32x4_matches_the_scalar_routine_within_tolerance() {
        check(__axle_simd_cos_f32x4, f32::cos);
    }

    /// A lane the fold cannot serve takes the scalar routine's answer, and
    /// the lanes beside it keep theirs.
    #[test]
    fn test_out_of_range_and_non_finite_lanes_take_the_scalar_answer() {
        let input = [1.0e9_f32, f32::NAN, f32::INFINITY, 0.5];
        let got = apply(__axle_simd_sin_f32x4, input);
        assert_eq!(got[0], 1.0e9_f32.sin());
        assert!(got[1].is_nan());
        assert!(got[2].is_nan());
        assert!((got[3] - 0.5_f32.sin()).abs() <= TOLERANCE);
    }

    /// The sign of zero survives: `sin(-0.0)` is `-0.0`.
    #[test]
    fn test_sin_f32x4_keeps_the_sign_of_zero() {
        let input = [-0.0_f32, 0.0, -0.0, 0.0];
        let got = apply(__axle_simd_sin_f32x4, input);
        assert!(got[0].is_sign_negative() && got[0] == 0.0);
        assert!(got[1].is_sign_positive() && got[1] == 0.0);
    }
}
