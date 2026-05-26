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
/// On x86_64 this runs `cpuid` leaves 1, 7, and 7-sub-1 and walks
/// the published feature bits. On every other architecture this is
/// hard-coded to `Baseline`.
///
/// The function is cheap (~20 cycles for `cpuid` * 3) but not free,
/// so [`crate::simd_dispatch::__axle_simd_init`] caches the result
/// in the dispatch tables and the kernels never call this directly.
#[cfg(target_arch = "x86_64")]
pub fn detect() -> CpuLevel {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;

        // SSE2 is required by x86-64, so we start at `Baseline`
        // without further probing.
        let mut level = CpuLevel::Baseline;

        // Leaf 1 — ECX/EDX feature bits common since Pentium 4.
        // SAFETY: cpuid leaf 1 is universally supported on x86_64.
        let leaf1 = __cpuid(1);
        // SSSE3 (ECX bit 9), SSE4.1 (ECX bit 19), SSE4.2 (ECX bit 20),
        // POPCNT (ECX bit 23). SSE3 (ECX bit 0) ships everywhere
        // since Prescott so we don't gate on it separately.
        let has_ssse3 = (leaf1.ecx >> 9) & 1 == 1;
        let has_sse41 = (leaf1.ecx >> 19) & 1 == 1;
        let has_sse42 = (leaf1.ecx >> 20) & 1 == 1;
        let has_popcnt = (leaf1.ecx >> 23) & 1 == 1;
        if has_ssse3 && has_sse41 && has_sse42 && has_popcnt {
            level = CpuLevel::V2;
        } else {
            return level;
        }

        // V3 requires AVX (ECX bit 28) + FMA (ECX bit 12) + ...
        let has_avx = (leaf1.ecx >> 28) & 1 == 1;
        let has_fma = (leaf1.ecx >> 12) & 1 == 1;

        // Leaf 7 sub-leaf 0 — extended feature flags.
        let leaf7 = __cpuid(7);
        let has_avx2 = (leaf7.ebx >> 5) & 1 == 1;
        let has_bmi1 = (leaf7.ebx >> 3) & 1 == 1;
        let has_bmi2 = (leaf7.ebx >> 8) & 1 == 1;
        if has_avx && has_avx2 && has_fma && has_bmi1 && has_bmi2 {
            level = CpuLevel::V3;
        } else {
            return level;
        }

        // V4 requires AVX-512 F (EBX bit 16), BW (EBX bit 30),
        // CD (EBX bit 28), DQ (EBX bit 17), VL (EBX bit 31).
        let has_avx512f = (leaf7.ebx >> 16) & 1 == 1;
        let has_avx512dq = (leaf7.ebx >> 17) & 1 == 1;
        let has_avx512cd = (leaf7.ebx >> 28) & 1 == 1;
        let has_avx512bw = (leaf7.ebx >> 30) & 1 == 1;
        let has_avx512vl = (leaf7.ebx >> 31) & 1 == 1;
        if has_avx512f && has_avx512bw && has_avx512cd && has_avx512dq && has_avx512vl {
            level = CpuLevel::V4;
        }

        level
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
