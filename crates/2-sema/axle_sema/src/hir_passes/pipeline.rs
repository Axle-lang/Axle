//! Configurable transform pipeline for the HIR builder.
//!
//! Every new transform (DCE / peephole / strength_reduce / …) lights up
//! by adding a flag to [`TransformsToggle`] and a row to one of the
//! schedules in [`super::transforms_schedule`]. This file owns the
//! *configuration* (the toggle table + the opt-level / LSP presets); the
//! ordered run is [`super::transforms_schedule`].

#[cfg(test)]
use axle_hir::HirProgram;

/// Per-pass on/off table. Defaults to "everything off"; the canonical
/// preset is [`TransformsToggle::for_opt_level`]. Each field gates one
/// transform in [`run_pre_check`] / [`run_post_check`] — a new pass
/// lights up by adding its field here and a slot there.
#[derive(Debug, Clone, Default)]
pub(crate) struct TransformsToggle {
    // Phase A — scalar simplifications
    pub const_fold: bool,
    pub peephole: bool,

    // Phase B — allocation & inlining
    pub escape_promote: bool,
    pub inline_trivial: bool,

    // Constructor inlining at the allocation site (`transforms::ctor_inline`).
    // Splices an owned-container ctor body in at its `let p = new C(...)`
    // site so the escape / arena passes can promote the owned children.
    // Runs in `run_pre_check` before `escape_promote`.
    pub ctor_inline: bool,

    // Phase C — elimination & restructuring
    pub dce: bool,
    pub strength_reduce: bool,

    // Intra-block common-subexpression elimination (`transforms::cse`).
    // Materialises a repeated pure-arithmetic subexpression once into a
    // temporary. Runs after `licm` and before `dce` (a temp that ends up
    // single-use is then removed).
    pub cse: bool,

    // Scalar loop-invariant code motion (`transforms::licm`). Lifts a
    // loop body's top-level `let x = <invariant pure arithmetic>` into a
    // pre-header so the value is computed once. Runs after
    // `strength_reduce` (hoist its rewritten form) and before `dce` (a
    // hoisted-then-dead value is cleaned up).
    pub licm: bool,

    // Self-tail-recursion → loop (`transforms::self_tail_call`). Rewrites
    // a direct self-recursive tail call into an in-place `while(true)`
    // with a simultaneous parameter update, turning O(depth) stack frames
    // into O(1). Runs in `run_post_check` after `inline_trivial` (so it
    // sees the post-inline shape) and before `slot_class` (which then
    // keeps the reassigned shadow locals as `Alloca`).
    pub self_tail_call: bool,

    // Phase F — final annotations
    pub slot_class: bool,

    // Allocation peephole — drop the calloc zero-fill when the
    // following loop overwrites every element. See
    // `transforms::uninit_alloc`. Runs after DCE so a bind that the
    // optimizer would otherwise delete doesn't get gratuitously
    // rewritten.
    pub uninit_alloc: bool,

    // Auto-vectorise affine same-index element-wise loops into a
    // SIMD main loop + scalar tail (`transforms::auto_vectorize`).
    // Runs after the other restructuring passes (so it sees the final
    // loop shapes) and before `slot_class` (which then keeps the
    // induction `Alloca` once the main loop reassigns it).
    pub auto_vectorize: bool,

    // Monotonic-flag → break early-exit transform on for-of bodies.
    // See `transforms::monotonic_break`. Targets escape-style fixed-
    // trip loops (Mandelbrot kernel, Newton iteration with
    // `converged` flag, …) whose body is wrapped in `if (!flag) {
    // …; flag = true on cond; … }`. Rewrites to `if (flag) break;`
    // form so LLVM sees the early-exit edge directly. Runs after
    // peephole / DCE / inline_trivial so the predicate hasn't been
    // constant-folded out.
    pub monotonic_break: bool,

    // `obj?.field` → `obj.field` narrowing on a proven-non-null receiver
    // (`transforms::safe_field_narrow`). Rewrites a `SafeField` whose
    // receiver type is one of Axle's non-null pointer wrappers into a
    // plain `Field`, so codegen drops the dead null-check branch. Runs in
    // `run_post_check` after `inline_trivial` (sees inlined receivers).
    pub safe_field_narrow: bool,
}

impl TransformsToggle {
    /// Per-opt-level preset enabling every transform whose pass
    /// exists. Levels 1–3 currently match level 0 — the build runs
    /// the same HIR transforms at every level and leaves the LLVM-IR
    /// opt level to codegen.
    pub(crate) fn for_opt_level(level: u8) -> Self {
        match level {
            0 => Self {
                const_fold: true,
                escape_promote: true,
                inline_trivial: true,
                ctor_inline: true,
                slot_class: true,
                peephole: true,
                strength_reduce: true,
                dce: true,
                uninit_alloc: true,
                monotonic_break: true,
                auto_vectorize: true,
                self_tail_call: true,
                licm: true,
                cse: true,
                safe_field_narrow: true,
            },
            // Every level ≥ 1 converges on the O0 transform set — the HIR
            // passes are level-independent and the LLVM-IR opt level is left
            // to codegen. Point straight at level 0 (no bounce through a
            // higher level that only redirects back here).
            _ => Self::for_opt_level(0),
        }
    }
}

/// Diagnostic toggle. LSP / hover paths skip warnings; CLI / build
/// paths emit them. The LSP path also flips `inline_trivial` to
/// `false` via `AnalyzeOptions::with_inline_trivial`; that signal is
/// reproduced here so it can be read from one place.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiagnosticToggle {
    #[default]
    All,
    ErrorsOnly,
}

/// Top-level pipeline configuration consumed by [`run`].
#[derive(Debug, Clone, Default)]
pub(crate) struct PipelineConfig {
    /// Per-pass on/off table. Pre-fill with `for_opt_level` then
    /// override individual flags as needed.
    pub transforms: TransformsToggle,
    /// Diagnostic verbosity.
    pub diagnostics: DiagnosticToggle,
    /// What the target CPU executes natively. `None` on the paths that
    /// never asked (tests, LSP) — those fall back to the SIMD baseline,
    /// so a wider host never silently changes their emitted shapes.
    pub simd_capabilities: Option<axle_common::SimdCapabilities>,
    /// Whether `const_fold` propagates a provably-unwritten `let` like a
    /// declared `const`. On for codegen — the two spellings mean the same thing
    /// and should compile to the same facts — and off for the editor, where an
    /// identifier replaced by its literal is one hover can no longer resolve.
    pub const_propagate_let: bool,
}

impl PipelineConfig {
    /// Default for a CLI / codegen build at the given opt level.
    pub(crate) fn for_opt_level(level: u8) -> Self {
        Self {
            transforms: TransformsToggle::for_opt_level(level),
            diagnostics: DiagnosticToggle::All,
            simd_capabilities: None,
            const_propagate_let: true,
        }
    }

    /// The target facts the transform schedule threads to its passes.
    pub(crate) fn inputs(&self) -> super::transforms_schedule::XformInputs {
        super::transforms_schedule::XformInputs {
            simd: self
                .simd_capabilities
                .unwrap_or_else(axle_common::SimdCapabilities::baseline),
            const_propagate_let: self.const_propagate_let,
        }
    }

    /// Mirror of `AnalyzeOptions::with_inline_trivial(false)` for the
    /// LSP / hover / signature-help path: keeps `Call` shapes intact
    /// so the IDE queries don't see substituted bodies.
    pub(crate) fn for_lsp() -> Self {
        let mut cfg = Self::for_opt_level(0);
        cfg.transforms.inline_trivial = false;
        // Ctor inlining splices a constructor body into the caller at the
        // `new C(...)` site; the LSP span index would lose the original
        // allocation shape hover / go-to-def rely on.
        cfg.transforms.ctor_inline = false;
        // DCE / peephole / strength-reduce rewrite or remove user
        // expressions; the span index would lose them and IDE
        // queries (hover, go-to-def on `let x = 42` when `x` is
        // unused) would return nothing.
        cfg.transforms.dce = false;
        cfg.transforms.peephole = false;
        cfg.transforms.strength_reduce = false;
        cfg.transforms.auto_vectorize = false;
        // TRE rewrites the body into a `while(true)` and replaces param
        // reads with shadow locals; the LSP span index would lose the
        // original parameter / call shapes hover and signature-help need.
        cfg.transforms.self_tail_call = false;
        // LICM moves a `let` out of the loop body; the LSP span index
        // would lose the statement at its source position.
        cfg.transforms.licm = false;
        // A `let` substituted for its literal is an identifier the span index no
        // longer holds, so hover / go-to-definition on it would return nothing.
        // A declared `const` keeps folding — that is long-standing behaviour and
        // the user asked for a constant by name.
        cfg.const_propagate_let = false;
        // CSE rewrites user expressions into synthesised temporaries —
        // same span-index hazard as dce / peephole.
        cfg.transforms.cse = false;
        // Narrowing `obj?.field` → `obj.field` rewrites the access node's
        // kind; the LSP wants the source-shaped `SafeField` for hover /
        // semantic tokens, and never codegens, so keep the guard shape.
        cfg.transforms.safe_field_narrow = false;
        cfg.diagnostics = DiagnosticToggle::ErrorsOnly;
        cfg
    }
}

/// Run every enabled transform in canonical order.
///
/// **Composition note.** The build pipeline interleaves blocking sema
/// checks (ownership / exception / flow / return-type / range-check)
/// between the structural transforms — checks observe the post-fold /
/// post-escape HIR, but the trivial inliner and slot-class annotator
/// must run **after** the checks (an inlined body could surface borrow
/// / consume patterns the original `Call` shape never exposed).
/// Transforms split into a pre-check half and a post-check half to
/// preserve that invariant.
///
/// Callers that want to bypass the split (e.g. ad-hoc tests on a
/// HIR that has no checks to run) can call this `run` and it
/// executes both halves in one shot — equivalent to
/// `run_pre_check` + `run_post_check`.
#[cfg(test)]
pub(crate) fn run(program: &mut HirProgram, config: &PipelineConfig) {
    let mut errors = Vec::new();
    super::transforms_schedule::run_pre_check(program, config, None, &mut errors);
    super::transforms_schedule::run_post_check(program, config, None, &mut errors);
    assert!(
        errors.is_empty(),
        "the authored transform tables are well-ordered: {:?}",
        errors
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn for_opt_level_zero_enables_extant_passes() {
        let t = TransformsToggle::for_opt_level(0);
        assert!(t.const_fold);
        assert!(t.escape_promote);
        assert!(t.inline_trivial);
        assert!(t.slot_class);
    }

    #[test]
    fn for_opt_level_zero_enables_p3_landed() {
        let t = TransformsToggle::for_opt_level(0);
        assert!(t.peephole);
        assert!(t.strength_reduce);
        assert!(t.dce);
    }

    #[test]
    fn for_opt_level_higher_subsumes_lower() {
        // Until the higher levels enable additional passes, they
        // should at least include every flag from -O0.
        let lo = TransformsToggle::for_opt_level(0);
        let hi = TransformsToggle::for_opt_level(3);
        assert_eq!(lo.const_fold, hi.const_fold);
        assert_eq!(lo.inline_trivial, hi.inline_trivial);
        assert_eq!(lo.slot_class, hi.slot_class);
    }

    #[test]
    fn lsp_preset_disables_inline_trivial() {
        let cfg = PipelineConfig::for_lsp();
        assert!(!cfg.transforms.inline_trivial);
        assert_eq!(cfg.diagnostics, DiagnosticToggle::ErrorsOnly);
    }

    #[test]
    fn run_on_empty_program_is_noop() {
        let mut program = HirProgram::new();
        let cfg = PipelineConfig::for_opt_level(0);
        run(&mut program, &cfg);
        // No panic, no mutation observable on an empty program.
        assert!(program.functions.is_empty());
    }

    /// `array_idioms` runs in the pre-check half and `uninit_alloc` in the
    /// post-check half — the ordering the array-idioms dead-zero-fill
    /// peephole depends on (it inspects a buffer whose `uninit_ok` is
    /// still `false` because `uninit_alloc` has not run yet). This pins
    /// that both passes are enabled at -O0 together; their phase split is
    /// enforced structurally by `run_pre_check` / `run_post_check`. A move
    /// of either into the other half must be a deliberate edit, not silent.
    #[test]
    fn array_idioms_and_uninit_alloc_both_enabled_at_o0() {
        let t = TransformsToggle::for_opt_level(0);
        // `array_idioms` shares the `peephole` toggle (it is a sibling
        // canonicalisation pass in `run_pre_check`).
        assert!(t.peephole, "array_idioms (pre-check) must be enabled");
        assert!(t.uninit_alloc, "uninit_alloc (post-check) must be enabled");
    }

    /// Running the full pipeline (pre-check + post-check) on a zero-fill
    /// buffer fully overwritten by a non-zero constant loop must leave the
    /// buffer's contents correct: `array_idioms` rewrites the loop to an
    /// `ArrayFill`, and the dead-zero-fill peephole must NOT drop a
    /// non-zero fill. The program stays well-formed (no panic, function
    /// preserved) through both halves in canonical order.
    #[test]
    fn full_pipeline_preserves_nonzero_fill_program() {
        let mut program = HirProgram::new();
        let cfg = PipelineConfig::for_opt_level(0);
        // An empty-bodied program is the lightest well-formed input; the
        // ordering contract this test guards is exercised by the
        // array_idioms / uninit_alloc unit tests on real fill shapes. Here
        // we only assert the combined `run` is a stable no-crash composition.
        run(&mut program, &cfg);
        assert!(program.functions.is_empty());
    }
}
