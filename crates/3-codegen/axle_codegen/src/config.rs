//! Codegen configuration knobs — `OptLevel`.
//!
//! Kept separate from `compiler/` so the module stays focused
//! on the `Compiler` builder + its `compile_*` entry points.

use axle_codegen_kernel::machine::{self, MergeFunctions, PassPipeline};

/// Loop vectorisation again, then the cleanup its output needs, after the
/// `-O3` spec has run. The instcombine does not verify its fixpoint: missing it
/// in one iteration would abort the compiler on valid input.
const REVECTORISE_TAIL: &str =
    "function(loop-vectorize,instcombine<no-verify-fixpoint>,simplifycfg)";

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
    /// `hir_codegen::ops::magic_div`). Gated to the levels that reach LLVM's
    /// LICM, which lives only in the `default<O…>` pipeline: the rewrite pays
    /// off once LICM lifts the magic-prep call out of the loop, and below `-O2`
    /// the pipeline is canonicalisation, which has no LICM — there the rewrite
    /// would be a per-iteration division-bearing call, a net loss. The extra
    /// code it emits is unwanted at the size levels (`-Os`/`-Oz`).
    pub fn wants_runtime_div_magic(self) -> bool {
        matches!(self, Self::O2 | Self::O3)
    }

    /// Map to the kernel's `machine::OptLevel` for the target machine's
    /// code-generation phase (instruction selection, register allocation,
    /// scheduling). Distinct from the IR-pass pipeline driven by
    /// `run_passes`: `-O3` should make BOTH the IR passes and the code-gen
    /// scheduler maximally aggressive, not just the IR passes.
    ///
    /// `-O0` maps to `None`: no register allocator and no backend strength
    /// reduction, every SSA value spilled to a stack slot and reloaded per use
    /// — the shape a debugger can follow, and clang's own `-O0`. The choice
    /// travels *with* the empty pipeline spec, not against it: `None`
    /// re-materials every value onto the stack, so it is coherent only while
    /// the binding's alloca/store profile is left alone. Turning off the
    /// canonicalisation is the half that makes a pass-free `-O0` a level that
    /// means one thing, top to bottom.
    pub(crate) fn to_machine(self) -> machine::OptLevel {
        match self {
            Self::O0 => machine::OptLevel::None,
            Self::O1 => machine::OptLevel::Less,
            // Os/Oz reuse the Default codegen tier (clang's approach): the IR
            // pipeline string carries the size-vs-speed signal, the codegen
            // scheduler is left at -O2-ish behaviour to keep generated code
            // sane.
            Self::O2 | Self::Os | Self::Oz => machine::OptLevel::Default,
            Self::O3 => machine::OptLevel::Aggressive,
        }
    }

    /// LLVM new-pass-manager pipeline spec (see `opt -passes=...`),
    /// centralised so the string survives only at the LLVM boundary.
    ///
    /// `O0` is empty: no pass runs at all. The binding lowering emits every
    /// param and local as an `alloca` + `store`, and at `-O0` that profile is
    /// left exactly as written — the module is alloca-shaped by construction.
    ///
    /// [`O1`](Self::O1) carries the canonicalisation plus LLVM's cost-model
    /// inliner. `always-inline` runs first so a body the author demanded folded
    /// (`@inline(always)`) lands unconditionally; `inline` then weighs every
    /// remaining call site — a size-derived `Always` is an `inlinehint` at this
    /// level, so the model folds what pays and leaves out what would only grow
    /// each caller — instead of copying every small helper into every site,
    /// which no later pass here would undo. The inlined allocas are then
    /// promoted by `mem2reg`/`sroa`. `early-cse` is the one redundancy fold on
    /// top: codegen emits value pairs by construction (the sign correction of
    /// `/`, the `sext` of a read GEP beside its write GEP), cheap in a linear
    /// pass. `simplifycfg` cleans up what that exposes.
    ///
    /// # Why `-O0` runs nothing
    ///
    /// A floor that runs a handful of passes is a floor nobody can reason about: "did
    /// sema stamp this, or did a pass find it?" has no answer while a pass
    /// always runs. The canonicalisation only ever existed at `-O0` to undo the
    /// pathology the machine choice created — `None` re-materialises onto the
    /// stack what `mem2reg`/`sroa` just promoted — so the two are one decision
    /// and are retired together: empty spec, `None` machine. A truly pass-free
    /// `-O0` is also the stable anchor a debug-info pass needs to attach
    /// `llvm.dbg` to an unoptimised module.
    ///
    /// # Why the guards read `-O1`
    ///
    /// The spec is the measuring instrument for every guard a sema pass proved
    /// something: a test asserting a division is a bare `lshr`, a buffer size
    /// carries no product, a bounds trap is still there, reads the *shape of
    /// this module* to tell "sema stamped it" from "LLVM found it anyway". With
    /// the canonicalisation and the cost-model inliner at `-O1`, a guard that
    /// genuinely needs an alloca promoted (or a small callable folded) reads the
    /// `-O1` module; a guard that only needs the module as codegen wrote it reads
    /// `compile_hir_to_ir_str_raw`, which short-circuits `run_passes` and never
    /// touches this spec.
    pub(crate) fn pass_pipeline_spec(self) -> &'static str {
        match self {
            Self::O0 => "",
            Self::O1 => "always-inline,inline,mem2reg,sroa,early-cse,simplifycfg",
            Self::O2 => "default<O2>",
            Self::O3 => "default<O3>",
            // LLVM's new-pass-manager exposes `default<Os>` /
            // `default<Oz>` shorthands that load the size-tuned
            // pipeline (drops loop-unroll, slim inlining, etc.).
            Self::Os => "default<Os>",
            Self::Oz => "default<Oz>",
        }
    }

    /// Passes run after the level's spec, in the same pass-manager request.
    ///
    /// `-O3` re-runs the loop vectoriser once the spec has finished: a loop whose
    /// unit stride only becomes provable after the spec's own vectoriser slot
    /// has passed (a rectangle fill, say) leaves the pipeline scalar. The tail
    /// is `-O3` alone because it is a bet on code size and compile time that
    /// only the level asking for peak speed should take; `-O2` and the size
    /// levels keep the spec as the whole request.
    pub(crate) fn pass_pipeline_tail(self) -> Option<&'static str> {
        match self {
            Self::O3 => Some(REVECTORISE_TAIL),
            Self::O0 | Self::O1 | Self::O2 | Self::Os | Self::Oz => None,
        }
    }

    /// True when the level should merge structurally-identical function
    /// bodies (`mergefunc`) — not part of the `default<O…>` pipeline, so
    /// the [`PassPipeline`] carries it beside the spec. Axle monomorphises
    /// generics, so a generic instantiated for several concrete types
    /// produces near-identical bodies worth folding. Skipped at `O0` (no
    /// pipeline) and `O1` (canonicalisation only); on at `O2`..`Oz`.
    pub(crate) fn merge_functions(self) -> MergeFunctions {
        match self {
            Self::O2 | Self::O3 | Self::Os | Self::Oz => MergeFunctions::Yes,
            Self::O0 | Self::O1 => MergeFunctions::No,
        }
    }

    /// The whole pass-manager request this level asks for: the spec and the
    /// options the spec string does not carry.
    ///
    /// One accessor rather than two, because they are one decision — a level
    /// that changed its spec and not its options would be a level whose two
    /// halves disagree, and the call site is the wrong place to notice.
    pub(crate) fn pipeline(self) -> PassPipeline<'static> {
        PassPipeline {
            spec: self.pass_pipeline_spec(),
            tail: self.pass_pipeline_tail(),
            merge_functions: self.merge_functions(),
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

    #[test]
    fn pass_pipeline_spec_known_for_size_levels() {
        assert_eq!(OptLevel::Os.pass_pipeline_spec(), "default<Os>");
        assert_eq!(OptLevel::Oz.pass_pipeline_spec(), "default<Oz>");
    }

    #[test]
    fn test_pass_pipeline_tail_only_at_o3() {
        assert!(OptLevel::O3.pass_pipeline_tail().is_some());
        for level in [
            OptLevel::O0,
            OptLevel::O1,
            OptLevel::O2,
            OptLevel::Os,
            OptLevel::Oz,
        ] {
            assert_eq!(level.pass_pipeline_tail(), None, "{level:?}");
        }
    }

    #[test]
    fn test_pass_pipeline_tail_rides_the_levels_pipeline() {
        assert_eq!(
            OptLevel::O3.pipeline().tail,
            OptLevel::O3.pass_pipeline_tail()
        );
        assert_eq!(OptLevel::O2.pipeline().tail, None);
    }

    /// `O0` runs no pass: the spec is empty, so the module reaches the backend
    /// exactly as codegen wrote it. The non-vacuity assertion is `O1`, whose
    /// spec is not empty — the claim is about `O0`, not about every level.
    #[test]
    fn pass_pipeline_spec_is_empty_at_o0() {
        assert!(OptLevel::O0.pass_pipeline_spec().is_empty());
        assert!(!OptLevel::O1.pass_pipeline_spec().is_empty());
    }

    /// `O1` runs the canonicalisation spec plus the cost-model `inline`;
    /// `O2` is the first level with LLVM's own `default<O…>` pipeline.
    #[test]
    fn pass_pipeline_spec_canonicalises_at_o1() {
        let canonical = "always-inline,inline,mem2reg,sroa,early-cse,simplifycfg";
        assert_eq!(OptLevel::O1.pass_pipeline_spec(), canonical);
        assert_eq!(OptLevel::O2.pass_pipeline_spec(), "default<O2>");
        assert_eq!(OptLevel::O3.pass_pipeline_spec(), "default<O3>");
    }

    /// The scheduler moves with the spec: `O0` takes LLVM's `None` (every value
    /// spilled for debuggability), `O1` `Less`, and `O3` `Aggressive`. The
    /// `O3` assertion keeps this from passing on a constant `None`.
    #[test]
    fn to_machine_none_at_o0_less_at_o1() {
        assert_eq!(OptLevel::O0.to_machine(), machine::OptLevel::None);
        assert_eq!(OptLevel::O1.to_machine(), machine::OptLevel::Less);
        assert_eq!(OptLevel::O3.to_machine(), machine::OptLevel::Aggressive);
    }

    /// `mergefunc` is force-enabled from `O2` upward (monomorphised
    /// generics fold), and off at `O0`/`O1`.
    #[test]
    fn merge_functions_o2_and_above() {
        for off in [OptLevel::O0, OptLevel::O1] {
            assert_eq!(off.merge_functions(), MergeFunctions::No);
        }
        for on in [OptLevel::O2, OptLevel::O3, OptLevel::Os, OptLevel::Oz] {
            assert_eq!(on.merge_functions(), MergeFunctions::Yes);
        }
    }

    /// The two halves travel together: the level's spec and its options are
    /// one request, and reading them apart is what lets them drift.
    #[test]
    fn pipeline_carries_the_level_s_spec_and_its_options() {
        let o3 = OptLevel::O3.pipeline();
        assert_eq!(o3.spec, OptLevel::O3.pass_pipeline_spec());
        assert_eq!(o3.merge_functions, MergeFunctions::Yes);
        let o0 = OptLevel::O0.pipeline();
        assert!(o0.spec.is_empty());
        assert_eq!(o0.merge_functions, MergeFunctions::No);
    }
}
