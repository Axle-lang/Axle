//! The instruction level a function body is compiled for.
//!
//! A build compiled for a portable x86-64 level can carry, for a vector
//! function, a second copy compiled for `x86-64-v3`, and for a function that
//! holds a 512-bit vector a third compiled for `x86-64-v4`; the original enters
//! the highest copy the host is at least the level of
//! (`hir_passes::simd_multiversion`). The copies are the only bodies that are
//! not at the build's level.

use axle_common::SimdCapabilities;

/// A feature a copy of a vector function is entitled to assume, because every
/// level a copy is compiled for carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TierFeature {
    /// 256-bit integer and float lanes.
    Avx2,
    /// Fused multiply-add.
    Fma,
}

/// The level a function body's instructions are selected for.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetTier {
    /// The level the build was compiled for: every body written in source.
    #[default]
    Build,
    /// `x86-64-v3` (AVX2, FMA, BMI1/2): the copy of a vector function run when
    /// the host reports that level. Codegen compiles it for that CPU.
    X86V3,
    /// `x86-64-v4` (AVX-512 F, BW, CD, DQ, VL): the copy of a function that
    /// holds a 512-bit vector, run when the host reports that level.
    X86V4,
}

impl TargetTier {
    /// Whether a body of this tier may use `feature`: a copy has what its level
    /// promises whatever the build's own level, since only a host of that level
    /// ever enters it, and a body at the build's level has what `build` has.
    ///
    /// [`TierFeature`] lists only what both `x86-64-v3` and `x86-64-v4` carry,
    /// so a feature only one of them has cannot be asked here without first
    /// deciding what each tier answers.
    #[must_use]
    pub fn may_use(self, feature: TierFeature, build: &SimdCapabilities) -> bool {
        match (self, feature) {
            (TargetTier::X86V3 | TargetTier::X86V4, TierFeature::Avx2 | TierFeature::Fma) => true,
            (TargetTier::Build, TierFeature::Avx2) => build.has_avx2,
            (TargetTier::Build, TierFeature::Fma) => build.has_fma,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build with neither feature: only a copy's own level can supply them.
    fn baseline() -> SimdCapabilities {
        SimdCapabilities::baseline()
    }

    #[test]
    fn test_may_use_a_copy_has_what_its_level_promises_whatever_the_build_has() {
        for tier in [TargetTier::X86V3, TargetTier::X86V4] {
            assert!(tier.may_use(TierFeature::Avx2, &baseline()), "{tier:?}");
            assert!(tier.may_use(TierFeature::Fma, &baseline()), "{tier:?}");
        }
    }

    #[test]
    fn test_may_use_a_build_body_has_only_what_the_build_has() {
        let avx2_only = SimdCapabilities {
            has_avx2: true,
            ..baseline()
        };
        assert!(TargetTier::Build.may_use(TierFeature::Avx2, &avx2_only));
        assert!(!TargetTier::Build.may_use(TierFeature::Fma, &avx2_only));
        assert!(!TargetTier::Build.may_use(TierFeature::Avx2, &baseline()));
    }
}
