//! The instruction level a function body is compiled for.
//!
//! A build compiled for a portable x86-64 level can carry, for a vector
//! function, a second copy compiled for `x86-64-v3`, and for a function that
//! holds a 512-bit vector a third compiled for `x86-64-v4`; the original enters
//! the highest copy the host is at least the level of
//! (`hir_passes::simd_multiversion`). The copies are the only bodies that are
//! not at the build's level.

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
    /// Whether a body of this tier may use a feature, `build_has` saying whether
    /// the build itself has it: a copy has what its level promises whatever the
    /// build's own level, since only a host of that level ever enters it.
    ///
    /// Holds for the features `x86-64-v3` and `x86-64-v4` both carry (AVX2,
    /// FMA), which is every feature the codegen asks it of.
    #[must_use]
    pub fn may_use(self, build_has: bool) -> bool {
        match self {
            TargetTier::X86V3 | TargetTier::X86V4 => true,
            TargetTier::Build => build_has,
        }
    }
}
