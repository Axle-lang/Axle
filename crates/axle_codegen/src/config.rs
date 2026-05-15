//! Codegen configuration knobs — `OptLevel`, `MetadataFlags`.
//!
//! Extracted from `compiler.rs` (audit V2 phase 2) so the main
//! file stays focused on the `Compiler` builder + its `compile_*`
//! entry points.

/// IR optimization level requested by the caller. `O0` skips every
/// IR pass and matches the legacy behaviour; the higher levels are
/// wired by the LLVM `PassManager` plumbing (see `compiler.rs`
/// pass pipeline) once that lands.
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
    /// Distinct from the IR-pass pipeline driven by `run_ir_passes`:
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
    /// `O0` returns `""` because `run_ir_passes` short-circuits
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

/// On/off table for emitting LLVM-level optimisation hints
/// (metadata + attributes). Audit §7.4.
///
/// Constructors live ahead of their first call site (P1+), so the
/// `unused` lint would otherwise fire — the struct is the public
/// surface the audit's later phases plug into.
///
/// Pinning every flag to `false` reproduces today's behaviour: nothing
/// in `optimization/` actually flips them on yet (P1+ does). The struct
/// lives so call sites can already accept it without further churn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetadataFlags {
    pub tbaa: bool,
    pub range: bool,
    pub invariant_load: bool,
    pub nonnull_load: bool,
    pub align: bool,
    pub lifetime: bool,
    pub branch_weights: bool,
    pub fast_math: bool,
}

#[allow(dead_code)] // Audited for future use — wired in P1+.
impl MetadataFlags {
    /// Every flag off — exact pre-refonte behaviour.
    pub const fn all_off() -> Self {
        Self {
            tbaa: false,
            range: false,
            invariant_load: false,
            nonnull_load: false,
            align: false,
            lifetime: false,
            branch_weights: false,
            fast_math: false,
        }
    }

    /// Audit §7.4 preset for a given `OptLevel`. P0.3 keeps the table
    /// fully off so this commit is iso-comportement; later phases will
    /// populate the higher levels here.
    pub fn for_opt_level(_level: OptLevel) -> Self {
        Self::all_off()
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

    #[test]
    fn metadata_flags_all_off_default() {
        let flags = MetadataFlags::all_off();
        assert!(!flags.tbaa);
        assert!(!flags.range);
        assert!(!flags.invariant_load);
        assert!(!flags.nonnull_load);
        assert!(!flags.align);
        assert!(!flags.lifetime);
        assert!(!flags.branch_weights);
        assert!(!flags.fast_math);
        // for_opt_level mirrors all_off until P1+.
        assert_eq!(flags, MetadataFlags::for_opt_level(OptLevel::O3));
    }
}
