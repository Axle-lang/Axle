//! CPU feature probing for SIMD dispatch selection.
//!
//! Implements the `x86-64-v2 / v3 / v4` microarchitecture levels as
//! published by Red Hat / glibc:
//!
//! | Level | Features added on top of the previous level |
//! |---|---|
//! | Baseline (v1) | SSE2 — required by x86-64 itself |
//! | v2 | SSE3, SSSE3, SSE4.1, SSE4.2, POPCNT |
//! | v3 | AVX, AVX2, FMA, BMI1, BMI2 |
//! | v4 | AVX-512 F, BW, CD, DQ, VL |
//!
//! For non-x86_64 hosts ([`detect`] returns `Baseline`) the SIMD
//! dispatch tables resolve to a single portable variant; new
//! architectures wire their own levels here without touching the
//! `simd_dispatch::{fma, reduce}` callers.

/// Microarchitecture level recognised at startup. Higher variants
/// imply every feature of the lower variants.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CpuLevel {
    /// Bare x86-64 (SSE2). On non-x86_64 hosts this is the only
    /// level [`detect`] ever returns.
    Baseline,
    /// SSE3 / SSSE3 / SSE4.1 / SSE4.2 / POPCNT (Nehalem+).
    V2,
    /// AVX / AVX2 / FMA / BMI1 / BMI2 (Haswell+).
    V3,
    /// AVX-512 F + BW + CD + DQ + VL (Skylake-X+).
    V4,
}

/// The registers one level decision reads, taken from `cpuid` and `xgetbv` and
/// kept apart from the probe so the decision is a pure function of them.
#[cfg(target_arch = "x86_64")]
#[derive(Debug, Clone, Copy)]
struct ProbeRegisters {
    /// Highest basic `cpuid` leaf the CPU answers.
    max_leaf: u32,
    /// Leaf 1, ECX.
    leaf1_ecx: u32,
    /// Leaf 7 sub-leaf 0, EBX; zero when the CPU has no leaf 7.
    leaf7_ebx: u32,
    /// `XCR0`, the state components the OS saves and restores; zero when the OS
    /// has not enabled `XSAVE` (no `OSXSAVE` bit).
    xcr0: u64,
}

/// The level the registers admit.
///
/// A feature bit says the CPU has an instruction; `XCR0` says the OS will carry
/// the register state across a context switch. A vector instruction run on a
/// host whose OS has that state off (a hypervisor, a Windows `xsavedisable`)
/// faults with `#UD`, so the AVX levels need both.
#[cfg(target_arch = "x86_64")]
fn level_of(regs: ProbeRegisters) -> CpuLevel {
    // ── x86-64-v2 bits (leaf 1, ECX). ───────────────────────────────
    const ECX_SSSE3: u32 = 1 << 9;
    const ECX_SSE41: u32 = 1 << 19;
    const ECX_SSE42: u32 = 1 << 20;
    const ECX_POPCNT: u32 = 1 << 23;
    const ECX_FMA: u32 = 1 << 12;
    const ECX_AVX: u32 = 1 << 28;
    const V2_MASK: u32 = ECX_SSSE3 | ECX_SSE41 | ECX_SSE42 | ECX_POPCNT;

    // ── x86-64-v3 + v4 bits (leaf 7, sub-leaf 0, EBX). ──────────────
    const EBX_BMI1: u32 = 1 << 3;
    const EBX_AVX2: u32 = 1 << 5;
    const EBX_BMI2: u32 = 1 << 8;
    const EBX_AVX512F: u32 = 1 << 16;
    const EBX_AVX512DQ: u32 = 1 << 17;
    const EBX_AVX512CD: u32 = 1 << 28;
    const EBX_AVX512BW: u32 = 1 << 30;
    const EBX_AVX512VL: u32 = 1 << 31;
    const V4_MASK: u32 = EBX_AVX512F | EBX_AVX512DQ | EBX_AVX512CD | EBX_AVX512BW | EBX_AVX512VL;

    // ── XCR0 state components the OS must enable. ───────────────────
    const XCR0_SSE_AND_YMM: u64 = 0b110;
    const XCR0_OPMASK_AND_ZMM: u64 = 0b1110_0000;

    // SSE2 is mandated by x86-64 itself, so Baseline is always reached
    // without probing. SSE3 (ECX bit 0) ships everywhere since Prescott
    // and is not gated separately.
    if regs.leaf1_ecx & V2_MASK != V2_MASK {
        return CpuLevel::Baseline;
    }

    let has_avx_and_fma = (regs.leaf1_ecx & (ECX_AVX | ECX_FMA)) == (ECX_AVX | ECX_FMA);
    let v3_ebx_mask = EBX_AVX2 | EBX_BMI1 | EBX_BMI2;
    let os_saves_ymm = regs.xcr0 & XCR0_SSE_AND_YMM == XCR0_SSE_AND_YMM;
    if regs.max_leaf < 7
        || !has_avx_and_fma
        || !os_saves_ymm
        || regs.leaf7_ebx & v3_ebx_mask != v3_ebx_mask
    {
        return CpuLevel::V2;
    }

    let os_saves_zmm = regs.xcr0 & XCR0_OPMASK_AND_ZMM == XCR0_OPMASK_AND_ZMM;
    if regs.leaf7_ebx & V4_MASK == V4_MASK && os_saves_zmm {
        CpuLevel::V4
    } else {
        CpuLevel::V3
    }
}

/// Probe the host CPU and return its microarchitecture level.
///
/// On x86_64 this reads `cpuid` leaves 0, 1 and 7 (sub-leaf 0) and `XCR0`, and
/// hands them to [`level_of`]. On every other architecture this is
/// hard-coded to `Baseline`.
///
/// A handful of reads — cheap, but not free, so
/// [`crate::simd_dispatch::__axle_simd_init`] calls it on every init, and the
/// kernels never call it directly; the level is installed in the dispatch tables.
#[cfg(target_arch = "x86_64")]
pub fn detect() -> CpuLevel {
    use core::arch::x86_64::{__cpuid, __cpuid_count, _xgetbv};

    /// Leaf 1, ECX: the OS has enabled `XSAVE`, so `xgetbv` may be executed.
    const ECX_OSXSAVE: u32 = 1 << 27;

    let (max_leaf, leaf1_ecx) = (__cpuid(0).eax, __cpuid(1).ecx);
    // Leaf 7 is read only when it is within the highest basic leaf the CPU answers.
    let leaf7_ebx = if max_leaf >= 7 {
        __cpuid_count(7, 0).ebx
    } else {
        0
    };
    let xcr0 = if leaf1_ecx & ECX_OSXSAVE != 0 {
        // SAFETY: `OSXSAVE` is set, so the OS has enabled `XSAVE` and `xgetbv`
        // does not fault; register 0 is `XCR0`.
        unsafe { _xgetbv(0) }
    } else {
        0
    };
    level_of(ProbeRegisters {
        max_leaf,
        leaf1_ecx,
        leaf7_ebx,
        xcr0,
    })
}

#[cfg(not(target_arch = "x86_64"))]
pub fn detect() -> CpuLevel {
    CpuLevel::Baseline
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `x86-64-v2` ECX bits plus AVX and FMA: SSSE3, SSE4.1, SSE4.2, POPCNT, FMA, AVX.
    #[cfg(target_arch = "x86_64")]
    const ECX_V3: u32 = (1 << 9) | (1 << 19) | (1 << 20) | (1 << 23) | (1 << 12) | (1 << 28);
    /// BMI1, AVX2 and BMI2.
    #[cfg(target_arch = "x86_64")]
    const EBX_V3: u32 = (1 << 3) | (1 << 5) | (1 << 8);
    /// AVX-512 F, DQ, CD, BW and VL.
    #[cfg(target_arch = "x86_64")]
    const EBX_AVX512: u32 = (1 << 16) | (1 << 17) | (1 << 28) | (1 << 30) | (1 << 31);
    /// `XCR0`: SSE and YMM state.
    #[cfg(target_arch = "x86_64")]
    const XCR0_YMM: u64 = 0b110;
    /// `XCR0`: opmask and the two ZMM state components.
    #[cfg(target_arch = "x86_64")]
    const XCR0_ZMM: u64 = 0b1110_0000;

    #[cfg(target_arch = "x86_64")]
    fn registers(leaf1_ecx: u32, leaf7_ebx: u32, xcr0: u64) -> ProbeRegisters {
        ProbeRegisters {
            max_leaf: 7,
            leaf1_ecx,
            leaf7_ebx,
            xcr0,
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_a_cpu_without_the_v2_bits_is_baseline() {
        assert_eq!(level_of(registers(0, EBX_V3, XCR0_YMM)), CpuLevel::Baseline);
    }

    /// The feature bits say the CPU has AVX2; `XCR0` says the OS will not carry
    /// its register state, so running a `ymm` instruction would fault.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_an_avx2_cpu_whose_os_saves_no_ymm_state_is_v2() {
        assert_eq!(level_of(registers(ECX_V3, EBX_V3, 0)), CpuLevel::V2);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_an_avx2_cpu_with_ymm_state_is_v3() {
        assert_eq!(level_of(registers(ECX_V3, EBX_V3, XCR0_YMM)), CpuLevel::V3);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_an_avx512_cpu_whose_os_saves_no_zmm_state_is_v3() {
        assert_eq!(
            level_of(registers(ECX_V3, EBX_V3 | EBX_AVX512, XCR0_YMM)),
            CpuLevel::V3
        );
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_an_avx512_cpu_with_zmm_state_is_v4() {
        assert_eq!(
            level_of(registers(ECX_V3, EBX_V3 | EBX_AVX512, XCR0_YMM | XCR0_ZMM)),
            CpuLevel::V4
        );
    }

    /// A CPU that answers no leaf 7 has no AVX2 to claim, whatever EBX holds.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_a_cpu_with_no_leaf_seven_is_v2() {
        let regs = ProbeRegisters {
            max_leaf: 6,
            ..registers(ECX_V3, EBX_V3, XCR0_YMM)
        };
        assert_eq!(level_of(regs), CpuLevel::V2);
    }

    #[test]
    fn detect_returns_at_least_baseline() {
        // Every host we run tests on is at least baseline.
        let level = detect();
        assert!(level >= CpuLevel::Baseline);
    }

    #[test]
    fn level_ordering_matches_published_hierarchy() {
        assert!(CpuLevel::Baseline < CpuLevel::V2);
        assert!(CpuLevel::V2 < CpuLevel::V3);
        assert!(CpuLevel::V3 < CpuLevel::V4);
    }

    #[test]
    fn detect_is_idempotent() {
        // Two back-to-back probes return the same level; no
        // hidden state between calls.
        assert_eq!(detect(), detect());
    }
}
