//! What the machine half of the back end is asked for at one optimisation
//! level: the code-generation tier of the target machine, and the pass-manager
//! request.
//!
//! Entry: the [`OptLevel`] the compile was given. Exit: the values the LLVM
//! kernel's `machine` doors take. The level itself is read by the lowering,
//! which must name neither a pass nor a target machine; these answers are the
//! driver's, so they sit on a trait the driver owns.

use axle_codegen_lowering::OptLevel;

use axle_codegen_llvm_kernel::machine::{self, MergeFunctions, PassPipeline};

/// Loop vectorisation again, then the cleanup its output needs, after the
/// `-O3` spec has run.
const REVECTORISE_TAIL: &str = concat!(
    "function(loop-vectorize,",
    machine::cleanup_function_passes!(),
    ")"
);

/// The machine-side answers of an optimisation level.
pub(crate) trait MachineLevel: Copy {
    /// The LLVM kernel's `machine::OptLevel` for the target machine's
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
    fn to_machine(self) -> machine::OptLevel;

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
    fn pass_pipeline_spec(self) -> &'static str;

    /// Passes run after the level's spec, in the same pass-manager request.
    ///
    /// `-O3` re-runs the loop vectoriser once the spec has finished: a loop whose
    /// unit stride only becomes provable after the spec's own vectoriser slot
    /// has passed (a rectangle fill, say) leaves the pipeline scalar. The tail
    /// is `-O3` alone because it is a bet on code size and compile time that
    /// only the level asking for peak speed should take; `-O2` and the size
    /// levels keep the spec as the whole request.
    fn pass_pipeline_tail(self) -> Option<&'static str>;

    /// True when the level should merge structurally-identical function
    /// bodies (`mergefunc`) — not part of the `default<O…>` pipeline, so
    /// the [`PassPipeline`] carries it beside the spec. Axle monomorphises
    /// generics, so a generic instantiated for several concrete types
    /// produces near-identical bodies worth folding. Skipped at `O0` (no
    /// pipeline) and `O1` (canonicalisation only); on at `O2`..`Oz`.
    fn merge_functions(self) -> MergeFunctions;

    /// The whole pass-manager request this level asks for: the spec and the
    /// options the spec string does not carry.
    ///
    /// One accessor rather than two, because they are one decision — a level
    /// that changed its spec and not its options would be a level whose two
    /// halves disagree, and the call site is the wrong place to notice.
    fn pipeline(self) -> PassPipeline<'static>;
}

impl MachineLevel for OptLevel {
    fn to_machine(self) -> machine::OptLevel {
        match self {
            OptLevel::O0 => machine::OptLevel::None,
            OptLevel::O1 => machine::OptLevel::Less,
            // Os/Oz reuse the Default codegen tier (clang's approach): the IR
            // pipeline string carries the size-vs-speed signal, the codegen
            // scheduler is left at -O2-ish behaviour to keep generated code
            // sane.
            OptLevel::O2 | OptLevel::Os | OptLevel::Oz => machine::OptLevel::Default,
            OptLevel::O3 => machine::OptLevel::Aggressive,
        }
    }

    fn pass_pipeline_spec(self) -> &'static str {
        match self {
            OptLevel::O0 => "",
            OptLevel::O1 => "always-inline,inline,mem2reg,sroa,early-cse,simplifycfg",
            OptLevel::O2 => "default<O2>",
            OptLevel::O3 => "default<O3>",
            // LLVM's new-pass-manager exposes `default<Os>` /
            // `default<Oz>` shorthands that load the size-tuned
            // pipeline (drops loop-unroll, slim inlining, etc.).
            OptLevel::Os => "default<Os>",
            OptLevel::Oz => "default<Oz>",
        }
    }

    fn pass_pipeline_tail(self) -> Option<&'static str> {
        match self {
            OptLevel::O3 => Some(REVECTORISE_TAIL),
            OptLevel::O0 | OptLevel::O1 | OptLevel::O2 | OptLevel::Os | OptLevel::Oz => None,
        }
    }

    fn merge_functions(self) -> MergeFunctions {
        match self {
            OptLevel::O2 | OptLevel::O3 | OptLevel::Os | OptLevel::Oz => MergeFunctions::Yes,
            OptLevel::O0 | OptLevel::O1 => MergeFunctions::No,
        }
    }

    fn pipeline(self) -> PassPipeline<'static> {
        PassPipeline {
            spec: self.pass_pipeline_spec(),
            tail: self.pass_pipeline_tail(),
            merge_functions: self.merge_functions(),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_codegen_llvm_kernel::machine::{self, MergeFunctions};

    use super::MachineLevel;
    use axle_codegen_lowering::OptLevel;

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
