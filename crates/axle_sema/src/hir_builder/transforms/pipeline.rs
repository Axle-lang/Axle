//! Configurable transform pipeline for the HIR builder.
//!
//! Every new transform (DCE / peephole / strength_reduce / …) lights
//! up by adding a flag to [`TransformsToggle`] and a slot to [`run`].

use axle_hir::HirProgram;

use super::{
    abs_idiom, array_idioms, const_fold, dce, escape, inline_trivial, monotonic_break, peephole,
    slot_class, strength_reduce, uninit_alloc,
};

/// Per-pass on/off table. Defaults to "everything off"; the canonical
/// preset is [`TransformsToggle::for_opt_level`].
// Several toggles are read only by the `run` dispatch in this
// module; tightening the struct to `pub(crate)` makes the dead-code
// pass flag the as-yet-unwired knobs (cse, licm, reassoc, ...). They
// are intentionally kept as the configuration surface so a future
// pass implementation only needs to flip a field — not extend the
// struct again. Permit the dead fields on the whole struct.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub(crate) struct TransformsToggle {
    // Phase A — scalar simplifications
    pub const_fold: bool,
    pub const_propagate: bool,
    pub peephole: bool,

    // Phase B — allocation & inlining
    pub escape_promote: bool,
    pub inline_trivial: bool,
    pub inline_size_based: bool,

    // Phase C — elimination & restructuring
    pub dce: bool,
    pub strength_reduce: bool,
    pub reassoc: bool,
    pub cse: bool,
    pub licm: bool,

    // Phase D — analyses-driven elimination
    pub bounds_check_elim: bool,
    pub null_check_elim: bool,
    pub refcount_elision: bool,

    // Phase E — control-flow
    pub tail_call_elim: bool,

    // Phase F — final annotations
    pub slot_class: bool,

    // Allocation peephole — drop the calloc zero-fill when the
    // following loop overwrites every element. See
    // `transforms::uninit_alloc`. Runs after DCE so a bind that the
    // optimizer would otherwise delete doesn't get gratuitously
    // rewritten.
    pub uninit_alloc: bool,

    // Monotonic-flag → break early-exit transform on for-of bodies.
    // See `transforms::monotonic_break`. Targets escape-style fixed-
    // trip loops (Mandelbrot kernel, Newton iteration with
    // `converged` flag, …) whose body is wrapped in `if (!flag) {
    // …; flag = true on cond; … }`. Rewrites to `if (flag) break;`
    // form so LLVM sees the early-exit edge directly. Runs after
    // peephole / DCE / inline_trivial so the predicate hasn't been
    // constant-folded out.
    pub monotonic_break: bool,
}

impl TransformsToggle {
    /// Per-opt-level preset. Only flags whose pass is implemented
    /// today flip to `true`; the rest stay `false` until later
    /// phases ship the matching transform module.
    pub(crate) fn for_opt_level(level: u8) -> Self {
        match level {
            0 => Self {
                const_fold: true,
                escape_promote: true,
                inline_trivial: true,
                slot_class: true,
                peephole: true,
                strength_reduce: true,
                dce: true,
                uninit_alloc: true,
                monotonic_break: true,
                ..Self::default()
            },
            1..=3 => Self::for_opt_level(0),
            _ => Self::for_opt_level(3),
        }
    }
}

/// Diagnostic toggle. LSP / hover paths skip warnings; CLI / build
/// paths emit them. Today the LSP path also flips `inline_trivial`
/// to `false` via `AnalyzeOptions::with_inline_trivial`; we
/// reproduce that signal here so a future LSP refactor can read it
/// from one place.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiagnosticToggle {
    #[default]
    All,
    ErrorsOnly,
}

/// Top-level pipeline configuration consumed by [`run`].
// `opt_level` is documented for future opt-driven decisions; the
// per-toggle subset that's wired today reads from `transforms`.
#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub(crate) struct PipelineConfig {
    /// Optimisation level (0 → 3). Higher levels imply lower-level
    /// togglesets via `for_opt_level`.
    pub opt_level: u8,
    /// Per-pass on/off table. Pre-fill with `for_opt_level` then
    /// override individual flags as needed.
    pub transforms: TransformsToggle,
    /// Diagnostic verbosity.
    pub diagnostics: DiagnosticToggle,
}

impl PipelineConfig {
    /// Default for a CLI / codegen build at the given opt level.
    pub(crate) fn for_opt_level(level: u8) -> Self {
        Self {
            opt_level: level,
            transforms: TransformsToggle::for_opt_level(level),
            diagnostics: DiagnosticToggle::All,
        }
    }

    /// Mirror of `AnalyzeOptions::with_inline_trivial(false)` for the
    /// LSP / hover / signature-help path: keeps `Call` shapes intact
    /// so the IDE queries don't see substituted bodies.
    #[allow(dead_code)] // exposed for the LSP integration path (in progress) + the unit test below
    pub(crate) fn for_lsp() -> Self {
        let mut cfg = Self::for_opt_level(0);
        cfg.transforms.inline_trivial = false;
        // DCE / peephole / strength-reduce rewrite or remove user
        // expressions; the span index would lose them and IDE
        // queries (hover, go-to-def on `let x = 42` when `x` is
        // unused) would return nothing.
        cfg.transforms.dce = false;
        cfg.transforms.peephole = false;
        cfg.transforms.strength_reduce = false;
        cfg.diagnostics = DiagnosticToggle::ErrorsOnly;
        cfg
    }
}

/// Run every enabled transform in canonical order.
///
/// **Composition note.** The build pipeline today interleaves
/// blocking sema checks (ownership / exception / flow / return-type
/// / range-check) between the structural transforms — checks
/// observe the post-fold / post-escape HIR but the trivial inliner
/// and slot-class annotator must run **after** the checks (an
/// inlined body could surface borrow / consume patterns the original
/// `Call` shape never exposed). Transforms split into a pre-check
/// half and a post-check half to preserve that invariant.
///
/// Callers that want to bypass the split (e.g. ad-hoc tests on a
/// HIR that has no checks to run) can call this `run` and it
/// executes both halves in one shot — equivalent to
/// `run_pre_check` + `run_post_check`.
#[allow(dead_code)] // ad-hoc test convenience wrapper; production paths use run_pre_check / run_post_check
pub(crate) fn run(program: &mut HirProgram, config: &PipelineConfig) {
    run_pre_check(program, config);
    run_post_check(program, config);
}

/// Phase A + Phase B (allocation only) — runs **before** the
/// blocking sema checks. Today: `const_fold` + `escape_promote`.
pub(crate) fn run_pre_check(program: &mut HirProgram, config: &PipelineConfig) {
    let t = &config.transforms;

    // Phase A — scalar simplifications.
    if t.const_fold {
        const_fold::fold_program(program);
    }
    if t.peephole {
        peephole::run(program);
        // `abs_idiom` is the statement-pair sibling of the
        // expression-level `peephole` pass — same conceptual
        // responsibility (canonicalise an expensive-but-recognisable
        // shape into a cheaper form), so it shares the toggle.
        abs_idiom::run(program);
        // `array_idioms` rewrites `for-of` loops with memset / memcpy
        // body shapes into `HirStmtKind::ArrayFill` /
        // `HirStmtKind::ArrayCopy`, both of which lower to a single
        // intrinsic at codegen time. Same toggle: it's a sibling
        // canonicalisation pass.
        array_idioms::run(program);
    }
    // const_propagate — P3.x.

    // Phase B (allocation half) — escape promotion. The inliner
    // moves to `run_post_check` because its substituted bodies must
    // not bypass the ownership / flow checks.
    if t.escape_promote {
        escape::promote_stack_allocations(program);
    }
}

/// Phase B (inlining) + Phase C/D/E/F — runs **after** the blocking
/// sema checks. Today: `inline_trivial` + `slot_class`. P3.x lights
/// up DCE / CSE / LICM / strength-reduce / bounds-check-elim /
/// null-check-elim / refcount-elision / tail-call-elim here.
pub(crate) fn run_post_check(program: &mut HirProgram, config: &PipelineConfig) {
    let t = &config.transforms;

    // Phase B (inlining half).
    if t.inline_trivial {
        inline_trivial::run(program);
    }
    // inline_size_based — P6.2.

    // Phase C — elimination & restructuring.
    if t.strength_reduce {
        strength_reduce::run(program);
    }
    if t.dce {
        // DCE runs after strength_reduce / inline_trivial so any
        // freshly-dead bindings created by those passes are caught.
        dce::run(program);
    }
    if t.uninit_alloc {
        // Drop the calloc zero-fill on `let arr = T[N];` whose every
        // element is written by an immediately-following loop —
        // codegen swaps `calloc` for plain `malloc`, saving 40 Mo of
        // memset bandwidth on a `i32[10_000_000]`. Runs after DCE so
        // a freshly-removed loop doesn't keep the flag set on a
        // binding whose fill pattern no longer holds.
        uninit_alloc::run(program);
    }
    if t.monotonic_break {
        // `for { if !flag { … flag = true on cond … } }` →
        // `for { if flag break; … }`. Saves the wasted phi-shuffle
        // iterations after the flag flips (~85 ms on Mandelbrot).
        monotonic_break::run(program);
    }
    // reassoc, cse, licm — P3.x.

    // Phase D — analyses-driven elimination.
    // bounds_check_elim, null_check_elim, refcount_elision (TBD).

    // Phase E — control-flow.
    // tail_call_elim (TBD).

    // Phase F — final annotations.
    if t.slot_class {
        slot_class::run(program);
    }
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
    fn for_opt_level_zero_keeps_unimplemented_off() {
        let t = TransformsToggle::for_opt_level(0);
        assert!(!t.cse);
        assert!(!t.licm);
        assert!(!t.bounds_check_elim);
        assert!(!t.null_check_elim);
        assert!(!t.refcount_elision);
        assert!(!t.tail_call_elim);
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
}
