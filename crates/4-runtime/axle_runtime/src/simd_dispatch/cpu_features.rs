//! CPU feature probing for SIMD dispatch selection.
//!
//! Implements the `x86-64-v2 / v3 / v4` microarchitecture levels as
//! published by Red Hat / glibc:
//!
//! | Level | Features added on top of the previous level |
//! |---|---|
//! | Baseline (v1) | SSE2 — required by x86-64 itself |
//! | v2 | SSE3, SSSE3, SSE4.1, SSE4.2, POPCNT |
//! | v3 | AVX, AVX2, FMA, BMI1, BMI2, F16C, LZCNT, MOVBE |
//! | v4 | AVX-512 F, BW, CD, DQ, VL |
//!
//! For non-x86_64 hosts ([`detect_host`] returns `Baseline`) the SIMD
//! dispatch tables resolve to a single portable variant; new
//! architectures wire their own levels here without touching the
//! `simd_dispatch::fma` callers.

/// Microarchitecture level recognised at startup. Higher variants
/// imply every feature of the lower variants.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CpuLevel {
    /// Bare x86-64 (SSE2). On non-x86_64 hosts this is the only
    /// level [`detect_host`] ever returns.
    Baseline,
    /// SSE3 / SSSE3 / SSE4.1 / SSE4.2 / POPCNT (Nehalem+).
    V2,
    /// AVX / AVX2 / FMA / BMI1 / BMI2 / F16C / LZCNT / MOVBE (Haswell+).
    V3,
    /// AVX-512 F + BW + CD + DQ + VL (Skylake-X+).
    V4,
}

impl CpuLevel {
    /// The level as the CPU-level byte holds it: its position in the ladder,
    /// the scale `axle_common::limits::SIMD_CPU_LEVEL_V3` and `SIMD_CPU_LEVEL_V4`
    /// are written in.
    pub fn ordinal(self) -> u8 {
        match self {
            CpuLevel::Baseline => 0,
            CpuLevel::V2 => 1,
            CpuLevel::V3 => 2,
            CpuLevel::V4 => 3,
        }
    }

    /// This level, or the one `cap` names when that one is lower.
    #[must_use]
    pub fn at_most(self, cap: u8) -> CpuLevel {
        [CpuLevel::V4, CpuLevel::V3, CpuLevel::V2]
            .into_iter()
            .find(|level| *level <= self && level.ordinal() <= cap)
            .unwrap_or(CpuLevel::Baseline)
    }
}

/// Whether the host fuses `a * b + c` in hardware.
///
/// Apart from the level: FMA3 and AVX arrived before AVX2 on some CPUs (AMD
/// Piledriver, Steamroller), which are `V2` by the ladder and still run the
/// fused kernels.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum FmaUnit {
    /// FMA3 and AVX, with the `ymm` state saved by the OS.
    Fused,
    /// No fused instruction the runtime may execute.
    Absent,
}

/// What the startup probe found: the level the switch reads, and the FMA unit
/// the kernels are chosen by.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct HostSimd {
    /// The level the switch into the `x86-64-v3` copies compares.
    pub level: CpuLevel,
    /// The unit the FMA kernels are installed for.
    pub fma: FmaUnit,
}

impl HostSimd {
    /// The host held to `cap`, the ordinal of the highest level it may use. A
    /// cap that lowers the level below `V3` also drops the FMA unit, so a capped
    /// run behaves as a host of that level; a cap that lowers nothing, or no
    /// cap, leaves the host as it is, its FMA unit included (a `V2` host with
    /// FMA3 keeps it).
    #[must_use]
    pub fn capped(self, cap: Option<u8>) -> HostSimd {
        let Some(cap) = cap else {
            return self;
        };

        let level = self.level.at_most(cap);
        let fma = match level == self.level || level >= CpuLevel::V3 {
            true => self.fma,
            false => FmaUnit::Absent,
        };
        HostSimd { level, fma }
    }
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
    /// Leaf 0x8000_0001, ECX; zero when the CPU answers no extended leaf.
    leaf_ext1_ecx: u32,
    /// `XCR0`, the state components the OS saves and restores; zero when the OS
    /// has not enabled `XSAVE` (no `OSXSAVE` bit).
    xcr0: u64,
}

/// The register bits the level decision reads, one name each, so the decision,
/// the probe and the tests name a bit the same way.
#[cfg(target_arch = "x86_64")]
mod bits {
    // ── Leaf 1, ECX. ─────────────────────────────────────────────────
    pub(super) const ECX_SSSE3: u32 = 1 << 9;
    pub(super) const ECX_FMA: u32 = 1 << 12;
    pub(super) const ECX_SSE41: u32 = 1 << 19;
    pub(super) const ECX_SSE42: u32 = 1 << 20;
    pub(super) const ECX_MOVBE: u32 = 1 << 22;
    pub(super) const ECX_POPCNT: u32 = 1 << 23;
    /// The OS has enabled `XSAVE`, so `xgetbv` may be executed.
    pub(super) const ECX_OSXSAVE: u32 = 1 << 27;
    pub(super) const ECX_AVX: u32 = 1 << 28;
    pub(super) const ECX_F16C: u32 = 1 << 29;
    /// Every ECX bit `x86-64-v2` promises.
    pub(super) const ECX_V2_MASK: u32 = ECX_SSSE3 | ECX_SSE41 | ECX_SSE42 | ECX_POPCNT;
    /// Every ECX bit `x86-64-v3` promises: the `x86-64-v2` bits plus FMA, AVX,
    /// MOVBE and F16C. The decision reads the bits one by one, so only the
    /// tests that build a complete register need the union.
    #[cfg(test)]
    pub(super) const ECX_V3_MASK: u32 = ECX_V2_MASK | ECX_FMA | ECX_AVX | ECX_MOVBE | ECX_F16C;

    // ── Leaf 7 sub-leaf 0, EBX. ──────────────────────────────────────
    pub(super) const EBX_BMI1: u32 = 1 << 3;
    pub(super) const EBX_AVX2: u32 = 1 << 5;
    pub(super) const EBX_BMI2: u32 = 1 << 8;
    pub(super) const EBX_AVX512F: u32 = 1 << 16;
    pub(super) const EBX_AVX512DQ: u32 = 1 << 17;
    pub(super) const EBX_AVX512CD: u32 = 1 << 28;
    pub(super) const EBX_AVX512BW: u32 = 1 << 30;
    pub(super) const EBX_AVX512VL: u32 = 1 << 31;
    /// BMI1, AVX2 and BMI2: the EBX bits `x86-64-v3` promises.
    pub(super) const EBX_V3_MASK: u32 = EBX_AVX2 | EBX_BMI1 | EBX_BMI2;
    /// AVX-512 F, DQ, CD, BW and VL: the EBX bits `x86-64-v4` promises.
    pub(super) const EBX_V4_MASK: u32 =
        EBX_AVX512F | EBX_AVX512DQ | EBX_AVX512CD | EBX_AVX512BW | EBX_AVX512VL;

    /// Extended leaf `0x8000_0001`, ECX: LZCNT, which `x86-64-v3` also promises.
    pub(super) const EXT_ECX_LZCNT: u32 = 1 << 5;

    // ── XCR0: the state components the OS must save. ─────────────────
    /// SSE and `ymm` state, which the OS must save for a 256-bit instruction
    /// not to fault.
    pub(super) const XCR0_SSE_AND_YMM: u64 = 0b110;
    /// Opmask and the two `zmm` state components.
    pub(super) const XCR0_OPMASK_AND_ZMM: u64 = 0b1110_0000;
}

#[cfg(target_arch = "x86_64")]
use bits::{
    EBX_V3_MASK, EBX_V4_MASK, ECX_AVX, ECX_F16C, ECX_FMA, ECX_MOVBE, ECX_OSXSAVE, ECX_V2_MASK,
    EXT_ECX_LZCNT, XCR0_OPMASK_AND_ZMM, XCR0_SSE_AND_YMM,
};

#[cfg(target_arch = "x86_64")]
impl ProbeRegisters {
    /// Whether a fused 256-bit instruction may run: the CPU has FMA3 and AVX,
    /// and the OS carries the `ymm` state.
    fn admits_fused_ymm(self) -> bool {
        let has_avx_and_fma = (self.leaf1_ecx & (ECX_AVX | ECX_FMA)) == (ECX_AVX | ECX_FMA);
        let os_saves_ymm = (self.xcr0 & XCR0_SSE_AND_YMM) == XCR0_SSE_AND_YMM;
        has_avx_and_fma && os_saves_ymm
    }
}

/// The level the registers admit.
///
/// A feature bit says the CPU has an instruction; `XCR0` says the OS will carry
/// the register state across a context switch. A vector instruction run on a
/// host whose OS has that state off (a hypervisor, a Windows `xsavedisable`)
/// faults with `#UD`, so the AVX levels need both.
#[cfg(target_arch = "x86_64")]
fn level_of(regs: ProbeRegisters) -> CpuLevel {
    // SSE2 is mandated by x86-64 itself, so Baseline is always reached
    // without probing. SSE3 (ECX bit 0) ships everywhere since Prescott
    // and is not gated separately.
    if (regs.leaf1_ecx & ECX_V2_MASK) != ECX_V2_MASK {
        return CpuLevel::Baseline;
    }

    let has_v3_leaf1 = (regs.leaf1_ecx & (ECX_MOVBE | ECX_F16C)) == (ECX_MOVBE | ECX_F16C);
    let has_v3_leaf7 = (regs.leaf7_ebx & EBX_V3_MASK) == EBX_V3_MASK;
    let has_lzcnt = (regs.leaf_ext1_ecx & EXT_ECX_LZCNT) != 0;
    if regs.max_leaf < 7 || !regs.admits_fused_ymm() || !has_v3_leaf1 || !has_lzcnt || !has_v3_leaf7
    {
        return CpuLevel::V2;
    }

    let os_saves_zmm = (regs.xcr0 & XCR0_OPMASK_AND_ZMM) == XCR0_OPMASK_AND_ZMM;
    match (regs.leaf7_ebx & EBX_V4_MASK) == EBX_V4_MASK && os_saves_zmm {
        true => CpuLevel::V4,
        false => CpuLevel::V3,
    }
}

/// The FMA unit the registers admit: the FMA3 and AVX bits, and the `ymm`
/// state the fused kernels' 256-bit shapes need the OS to carry.
#[cfg(target_arch = "x86_64")]
fn fma_unit_of(regs: ProbeRegisters) -> FmaUnit {
    match regs.admits_fused_ymm() {
        true => FmaUnit::Fused,
        false => FmaUnit::Absent,
    }
}

/// Probe the host for the level and the FMA unit, from one read of the
/// registers.
///
/// On x86_64 this reads `cpuid` leaves 0, 1 and 7 (sub-leaf 0) and `XCR0`, and
/// hands them to [`level_of`]. On every other architecture the level is
/// hard-coded to `Baseline`.
///
/// [`crate::simd_dispatch::__axle_simd_init`] calls it once per init and the
/// kernels never call it: the level is installed in the dispatch tables.
#[cfg(target_arch = "x86_64")]
pub fn detect_host() -> HostSimd {
    let regs = probe_registers();
    HostSimd {
        level: level_of(regs),
        fma: fma_unit_of(regs),
    }
}

#[cfg(target_arch = "x86_64")]
fn probe_registers() -> ProbeRegisters {
    use core::arch::x86_64::{__cpuid, __cpuid_count, _xgetbv};

    /// The basic leaf that reports the structured extended features.
    const LEAF_STRUCTURED_EXTENDED_FEATURES: u32 = 7;
    /// The first extended leaf: its `eax` is the highest extended leaf answered.
    const LEAF_EXTENDED_MAX: u32 = 0x8000_0000;
    /// The extended leaf that reports `LZCNT` in `ecx`.
    const LEAF_EXTENDED_FEATURES: u32 = 0x8000_0001;

    let (max_leaf, leaf1_ecx) = (__cpuid(0).eax, __cpuid(1).ecx);

    // Leaf 7 is read only when it is within the highest basic leaf the CPU answers.
    let leaf7_ebx = match max_leaf >= LEAF_STRUCTURED_EXTENDED_FEATURES {
        true => __cpuid_count(LEAF_STRUCTURED_EXTENDED_FEATURES, 0).ebx,
        false => 0,
    };

    let max_ext_leaf = __cpuid(LEAF_EXTENDED_MAX).eax;
    let leaf_ext1_ecx = match max_ext_leaf >= LEAF_EXTENDED_FEATURES {
        true => __cpuid(LEAF_EXTENDED_FEATURES).ecx,
        false => 0,
    };

    let xcr0 = match leaf1_ecx & ECX_OSXSAVE != 0 {
        // SAFETY: `OSXSAVE` is set, so the OS has enabled `XSAVE` and `xgetbv`
        // does not fault; register 0 is `XCR0`.
        true => unsafe { _xgetbv(0) },
        false => 0,
    };
    ProbeRegisters {
        max_leaf,
        leaf1_ecx,
        leaf7_ebx,
        leaf_ext1_ecx,
        xcr0,
    }
}

#[cfg(not(target_arch = "x86_64"))]
pub fn detect_host() -> HostSimd {
    HostSimd {
        level: CpuLevel::Baseline,
        fma: FmaUnit::Absent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_arch = "x86_64")]
    use super::bits::{
        EBX_V3_MASK, EBX_V4_MASK, ECX_F16C, ECX_MOVBE, ECX_V3_MASK, EXT_ECX_LZCNT,
        XCR0_OPMASK_AND_ZMM, XCR0_SSE_AND_YMM,
    };

    #[cfg(target_arch = "x86_64")]
    fn registers(leaf1_ecx: u32, leaf7_ebx: u32, xcr0: u64) -> ProbeRegisters {
        ProbeRegisters {
            max_leaf: 7,
            leaf1_ecx,
            leaf7_ebx,
            leaf_ext1_ecx: EXT_ECX_LZCNT,
            xcr0,
        }
    }

    /// The bit positions are the architecture's, written out in digits so a
    /// constant mistyped in `bits` cannot be mirrored by the tests reading it.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_bits_are_the_positions_the_architecture_defines() {
        use super::bits::{EBX_AVX2, ECX_AVX, ECX_FMA, ECX_OSXSAVE};

        assert_eq!(ECX_FMA, 1 << 12);
        assert_eq!(ECX_OSXSAVE, 1 << 27);
        assert_eq!(ECX_AVX, 1 << 28);
        assert_eq!(EBX_AVX2, 1 << 5);
        assert_eq!(XCR0_SSE_AND_YMM, 0b110);
        assert_eq!(XCR0_OPMASK_AND_ZMM, 0b1110_0000);
        assert_eq!(EXT_ECX_LZCNT, 1 << 5);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_a_cpu_without_the_v2_bits_is_baseline() {
        assert_eq!(
            level_of(registers(0, EBX_V3_MASK, XCR0_SSE_AND_YMM)),
            CpuLevel::Baseline
        );
    }

    /// The feature bits say the CPU has AVX2; `XCR0` says the OS will not carry
    /// its register state, so running a `ymm` instruction would fault.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_an_avx2_cpu_whose_os_saves_no_ymm_state_is_v2() {
        assert_eq!(
            level_of(registers(ECX_V3_MASK, EBX_V3_MASK, 0)),
            CpuLevel::V2
        );
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_an_avx2_cpu_with_ymm_state_is_v3() {
        assert_eq!(
            level_of(registers(ECX_V3_MASK, EBX_V3_MASK, XCR0_SSE_AND_YMM)),
            CpuLevel::V3
        );
    }

    /// Every instruction `x86-64-v3` promises is required: a CPU missing one is
    /// driven at v2 rather than faulting on it.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_an_avx2_cpu_missing_a_promised_v3_instruction_is_v2() {
        for ecx in [ECX_V3_MASK & !ECX_F16C, ECX_V3_MASK & !ECX_MOVBE] {
            assert_eq!(
                level_of(registers(ecx, EBX_V3_MASK, XCR0_SSE_AND_YMM)),
                CpuLevel::V2
            );
        }
        let no_lzcnt = ProbeRegisters {
            leaf_ext1_ecx: 0,
            ..registers(ECX_V3_MASK, EBX_V3_MASK, XCR0_SSE_AND_YMM)
        };
        assert_eq!(level_of(no_lzcnt), CpuLevel::V2);
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_an_avx512_cpu_whose_os_saves_no_zmm_state_is_v3() {
        assert_eq!(
            level_of(registers(
                ECX_V3_MASK,
                EBX_V3_MASK | EBX_V4_MASK,
                XCR0_SSE_AND_YMM
            )),
            CpuLevel::V3
        );
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_an_avx512_cpu_with_zmm_state_is_v4() {
        assert_eq!(
            level_of(registers(
                ECX_V3_MASK,
                EBX_V3_MASK | EBX_V4_MASK,
                XCR0_SSE_AND_YMM | XCR0_OPMASK_AND_ZMM
            )),
            CpuLevel::V4
        );
    }

    /// A CPU that answers no leaf 7 has no AVX2 to claim, whatever EBX holds.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_level_of_a_cpu_with_no_leaf_seven_is_v2() {
        let regs = ProbeRegisters {
            max_leaf: 6,
            ..registers(ECX_V3_MASK, EBX_V3_MASK, XCR0_SSE_AND_YMM)
        };
        assert_eq!(level_of(regs), CpuLevel::V2);
    }

    /// FMA3 and AVX without AVX2: `V2` by the ladder, fused all the same.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_fma_unit_of_an_fma_cpu_without_avx2_is_fused_at_level_v2() {
        let regs = registers(ECX_V3_MASK, 0, XCR0_SSE_AND_YMM);
        assert_eq!(level_of(regs), CpuLevel::V2);
        assert_eq!(fma_unit_of(regs), FmaUnit::Fused);
    }

    /// The fused kernels' `ymm` loads fault where the OS saves no `ymm` state.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_fma_unit_of_an_fma_cpu_whose_os_saves_no_ymm_state_is_absent() {
        assert_eq!(
            fma_unit_of(registers(ECX_V3_MASK, EBX_V3_MASK, 0)),
            FmaUnit::Absent
        );
        assert_eq!(
            fma_unit_of(registers(0, EBX_V3_MASK, XCR0_SSE_AND_YMM)),
            FmaUnit::Absent
        );
    }

    #[test]
    fn test_host_capped_below_v3_loses_its_fma_unit_and_never_rises() {
        let host = HostSimd {
            level: CpuLevel::V3,
            fma: FmaUnit::Fused,
        };
        assert_eq!(host.capped(None), host);
        assert_eq!(host.capped(Some(CpuLevel::V4.ordinal())), host);
        let held = host.capped(Some(CpuLevel::V2.ordinal()));
        assert_eq!(held.level, CpuLevel::V2);
        assert_eq!(held.fma, FmaUnit::Absent);
        let low = HostSimd {
            level: CpuLevel::V2,
            fma: FmaUnit::Absent,
        };
        assert_eq!(low.capped(Some(CpuLevel::V4.ordinal())), low);
        // FMA3 without AVX2: a cap at or above its own level lowers nothing.
        let piledriver = HostSimd {
            level: CpuLevel::V2,
            fma: FmaUnit::Fused,
        };
        assert_eq!(piledriver.capped(Some(CpuLevel::V2.ordinal())), piledriver);
        assert_eq!(piledriver.capped(Some(CpuLevel::V4.ordinal())), piledriver);
        assert_eq!(
            piledriver.capped(Some(CpuLevel::Baseline.ordinal())).fma,
            FmaUnit::Absent
        );
    }

    /// `AXLE_SIMD_LEVEL=2` makes an AVX-512 host run the v3 copies, `1` the v2
    /// bodies, `0` the baseline; a cap above the host raises nothing.
    #[test]
    fn test_at_most_lowers_a_v4_host_one_rung_per_ordinal_and_never_raises() {
        assert_eq!(CpuLevel::V4.at_most(CpuLevel::V4.ordinal()), CpuLevel::V4);
        assert_eq!(CpuLevel::V4.at_most(CpuLevel::V3.ordinal()), CpuLevel::V3);
        assert_eq!(CpuLevel::V4.at_most(CpuLevel::V2.ordinal()), CpuLevel::V2);
        assert_eq!(
            CpuLevel::V4.at_most(CpuLevel::Baseline.ordinal()),
            CpuLevel::Baseline
        );
        assert_eq!(CpuLevel::V3.at_most(CpuLevel::V4.ordinal()), CpuLevel::V3);
    }

    /// The probe never claims an instruction set the standard library's own
    /// detection denies: a level or an FMA unit the host lacks would fault at the
    /// first fused or AVX instruction.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn test_detect_host_claims_only_what_the_host_has() {
        let host = detect_host();
        // The converse: a host the standard library says can run AVX2 and FMA
        // (its detection also requires the OS to save the `ymm` state) is not
        // read as FMA-less, which would send every fused kernel to the baseline
        // one on a machine that can run it, nor below the v2 floor every AVX2
        // CPU clears.
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
            assert_eq!(host.fma, FmaUnit::Fused);
            assert!(host.level >= CpuLevel::V2);
        }
        if host.level >= CpuLevel::V3 {
            assert!(std::is_x86_feature_detected!("avx2"));
            assert!(std::is_x86_feature_detected!("fma"));
        }
        if host.level >= CpuLevel::V4 {
            assert!(std::is_x86_feature_detected!("avx512f"));
        }
        if host.fma == FmaUnit::Fused {
            assert!(std::is_x86_feature_detected!("avx"));
            assert!(std::is_x86_feature_detected!("fma"));
        }
    }

    /// A host with no probe reports exactly the portable floor, with no FMA unit.
    #[cfg(not(target_arch = "x86_64"))]
    #[test]
    fn test_detect_host_reports_the_floor_off_x86_64() {
        let host = detect_host();
        assert_eq!(host.level, CpuLevel::Baseline);
        assert_eq!(host.fma, FmaUnit::Absent);
    }

    #[test]
    fn test_cpu_level_ordering_follows_the_published_hierarchy() {
        assert!(CpuLevel::Baseline < CpuLevel::V2);
        assert!(CpuLevel::V2 < CpuLevel::V3);
        assert!(CpuLevel::V3 < CpuLevel::V4);
    }

    #[test]
    fn test_detect_host_probed_twice_answers_the_same_level() {
        // Two back-to-back probes return the same level; no
        // hidden state between calls.
        assert_eq!(detect_host().level, detect_host().level);
    }
}
