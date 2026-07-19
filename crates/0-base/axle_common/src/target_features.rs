//! Host SIMD capability detection — pure data, no inkwell.
//!
//! `SimdCapabilities` carries the lane-width caps a target CPU can
//! actually execute, derived from the LLVM feature string returned
//! by `TargetMachine::get_host_cpu_features()`. The feature string
//! is a comma-separated list of `+feature` / `-feature` flags
//! (e.g. `"+avx2,+sse4.2,+fma,-avx512f"`); we parse it here
//! syntactically so the codegen crate is the only consumer that
//! needs to depend on inkwell.
//!
//! Sema reads `SimdCapabilities` through `AnalyzeOptions` to
//! reject `@vectorize(width: N)` requests the host can't satisfy
//! (E0292 in `axle_sema::error::msg::flow`). Treat the struct as
//! advisory — a crate-pinned target triple may differ from the
//! host CPU; the `--target` flag overrides feature detection so
//! cross-compilation still rejects unsupported widths against the
//! requested target rather than the build machine.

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
    /// …). Server / workstation x86_64 only; not yet on most
    /// consumer chips. Sema rejects `@vectorize(width: 16)` when
    /// this flag is `false` against the target.
    pub has_avx512f: bool,
    /// FMA — fused multiply-add (`vfmadd*` family). Required for
    /// the `f32xN.fma` / `f64xN.fma` intrinsics; sema flags the
    /// builtin call when the target lacks the feature.
    pub has_fma: bool,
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
        }
    }

    /// Parse an LLVM feature string of the form
    /// `"+avx2,+fma,-avx512f"`. Unknown flags are ignored, missing
    /// known flags fall back to `false`. The leading sign is
    /// required: a bare token without `+` / `-` is treated as the
    /// `+` form for forwards compatibility with sources that emit
    /// the simplified shape (`get_host_cpu_features` always
    /// includes the sign in modern LLVM).
    pub fn from_feature_string(s: &str) -> Self {
        let mut caps = Self::default();
        for raw in s.split(',') {
            let token = raw.trim();
            if token.is_empty() {
                continue;
            }
            let (enabled, name) = if let Some(rest) = token.strip_prefix('+') {
                (true, rest)
            } else if let Some(rest) = token.strip_prefix('-') {
                (false, rest)
            } else {
                (true, token)
            };
            match name {
                "sse" | "sse2" | "neon" => caps.has_sse2_or_neon = enabled,
                "avx2" => caps.has_avx2 = enabled,
                "avx512f" => caps.has_avx512f = enabled,
                "fma" => caps.has_fma = enabled,
                _ => {}
            }
        }
        // SSE2 / NEON is part of every shipping target's baseline — if
        // the feature string didn't mention either, infer it on rather
        // than refusing 128-bit lanes against the LLVM default.
        if !caps.has_sse2_or_neon && !s.contains("-sse") && !s.contains("-neon") {
            caps.has_sse2_or_neon = true;
        }
        caps
    }

    /// Maximum f32 lane count this target can execute. Used by
    /// sema to upper-bound `@vectorize(width: N)` and the
    /// forthcoming `f32xN` typed-vector parser.
    pub fn max_f32_lanes(&self) -> u32 {
        if self.has_avx512f {
            16
        } else if self.has_avx2 {
            8
        } else if self.has_sse2_or_neon {
            4
        } else {
            1
        }
    }

    /// Maximum i32 lane count this target can execute. Same shape
    /// as `max_f32_lanes` — AVX-512F gates 16-lane integer ops the
    /// same way it gates floats.
    pub fn max_i32_lanes(&self) -> u32 {
        self.max_f32_lanes()
    }

    /// `true` iff `width` fits the host's largest supported f32 /
    /// i32 lane count. Sema's vectorize-width check uses this
    /// directly: any `@vectorize(width: N)` with `N > max` becomes
    /// E0292.
    pub fn supports_lane_width(&self, width: u32) -> bool {
        width <= self.max_f32_lanes()
    }

    /// Widest vector register, in bits, this target executes natively.
    /// `auto_vectorize` divides it by the element width to pick a lane
    /// count, so a host without AVX still gets the 128-bit baseline —
    /// the shape every supported target can execute.
    pub fn max_lane_bits(&self) -> u32 {
        if self.has_avx512f {
            crate::limits::SIMD_AVX512_LANE_BITS
        } else if self.has_avx2 {
            crate::limits::SIMD_AVX2_LANE_BITS
        } else {
            crate::limits::SIMD_BASELINE_LANE_BITS
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn explicit_negative_sse_is_honoured() {
        // A target string that explicitly disables SSE (rare, but
        // possible on some no-SIMD embedded triples) collapses the
        // baseline to 1 lane.
        let c = SimdCapabilities::from_feature_string("-sse,-sse2");
        assert!(!c.has_sse2_or_neon);
        assert_eq!(c.max_f32_lanes(), 1);
    }
}
