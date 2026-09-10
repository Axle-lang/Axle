//! Horizontal reductions (`sum` / `max` / `min`) per
//! `(elem, lanes, op)` triple.
//!
//! Symbol naming mirrors [`super::fma`]:
//! `__axle_simd_reduce_<op>_<elem>x<lanes>` — for example
//! `__axle_simd_reduce_fadd_f32x8`, `__axle_simd_reduce_fmin_f64x4`.
//!
//! # ABI
//!
//! Reductions take **2 pointer arguments**: `(in, out)` where `in`
//! points at `lanes * sizeof(elem)` bytes of input and `out` points
//! at one `elem`-sized cell receiving the scalar result.
//!
//! # Multi-versioning
//!
//! - **`sum`** ships a portable scalar baseline (LLVM autovectorises)
//!   and a `target_feature(avx2)` variant emitting AVX horizontal-add
//!   sequences. Both produce the same lane-by-lane sum order, modulo
//!   floating-point associativity tolerated for sums.
//! - **`max` / `min`** have one kernel, the scalar baseline: a chain of
//!   `_mm_max_*` collapses to the throughput LLVM already reaches by
//!   autovectorising the loop, so a second variant would buy nothing.
//!
//! The dispatch table writes use `Ordering::Release` to pair with the
//! trampoline's `Acquire` load, so a caller that observes an installed
//! kernel pointer also observes every write `install` made before it.
//! On x86 the `Acquire` load is a plain `mov` — the contract is honoured
//! at no cost.

use core::sync::atomic::{AtomicPtr, Ordering};

use super::cpu_features::CpuLevel;

/// Universal `(in*, out*)` reduction kernel signature. Common to
/// every shape so the dispatch slot can be `AtomicPtr<()>`-sized and
/// trampoline `transmute` stays tiny.
type ReduceFn = unsafe extern "C" fn(*const u8, *mut u8);

/// Define a `(sum, max, min)` family for one `(lane, lanes)` shape.
///
/// One macro invocation declares:
/// - three `AtomicPtr<()>` dispatch slots,
/// - three `#[no_mangle] pub unsafe extern "C"` trampolines,
/// - three scalar baseline kernels (the LLVM-autovectorise path).
///
/// V3 variants for `sum` are declared separately because they need
/// shape-specific AVX intrinsics that don't macro-out cleanly.
macro_rules! define_reduce_shape {
    (
        shape = ($lane:ty, $lanes:literal),
        zero = $zero:expr,
        tramp_sum = $tramp_sum:ident, tramp_max = $tramp_max:ident, tramp_min = $tramp_min:ident,
        slot_sum  = $slot_sum:ident,  slot_max  = $slot_max:ident,  slot_min  = $slot_min:ident,
        base_sum  = $base_sum:ident,  base_max  = $base_max:ident,  base_min  = $base_min:ident $(,)?
    ) => {
        static $slot_sum: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
        static $slot_max: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
        static $slot_min: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

        unsafe extern "C" fn $base_sum(input: *const u8, out: *mut u8) {
            let p = input as *const $lane;
            let mut acc: $lane = $zero;
            for i in 0..$lanes {
                acc += *p.add(i);
            }
            *(out as *mut $lane) = acc;
        }
        unsafe extern "C" fn $base_max(input: *const u8, out: *mut u8) {
            let p = input as *const $lane;
            let mut best: $lane = *p;
            for i in 1..$lanes {
                let v = *p.add(i);
                if v > best {
                    best = v;
                }
            }
            *(out as *mut $lane) = best;
        }
        unsafe extern "C" fn $base_min(input: *const u8, out: *mut u8) {
            let p = input as *const $lane;
            let mut best: $lane = *p;
            for i in 1..$lanes {
                let v = *p.add(i);
                if v < best {
                    best = v;
                }
            }
            *(out as *mut $lane) = best;
        }

        define_reduce_trampoline!($tramp_sum, $slot_sum, $base_sum);
        define_reduce_trampoline!($tramp_max, $slot_max, $base_max);
        define_reduce_trampoline!($tramp_min, $slot_min, $base_min);
    };
}

macro_rules! define_reduce_trampoline {
    ($name:ident, $slot:ident, $fallback:ident) => {
        /// # Safety
        /// `input` must point at `lanes × sizeof(elem)` bytes;
        /// `out` at one `elem`-sized cell. See module docs.
        #[no_mangle]
        pub unsafe extern "C" fn $name(input: *const u8, out: *mut u8) {
            let ptr = $slot.load(Ordering::Acquire);
            let f: ReduceFn = if ptr.is_null() {
                $fallback
            } else {
                core::mem::transmute::<*mut (), ReduceFn>(ptr)
            };
            f(input, out)
        }
    };
}

define_reduce_shape! {
    shape = (f32, 4), zero = 0.0f32,
    tramp_sum = __axle_simd_reduce_fadd_f32x4,
    tramp_max = __axle_simd_reduce_fmax_f32x4,
    tramp_min = __axle_simd_reduce_fmin_f32x4,
    slot_sum = SUM_F32X4, slot_max = MAX_F32X4, slot_min = MIN_F32X4,
    base_sum = sum_f32x4_baseline, base_max = max_f32x4_baseline, base_min = min_f32x4_baseline,
}

define_reduce_shape! {
    shape = (f32, 8), zero = 0.0f32,
    tramp_sum = __axle_simd_reduce_fadd_f32x8,
    tramp_max = __axle_simd_reduce_fmax_f32x8,
    tramp_min = __axle_simd_reduce_fmin_f32x8,
    slot_sum = SUM_F32X8, slot_max = MAX_F32X8, slot_min = MIN_F32X8,
    base_sum = sum_f32x8_baseline, base_max = max_f32x8_baseline, base_min = min_f32x8_baseline,
}

define_reduce_shape! {
    shape = (f64, 2), zero = 0.0f64,
    tramp_sum = __axle_simd_reduce_fadd_f64x2,
    tramp_max = __axle_simd_reduce_fmax_f64x2,
    tramp_min = __axle_simd_reduce_fmin_f64x2,
    slot_sum = SUM_F64X2, slot_max = MAX_F64X2, slot_min = MIN_F64X2,
    base_sum = sum_f64x2_baseline, base_max = max_f64x2_baseline, base_min = min_f64x2_baseline,
}

define_reduce_shape! {
    shape = (f64, 4), zero = 0.0f64,
    tramp_sum = __axle_simd_reduce_fadd_f64x4,
    tramp_max = __axle_simd_reduce_fmax_f64x4,
    tramp_min = __axle_simd_reduce_fmin_f64x4,
    slot_sum = SUM_F64X4, slot_max = MAX_F64X4, slot_min = MIN_F64X4,
    base_sum = sum_f64x4_baseline, base_max = max_f64x4_baseline, base_min = min_f64x4_baseline,
}

// ── v3 sum variants — AVX horizontal-add sequences. ─────────────────
//
// SSE3 has the `hadd` family; gating them behind `avx2` is overly
// strict but matches the V3 dispatch level (the install path only
// reaches here when the host is at least V3). The 256-bit shapes
// genuinely need AVX (extractf128 / cast).

#[cfg(target_arch = "x86_64")]
mod x86_v3 {
    use core::arch::x86_64::*;

    #[target_feature(enable = "sse3")]
    pub unsafe extern "C" fn sum_f32x4_v3(input: *const u8, out: *mut u8) {
        let v = _mm_loadu_ps(input as *const f32);
        let s1 = _mm_hadd_ps(v, v);
        let s2 = _mm_hadd_ps(s1, s1);
        _mm_store_ss(out as *mut f32, s2);
    }

    #[target_feature(enable = "avx2")]
    pub unsafe extern "C" fn sum_f32x8_v3(input: *const u8, out: *mut u8) {
        let v = _mm256_loadu_ps(input as *const f32);
        let lo = _mm256_castps256_ps128(v);
        let hi = _mm256_extractf128_ps(v, 1);
        let s = _mm_add_ps(lo, hi);
        let s1 = _mm_hadd_ps(s, s);
        let s2 = _mm_hadd_ps(s1, s1);
        _mm_store_ss(out as *mut f32, s2);
    }

    #[target_feature(enable = "sse3")]
    pub unsafe extern "C" fn sum_f64x2_v3(input: *const u8, out: *mut u8) {
        let v = _mm_loadu_pd(input as *const f64);
        let s = _mm_hadd_pd(v, v);
        _mm_store_sd(out as *mut f64, s);
    }

    #[target_feature(enable = "avx2")]
    pub unsafe extern "C" fn sum_f64x4_v3(input: *const u8, out: *mut u8) {
        let v = _mm256_loadu_pd(input as *const f64);
        let lo = _mm256_castpd256_pd128(v);
        let hi = _mm256_extractf128_pd(v, 1);
        let s = _mm_add_pd(lo, hi);
        let s2 = _mm_hadd_pd(s, s);
        _mm_store_sd(out as *mut f64, s2);
    }
}

/// Install the best reduction kernel for each shape. Called by
/// [`crate::simd_dispatch::__axle_simd_init`]. The V3 sum variants
/// are installed only when `cpuid` confirmed AVX2+FMA; `max` / `min`
/// always use the baseline.
pub fn install(level: CpuLevel) {
    fn put(slot: &AtomicPtr<()>, f: ReduceFn) {
        slot.store(f as *mut (), Ordering::Release);
    }

    let use_v3 = matches!(level, CpuLevel::V3 | CpuLevel::V4);
    let _ = use_v3; // silenced on non-x86_64 where v3 mod is absent

    #[cfg(target_arch = "x86_64")]
    {
        put(
            &SUM_F32X4,
            if use_v3 {
                x86_v3::sum_f32x4_v3
            } else {
                sum_f32x4_baseline
            },
        );
        put(
            &SUM_F32X8,
            if use_v3 {
                x86_v3::sum_f32x8_v3
            } else {
                sum_f32x8_baseline
            },
        );
        put(
            &SUM_F64X2,
            if use_v3 {
                x86_v3::sum_f64x2_v3
            } else {
                sum_f64x2_baseline
            },
        );
        put(
            &SUM_F64X4,
            if use_v3 {
                x86_v3::sum_f64x4_v3
            } else {
                sum_f64x4_baseline
            },
        );
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        put(&SUM_F32X4, sum_f32x4_baseline);
        put(&SUM_F32X8, sum_f32x8_baseline);
        put(&SUM_F64X2, sum_f64x2_baseline);
        put(&SUM_F64X4, sum_f64x4_baseline);
    }

    put(&MAX_F32X4, max_f32x4_baseline);
    put(&MAX_F32X8, max_f32x8_baseline);
    put(&MAX_F64X2, max_f64x2_baseline);
    put(&MAX_F64X4, max_f64x4_baseline);

    put(&MIN_F32X4, min_f32x4_baseline);
    put(&MIN_F32X8, min_f32x8_baseline);
    put(&MIN_F64X2, min_f64x2_baseline);
    put(&MIN_F64X4, min_f64x4_baseline);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sum_f32x4_baseline_matches_naive() {
        let xs: [f32; 4] = [1.0, 2.0, 3.0, 4.0];
        let mut out = 0.0f32;
        unsafe {
            __axle_simd_reduce_fadd_f32x4(
                xs.as_ptr() as *const u8,
                &mut out as *mut f32 as *mut u8,
            );
        }
        assert!((out - 10.0).abs() < 1e-6);
    }

    #[test]
    fn sum_f64x4_after_install_matches_naive() {
        crate::simd_dispatch::__axle_simd_init();
        let xs: [f64; 4] = [10.0, 20.0, 30.0, 40.0];
        let mut out = 0.0f64;
        unsafe {
            __axle_simd_reduce_fadd_f64x4(
                xs.as_ptr() as *const u8,
                &mut out as *mut f64 as *mut u8,
            );
        }
        assert!((out - 100.0).abs() < 1e-9);
    }

    #[test]
    fn max_min_f32x8_extreme_lanes() {
        crate::simd_dispatch::__axle_simd_init();
        let xs: [f32; 8] = [1.0, -2.0, 3.0, -4.0, 5.0, -6.0, 7.0, -8.0];
        let mut hi = 0.0f32;
        let mut lo = 0.0f32;
        unsafe {
            __axle_simd_reduce_fmax_f32x8(xs.as_ptr() as *const u8, &mut hi as *mut f32 as *mut u8);
            __axle_simd_reduce_fmin_f32x8(xs.as_ptr() as *const u8, &mut lo as *mut f32 as *mut u8);
        }
        assert!((hi - 7.0).abs() < 1e-6);
        assert!((lo - -8.0).abs() < 1e-6);
    }

    #[test]
    fn min_f64x2_single_pair() {
        crate::simd_dispatch::__axle_simd_init();
        let xs: [f64; 2] = [42.5, -3.25];
        let mut lo = 0.0f64;
        unsafe {
            __axle_simd_reduce_fmin_f64x2(xs.as_ptr() as *const u8, &mut lo as *mut f64 as *mut u8);
        }
        assert!((lo - -3.25).abs() < 1e-9);
    }

    #[test]
    fn sum_f32x8_after_install_matches_naive() {
        crate::simd_dispatch::__axle_simd_init();
        let xs: [f32; 8] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let mut out = 0.0f32;
        unsafe {
            __axle_simd_reduce_fadd_f32x8(
                xs.as_ptr() as *const u8,
                &mut out as *mut f32 as *mut u8,
            );
        }
        assert!((out - 36.0).abs() < 1e-4);
    }

    #[test]
    fn sum_f64x2_after_install_matches_naive() {
        crate::simd_dispatch::__axle_simd_init();
        let xs: [f64; 2] = [10.5, 20.25];
        let mut out = 0.0f64;
        unsafe {
            __axle_simd_reduce_fadd_f64x2(
                xs.as_ptr() as *const u8,
                &mut out as *mut f64 as *mut u8,
            );
        }
        assert!((out - 30.75).abs() < 1e-9);
    }

    #[test]
    fn max_min_f64x4_extreme_lanes() {
        crate::simd_dispatch::__axle_simd_init();
        let xs: [f64; 4] = [-1.5, 9.5, -20.0, 3.0];
        let mut hi = 0.0f64;
        let mut lo = 0.0f64;
        unsafe {
            __axle_simd_reduce_fmax_f64x4(xs.as_ptr() as *const u8, &mut hi as *mut f64 as *mut u8);
            __axle_simd_reduce_fmin_f64x4(xs.as_ptr() as *const u8, &mut lo as *mut f64 as *mut u8);
        }
        assert!((hi - 9.5).abs() < 1e-9);
        assert!((lo - -20.0).abs() < 1e-9);
    }

    #[test]
    fn max_min_f32x4_single_extreme_lane() {
        crate::simd_dispatch::__axle_simd_init();
        let xs: [f32; 4] = [0.0, -0.5, 100.0, 50.0];
        let mut hi = 0.0f32;
        let mut lo = 0.0f32;
        unsafe {
            __axle_simd_reduce_fmax_f32x4(xs.as_ptr() as *const u8, &mut hi as *mut f32 as *mut u8);
            __axle_simd_reduce_fmin_f32x4(xs.as_ptr() as *const u8, &mut lo as *mut f32 as *mut u8);
        }
        assert!((hi - 100.0).abs() < 1e-6);
        assert!((lo - -0.5).abs() < 1e-6);
    }

    #[test]
    fn install_before_use_is_not_required_baseline_still_correct() {
        // The trampoline must fall back to the scalar baseline when the
        // dispatch slot is still null (i.e. before `__axle_simd_init` ever
        // runs on this kernel) — calling a reduction without an explicit
        // install must not read an uninitialised function pointer.
        // This test only asserts a value is produced correctly; it
        // intentionally does not call `__axle_simd_init` first, relying on
        // whichever state the process is already in (either untouched, in
        // which case the null-slot fallback fires, or already installed by
        // a sibling test, in which case the installed kernel must agree
        // with the baseline anyway since both compute the same sum).
        let xs: [f32; 4] = [2.0, 2.0, 2.0, 2.0];
        let mut out = 0.0f32;
        unsafe {
            __axle_simd_reduce_fadd_f32x4(
                xs.as_ptr() as *const u8,
                &mut out as *mut f32 as *mut u8,
            );
        }
        assert!((out - 8.0).abs() < 1e-6);
    }
}
