//! Fused multiply-add (`a * b + c`) kernels per `(elem, lanes)` shape.
//!
//! Each shape exposes one public `#[no_mangle]` trampoline symbol —
//! `__axle_simd_fma_f32x4`, `…_f32x8`, `…_f64x2`, `…_f64x4` — that the
//! `axle_codegen` SIMD lowering emits a `call` to. The trampoline
//! loads a function pointer (installed by
//! [`crate::simd_dispatch::__axle_simd_init`]) and tail-calls the
//! best variant for the host CPU.
//!
//! # ABI
//!
//! All kernels take **4 pointer arguments**: `(a, b, c, out)`, each
//! pointing at exactly `lanes * sizeof(elem)` bytes of contiguous
//! IEEE-754 data. The output buffer must not alias `a` / `b` / `c`.
//!
//! Pointer-based instead of vector-typed args is intentional:
//! - x86-64 SysV passes `__m256` in YMM registers — but Windows x64
//!   passes it as a hidden pointer. Two different ABIs to maintain.
//! - The caller already allocates each operand in an `alloca` (the
//!   user's `let v : f32x8 = …;` lowers to one), so the spill is paid
//!   for by the source-level binding, not by the call boundary.
//!
//! # Multi-versioning
//!
//! For each shape we provide:
//! - **baseline** : a portable lane-by-lane loop of *fused* multiply-adds
//!   (`mul_add`: one rounding, as the hardware instruction does). On a
//!   host without FMA that is a libm call per lane, slower than a
//!   multiply and an add but the same answer as every other host: a
//!   separate multiply and add round twice and would make the result
//!   depend on the CPU the program happens to run on.
//! - **v3** : guarded by `#[target_feature(enable = "avx2,fma")]`,
//!   emits a single AVX2 FMA instruction unconditionally — installed
//!   only when `cpuid` confirms the host supports it.
//!
//! [`install`] populates the dispatch table with the right variant
//! at startup (storing each pointer with `Release`); from then on every
//! call is one `Acquire` load of the pointer plus an indirect `call`
//! (predicted perfectly after warm-up). The `Acquire`/`Release` pair
//! honours the visibility contract — a caller that observes the installed
//! pointer also observes every write `install` made before it — at zero
//! cost on x86 (a plain `mov`).

use core::sync::atomic::{AtomicPtr, Ordering};
use core::{mem, ptr};

use super::cpu_features::CpuLevel;

/// Universal 4-pointer FMA kernel signature. Common to every shape
/// so the dispatch table can be `AtomicPtr<()>`-sized and trampoline
/// `transmute` stays tiny.
type FmaFn = unsafe extern "C" fn(*const u8, *const u8, *const u8, *mut u8);

/// A lane type with a single-rounding `a * b + c`.
trait FusedMulAdd: Copy {
    fn fused_mul_add(self, factor: Self, addend: Self) -> Self;
}

impl FusedMulAdd for f32 {
    fn fused_mul_add(self, factor: Self, addend: Self) -> Self {
        self.mul_add(factor, addend)
    }
}

impl FusedMulAdd for f64 {
    fn fused_mul_add(self, factor: Self, addend: Self) -> Self {
        self.mul_add(factor, addend)
    }
}

/// Lane-by-lane fused baseline: the "always works" path when the CPU probe
/// returns Baseline / V2, and the reference the AVX2 kernels agree with.
unsafe fn fma_scalar<T: FusedMulAdd, const N: usize>(
    a: *const u8,
    b: *const u8,
    c: *const u8,
    out: *mut u8,
) {
    let av = a as *const T;
    let bv = b as *const T;
    let cv = c as *const T;
    let ov = out as *mut T;
    for i in 0..N {
        *ov.add(i) = (*av.add(i)).fused_mul_add(*bv.add(i), *cv.add(i));
    }
}

/// Define one FMA shape: dispatch slot, trampoline, baseline kernel,
/// v3 kernel (AVX2+FMA on x86_64, baseline-alias elsewhere). One
/// macro invocation per `(lane_type, lanes)` pair collapses the
/// per-shape boilerplate to ~10 lines from ~50.
///
/// `$avx_load` / `$avx_store` / `$avx_fma` are the
/// `core::arch::x86_64` intrinsics used by the v3 variant —
/// `_mm_loadu_ps` / `_mm_storeu_ps` / `_mm_fmadd_ps` for 128-bit
/// float, `_mm256_*` for 256-bit, etc.
macro_rules! define_fma_shape {
    (
        $(#[$attr:meta])*
        shape = ($lane:ty, $lanes:literal),
        trampoline = $tramp:ident,
        slot = $slot:ident,
        baseline = $baseline:ident,
        v3 = $v3:ident,
        avx { $avx_load:ident, $avx_store:ident, $avx_fma:ident, }
    ) => {
        static $slot: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

        unsafe extern "C" fn $baseline(
            a: *const u8,
            b: *const u8,
            c: *const u8,
            out: *mut u8,
        ) {
            fma_scalar::<$lane, $lanes>(a, b, c, out)
        }

        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "avx2,fma")]
        unsafe extern "C" fn $v3(
            a: *const u8,
            b: *const u8,
            c: *const u8,
            out: *mut u8,
        ) {
            use core::arch::x86_64::*;
            let av = $avx_load(a as *const $lane);
            let bv = $avx_load(b as *const $lane);
            let cv = $avx_load(c as *const $lane);
            $avx_store(out as *mut $lane, $avx_fma(av, bv, cv));
        }

        #[cfg(not(target_arch = "x86_64"))]
        unsafe extern "C" fn $v3(
            a: *const u8,
            b: *const u8,
            c: *const u8,
            out: *mut u8,
        ) {
            $baseline(a, b, c, out)
        }

        $(#[$attr])*
        /// # Safety
        /// Caller passes valid pointers to `lanes × sizeof(lane)`
        /// bytes per operand; `out` must not alias the inputs.
        #[no_mangle]
        pub unsafe extern "C" fn $tramp(
            a: *const u8,
            b: *const u8,
            c: *const u8,
            out: *mut u8,
        ) {
            let ptr = $slot.load(Ordering::Acquire);
            let f: FmaFn = if ptr.is_null() {
                $baseline
            } else {
                mem::transmute::<*mut (), FmaFn>(ptr)
            };
            f(a, b, c, out)
        }
    };
}

define_fma_shape! {
    /// `<4 x float> fma` — 16-byte buffers.
    shape = (f32, 4),
    trampoline = __axle_simd_fma_f32x4,
    slot = FMA_F32X4,
    baseline = fma_f32x4_baseline,
    v3 = fma_f32x4_v3,
    avx { _mm_loadu_ps, _mm_storeu_ps, _mm_fmadd_ps, }
}

define_fma_shape! {
    /// `<8 x float> fma` — 32-byte buffers.
    shape = (f32, 8),
    trampoline = __axle_simd_fma_f32x8,
    slot = FMA_F32X8,
    baseline = fma_f32x8_baseline,
    v3 = fma_f32x8_v3,
    avx { _mm256_loadu_ps, _mm256_storeu_ps, _mm256_fmadd_ps, }
}

define_fma_shape! {
    /// `<2 x double> fma` — 16-byte buffers.
    shape = (f64, 2),
    trampoline = __axle_simd_fma_f64x2,
    slot = FMA_F64X2,
    baseline = fma_f64x2_baseline,
    v3 = fma_f64x2_v3,
    avx { _mm_loadu_pd, _mm_storeu_pd, _mm_fmadd_pd, }
}

define_fma_shape! {
    /// `<4 x double> fma` — 32-byte buffers.
    shape = (f64, 4),
    trampoline = __axle_simd_fma_f64x4,
    slot = FMA_F64X4,
    baseline = fma_f64x4_baseline,
    v3 = fma_f64x4_v3,
    avx { _mm256_loadu_pd, _mm256_storeu_pd, _mm256_fmadd_pd, }
}

/// Install the best FMA kernel for each shape in the dispatch table.
/// Called from [`crate::simd_dispatch::__axle_simd_init`].
pub fn install(level: CpuLevel) {
    let use_v3 = matches!(level, CpuLevel::V3 | CpuLevel::V4);
    macro_rules! pick {
        ($slot:ident, $baseline:ident, $v3:ident) => {
            let f: FmaFn = if use_v3 { $v3 } else { $baseline };
            $slot.store(f as *mut (), Ordering::Release);
        };
    }
    pick!(FMA_F32X4, fma_f32x4_baseline, fma_f32x4_v3);
    pick!(FMA_F32X8, fma_f32x8_baseline, fma_f32x8_v3);
    pick!(FMA_F64X2, fma_f64x2_baseline, fma_f64x2_v3);
    pick!(FMA_F64X4, fma_f64x4_baseline, fma_f64x4_v3);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd_dispatch;

    /// `(1 + e)(1 - e) - 1` is `-e²` fused and `0` when the product is rounded
    /// before the subtraction.
    #[test]
    fn test_baseline_f64_keeps_the_single_rounding_of_a_fused_multiply_add() {
        let e = 2f64.powi(-27);
        let a = [1.0 + e, 1.0 + e];
        let b = [1.0 - e, 1.0 - e];
        let c = [-1.0f64, -1.0];
        let mut out = [0.0f64; 2];
        unsafe {
            fma_f64x2_baseline(
                a.as_ptr() as *const u8,
                b.as_ptr() as *const u8,
                c.as_ptr() as *const u8,
                out.as_mut_ptr() as *mut u8,
            );
        }
        assert_eq!(out, [-e * e; 2]);
    }

    #[test]
    fn test_baseline_f32_keeps_the_single_rounding_of_a_fused_multiply_add() {
        let e = 2f32.powi(-13);
        let a = [1.0 + e; 4];
        let b = [1.0 - e; 4];
        let c = [-1.0f32; 4];
        let mut out = [0.0f32; 4];
        unsafe {
            fma_f32x4_baseline(
                a.as_ptr() as *const u8,
                b.as_ptr() as *const u8,
                c.as_ptr() as *const u8,
                out.as_mut_ptr() as *mut u8,
            );
        }
        assert_eq!(out, [-e * e; 4]);
    }

    #[test]
    fn fma_f32x4_baseline_matches_scalar() {
        let a = [1.0f32, 2.0, 3.0, 4.0];
        let b = [2.0f32; 4];
        let c = [1.0f32; 4];
        let expected = [3.0f32, 5.0, 7.0, 9.0];
        let mut out = [0.0f32; 4];
        unsafe {
            __axle_simd_fma_f32x4(
                a.as_ptr() as *const u8,
                b.as_ptr() as *const u8,
                c.as_ptr() as *const u8,
                out.as_mut_ptr() as *mut u8,
            );
        }
        for i in 0..4 {
            assert!((out[i] - expected[i]).abs() < 1e-6, "lane {i}");
        }
    }

    #[test]
    fn fma_f32x8_baseline_matches_scalar() {
        let a: [f32; 8] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let b: [f32; 8] = [2.0; 8];
        let c: [f32; 8] = [1.0; 8];
        let expected = [3.0f32, 5.0, 7.0, 9.0, 11.0, 13.0, 15.0, 17.0];
        let mut out = [0.0f32; 8];
        unsafe {
            __axle_simd_fma_f32x8(
                a.as_ptr() as *const u8,
                b.as_ptr() as *const u8,
                c.as_ptr() as *const u8,
                out.as_mut_ptr() as *mut u8,
            );
        }
        for i in 0..8 {
            assert!(
                (out[i] - expected[i]).abs() < 1e-6,
                "lane {i}: got {} expected {}",
                out[i],
                expected[i]
            );
        }
    }

    #[test]
    fn fma_f64x2_baseline_matches_scalar() {
        let a = [10.0f64, 20.0];
        let b = [3.0f64, 4.0];
        let c = [1.0f64, 2.0];
        let expected = [31.0f64, 82.0];
        let mut out = [0.0f64; 2];
        unsafe {
            __axle_simd_fma_f64x2(
                a.as_ptr() as *const u8,
                b.as_ptr() as *const u8,
                c.as_ptr() as *const u8,
                out.as_mut_ptr() as *mut u8,
            );
        }
        for i in 0..2 {
            assert!((out[i] - expected[i]).abs() < 1e-9, "lane {i}");
        }
    }

    #[test]
    fn fma_f64x4_with_install_picks_runtime_variant() {
        simd_dispatch::__axle_simd_init();
        let a = [2.0f64, 4.0, 6.0, 8.0];
        let b = [3.0f64; 4];
        let c = [1.0f64; 4];
        let expected = [7.0, 13.0, 19.0, 25.0];
        let mut out = [0.0f64; 4];
        unsafe {
            __axle_simd_fma_f64x4(
                a.as_ptr() as *const u8,
                b.as_ptr() as *const u8,
                c.as_ptr() as *const u8,
                out.as_mut_ptr() as *mut u8,
            );
        }
        for i in 0..4 {
            assert!((out[i] - expected[i]).abs() < 1e-9, "lane {i}");
        }
    }
}
