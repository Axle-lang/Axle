//! Horizontal reductions (`sum` / `max` / `min`) per
//! `(elem, lanes, op)` triple.
//!
//! Symbol naming mirrors [`super::fma`]:
//! `__axle_simd_reduce_<op>_<elem>x<lanes>`, e.g.
//! `__axle_simd_reduce_fadd_f32x8`, `…_smax_i32x4`, `…_fmin_f64x4`.
//!
//! # ABI
//!
//! Reductions take **2 pointer arguments**: `(in, out)` where `in`
//! points at `lanes * sizeof(elem)` bytes of input and `out` points
//! at one `elem`-sized cell receiving the scalar result.
//!
//! # Multi-versioning
//!
//! Same convention as FMA: a portable scalar fallback (LLVM
//! autovectorises) plus a `target_feature(avx2)` variant when
//! relevant. Reductions don't gain as dramatically from `+fma` as
//! FMA itself, so we keep the variant set small until profiling
//! identifies a hot spot.

use super::cpu_features::CpuLevel;
use core::sync::atomic::{AtomicPtr, Ordering};

// ── Reduction kinds. ────────────────────────────────────────────────

type ReduceFn = unsafe extern "C" fn(*const u8, *mut u8);

// `sum`, `max`, `min` × the four currently-wired shapes
// (f32x4, f32x8, f64x2, f64x4) — append-only as we extend.
static SUM_F32X4: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static SUM_F32X8: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static SUM_F64X2: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static SUM_F64X4: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

static MAX_F32X4: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static MAX_F32X8: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static MAX_F64X2: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static MAX_F64X4: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

static MIN_F32X4: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static MIN_F32X8: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static MIN_F64X2: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static MIN_F64X4: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

/// Install the best reduction kernels for the host. Called from
/// [`crate::simd_dispatch::__axle_simd_init`].
pub fn install(level: CpuLevel) {
    let use_v3 = matches!(level, CpuLevel::V3 | CpuLevel::V4);

    install_one(
        &SUM_F32X4,
        if use_v3 {
            sum_f32x4_v3 as ReduceFn
        } else {
            sum_f32x4_baseline
        },
    );
    install_one(
        &SUM_F32X8,
        if use_v3 {
            sum_f32x8_v3 as ReduceFn
        } else {
            sum_f32x8_baseline
        },
    );
    install_one(
        &SUM_F64X2,
        if use_v3 {
            sum_f64x2_v3 as ReduceFn
        } else {
            sum_f64x2_baseline
        },
    );
    install_one(
        &SUM_F64X4,
        if use_v3 {
            sum_f64x4_v3 as ReduceFn
        } else {
            sum_f64x4_baseline
        },
    );

    install_one(&MAX_F32X4, max_f32x4_baseline);
    install_one(&MAX_F32X8, max_f32x8_baseline);
    install_one(&MAX_F64X2, max_f64x2_baseline);
    install_one(&MAX_F64X4, max_f64x4_baseline);

    install_one(&MIN_F32X4, min_f32x4_baseline);
    install_one(&MIN_F32X8, min_f32x8_baseline);
    install_one(&MIN_F64X2, min_f64x2_baseline);
    install_one(&MIN_F64X4, min_f64x4_baseline);
}

fn install_one(slot: &AtomicPtr<()>, kernel: ReduceFn) {
    slot.store(kernel as *mut (), Ordering::Release);
}

// ── Trampolines. ────────────────────────────────────────────────────

macro_rules! tramp {
    ($name:ident, $slot:ident, $fallback:ident) => {
        /// # Safety
        /// `in` must point at the lane-data block and `out` at a
        /// matching scalar cell. See module docs.
        #[no_mangle]
        pub unsafe extern "C" fn $name(input: *const u8, out: *mut u8) {
            let ptr = $slot.load(Ordering::Relaxed);
            let f: ReduceFn = if ptr.is_null() {
                $fallback
            } else {
                core::mem::transmute::<*mut (), ReduceFn>(ptr)
            };
            f(input, out)
        }
    };
}

tramp!(__axle_simd_reduce_fadd_f32x4, SUM_F32X4, sum_f32x4_baseline);
tramp!(__axle_simd_reduce_fadd_f32x8, SUM_F32X8, sum_f32x8_baseline);
tramp!(__axle_simd_reduce_fadd_f64x2, SUM_F64X2, sum_f64x2_baseline);
tramp!(__axle_simd_reduce_fadd_f64x4, SUM_F64X4, sum_f64x4_baseline);

tramp!(__axle_simd_reduce_fmax_f32x4, MAX_F32X4, max_f32x4_baseline);
tramp!(__axle_simd_reduce_fmax_f32x8, MAX_F32X8, max_f32x8_baseline);
tramp!(__axle_simd_reduce_fmax_f64x2, MAX_F64X2, max_f64x2_baseline);
tramp!(__axle_simd_reduce_fmax_f64x4, MAX_F64X4, max_f64x4_baseline);

tramp!(__axle_simd_reduce_fmin_f32x4, MIN_F32X4, min_f32x4_baseline);
tramp!(__axle_simd_reduce_fmin_f32x8, MIN_F32X8, min_f32x8_baseline);
tramp!(__axle_simd_reduce_fmin_f64x2, MIN_F64X2, min_f64x2_baseline);
tramp!(__axle_simd_reduce_fmin_f64x4, MIN_F64X4, min_f64x4_baseline);

// ── Baseline scalar kernels (LLVM autovectorises). ──────────────────

macro_rules! scalar_kernels {
    ($elem:ty, $lanes:literal, $sum:ident, $max:ident, $min:ident) => {
        unsafe extern "C" fn $sum(input: *const u8, out: *mut u8) {
            let p = input as *const $elem;
            let mut acc: $elem = 0.0;
            for i in 0..$lanes {
                acc += *p.add(i);
            }
            *(out as *mut $elem) = acc;
        }
        unsafe extern "C" fn $max(input: *const u8, out: *mut u8) {
            let p = input as *const $elem;
            let mut best: $elem = *p;
            for i in 1..$lanes {
                let v = *p.add(i);
                if v > best {
                    best = v;
                }
            }
            *(out as *mut $elem) = best;
        }
        unsafe extern "C" fn $min(input: *const u8, out: *mut u8) {
            let p = input as *const $elem;
            let mut best: $elem = *p;
            for i in 1..$lanes {
                let v = *p.add(i);
                if v < best {
                    best = v;
                }
            }
            *(out as *mut $elem) = best;
        }
    };
}

scalar_kernels!(
    f32,
    4,
    sum_f32x4_baseline,
    max_f32x4_baseline,
    min_f32x4_baseline
);
scalar_kernels!(
    f32,
    8,
    sum_f32x8_baseline,
    max_f32x8_baseline,
    min_f32x8_baseline
);
scalar_kernels!(
    f64,
    2,
    sum_f64x2_baseline,
    max_f64x2_baseline,
    min_f64x2_baseline
);
scalar_kernels!(
    f64,
    4,
    sum_f64x4_baseline,
    max_f64x4_baseline,
    min_f64x4_baseline
);

// ── v3 sum variants — AVX horizontal add. ───────────────────────────

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe extern "C" fn sum_f32x4_v3(input: *const u8, out: *mut u8) {
    use core::arch::x86_64::*;
    let v = _mm_loadu_ps(input as *const f32);
    // Horizontal add: [a+b, c+d, a+b, c+d] then [a+b+c+d, ..., ...]
    let s1 = _mm_hadd_ps(v, v);
    let s2 = _mm_hadd_ps(s1, s1);
    _mm_store_ss(out as *mut f32, s2);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe extern "C" fn sum_f32x8_v3(input: *const u8, out: *mut u8) {
    use core::arch::x86_64::*;
    let v = _mm256_loadu_ps(input as *const f32);
    // Combine upper + lower 128-bit halves, then horizontal-add twice.
    let lo = _mm256_castps256_ps128(v);
    let hi = _mm256_extractf128_ps(v, 1);
    let s = _mm_add_ps(lo, hi);
    let s1 = _mm_hadd_ps(s, s);
    let s2 = _mm_hadd_ps(s1, s1);
    _mm_store_ss(out as *mut f32, s2);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe extern "C" fn sum_f64x2_v3(input: *const u8, out: *mut u8) {
    use core::arch::x86_64::*;
    let v = _mm_loadu_pd(input as *const f64);
    let s = _mm_hadd_pd(v, v);
    _mm_store_sd(out as *mut f64, s);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe extern "C" fn sum_f64x4_v3(input: *const u8, out: *mut u8) {
    use core::arch::x86_64::*;
    let v = _mm256_loadu_pd(input as *const f64);
    let lo = _mm256_castpd256_pd128(v);
    let hi = _mm256_extractf128_pd(v, 1);
    let s = _mm_add_pd(lo, hi);
    let s2 = _mm_hadd_pd(s, s);
    _mm_store_sd(out as *mut f64, s2);
}

#[cfg(not(target_arch = "x86_64"))]
mod non_x86 {
    use super::*;
    pub unsafe extern "C" fn sum_f32x4_v3(input: *const u8, out: *mut u8) {
        sum_f32x4_baseline(input, out)
    }
    pub unsafe extern "C" fn sum_f32x8_v3(input: *const u8, out: *mut u8) {
        sum_f32x8_baseline(input, out)
    }
    pub unsafe extern "C" fn sum_f64x2_v3(input: *const u8, out: *mut u8) {
        sum_f64x2_baseline(input, out)
    }
    pub unsafe extern "C" fn sum_f64x4_v3(input: *const u8, out: *mut u8) {
        sum_f64x4_baseline(input, out)
    }
}
#[cfg(not(target_arch = "x86_64"))]
use non_x86::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sum_f32x4_baseline_matches_naive() {
        let xs = [1.0f32, 2.0, 3.0, 4.0];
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
        let xs = [10.0f64, 20.0, 30.0, 40.0];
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
        let xs = [1.0f32, -2.0, 3.0, -4.0, 5.0, -6.0, 7.0, -8.0];
        let mut hi = 0.0f32;
        let mut lo = 0.0f32;
        unsafe {
            __axle_simd_reduce_fmax_f32x8(xs.as_ptr() as *const u8, &mut hi as *mut f32 as *mut u8);
            __axle_simd_reduce_fmin_f32x8(xs.as_ptr() as *const u8, &mut lo as *mut f32 as *mut u8);
        }
        assert!((hi - 7.0).abs() < 1e-6);
        assert!((lo - -8.0).abs() < 1e-6);
    }
}
