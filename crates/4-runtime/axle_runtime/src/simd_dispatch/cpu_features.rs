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

/// Probe the host CPU and return its microarchitecture level.
///
/// On x86_64 this runs `cpuid` leaves 1 and 7 (sub-leaf 0) and walks
/// the published feature bits. On every other architecture this is
/// hard-coded to `Baseline`.
///
/// Cheap (~40 cycles for two `cpuid` reads) but not free, so
/// [`crate::simd_dispatch::__axle_simd_init`] caches the result in
/// the dispatch tables and the kernels never call this directly.
#[cfg(target_arch = "x86_64")]
pub fn detect() -> CpuLevel {
    use std::arch::x86_64::__cpuid;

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

    // SSE2 is mandated by x86-64 itself, so Baseline is always reached
    // without probing. SSE3 (ECX bit 0) ships everywhere since Prescott
    // and is not gated separately.
    // SAFETY: cpuid leaf 1 is universally supported on x86_64.
    let leaf1 = unsafe { __cpuid(1) };
    if leaf1.ecx & V2_MASK != V2_MASK {
        return CpuLevel::Baseline;
    }

    let has_avx_and_fma = (leaf1.ecx & (ECX_AVX | ECX_FMA)) == (ECX_AVX | ECX_FMA);
    // SAFETY: cpuid leaf 7 (sub-leaf 0) is supported on every x86_64 that
    // reports leaf 1 above — always the case here (this line is reached only
    // past the leaf-1 read).
    let leaf7 = unsafe { __cpuid(7) };
    let v3_ebx_mask = EBX_AVX2 | EBX_BMI1 | EBX_BMI2;
    if !has_avx_and_fma || leaf7.ebx & v3_ebx_mask != v3_ebx_mask {
        return CpuLevel::V2;
    }

    if leaf7.ebx & V4_MASK == V4_MASK {
        CpuLevel::V4
    } else {
        CpuLevel::V3
    }
}

#[cfg(not(target_arch = "x86_64"))]
pub fn detect() -> CpuLevel {
    CpuLevel::Baseline
}

#[cfg(test)]
mod tests {
    use super::*;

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
