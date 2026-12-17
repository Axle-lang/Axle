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
//! | Kernel | Installed when | How it fuses |
//! |---|---|---|
//! | **fused** | `cpuid` reports FMA3 and AVX and the OS saves `ymm` (`FmaUnit::Fused`), AVX2 or not | one `vfmadd` per vector, under `#[target_feature(enable = "avx,fma")]` |
//! | **baseline** `f32` | every other host | exact through `f64`, rounded to odd (`fused_f32`): four lanes per SSE2 step, no call, no branch |
//! | **baseline** `f64` | every other host | `f64::mul_add` per lane, a libm call |
//!
//! Every kernel rounds each lane once, so a host never changes a result: a
//! separate multiply and add round twice and would make the answer depend on
//! the CPU the program happens to run on.
//!
//! The caller is compiled for the build's level, whose registers are 128 bits
//! wide: a 256-bit operand reaches its slot as two 16-byte stores. A fused
//! kernel reads it back as the same two halves, each load the size of the
//! store it follows, so the store forwards to it instead of stalling a 32-byte
//! load that spans two pending stores.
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

use super::cpu_features::FmaUnit;
use super::fused_f32;

/// Universal 4-pointer FMA kernel signature. Common to every shape
/// so the dispatch table can be `AtomicPtr<()>`-sized and trampoline
/// `transmute` stays tiny.
type FmaFn = unsafe extern "C" fn(*const u8, *const u8, *const u8, *mut u8);

/// A lane type with a single-rounding `a * b + c` over a block of lanes.
trait FusedMulAdd: Copy {
    /// `out[i] = a[i] * b[i] + c[i]` for `N` lanes, each rounded once.
    ///
    /// # Safety
    /// `a`, `b` and `c` point at `N` readable lanes, `out` at `N` writable
    /// ones that alias none of them.
    unsafe fn fused_lanes<const N: usize>(
        a: *const Self,
        b: *const Self,
        c: *const Self,
        out: *mut Self,
    );
}

impl FusedMulAdd for f32 {
    unsafe fn fused_lanes<const N: usize>(
        a: *const f32,
        b: *const f32,
        c: *const f32,
        out: *mut f32,
    ) {
        fused_f32::lanes::<N>(a, b, c, out)
    }
}

impl FusedMulAdd for f64 {
    unsafe fn fused_lanes<const N: usize>(
        a: *const f64,
        b: *const f64,
        c: *const f64,
        out: *mut f64,
    ) {
        for i in 0..N {
            *out.add(i) = (*a.add(i)).mul_add(*b.add(i), *c.add(i));
        }
    }
}

/// The baseline: the path of a host with no FMA unit, and the reference the
/// fused kernels agree with.
unsafe fn fma_scalar<T: FusedMulAdd, const N: usize>(
    a: *const u8,
    b: *const u8,
    c: *const u8,
    out: *mut u8,
) {
    T::fused_lanes::<N>(a as *const T, b as *const T, c as *const T, out as *mut T)
}

/// Define one FMA shape: dispatch slot, trampoline, baseline kernel, fused
/// kernel (FMA3 on x86_64, baseline-alias elsewhere), one invocation per
/// `(lane_type, lanes)` pair.
///
/// `$avx_load` / `$avx_store` / `$avx_fma` are what the fused kernel is made
/// of: `_mm_loadu_ps` / `_mm_storeu_ps` / `_mm_fmadd_ps` for a 128-bit float
/// shape; for a 256-bit one, a load by halves ([`load_halves_ps`]) and the
/// `_mm256_*` store and multiply-add.
macro_rules! define_fma_shape {
    (
        $(#[$attr:meta])*
        shape = ($lane:ty, $lanes:literal),
        trampoline = $tramp:ident,
        slot = $slot:ident,
        baseline = $baseline:ident,
        fused = $fused:ident,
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
        #[target_feature(enable = "avx,fma")]
        unsafe extern "C" fn $fused(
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
        unsafe extern "C" fn $fused(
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
                // SAFETY: `install` is the slot's only writer, and it stores
                // nothing but `FmaFn` pointers cast to `*mut ()`; the slot is
                // not null here, so it holds one of them.
                mem::transmute::<*mut (), FmaFn>(ptr)
            };
            f(a, b, c, out)
        }
    };
}

/// Every FMA shape, each defined by [`define_fma_shape!`], and the list of
/// the shapes defined, which a test holds to
/// `axle_common::limits::SIMD_DISPATCH_SHAPES`: the list codegen routes to these
/// trampolines is the list the runtime defines, by construction rather than by
/// a second literal.
macro_rules! define_fma_shapes {
    ($(
        {
            $(#[$attr:meta])*
            shape = ($lane:ty, $lanes:literal),
            trampoline = $tramp:ident,
            slot = $slot:ident,
            baseline = $baseline:ident,
            fused = $fused:ident,
            avx { $avx_load:ident, $avx_store:ident, $avx_fma:ident, }
        }
    )*) => {
        $(
            define_fma_shape! {
                $(#[$attr])*
                shape = ($lane, $lanes),
                trampoline = $tramp,
                slot = $slot,
                baseline = $baseline,
                fused = $fused,
                avx { $avx_load, $avx_store, $avx_fma, }
            }
        )*

        /// The `(lane type, lanes)` of every shape defined above, in order.
        #[cfg(test)]
        const DEFINED_SHAPES: &[(&str, u32)] = &[$((stringify!($lane), $lanes)),*];
    };
}

/// Eight `f32` read as the two 16-byte halves the caller stored.
///
/// # Safety
/// `p` points at eight readable `f32`; the host has AVX.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn load_halves_ps(p: *const f32) -> core::arch::x86_64::__m256 {
    use core::arch::x86_64::_mm256_loadu2_m128;
    /// The lane the upper half starts at.
    const UPPER: usize = 4;
    _mm256_loadu2_m128(p.add(UPPER), p)
}

/// Four `f64` read as the two 16-byte halves the caller stored.
///
/// # Safety
/// `p` points at four readable `f64`; the host has AVX.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn load_halves_pd(p: *const f64) -> core::arch::x86_64::__m256d {
    use core::arch::x86_64::_mm256_loadu2_m128d;
    /// The lane the upper half starts at.
    const UPPER: usize = 2;
    _mm256_loadu2_m128d(p.add(UPPER), p)
}

define_fma_shapes! {
    {
        /// `<4 x float> fma` — 16-byte buffers.
        shape = (f32, 4),
        trampoline = __axle_simd_fma_f32x4,
        slot = FMA_F32X4,
        baseline = fma_f32x4_baseline,
        fused = fma_f32x4_fused,
        avx { _mm_loadu_ps, _mm_storeu_ps, _mm_fmadd_ps, }
    }
    {
        /// `<8 x float> fma` — 32-byte buffers.
        shape = (f32, 8),
        trampoline = __axle_simd_fma_f32x8,
        slot = FMA_F32X8,
        baseline = fma_f32x8_baseline,
        fused = fma_f32x8_fused,
        avx { load_halves_ps, _mm256_storeu_ps, _mm256_fmadd_ps, }
    }
    {
        /// `<2 x double> fma` — 16-byte buffers.
        shape = (f64, 2),
        trampoline = __axle_simd_fma_f64x2,
        slot = FMA_F64X2,
        baseline = fma_f64x2_baseline,
        fused = fma_f64x2_fused,
        avx { _mm_loadu_pd, _mm_storeu_pd, _mm_fmadd_pd, }
    }
    {
        /// `<4 x double> fma` — 32-byte buffers.
        shape = (f64, 4),
        trampoline = __axle_simd_fma_f64x4,
        slot = FMA_F64X4,
        baseline = fma_f64x4_baseline,
        fused = fma_f64x4_fused,
        avx { load_halves_pd, _mm256_storeu_pd, _mm256_fmadd_pd, }
    }
}

/// Install the best FMA kernel for each shape in the dispatch table.
/// Called from [`crate::simd_dispatch::__axle_simd_init`].
pub fn install(unit: FmaUnit) {
    macro_rules! pick {
        ($slot:ident, $baseline:ident, $fused:ident) => {
            let f: FmaFn = match unit {
                FmaUnit::Fused => $fused,
                FmaUnit::Absent => $baseline,
            };
            $slot.store(f as *mut (), Ordering::Release);
        };
    }
    pick!(FMA_F32X4, fma_f32x4_baseline, fma_f32x4_fused);
    pick!(FMA_F32X8, fma_f32x8_baseline, fma_f32x8_fused);
    pick!(FMA_F64X2, fma_f64x2_baseline, fma_f64x2_fused);
    pick!(FMA_F64X4, fma_f64x4_baseline, fma_f64x4_fused);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, PoisonError};

    use crate::simd_dispatch::cpu_features;
    use crate::simd_dispatch::operands_tests::{f32_operands, f64_operands};

    /// Held by every test that rewrites the process-wide trampoline slots, so
    /// two of them never interleave an install with the call that reads it.
    static SLOT_WRITERS: Mutex<()> = Mutex::new(());

    /// The distance between the operand windows compared, so the comparison
    /// covers the list without visiting every overlapping window.
    #[cfg(target_arch = "x86_64")]
    const WINDOW_STRIDE: usize = 5;

    /// How many rotations of a window serve as the second and third operand.
    #[cfg(target_arch = "x86_64")]
    const SHIFTS: usize = 2;

    /// Every lane of `baseline` and `fused` must agree to the bit on
    /// `lanes`-wide windows of `operands`, three windows at a time. A NaN
    /// carries a payload the two implementations may fill differently, so two
    /// NaNs agree.
    #[cfg(target_arch = "x86_64")]
    fn assert_same_bits<T: Copy + core::fmt::Debug + LaneBits, const N: usize>(
        operands: &[T],
        baseline: FmaFn,
        fused: FmaFn,
    ) {
        for window in operands.windows(N).step_by(WINDOW_STRIDE) {
            for shift in 1..=SHIFTS {
                let a: [T; N] = core::array::from_fn(|i| window[i]);
                let b: [T; N] = core::array::from_fn(|i| window[(i + shift) % N]);
                let c: [T; N] = core::array::from_fn(|i| window[(i + 2 * shift + 1) % N]);
                let (mut by_base, mut by_fused) = (a, a);
                unsafe {
                    baseline(
                        a.as_ptr() as *const u8,
                        b.as_ptr() as *const u8,
                        c.as_ptr() as *const u8,
                        by_base.as_mut_ptr() as *mut u8,
                    );
                    fused(
                        a.as_ptr() as *const u8,
                        b.as_ptr() as *const u8,
                        c.as_ptr() as *const u8,
                        by_fused.as_mut_ptr() as *mut u8,
                    );
                }
                for lane in 0..N {
                    let (x, y) = (by_base[lane], by_fused[lane]);
                    assert!(
                        x.lane_bits() == y.lane_bits() || (x.is_nan_lane() && y.is_nan_lane()),
                        "lane {lane}: baseline {x:?} against fused {y:?} for {:?} * {:?} + {:?}",
                        a[lane],
                        b[lane],
                        c[lane]
                    );
                }
            }
        }
    }

    /// The bits and the NaN test of both lane types, so one helper serves
    /// `f32` and `f64`.
    #[cfg(target_arch = "x86_64")]
    trait LaneBits {
        fn lane_bits(&self) -> u64;
        fn is_nan_lane(&self) -> bool;
    }

    #[cfg(target_arch = "x86_64")]
    impl LaneBits for f32 {
        fn lane_bits(&self) -> u64 {
            u64::from(self.to_bits())
        }
        fn is_nan_lane(&self) -> bool {
            self.is_nan()
        }
    }

    #[cfg(target_arch = "x86_64")]
    impl LaneBits for f64 {
        fn lane_bits(&self) -> u64 {
            self.to_bits()
        }
        fn is_nan_lane(&self) -> bool {
            self.is_nan()
        }
    }

    /// The contract the dispatch rests on: the kernel a CPU gets and the kernel
    /// another CPU gets answer with the same bits. Runs where the host can
    /// execute the fused kernels; elsewhere there is nothing to compare.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_fused_and_baseline_kernels_agree_to_the_bit_on_adversarial_operands() {
        let host = crate::simd_dispatch::cpu_features::detect_host();
        if host.fma != FmaUnit::Fused {
            // The fused kernels cannot run here; what still holds is that a host
            // the probe calls FMA-less is never one it ranks at `v3` or above,
            // whose switch would then pick copies that need the unit.
            assert!(
                host.level < crate::simd_dispatch::cpu_features::CpuLevel::V3,
                "a host with no FMA unit was ranked {:?}",
                host.level
            );
            eprintln!("skipped: the host has no FMA unit, so the fused kernels are not run");
            return;
        }
        let wide = f64_operands();
        let narrow = f32_operands();
        assert_same_bits::<f64, 2>(&wide, fma_f64x2_baseline, fma_f64x2_fused);
        assert_same_bits::<f64, 4>(&wide, fma_f64x4_baseline, fma_f64x4_fused);
        assert_same_bits::<f32, 4>(&narrow, fma_f32x4_baseline, fma_f32x4_fused);
        assert_same_bits::<f32, 8>(&narrow, fma_f32x8_baseline, fma_f32x8_fused);
    }

    /// The shapes codegen sends to a trampoline are the shapes defined here:
    /// one missing is a link error, one extra a kernel never called.
    #[test]
    fn test_defined_shapes_are_the_dispatch_shapes_codegen_routes() {
        assert_eq!(DEFINED_SHAPES, axle_common::limits::SIMD_DISPATCH_SHAPES);
    }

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
    fn test_install_for_the_hosts_unit_serves_the_trampoline_with_the_fused_result() {
        let _slots = SLOT_WRITERS.lock().unwrap_or_else(PoisonError::into_inner);
        install(cpu_features::detect_host().fma);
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
