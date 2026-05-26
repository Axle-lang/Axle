//! Fused multiply-add (`a * b + c`) kernels per `(elem, lanes)` shape.
//!
//! Each shape exposes one public `#[no_mangle]` trampoline symbol —
//! `__axle_simd_fma_f32x4`, `…_f32x8`, `…_f64x2`, `…_f64x4` — that the
//! `axle_codegen` SIMD lowering emits a `call` to. The trampoline
//! loads a function pointer (installed by
//! [`crate::simd_dispatch::__axle_simd_init`]) and jumps to the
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
//! - LLVM legalises a `<N x T> load align 1` into the optimal sequence
//!   for the target — usually two `movups` for SSE or one `vmovups`
//!   for AVX. The runtime traffic is one cache line per operand, far
//!   below the FMA's own latency budget.
//!
//! # Multi-versioning
//!
//! For each shape we provide:
//! - **baseline** : SSE2-only, emits `mulps + addps` (or scalar
//!   fallback). Always linkable on x86-64.
//! - **v3** : guarded by `#[target_feature(enable = "avx2,fma")]`,
//!   emits a single `vfmadd231ps` / `vfmadd231pd`.
//!
//! [`install`] populates the dispatch table with the right variant
//! at startup; from then on every call is one `load` of the pointer
//! plus an indirect `call` (predicted perfectly after warm-up).

use super::cpu_features::CpuLevel;
use core::sync::atomic::{AtomicPtr, Ordering};

// ── Type alias: the universal 4-pointer FMA kernel signature. ───────
type FmaFn = unsafe extern "C" fn(*const u8, *const u8, *const u8, *mut u8);

// ── Per-shape dispatch table. `null` until `install` runs — the ─────
// trampolines treat that as the baseline-variant address (set
// statically below) so a missed `init` call still produces a correct
// (if slow) result.
static FMA_F32X4: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static FMA_F32X8: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static FMA_F64X2: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());
static FMA_F64X4: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

/// Install the best FMA kernel for each shape in the dispatch table.
/// Called from [`crate::simd_dispatch::__axle_simd_init`].
pub fn install(level: CpuLevel) {
    install_one(&FMA_F32X4, pick_f32x4(level));
    install_one(&FMA_F32X8, pick_f32x8(level));
    install_one(&FMA_F64X2, pick_f64x2(level));
    install_one(&FMA_F64X4, pick_f64x4(level));
}

fn install_one(slot: &AtomicPtr<()>, kernel: FmaFn) {
    slot.store(kernel as *mut (), Ordering::Release);
}

/// Returns the variant for `f32x4`. AVX2+FMA on V3/V4, otherwise the
/// portable baseline (SSE2 `mulps + addps`).
fn pick_f32x4(level: CpuLevel) -> FmaFn {
    match level {
        CpuLevel::V3 | CpuLevel::V4 => f32x4_v3 as FmaFn,
        CpuLevel::Baseline | CpuLevel::V2 => f32x4_baseline as FmaFn,
    }
}

fn pick_f32x8(level: CpuLevel) -> FmaFn {
    match level {
        CpuLevel::V3 | CpuLevel::V4 => f32x8_v3 as FmaFn,
        CpuLevel::Baseline | CpuLevel::V2 => f32x8_baseline as FmaFn,
    }
}

fn pick_f64x2(level: CpuLevel) -> FmaFn {
    match level {
        CpuLevel::V3 | CpuLevel::V4 => f64x2_v3 as FmaFn,
        CpuLevel::Baseline | CpuLevel::V2 => f64x2_baseline as FmaFn,
    }
}

fn pick_f64x4(level: CpuLevel) -> FmaFn {
    match level {
        CpuLevel::V3 | CpuLevel::V4 => f64x4_v3 as FmaFn,
        CpuLevel::Baseline | CpuLevel::V2 => f64x4_baseline as FmaFn,
    }
}

// ── Trampolines exposed to LLVM-generated code. ─────────────────────
//
// Each one loads the per-shape function pointer and tail-calls it.
// `Relaxed` is sufficient because `install` runs strictly before any
// trampoline (codegen emits `__axle_simd_init` as the first stmt of
// `main`) and the variants are functionally equivalent under data
// races on the pointer slot.

/// `<4 x float> fma`. See [module-level docs](self) for the ABI.
///
/// # Safety
/// Callers must pass valid pointers to `4 * 4 = 16` bytes each;
/// `out` must not alias the input buffers.
#[no_mangle]
pub unsafe extern "C" fn __axle_simd_fma_f32x4(
    a: *const u8,
    b: *const u8,
    c: *const u8,
    out: *mut u8,
) {
    let ptr = FMA_F32X4.load(Ordering::Relaxed);
    let f: FmaFn = if ptr.is_null() {
        f32x4_baseline
    } else {
        core::mem::transmute::<*mut (), FmaFn>(ptr)
    };
    f(a, b, c, out)
}

/// `<8 x float> fma`. See [module-level docs](self) for the ABI.
///
/// # Safety
/// 32-byte buffers; `out` must not alias the inputs.
#[no_mangle]
pub unsafe extern "C" fn __axle_simd_fma_f32x8(
    a: *const u8,
    b: *const u8,
    c: *const u8,
    out: *mut u8,
) {
    let ptr = FMA_F32X8.load(Ordering::Relaxed);
    let f: FmaFn = if ptr.is_null() {
        f32x8_baseline
    } else {
        core::mem::transmute::<*mut (), FmaFn>(ptr)
    };
    f(a, b, c, out)
}

/// `<2 x double> fma`. See [module-level docs](self) for the ABI.
///
/// # Safety
/// 16-byte buffers; `out` must not alias the inputs.
#[no_mangle]
pub unsafe extern "C" fn __axle_simd_fma_f64x2(
    a: *const u8,
    b: *const u8,
    c: *const u8,
    out: *mut u8,
) {
    let ptr = FMA_F64X2.load(Ordering::Relaxed);
    let f: FmaFn = if ptr.is_null() {
        f64x2_baseline
    } else {
        core::mem::transmute::<*mut (), FmaFn>(ptr)
    };
    f(a, b, c, out)
}

/// `<4 x double> fma`. See [module-level docs](self) for the ABI.
///
/// # Safety
/// 32-byte buffers; `out` must not alias the inputs.
#[no_mangle]
pub unsafe extern "C" fn __axle_simd_fma_f64x4(
    a: *const u8,
    b: *const u8,
    c: *const u8,
    out: *mut u8,
) {
    let ptr = FMA_F64X4.load(Ordering::Relaxed);
    let f: FmaFn = if ptr.is_null() {
        f64x4_baseline
    } else {
        core::mem::transmute::<*mut (), FmaFn>(ptr)
    };
    f(a, b, c, out)
}

// ── Baseline variants (always available on x86-64). ─────────────────
//
// These compile under any feature set the host crate is built with.
// On a v3+ runtime they're never selected, but they remain linkable
// so the dispatch table can fall back if `install` is somehow not
// called.

unsafe extern "C" fn f32x4_baseline(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    fma_scalar::<f32, 4>(a, b, c, out)
}
unsafe extern "C" fn f32x8_baseline(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    fma_scalar::<f32, 8>(a, b, c, out)
}
unsafe extern "C" fn f64x2_baseline(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    fma_scalar::<f64, 2>(a, b, c, out)
}
unsafe extern "C" fn f64x4_baseline(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    fma_scalar::<f64, 4>(a, b, c, out)
}

/// Scalar FMA loop — LLVM autovectorises it under the host target
/// features. Used as the baseline variant; on a `+sse2` build LLVM
/// emits `mulps + addps`, on `+fma` builds it folds into
/// `vfmadd231ps`. This is the "always works" path of the dispatch.
unsafe fn fma_scalar<
    T: Copy + core::ops::Mul<Output = T> + core::ops::Add<Output = T>,
    const N: usize,
>(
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
        let ai = *av.add(i);
        let bi = *bv.add(i);
        let ci = *cv.add(i);
        *ov.add(i) = ai * bi + ci;
    }
}

// ── v3 variants (AVX2 + FMA). ───────────────────────────────────────
//
// `target_feature` puts the function into a region where LLVM is
// licensed to emit AVX2 / FMA instructions. The function pointer is
// only installed when `cpuid` confirms the host supports them, so
// running them on a v2 CPU is impossible by construction.

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe extern "C" fn f32x4_v3(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    use core::arch::x86_64::*;
    let av = _mm_loadu_ps(a as *const f32);
    let bv = _mm_loadu_ps(b as *const f32);
    let cv = _mm_loadu_ps(c as *const f32);
    _mm_storeu_ps(out as *mut f32, _mm_fmadd_ps(av, bv, cv));
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe extern "C" fn f32x8_v3(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    use core::arch::x86_64::*;
    let av = _mm256_loadu_ps(a as *const f32);
    let bv = _mm256_loadu_ps(b as *const f32);
    let cv = _mm256_loadu_ps(c as *const f32);
    _mm256_storeu_ps(out as *mut f32, _mm256_fmadd_ps(av, bv, cv));
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe extern "C" fn f64x2_v3(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    use core::arch::x86_64::*;
    let av = _mm_loadu_pd(a as *const f64);
    let bv = _mm_loadu_pd(b as *const f64);
    let cv = _mm_loadu_pd(c as *const f64);
    _mm_storeu_pd(out as *mut f64, _mm_fmadd_pd(av, bv, cv));
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe extern "C" fn f64x4_v3(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    use core::arch::x86_64::*;
    let av = _mm256_loadu_pd(a as *const f64);
    let bv = _mm256_loadu_pd(b as *const f64);
    let cv = _mm256_loadu_pd(c as *const f64);
    _mm256_storeu_pd(out as *mut f64, _mm256_fmadd_pd(av, bv, cv));
}

// On non-x86_64 targets, the v3 stubs are identical to the baseline.
// `install` never selects them (cpu_features::detect → Baseline) but
// the references must resolve for the linker.

#[cfg(not(target_arch = "x86_64"))]
unsafe extern "C" fn f32x4_v3(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    f32x4_baseline(a, b, c, out)
}
#[cfg(not(target_arch = "x86_64"))]
unsafe extern "C" fn f32x8_v3(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    f32x8_baseline(a, b, c, out)
}
#[cfg(not(target_arch = "x86_64"))]
unsafe extern "C" fn f64x2_v3(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    f64x2_baseline(a, b, c, out)
}
#[cfg(not(target_arch = "x86_64"))]
unsafe extern "C" fn f64x4_v3(a: *const u8, b: *const u8, c: *const u8, out: *mut u8) {
    f64x4_baseline(a, b, c, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_fma_f32x8(a: [f32; 8], b: [f32; 8], c: [f32; 8]) -> [f32; 8] {
        let mut out = [0.0f32; 8];
        unsafe {
            __axle_simd_fma_f32x8(
                a.as_ptr() as *const u8,
                b.as_ptr() as *const u8,
                c.as_ptr() as *const u8,
                out.as_mut_ptr() as *mut u8,
            );
        }
        out
    }

    #[test]
    fn fma_f32x8_baseline_matches_scalar() {
        // Force the baseline path (don't call install).
        let a = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let b = [2.0; 8];
        let c = [1.0; 8];
        let expected = [3.0, 5.0, 7.0, 9.0, 11.0, 13.0, 15.0, 17.0];
        let got = run_fma_f32x8(a, b, c);
        for i in 0..8 {
            assert!(
                (got[i] - expected[i]).abs() < 1e-6,
                "lane {i}: got {} expected {}",
                got[i],
                expected[i],
            );
        }
    }

    #[test]
    fn fma_f64x4_with_install_picks_runtime_variant() {
        crate::simd_dispatch::__axle_simd_init();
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
            assert!(
                (out[i] - expected[i]).abs() < 1e-9,
                "lane {i}: got {} expected {}",
                out[i],
                expected[i],
            );
        }
    }
}
