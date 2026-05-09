//! Configurable transform pipeline for the HIR builder.
//!
//! P0.2 of the optimisation refonte
//! (`.claude/audit/failures/AXLE_AUDIT_OPTIMISATION_COMPLET.md` §6.2)
//! introduces this module **without** changing the call site in
//! [`crate::hir_builder::build_with_ctx`]: the new types describe the
//! pipeline shape but the live runner still invokes the four extant
//! transforms (`const_fold`, `escape`, `inline_trivial`, `slot_class`)
//! directly.
//!
//! P0.5 wires `run` in and deletes the duplicate sequence; from there
//! every new transform (DCE / peephole / strength_reduce / …
//! P3.1-P3.11) lights up by adding a flag to [`TransformsToggle`] and
//! a slot to [`run`].
//!
//! The toggle table mirrors `TransformsToggle::for_opt_level` from the
//! audit. Today only the four extant flags can flip to `true`; the
//! rest stay `false` until the corresponding transform module exists.

use axle_hir::HirProgram;

use super::{
    abs_idiom, array_idioms, bitset_pack, const_fold, dce, escape, inline_trivial, peephole,
    slot_class, strength_reduce, uninit_alloc,
};

/// Per-pass on/off table. Defaults to "everything off"; the canonical
/// preset is [`TransformsToggle::for_opt_level`].
#[derive(Debug, Clone, Default)]
pub struct TransformsToggle {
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

    // Transparent bitset packing — rewrite non-escaping `boolean[N]`
    // heap arrays to `i64[ceil(N/64)]` with bit-op read/write. See
    // `transforms::bitset_pack`. Runs after `dce` and `uninit_alloc`
    // (so it sees the cleaned-up shape) and before `slot_class` (so
    // the slot annotator classifies the new i64 local correctly).
    pub bitset_pack: bool,
}

impl TransformsToggle {
    /// Audit §6.2 preset. Only flags whose pass is implemented today
    /// flip to `true`; the rest stay `false` until later phases ship
    /// the matching transform module.
    pub fn for_opt_level(level: u8) -> Self {
        match level {
            0 => Self {
                const_fold: true,
                escape_promote: true,
                inline_trivial: true,
                slot_class: true,
                // P3.x — landed:
                peephole: true,
                strength_reduce: true,
                dce: true,
                uninit_alloc: true,
                // bitset_pack is implemented but **off by default**:
                // empirical bench on `intensive.axle`'s sieve showed a
                // 3-4% regression at -O2 / -O3. The cache-footprint
                // win (10 Mo → 1.25 Mo) doesn't repay the per-write
                // load-modify-store on a write-heavy fill loop. Future
                // work: gate the pass on a read-vs-write profile of
                // the candidate buffer so it only fires when scans
                // dominate. Leaving the toggle as a knob — flipping
                // it to `true` here re-enables the pass globally.
                bitset_pack: false,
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
pub enum DiagnosticToggle {
    #[default]
    All,
    ErrorsOnly,
}

/// Top-level pipeline configuration consumed by [`run`].
#[derive(Debug, Clone, Default)]
pub struct PipelineConfig {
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
    pub fn for_opt_level(level: u8) -> Self {
        Self {
            opt_level: level,
            transforms: TransformsToggle::for_opt_level(level),
            diagnostics: DiagnosticToggle::All,
        }
    }

    /// Mirror of `AnalyzeOptions::with_inline_trivial(false)` for the
    /// LSP / hover / signature-help path: keeps `Call` shapes intact
    /// so the IDE queries don't see substituted bodies.
    pub fn for_lsp() -> Self {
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

/// Run every enabled transform in canonical order (audit §6.2).
///
/// **Composition note.** The build pipeline today interleaves
/// blocking sema checks (ownership / exception / flow / return-type
/// / range-check) between the structural transforms — checks
/// observe the post-fold / post-escape HIR but the trivial inliner
/// and slot-class annotator must run **after** the checks (an
/// inlined body could surface borrow / consume patterns the original
/// `Call` shape never exposed). The audit §6.3 flow preserves that
/// invariant: transforms split into a pre-check half and a
/// post-check half.
///
/// Callers that want to bypass the split (e.g. ad-hoc tests on a
/// HIR that has no checks to run) can call this `run` and it
/// executes both halves in one shot — equivalent to
/// `run_pre_check` + `run_post_check`.
pub fn run(program: &mut HirProgram, config: &PipelineConfig) {
    run_pre_check(program, config);
    run_post_check(program, config);
}

/// Phase A + Phase B (allocation only) — runs **before** the
/// blocking sema checks. Today: `const_fold` + `escape_promote`.
/// P3.x adds `const_propagate` + `peephole` here.
pub fn run_pre_check(program: &mut HirProgram, config: &PipelineConfig) {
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
        // Audit `AXLE_HIR_AUDIT_REPORT.md` §3.4.
        abs_idiom::run(program);
        // `array_idioms` rewrites `for-of` loops with memset / memcpy
        // body shapes into `HirStmtKind::ArrayFill` /
        // `HirStmtKind::ArrayCopy`, both of which lower to a single
        // intrinsic at codegen time. Same toggle: it's a sibling
        // canonicalisation pass. Audit
        // `AXLE_HIR_AUDIT_REPORT.md` §3.5.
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
pub fn run_post_check(program: &mut HirProgram, config: &PipelineConfig) {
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
    if t.bitset_pack {
        // Pack non-escaping `boolean[N]` heap arrays into
        // `i64[ceil(N/64)]` with bit-op read/write. 8x less DRAM
        // traffic on the prime-sieve hot scan. Runs late so the
        // input is the cleaned-up post-DCE shape.
        bitset_pack::run(program);
    }
    // reassoc, cse, licm — P3.x.

    // Phase D — analyses-driven elimination.
    // bounds_check_elim, null_check_elim, refcount_elision — P3.x.

    // Phase E — control-flow.
    // tail_call_elim — P3.11.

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
