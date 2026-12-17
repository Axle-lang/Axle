//! SIMD capability snapshot — pure data, no inkwell.
//!
//! `SimdCapabilities` carries the lane-width caps and the FMA licence of the
//! machine the **emitted code** runs on. It is derived from the CPU name and
//! the LLVM feature string codegen stamps on every function
//! ([`SimdCapabilities::from_target`]), so sema never plans a lane width or a
//! fused multiply-add the instruction set it is emitted against cannot
//! execute. A feature string is a comma-separated list of `+feature` /
//! `-feature` flags (e.g. `"+avx2,+sse4.2,+fma,-avx512f"`), parsed here
//! syntactically so only the codegen crate depends on inkwell.
//!
//! Sema reads `SimdCapabilities` through `AnalyzeOptions` to reject
//! `@vectorize(width: N)` requests the target can't satisfy (`E0292` in
//! `axle_sema_core::error::msg::simd`) and to size `auto_vectorize` lanes.

use std::fmt;

use crate::limits;
use crate::target::feature_entry::{self, FeatureSwitch, ENABLE_SIGN};
use crate::target::Arch;

/// Width of one `f32` lane, which turns a register width into a lane count.
const F32_LANE_BITS: u32 = 32;

/// The CPU name the `x86-64-v3` copy of a vector function is compiled for —
/// the level the [`RuntimeUpgrade::X86V3`] switch tests the host against.
pub const X86_V3_CPU: &str = "x86-64-v3";

/// The CPU name the `x86-64-v4` copy of a function holding a 512-bit vector is
/// compiled for — the level the second switch tests the host against.
pub const X86_V4_CPU: &str = "x86-64-v4";

/// x86-64 CPU names the mapping treats as holding AVX2 and FMA but not AVX-512.
///
/// One of the two tables `from_target` reads: a CPU name is answered from here,
/// not from LLVM, and a name neither table holds degrades to the baseline. A
/// processor LLVM accepts under two spellings has a row for each: a missing
/// spelling would plan the narrow baseline for a machine that is wider.
const X86_AVX2_FMA_CPUS: &[&str] = &[
    X86_V3_CPU,
    "haswell",
    "core-avx2",
    "core_4th_gen_avx",
    "core_4th_gen_avx_tsx",
    "broadwell",
    "core_5th_gen_avx",
    "core_5th_gen_avx_tsx",
    "skylake",
    "alderlake",
    "raptorlake",
    "meteorlake",
    "arrowlake",
    "arrowlake-s",
    "arrowlake_s",
    "lunarlake",
    "pantherlake",
    "gracemont",
    "sierraforest",
    "grandridge",
    "clearwaterforest",
    "bdver4",
    "znver1",
    "znver2",
    "znver3",
];

/// x86-64 CPU names the mapping treats as holding AVX-512F (and so AVX2 and
/// FMA). The second of the two tables `from_target` reads.
const X86_AVX512_CPUS: &[&str] = &[
    X86_V4_CPU,
    "skylake-avx512",
    "skylake_avx512",
    "skx",
    "cascadelake",
    "cooperlake",
    "cannonlake",
    "icelake-client",
    "icelake_client",
    "icelake-server",
    "icelake_server",
    "tigerlake",
    "rocketlake",
    "sapphirerapids",
    "emeraldrapids",
    "graniterapids",
    "graniterapids-d",
    "graniterapids_d",
    "diamondrapids",
    "znver4",
    "znver5",
    "knl",
    "mic_avx512",
    "knm",
];

/// Coarse-grained SIMD capability snapshot. The flags answer the
/// "can this CPU execute *some* lane of width N for type T?" question;
/// they do not encode every individual ISA extension. Granular feature
/// queries should call into `inkwell::TargetMachine` directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SimdCapabilities {
    /// SSE2 baseline — 128-bit lanes (`f32x4`, `i32x4`, …). Every
    /// x86_64 CPU since 2003 has it; baseline target triples assume
    /// it. AArch64 NEON also surfaces here for parity with the
    /// 128-bit lane shapes.
    pub has_sse2_or_neon: bool,
    /// AVX2 — unlocks 256-bit lane shapes (`f32x8`, `i32x8`, …)
    /// across most x86_64 CPUs from ~2013 onwards.
    pub has_avx2: bool,
    /// AVX-512F — unlocks 512-bit lane shapes (`f32x16`, `i32x16`,
    /// …). Server / workstation x86_64 only; absent from most
    /// consumer chips. `max_f32_lanes` reads it, so sema rejects
    /// `@vectorize(width: 16)` on a machine without it.
    pub has_avx512f: bool,
    /// FMA — fused multiply-add (`vfmadd*` family). Read by
    /// `auto_vectorize`, which refuses to contract `a * b + c` into a
    /// fused form when the machine lacks it; no diagnostic turns on
    /// this flag.
    pub has_fma: bool,
    /// Whether a function of this build may be emitted a second time for a
    /// wider level the host is checked for at run time.
    pub runtime_upgrade: RuntimeUpgrade,
}

/// A wider instruction level the code of a build may switch to at run time,
/// once `__axle_simd_init` has read the host.
///
/// Answered by the target alone: an x86-64 build compiled without AVX2 and FMA
/// can carry an `x86-64-v3` copy of its vector code, and a second `x86-64-v4`
/// copy of the functions that hold a 512-bit vector; a build that already has
/// AVX2 and FMA, an AArch64 build (NEON and FMA are its baseline) and a
/// consumer that emits nothing (the editor, the tests) have nothing to switch to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RuntimeUpgrade {
    /// The code runs at the level it was compiled for.
    #[default]
    None,
    /// A vector function may carry an `x86-64-v3` (AVX2 + FMA) copy, run when
    /// the host is at least that level, and a function holding a 512-bit
    /// vector an `x86-64-v4` (AVX-512) copy above it.
    X86V3,
}

/// The features of `list` the build switches on, in LLVM's spelling.
///
/// What a build enables is a demand on every host its code runs on, so a copy
/// made for a wider CPU may assume it too. What it disables describes the
/// level the build was held to, which is the level such a copy leaves.
pub fn enabled_features(list: &str) -> String {
    feature_entry::well_formed_entries(list)
        .filter(|entry| entry.switch == FeatureSwitch::Enable)
        .map(|entry| format!("{ENABLE_SIGN}{}", entry.name))
        .collect::<Vec<_>>()
        .join(",")
}

impl SimdCapabilities {
    /// Permissive default — assume the baseline lane width but
    /// nothing wider. Used as the fallback when no target feature
    /// string was supplied (e.g. tests, LSP analysis paths).
    pub fn baseline() -> Self {
        Self {
            has_sse2_or_neon: true,
            has_avx2: false,
            has_avx512f: false,
            has_fma: false,
            runtime_upgrade: RuntimeUpgrade::None,
        }
    }

    /// Parse an LLVM feature string of the form
    /// `"+avx2,+fma,-avx512f"`. Unknown flags are ignored, a known flag
    /// the string does not mention keeps its baseline value. An entry that is
    /// no entry of the grammar (no sign, whitespace around it, no name) is
    /// skipped, as the driver refuses the value it sits in.
    ///
    /// SSE2 / NEON is part of every shipping target's baseline, so the parse
    /// starts from [`Self::baseline`] and only a token that names the baseline
    /// itself (`-sse`, `-sse2`, `-neon`) switches it off. Disabling a later
    /// level (`-sse4.2`) leaves the 128-bit lanes in place, but switches off
    /// what is built on it: AVX, AVX2, AVX-512F and FMA all require the SSE
    /// levels, so LLVM emits none of their instructions once one is off.
    pub fn from_feature_string(s: &str) -> Self {
        let mut caps = Self::baseline();
        caps.apply_feature_tokens(s);
        caps
    }

    /// Capabilities of the code emitted for `arch` with the CPU name `cpu` and
    /// feature string `features` — the pair codegen stamps on every function.
    ///
    /// The CPU name fixes the starting set against the two tables above: this
    /// function reads them rather than asking LLVM, so the tables are the whole
    /// answer here. `features` is then applied on top in order, later tokens
    /// winning as in LLVM. An unknown CPU name answers the architecture's
    /// baseline by design, the conservative direction: it under-vectorises and
    /// never licenses an instruction the target may lack. AArch64 always has
    /// NEON and FMA.
    pub fn from_target(arch: Arch, cpu: Option<&str>, features: Option<&str>) -> Self {
        let mut caps = match arch {
            Arch::Aarch64 => Self {
                has_sse2_or_neon: true,
                has_fma: true,
                ..Self::default()
            },
            Arch::X86_64 => Self::of_x86_cpu(cpu),
        };
        if let Some(features) = features {
            caps.apply_feature_tokens(features);
        }
        caps.runtime_upgrade = match (arch, caps.has_avx2 && caps.has_fma) {
            (Arch::X86_64, false) => RuntimeUpgrade::X86V3,
            (Arch::X86_64, true) | (Arch::Aarch64, _) => RuntimeUpgrade::None,
        };
        caps
    }

    fn of_x86_cpu(cpu: Option<&str>) -> Self {
        let name = cpu.unwrap_or_default().trim().to_ascii_lowercase();
        let baseline = Self::baseline();
        if X86_AVX512_CPUS.contains(&name.as_str()) {
            Self {
                has_avx2: true,
                has_avx512f: true,
                has_fma: true,
                ..baseline
            }
        } else if X86_AVX2_FMA_CPUS.contains(&name.as_str()) {
            Self {
                has_avx2: true,
                has_fma: true,
                ..baseline
            }
        } else {
            baseline
        }
    }

    fn apply_feature_tokens(&mut self, s: &str) {
        for entry in feature_entry::well_formed_entries(s) {
            let enabled = entry.switch == FeatureSwitch::Enable;
            match entry.name {
                // Everything wider is built on the baseline: switching it off
                // switches off what requires it.
                "sse" | "sse2" | "neon" => {
                    self.has_sse2_or_neon = enabled;
                    if !enabled {
                        self.has_avx2 = false;
                        self.has_avx512f = false;
                        self.has_fma = false;
                    }
                }
                // The SSE levels above the baseline and AVX are the rungs under
                // AVX2: LLVM drops everything wider than the one switched off.
                "sse3" | "ssse3" | "sse4.1" | "sse4.2" | "avx" => {
                    if !enabled {
                        self.has_avx2 = false;
                        self.has_avx512f = false;
                        self.has_fma = false;
                    }
                }
                // LLVM's implication chain: AVX-512F requires AVX2 and each
                // wider level requires the baseline, so enabling one enables
                // what it is built on and disabling one disables what needs it.
                "avx2" => {
                    self.has_avx2 = enabled;
                    match enabled {
                        true => self.has_sse2_or_neon = true,
                        false => self.has_avx512f = false,
                    }
                }
                "avx512f" => {
                    self.has_avx512f = enabled;
                    if enabled {
                        self.has_avx2 = true;
                        self.has_sse2_or_neon = true;
                    }
                }
                "fma" => {
                    self.has_fma = enabled;
                    if enabled {
                        self.has_sse2_or_neon = true;
                    }
                }
                _ => {}
            }
        }
    }

    /// Maximum f32 lane count the build's target can execute. Used by
    /// sema to upper-bound `@vectorize(width: N)` and the
    /// `f32xN` typed-vector parser.
    pub fn max_f32_lanes(&self) -> u32 {
        match self.has_sse2_or_neon {
            true => self.max_lane_bits() / F32_LANE_BITS,
            false => 1,
        }
    }

    /// `true` iff `width` fits the largest f32 / i32 lane count these
    /// capabilities execute (the build target's, or the host's when no target
    /// is named). `N > max` in a `@vectorize(width: N)` is E0292.
    pub fn supports_lane_width(&self, width: u32) -> bool {
        width <= self.max_f32_lanes()
    }

    /// Widest vector register, in bits, the build's target executes natively.
    /// `auto_vectorize` divides it by the element width to pick a lane
    /// count, so a machine without AVX still gets the 128-bit baseline —
    /// the shape every triple Axle targets can execute.
    pub fn max_lane_bits(&self) -> u32 {
        if self.has_avx512f {
            limits::SIMD_AVX512_LANE_BITS
        } else if self.has_avx2 {
            limits::SIMD_AVX2_LANE_BITS
        } else {
            limits::SIMD_BASELINE_LANE_BITS
        }
    }

    /// What the body of a function's runtime upgrade executes: the
    /// `x86-64-v3` copy's capabilities when the build carries one
    /// ([`RuntimeUpgrade::X86V3`]), the build's own otherwise.
    ///
    /// The copy is compiled for `x86-64-v3` alone, without the build's feature
    /// list, so its capabilities are that CPU's. Sema plans the copy's loops
    /// with these and the original's with the build's: each body gets the
    /// lanes it runs in one register.
    #[must_use]
    pub fn upgraded(&self) -> Self {
        match self.runtime_upgrade {
            RuntimeUpgrade::X86V3 => Self::from_target(Arch::X86_64, Some(X86_V3_CPU), None),
            RuntimeUpgrade::None => *self,
        }
    }

    /// What the `x86-64-v4` copy of a function executes: AVX-512 registers when
    /// the build carries an upgrade at all, the build's own otherwise.
    ///
    /// The copy is compiled for `x86-64-v4` alone, as the v3 copy is for v3;
    /// sema plans its loops with these capabilities, so a loop it rewrites
    /// there takes 512-bit lanes.
    #[must_use]
    pub fn upgraded_v4(&self) -> Self {
        match self.runtime_upgrade {
            RuntimeUpgrade::X86V3 => Self::from_target(Arch::X86_64, Some(X86_V4_CPU), None),
            RuntimeUpgrade::None => *self,
        }
    }

    /// Whether a machine offering `self` can run code planned against `planned`:
    /// every capability `planned` relies on is one `self` has.
    ///
    /// The direction matters. A plan narrower than the machine only leaves
    /// speed unused; a plan wider than the machine is an instruction the
    /// target may not execute.
    pub fn covers(self, planned: Self) -> bool {
        let sse2_or_neon = !planned.has_sse2_or_neon || self.has_sse2_or_neon;
        let avx2 = !planned.has_avx2 || self.has_avx2;
        let avx512f = !planned.has_avx512f || self.has_avx512f;
        let fma = !planned.has_fma || self.has_fma;
        sse2_or_neon && avx2 && avx512f && fma
    }
}

impl fmt::Display for SimdCapabilities {
    /// The capabilities that are on, comma-separated, or `none`.
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let flags = [
            (self.has_sse2_or_neon, "sse2/neon"),
            (self.has_avx2, "avx2"),
            (self.has_avx512f, "avx512f"),
            (self.has_fma, "fma"),
        ];
        let names: Vec<&str> = flags
            .iter()
            .filter(|(enabled, _)| *enabled)
            .map(|(_, name)| *name)
            .collect();
        match names.is_empty() {
            true => out.write_str("none"),
            false => out.write_str(&names.join(", ")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `f32` lanes of the 128-bit baseline every shipping target has.
    const BASELINE_F32_LANES: u32 = 4;

    #[test]
    fn test_covers_refuses_a_plan_wider_than_the_machine() {
        let avx2_plan = SimdCapabilities::from_feature_string("+avx2");
        assert!(!SimdCapabilities::baseline().covers(avx2_plan));
        assert!(avx2_plan.covers(avx2_plan));
    }

    #[test]
    fn test_covers_accepts_a_plan_narrower_than_the_machine() {
        let avx2_machine = SimdCapabilities::from_feature_string("+avx2,+fma");
        assert!(avx2_machine.covers(SimdCapabilities::baseline()));
    }

    #[test]
    fn test_covers_refuses_a_fused_multiply_add_the_machine_lacks() {
        let fma_plan = SimdCapabilities::from_feature_string("+fma");
        assert!(!SimdCapabilities::baseline().covers(fma_plan));
    }

    #[test]
    fn test_display_names_the_enabled_capabilities() {
        assert_eq!(SimdCapabilities::default().to_string(), "none");
        assert_eq!(
            SimdCapabilities::from_feature_string("+avx2,+fma").to_string(),
            "sse2/neon, avx2, fma"
        );
    }

    #[test]
    fn empty_feature_string_yields_sse2_baseline() {
        let c = SimdCapabilities::from_feature_string("");
        assert!(c.has_sse2_or_neon);
        assert!(!c.has_avx2);
        assert!(!c.has_avx512f);
        assert_eq!(c.max_f32_lanes(), 4);
    }

    #[test]
    fn max_lane_bits_follows_the_widest_available_register() {
        assert_eq!(SimdCapabilities::baseline().max_lane_bits(), 128);
        assert_eq!(
            SimdCapabilities::from_feature_string("+avx2").max_lane_bits(),
            256
        );
        assert_eq!(
            SimdCapabilities::from_feature_string("+avx2,+avx512f").max_lane_bits(),
            512
        );
    }

    /// A target with no vector unit at all still reports the baseline: the
    /// 128-bit shapes are what every supported triple can execute, and
    /// `auto_vectorize` divides this by the element width.
    #[test]
    fn max_lane_bits_falls_back_to_the_baseline_without_features() {
        let none = SimdCapabilities::default();
        assert!(!none.has_sse2_or_neon);
        assert_eq!(none.max_lane_bits(), 128);
    }

    #[test]
    fn parses_avx2_flag() {
        let c = SimdCapabilities::from_feature_string("+avx2,+fma");
        assert!(c.has_avx2);
        assert!(c.has_fma);
        assert_eq!(c.max_f32_lanes(), 8);
    }

    #[test]
    fn parses_avx512_flag() {
        let c = SimdCapabilities::from_feature_string("+avx2,+avx512f,+fma");
        assert!(c.has_avx512f);
        assert_eq!(c.max_f32_lanes(), 16);
    }

    #[test]
    fn negative_flag_disables_feature() {
        let c = SimdCapabilities::from_feature_string("+avx2,-avx2");
        assert!(!c.has_avx2);
    }

    #[test]
    fn supports_lane_width_caps_at_max() {
        let avx512 = SimdCapabilities::from_feature_string("+avx2,+avx512f");
        assert!(avx512.supports_lane_width(16));
        assert!(!avx512.supports_lane_width(32));
        let sse = SimdCapabilities::from_feature_string("");
        assert!(sse.supports_lane_width(4));
        assert!(!sse.supports_lane_width(8));
    }

    #[test]
    fn test_from_target_default_x86_baseline_is_128_bit_without_fma() {
        let c = SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v2"), None);
        assert!(c.has_sse2_or_neon);
        assert!(!c.has_avx2 && !c.has_avx512f && !c.has_fma);
        assert_eq!(c.max_lane_bits(), 128);
    }

    #[test]
    fn test_from_target_x86_64_v3_has_avx2_and_fma() {
        let c = SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v3"), None);
        assert!(c.has_avx2 && c.has_fma && !c.has_avx512f);
        assert_eq!(c.max_lane_bits(), 256);
    }

    /// The default x86-64 build can carry a v3 copy; a build already at v3,
    /// one whose features name AVX2 and FMA, and an AArch64 one have nothing to
    /// switch to.
    #[test]
    fn test_from_target_runtime_upgrade_exists_only_below_x86_64_v3() {
        let portable = SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v2"), None);
        assert_eq!(portable.runtime_upgrade, RuntimeUpgrade::X86V3);
        let v3 = SimdCapabilities::from_target(Arch::X86_64, Some(X86_V3_CPU), None);
        assert_eq!(v3.runtime_upgrade, RuntimeUpgrade::None);
        let featured =
            SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v2"), Some("+avx2,+fma"));
        assert_eq!(featured.runtime_upgrade, RuntimeUpgrade::None);
        let arm = SimdCapabilities::from_target(Arch::Aarch64, None, None);
        assert_eq!(arm.runtime_upgrade, RuntimeUpgrade::None);
        assert_eq!(
            SimdCapabilities::baseline().runtime_upgrade,
            RuntimeUpgrade::None
        );
    }

    /// The upgrade of a default x86-64 build is the v3 copy's: AVX2 and FMA,
    /// with nothing further to switch to. A build with no upgrade is its own.
    #[test]
    fn test_upgraded_is_the_x86_64_v3_copy_or_the_build_itself() {
        let portable = SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v2"), None);
        let copy = portable.upgraded();
        assert_eq!(portable.max_lane_bits(), 128);
        assert_eq!(copy.max_lane_bits(), 256);
        assert!(copy.has_fma && copy.has_avx2);
        assert_eq!(copy.runtime_upgrade, RuntimeUpgrade::None);

        let v3 = SimdCapabilities::from_target(Arch::X86_64, Some(X86_V3_CPU), None);
        assert_eq!(v3.upgraded(), v3);
        let arm = SimdCapabilities::from_target(Arch::Aarch64, None, None);
        assert_eq!(arm.upgraded(), arm);
    }

    /// The v4 copy's capabilities are AVX-512 with nothing further to switch to;
    /// a build with no upgrade has no v4 copy and keeps its own.
    #[test]
    fn test_upgraded_v4_is_the_avx512_copy_or_the_build_itself() {
        let portable = SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v2"), None);
        let copy = portable.upgraded_v4();
        assert_eq!(copy.max_lane_bits(), 512);
        assert!(copy.has_avx512f && copy.has_fma);
        assert_eq!(copy.runtime_upgrade, RuntimeUpgrade::None);

        let v3 = SimdCapabilities::from_target(Arch::X86_64, Some(X86_V3_CPU), None);
        assert_eq!(v3.upgraded_v4(), v3);
        let arm = SimdCapabilities::from_target(Arch::Aarch64, None, None);
        assert_eq!(arm.upgraded_v4(), arm);
    }

    /// A copy gets the build's enabled features and none of its negatives: a
    /// `-avx2` carried onto an `x86-64-v3` copy would take back the level the
    /// copy exists to reach.
    #[test]
    fn test_enabled_features_keeps_the_positives_and_drops_the_negatives() {
        assert_eq!(enabled_features("+aes,-avx2"), "+aes");
        assert_eq!(enabled_features("-fast-shld-rotate"), "");
        assert_eq!(enabled_features(""), "");
        assert_eq!(enabled_features("+avx2,+fma"), "+avx2,+fma");
        // An entry outside the grammar is skipped, not read as its nearest
        // well-formed spelling.
        assert_eq!(enabled_features("avx2, +fma,,+aes"), "+aes");
    }

    #[test]
    fn test_from_target_x86_64_v4_has_avx512() {
        let c = SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v4"), None);
        assert_eq!(c.max_lane_bits(), 512);
    }

    /// A host-tuned build passes the CPU name and the full feature string; the
    /// string decides.
    #[test]
    fn test_from_target_native_pair_follows_the_feature_string() {
        let c = SimdCapabilities::from_target(
            Arch::X86_64,
            Some("znver3"),
            Some("+avx2,+fma,+sse4.2,-avx512f"),
        );
        assert!(c.has_avx2 && c.has_fma && !c.has_avx512f);
    }

    #[test]
    fn test_from_target_explicit_features_override_the_cpu_name() {
        let widened = SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v2"), Some("+avx2"));
        assert!(widened.has_avx2 && !widened.has_fma);
        let narrowed =
            SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v3"), Some("-avx2,-fma"));
        assert!(!narrowed.has_avx2 && !narrowed.has_fma);
        assert_eq!(narrowed.max_lane_bits(), 128);
    }

    #[test]
    fn test_from_target_dropping_avx2_drops_avx512() {
        let c = SimdCapabilities::from_target(Arch::X86_64, Some("x86-64-v4"), Some("-avx2"));
        assert!(!c.has_avx512f);
    }

    /// Both spellings of one processor answer the same capabilities.
    #[test]
    fn test_from_target_answers_both_spellings_of_a_processor_alike() {
        let spellings = [
            ("arrowlake-s", "arrowlake_s"),
            ("haswell", "core_4th_gen_avx"),
            ("broadwell", "core_5th_gen_avx_tsx"),
            ("skylake-avx512", "skylake_avx512"),
            ("icelake-client", "icelake_client"),
            ("icelake-server", "icelake_server"),
            ("graniterapids-d", "graniterapids_d"),
            ("knl", "mic_avx512"),
        ];
        for (name, alias) in spellings {
            let named = SimdCapabilities::from_target(Arch::X86_64, Some(name), None);
            let aliased = SimdCapabilities::from_target(Arch::X86_64, Some(alias), None);
            assert!(named.has_avx2, "{name}");
            assert_eq!(named, aliased, "{name} / {alias}");
        }
    }

    #[test]
    fn test_from_target_unknown_x86_cpu_is_the_baseline() {
        let c = SimdCapabilities::from_target(Arch::X86_64, Some("no-such-cpu"), None);
        assert_eq!(
            c,
            SimdCapabilities {
                runtime_upgrade: RuntimeUpgrade::X86V3,
                ..SimdCapabilities::baseline()
            }
        );
    }

    #[test]
    fn test_from_target_aarch64_has_neon_and_fma_but_no_wide_lanes() {
        let c = SimdCapabilities::from_target(Arch::Aarch64, Some("generic"), None);
        assert!(c.has_sse2_or_neon && c.has_fma && !c.has_avx2);
        assert_eq!(c.max_lane_bits(), 128);
    }

    #[test]
    fn explicit_negative_sse_is_honoured() {
        // A target string that explicitly disables SSE (rare, but
        // possible on some no-SIMD embedded triples) collapses the
        // baseline to 1 lane.
        let c = SimdCapabilities::from_feature_string("-sse,-sse2");
        assert!(!c.has_sse2_or_neon);
        assert_eq!(c.max_f32_lanes(), 1);
    }

    #[test]
    fn test_from_feature_string_disabling_a_later_sse_level_keeps_the_baseline() {
        // `-sse4.2` and `-sse3` switch off an extension above the baseline:
        // the 128-bit lanes SSE2 gives are still there.
        for features in [
            "-sse4.2",
            "+avx2,-sse4.2",
            "-sse3,-ssse3,-sse4.1",
            "+fma,-avx",
        ] {
            let c = SimdCapabilities::from_feature_string(features);
            assert!(c.has_sse2_or_neon, "{features}");
        }
        let c = SimdCapabilities::from_feature_string("-sse4.2");
        assert_eq!(c.max_f32_lanes(), BASELINE_F32_LANES);
    }

    #[test]
    fn test_from_feature_string_disabling_a_rung_under_avx2_drops_what_needs_it() {
        for features in [
            "+avx2,-avx",
            "+avx2,-sse4.2",
            "+avx2,+avx512f,-sse4.1",
            "+fma,-avx",
        ] {
            let c = SimdCapabilities::from_feature_string(features);
            assert!(!c.has_avx2, "{features}");
            assert!(!c.has_avx512f, "{features}");
            assert!(!c.has_fma, "{features}");
            assert_eq!(c.max_f32_lanes(), BASELINE_F32_LANES, "{features}");
        }
    }

    #[test]
    fn test_from_feature_string_disabling_the_baseline_disables_what_is_built_on_it() {
        // AVX2, AVX-512F and FMA all require SSE2: a string that switches the
        // baseline off after enabling them leaves no vector lane at all.
        let c = SimdCapabilities::from_feature_string("+avx2,+avx512f,+fma,-sse2");
        assert_eq!(c, SimdCapabilities::default());
        assert_eq!(c.max_f32_lanes(), 1);
    }

    /// The order of the tokens decides: a level enabled after the baseline was
    /// switched off brings the baseline back, as LLVM's implication chain does.
    #[test]
    fn test_from_feature_string_enabling_a_wider_level_enables_the_baseline() {
        for features in ["-sse2,+avx2", "-sse2,+avx512f", "-sse2,+fma"] {
            let c = SimdCapabilities::from_feature_string(features);
            assert!(c.has_sse2_or_neon, "{features}");
        }
    }
}
