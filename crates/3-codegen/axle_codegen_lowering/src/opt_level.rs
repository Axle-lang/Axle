//! The optimisation level a compile is asked for, and what it answers about
//! the HIR transforms and the IR pipeline.
//!
//! Entry: a number from the command line. Exit: a level every stage asks its
//! own question of; what the pass manager and the target machine are handed
//! for it is the driver's to say.

/// Optimisation level requested by the caller.
///
/// One number governs three independent pipelines, and the ladder is a monotone
/// chain over all of them: each level runs everything the level below it ran.
///
/// | level | HIR transforms (sema) | LLVM IR passes | codegen scheduler |
/// |---|---|---|---|
/// | [`O0`](Self::O0) | none | none | LLVM `None` |
/// | [`O1`](Self::O1) | all | the canonicalisation spec + the cost-model inliner | `Less` |
/// | [`O2`](Self::O2) / [`O3`](Self::O3) | all | `-O2` / `-O3` | `Default` / `Aggressive` |
/// | [`Os`](Self::Os) / [`Oz`](Self::Oz) | all | size-tuned | `Default` |
///
/// `O0` is the floor on every axis: it is the only level at which neither a HIR
/// transform nor an LLVM IR pass runs, which is what makes it the answer to
/// "is one of my optimisations doing this" and the anchor a debug-info pass
/// attaches to. `O1` is the default, and is where a build with no `-O` has
/// always sat — every HIR transform, then the canonicalisation IR pipeline with
/// LLVM's cost-model inliner behind them.
///
/// The questions below `-O2` are asked apart so each call site says which it
/// means: [`runs_ir_pipeline`](Self::runs_ir_pipeline) is "any LLVM IR pass
/// runs" (`-O ≥ 1`), [`runs_optimiser`](Self::runs_optimiser) is "the LLVM
/// optimiser runs" (`-O ≥ 2`), and
/// [`runs_cost_model_inliner`](Self::runs_cost_model_inliner) is "LLVM's inliner
/// runs" (`-O ≥ 1`). `O1` answers yes to the first and the third and no to the
/// second; `O0` to none.
///
/// The consequence to know: **LLVM's own `-O1` pipeline is not reachable.** The
/// numeric ladder spends `1` on the HIR-plus-canonicalisation tier and reaches
/// into the `default<O…>` pipeline only for the one pass a canonicalisation
/// level cannot do without, the cost-model inliner — nothing in the tree asks
/// for LLVM `-O1` as a whole. `-O2` is the first level with LLVM's optimiser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OptLevel {
    /// The floor: no HIR transform, no LLVM IR pass.
    O0,
    /// Every HIR transform and the canonicalisation IR pipeline. The default.
    #[default]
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
            3..=u8::MAX => Self::O3,
        }
    }

    /// True when the level runs the LLVM IR pass pipeline at all — `-O ≥ 1`.
    ///
    /// False only at [`O0`](Self::O0), whose spec is empty. This answers "does
    /// any IR pass run", not "does the optimiser run": below `-O2` the pipeline
    /// is the canonicalisation spec and the cost-model inliner, which promote the
    /// binding alloca/store traffic and fold what the model keeps, and stop
    /// there. For the optimiser's own gate see
    /// [`runs_optimiser`](Self::runs_optimiser).
    pub fn runs_ir_pipeline(self) -> bool {
        !matches!(self, Self::O0)
    }

    /// True when the level runs LLVM's optimiser pipeline — `-O ≥ 2`.
    ///
    /// The full `default<O…>` pipeline (LICM, DSE, GVN, loop-unroll,
    /// vectorisation), as opposed to the canonicalisation spec plus the
    /// cost-model inliner the levels below it carry. This is the predicate for
    /// "was a fact found by the full optimiser, not stamped by sema". It is not
    /// the inliner question: the cost-model inliner runs from `-O1`, and
    /// [`runs_cost_model_inliner`](Self::runs_cost_model_inliner) is that one.
    pub fn runs_optimiser(self) -> bool {
        !matches!(self, Self::O0 | Self::O1)
    }

    /// True when the level's IR pipeline carries LLVM's cost-model inliner —
    /// `-O ≥ 1`.
    ///
    /// `-O1` carries it beside the canonicalisation (the `inline` CGSCC pass,
    /// which sees every call site and weighs each one), from `-O2` the whole
    /// `default<O…>` pipeline does. `-O0` runs no pass at all, so no inliner
    /// does. Where it runs, a size-derived `InlineHint::Always` is transcribed
    /// as an `inlinehint` and this model keeps its verdict; where it does not —
    /// `-O0` alone — the stamp stays a forced `alwaysinline`, inert because no
    /// pass consumes it. Distinct from [`runs_optimiser`](Self::runs_optimiser),
    /// the full-optimiser question; the two answer differently at `-O1`, which is
    /// why the attribute table asks this one.
    pub fn runs_cost_model_inliner(self) -> bool {
        !matches!(self, Self::O0)
    }

    /// True when sema should run its optional HIR transforms.
    ///
    /// The one predicate the whole floor rests on. False only at
    /// [`O0`](Self::O0) — every other level runs the full set, since the
    /// transforms are level-independent and the level's remaining resolution is
    /// spent on the LLVM pipeline.
    pub fn enables_hir_transforms(self) -> bool {
        !matches!(self, Self::O0)
    }

    /// True when the level prioritises code size over speed
    /// (`-Os`/`-Oz`). Lets call sites flip on size-tuned passes
    /// (smaller inline thresholds, no aggressive unrolling) without
    /// hardcoding the variant list.
    pub fn is_size_optimised(self) -> bool {
        matches!(self, Self::Os | Self::Oz)
    }

    /// True when codegen should replace a loop-invariant runtime divisor's
    /// hardware `idiv` with a hoistable magic-multiply (see
    /// `ops::magic_div`). Gated to the levels that reach LLVM's
    /// LICM, which lives only in the `default<O…>` pipeline: the rewrite pays
    /// off once LICM lifts the magic-prep call out of the loop, and below `-O2`
    /// the pipeline is canonicalisation, which has no LICM — there the rewrite
    /// would be a per-iteration division-bearing call, a net loss. The extra
    /// code it emits is unwanted at the size levels (`-Os`/`-Oz`).
    pub fn wants_runtime_div_magic(self) -> bool {
        matches!(self, Self::O2 | Self::O3)
    }

    /// True when a division of a narrow integer by a constant is left as a plain
    /// `sdiv` / `srem`. From `-O2` the back end's own pipeline strength-reduces it
    /// to a product as wide as the operand, where codegen's table holds only
    /// 64-bit magic and pays a 128-bit product for an `i32`. Below `-O2` no pass
    /// strength-reduces a division, and the size levels keep the hardware divide
    /// on purpose.
    pub fn keeps_narrow_constant_division_plain(self) -> bool {
        matches!(self, Self::O2 | Self::O3)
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

    /// The IR pipeline starts at `-O1`: `O0` runs no pass at all, and every
    /// level above it runs at least the canonicalisation. The non-vacuity pair
    /// is `O0` versus `O1` — a predicate that answered the same for both would
    /// red here.
    #[test]
    fn runs_ir_pipeline_starts_at_o1() {
        assert!(!OptLevel::O0.runs_ir_pipeline());
        for on in [
            OptLevel::O1,
            OptLevel::O2,
            OptLevel::O3,
            OptLevel::Os,
            OptLevel::Oz,
        ] {
            assert!(on.runs_ir_pipeline(), "{on:?} must run the IR pipeline");
        }
    }

    /// The LLVM optimiser starts at `-O2`: `O0` and `O1` differ in the IR
    /// passes behind them, not only in the HIR transforms sema runs.
    #[test]
    fn runs_optimiser_starts_at_o2() {
        assert!(!OptLevel::O0.runs_optimiser());
        assert!(!OptLevel::O1.runs_optimiser());
        assert!(OptLevel::O2.runs_optimiser());
        assert!(OptLevel::O3.runs_optimiser());
        // Size-tuned levels still run the optimiser.
        assert!(OptLevel::Os.runs_optimiser());
        assert!(OptLevel::Oz.runs_optimiser());
    }

    /// The two pipeline predicates are different questions, and `O1` is the
    /// only level that tells them apart: it runs an IR pipeline without the
    /// optimiser. A refactor collapsing them back onto one predicate reddens
    /// here.
    #[test]
    fn the_two_pipeline_predicates_differ_at_o1() {
        assert!(OptLevel::O1.runs_ir_pipeline());
        assert!(!OptLevel::O1.runs_optimiser());
    }

    /// The cost-model-inliner predicate starts at `-O1`: the canonicalisation it
    /// rides beside, not the full optimiser. `O0` is the non-vacuity pair — it
    /// runs no pass, so no inliner.
    #[test]
    fn runs_cost_model_inliner_starts_at_o1() {
        assert!(!OptLevel::O0.runs_cost_model_inliner());
        for on in [
            OptLevel::O1,
            OptLevel::O2,
            OptLevel::O3,
            OptLevel::Os,
            OptLevel::Oz,
        ] {
            assert!(on.runs_cost_model_inliner(), "{on:?} must carry an inliner");
        }
    }

    /// `-O1` is the level that tells the inliner question from the
    /// full-optimiser question: it carries the cost-model inliner while the
    /// optimiser is off. A refactor collapsing the two reddens here.
    #[test]
    fn the_inliner_and_the_optimiser_differ_at_o1() {
        assert!(OptLevel::O1.runs_cost_model_inliner());
        assert!(!OptLevel::O1.runs_optimiser());
    }

    /// The floor, and the whole point of the ladder: `O0` is the one level that
    /// runs no HIR transform. Every other level runs the full set — they are
    /// level-independent, so the remaining resolution buys LLVM passes.
    #[test]
    fn enables_hir_transforms_is_off_only_at_o0() {
        assert!(!OptLevel::O0.enables_hir_transforms());
        assert!(OptLevel::O1.enables_hir_transforms());
        assert!(OptLevel::O2.enables_hir_transforms());
        assert!(OptLevel::O3.enables_hir_transforms());
        assert!(OptLevel::Os.enables_hir_transforms());
        assert!(OptLevel::Oz.enables_hir_transforms());
    }

    /// The axes behind the ladder are independent, and the pair that proves it
    /// is `O1`: HIR transforms and the canonicalisation pipeline on, the
    /// optimiser off. A refactor that collapses them reddens here.
    #[test]
    fn o1_runs_hir_transforms_and_canonicalisation_without_the_optimiser() {
        assert!(OptLevel::O1.enables_hir_transforms());
        assert!(OptLevel::O1.runs_ir_pipeline());
        assert!(!OptLevel::O1.runs_optimiser());
    }

    /// The default is `O1`, so a build with no `-O` runs every HIR transform
    /// with only the canonicalisation IR pipeline behind them.
    #[test]
    fn default_level_is_o1() {
        assert_eq!(OptLevel::default(), OptLevel::O1);
    }

    #[test]
    fn is_size_optimised_only_for_os_oz() {
        assert!(!OptLevel::O0.is_size_optimised());
        assert!(!OptLevel::O3.is_size_optimised());
        assert!(OptLevel::Os.is_size_optimised());
        assert!(OptLevel::Oz.is_size_optimised());
    }
}
