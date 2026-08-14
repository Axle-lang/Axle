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

    /// True when codegen should replace a loop-invariant runtime divisor's
    /// hardware `idiv` with a hoistable magic-multiply (see
    /// `hir_codegen::ops::magic_div`). Gated to the speed levels: the
    /// rewrite only pays off once LLVM's LICM lifts the magic-prep call out
    /// of the loop (never at `-O0`, whose pipeline runs no LICM — there it
    /// would be a per-iteration division-bearing call, a net loss), and the
    /// extra code it emits is unwanted at the size levels (`-Os`/`-Oz`).
    pub fn wants_runtime_div_magic(self) -> bool {
        matches!(self, Self::O1 | Self::O2 | Self::O3)
    }

    /// Map to LLVM's `OptimizationLevel` for the target machine's
    /// code-generation phase (instruction selection, register allocation,
    /// scheduling). Distinct from the IR-pass pipeline driven by
    /// `run_passes`: `-O3` should make BOTH the IR passes and the code-gen
    /// scheduler maximally aggressive, not just the IR passes.
    ///
    /// `-O0` maps to `Less`, **not** `None`. `None` selects LLVM's fast
    /// path: no register allocation (every SSA value is spilled to a stack
    /// slot and reloaded per use, for debuggability, as at clang `-O0`) and
    /// no backend strength reduction (a constant `sdiv`/`srem` stays a
    /// hardware `idiv`). On compute-bound code that made the `-O0` binary
    /// pathologically slow — the mem2reg-cleaned IR the pipeline produces
    /// was re-materialised straight back onto the stack. `Less` turns on the
    /// greedy register allocator and the backend's own strength reduction
    /// while staying cheap to run, so `-O0` keeps its *IR*-level contract
    /// (the pipeline is still only `always-inline,mem2reg,sroa,simplifycfg`
    /// — no IR optimisation) yet emits register-based machine code.
    pub(crate) fn to_inkwell(self) -> inkwell::OptimizationLevel {
        match self {
            Self::O0 => inkwell::OptimizationLevel::Less,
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
    /// Centralised here so the string survives only at the LLVM
    /// boundary, not as a magic literal at the call site.
    ///
    /// `O0` is NOT empty: it runs a minimal, semantically-neutral
    /// canonicalization (`always-inline,mem2reg,sroa,simplifycfg`) so a
    /// default build stops shipping the all-in-memory alloca/store profile
    /// the binding lowering emits (each param/local is an `alloca`+`store`;
    /// without `mem2reg`/`sroa` every read is a `load`). `always-inline`
    /// runs first so the `alwaysinline`-tagged trivial wrappers sema stamps
    /// (`inline_decision`: `Math::sqrt` and friends) are folded into their
    /// call sites even at `-O0` — otherwise every stdlib helper call pays a
    /// thunk hop; the inlined allocas then get promoted by the following
    /// `mem2reg`/`sroa`. All four passes reorder nothing observable and add
    /// no aggressive transforms — the reproducible-ish `O0` contract holds
    /// while the backend no longer receives dead memory / call traffic.
    /// (`instcombine` is intentionally omitted: run standalone it asserts a
    /// 1-iteration fixpoint LLVM only guarantees inside `default<O…>`.)
    pub(crate) fn pass_pipeline_spec(self) -> &'static str {
        match self {
            // `early-cse` is the one redundancy fold `-O0` gets. Nothing else in
            // this spec removes a value computed twice, and codegen emits such
            // pairs by construction: the sign-correction sequence of a `/` and a
            // `%` on the same operands, a `sext` for a read GEP and the same
            // `sext` for the write GEP beside it. Measured on the post-pipeline
            // module — `dijkstra_heap` -19%, `graph_bfs_hashset` and
            // `arraylist_intensive` -12%, `lru_cache` -11%.
            //
            // It pays for itself: the whole `-O0` pipeline costs 1.13 ms against
            // 252 ms of `emit+link`, and a linear single-pass CSE shrinks exactly
            // what that 252 ms has to write. `instcombine` stays out — run
            // standalone it asserts a 1-iteration fixpoint LLVM only guarantees
            // inside `default<O…>`.
            //
            // ## Why the spec stops here, and what the budget actually is
            //
            // The obvious next step is arithmetic: `simplifycfg` runs last and
            // exposes what nothing then folds, so adding a second `early-cse,
            // simplifycfg` round, or `sccp` + `instcombine<no-verify-fixpoint>`
            // (the parameter that disarms the fixpoint assert above), removes a
            // measured 0.5% / 5.7% of instructions across `tests/bench` for
            // ~0.1 ms. Both are rejected, and the reason is not compile time.
            //
            // `-O0` is the **measurement instrument** for every guard that a
            // sema pass proved something. Those tests assert on the shape of
            // this module — a division that must be a bare `lshr`, a buffer
            // size that must carry no product, a bounds trap that must still be
            // there in the control sample. They can only tell "sema stamped it"
            // from "LLVM found it anyway" while the backend is too weak to find
            // it. Measured, not supposed: `sccp` + `instcombine` reds 11 of
            // them, and a second `simplifycfg` alone reds 2 — including
            // `relational_growfactor_ir`'s control, where the pass deletes an
            // `axle_panic_oob` that sema deliberately did **not** elide. That
            // guard does not fail loudly afterwards; it passes, blind, against
            // a floor nobody proved.
            //
            // Anything stronger therefore belongs at `-O1`+, where no guard
            // reads the shape. The budget for `-O0` is spent.
            Self::O0 => "always-inline,mem2reg,sroa,early-cse,simplifycfg",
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

    /// True when the level should merge structurally-identical function
    /// bodies (`mergefunc`) — not part of the `default<O…>` pipeline, so
    /// it is force-enabled on `PassBuilderOptions`. Axle monomorphises
    /// generics, so a generic instantiated for several concrete types
    /// produces near-identical bodies worth folding. Skipped at `O0`
    /// (canonicalization only) and `O1` (kept lean); on at `O2`..`Oz`.
    pub(crate) fn wants_merge_functions(self) -> bool {
        matches!(self, Self::O2 | Self::O3 | Self::Os | Self::Oz)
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

    /// `O0` runs the neutral canonicalization pipeline (not empty): the
    /// binding alloca/store traffic must be promoted even in a default
    /// build, so the backend never receives an all-in-memory profile.
    #[test]
    fn pass_pipeline_spec_o0_is_canonicalization() {
        assert_eq!(
            OptLevel::O0.pass_pipeline_spec(),
            "always-inline,mem2reg,sroa,early-cse,simplifycfg"
        );
    }

    /// `mergefunc` is force-enabled from `O2` upward (monomorphised
    /// generics fold), and off at `O0`/`O1`.
    #[test]
    fn wants_merge_functions_o2_and_above() {
        assert!(!OptLevel::O0.wants_merge_functions());
        assert!(!OptLevel::O1.wants_merge_functions());
        assert!(OptLevel::O2.wants_merge_functions());
        assert!(OptLevel::O3.wants_merge_functions());
        assert!(OptLevel::Os.wants_merge_functions());
        assert!(OptLevel::Oz.wants_merge_functions());
    }
}
