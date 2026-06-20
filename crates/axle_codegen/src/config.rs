//! Codegen configuration knobs — `OptLevel`.
//!
//! Kept separate from `compiler/` so the module stays focused
//! on the `Compiler` builder + its `compile_*` entry points.

/// IR optimization level requested by the caller. `O0` skips every
/// IR pass; `O1`..`O3` / `Os` / `Oz` invoke the LLVM `PassManager`
/// pipeline assembled in `compiler::pipeline`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OptLevel {
    #[default]
    O0,
    O1,
    O2,
    O3,
    /// Optimise for size — equivalent to `-Os` in clang. Picked when
    /// binary footprint matters more than peak speed (small targets,
    /// embedded). LLVM still applies most performance passes but
    /// avoids those that grow code (loop unrolling, large inlining).
    Os,
    /// Aggressive size optimisation — equivalent to `-Oz`. Strictly
    /// smaller output than `Os` at the cost of speed.
    Oz,
}

impl OptLevel {
    /// Parse a numeric `-O` argument coming from the CLI. Values
    /// at or above 3 saturate to [`OptLevel::O3`] — clap doesn't
    /// constrain the input range, so a CLI typo (`-O 7`) is
    /// treated as "max optimisation" rather than a hard error.
    pub fn from_u8(level: u8) -> Self {
        match level {
            0 => Self::O0,
            1 => Self::O1,
            2 => Self::O2,
            _ => Self::O3,
        }
    }

    /// True when at least one IR optimization pass should run.
    pub fn enables_passes(self) -> bool {
        !matches!(self, Self::O0)
    }

    /// True when the level prioritises code size over speed
    /// (`-Os`/`-Oz`). Lets call sites flip on size-tuned passes
    /// (smaller inline thresholds, no aggressive unrolling) without
    /// hardcoding the variant list.
    pub fn is_size_optimised(self) -> bool {
        matches!(self, Self::Os | Self::Oz)
    }

    /// Map to LLVM's `OptimizationLevel` for the target machine's
    /// code-generation phase (instruction selection, scheduling).
    /// Distinct from the IR-pass pipeline driven by `run_passes`:
    /// `-O3` should make BOTH the IR passes and the code-gen
    /// scheduler maximally aggressive, not just the IR passes.
    pub(crate) fn to_inkwell(self) -> inkwell::OptimizationLevel {
        match self {
            Self::O0 => inkwell::OptimizationLevel::None,
            Self::O1 => inkwell::OptimizationLevel::Less,
            // Os/Oz reuse the Default codegen tier (clang's
            // approach): the IR pipeline string carries the
            // size-vs-speed signal, the codegen scheduler is left
            // at -O2-ish behaviour to keep generated code sane.
            Self::O2 | Self::Os | Self::Oz => inkwell::OptimizationLevel::Default,
            Self::O3 => inkwell::OptimizationLevel::Aggressive,
        }
    }

    /// LLVM new-pass-manager pipeline spec (see `opt -passes=...`).
    /// `O0` returns `""` because `run_passes` short-circuits
    /// before consulting the spec — kept consistent for type safety.
    /// Centralised here so the string survives only at the LLVM
    /// boundary, not as a magic literal at the call site.
    pub(crate) fn pass_pipeline_spec(self) -> &'static str {
        match self {
            Self::O0 => "",
            Self::O1 => "default<O1>",
            Self::O2 => "default<O2>",
            Self::O3 => "default<O3>",
            // LLVM's new-pass-manager exposes `default<Os>` /
            // `default<Oz>` shorthands that load the size-tuned
            // pipeline (drops loop-unroll, slim inlining, etc.).
            Self::Os => "default<Os>",
            Self::Oz => "default<Oz>",
        }
    }
}

#[cfg(test)]
mod opt_level_tests {
    use super::*;

    /// `from_u8` covers the 0..=3 range exactly; values above 3
    /// saturate to `O3`. Documented as part of the public CLI
    /// contract — `-O 9` shouldn't reject the build, it should
    /// just be `-O 3`.
    #[test]
    fn from_u8_maps_canonical_levels() {
        assert_eq!(OptLevel::from_u8(0), OptLevel::O0);
        assert_eq!(OptLevel::from_u8(1), OptLevel::O1);
        assert_eq!(OptLevel::from_u8(2), OptLevel::O2);
        assert_eq!(OptLevel::from_u8(3), OptLevel::O3);
    }

    #[test]
    fn from_u8_saturates_above_three() {
        assert_eq!(OptLevel::from_u8(4), OptLevel::O3);
        assert_eq!(OptLevel::from_u8(255), OptLevel::O3);
    }

    #[test]
    fn enables_passes_is_off_only_at_o0() {
        assert!(!OptLevel::O0.enables_passes());
        assert!(OptLevel::O1.enables_passes());
        assert!(OptLevel::O2.enables_passes());
        assert!(OptLevel::O3.enables_passes());
        // Size-tuned levels still run the IR pipeline.
        assert!(OptLevel::Os.enables_passes());
        assert!(OptLevel::Oz.enables_passes());
    }

    #[test]
    fn is_size_optimised_only_for_os_oz() {
        assert!(!OptLevel::O0.is_size_optimised());
        assert!(!OptLevel::O3.is_size_optimised());
        assert!(OptLevel::Os.is_size_optimised());
        assert!(OptLevel::Oz.is_size_optimised());
    }

    #[test]
    fn pass_pipeline_spec_known_for_size_levels() {
        assert_eq!(OptLevel::Os.pass_pipeline_spec(), "default<Os>");
        assert_eq!(OptLevel::Oz.pass_pipeline_spec(), "default<Oz>");
    }
}
