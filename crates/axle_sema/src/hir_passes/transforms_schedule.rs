//! The transform schedules — the pre-check and post-check HIR-rewrite
//! tables as data.
//!
//! The *mechanism* (run in order, time each, gate each) is
//! [`axle_sema_kernel::pass::Schedule`]; the *policy* (which transforms,
//! in which order, and which [`TransformsToggle`] field gates each) is
//! these two tables. A transform lights up by adding its field to
//! `TransformsToggle` (in [`super::pipeline`]) and one row here.
//!
//! The split is load-bearing: `run_pre_check` runs **before** the
//! blocking sema checks (checks observe the post-fold / post-escape
//! HIR), `run_post_check` runs **after** them (an inlined body could
//! surface consume patterns the original `Call` never exposed). Order
//! within each half is authored as the row order — the kernel never
//! re-sorts.

use crate::hir_shared::schedule_report::report_schedule_error;
use crate::SemanticError;
use axle_common::Profiler;
use axle_hir::HirProgram;
use axle_sema_kernel::pass::{no_hook, OrderError, PassEntry, Schedule};

use super::pipeline::{PipelineConfig, TransformsToggle};
use super::{
    abs_idiom, array_idioms, auto_vectorize, const_fold, cse, ctor_inline, dce, escape,
    inline_trivial, licm, monotonic_break, peephole, self_tail_call, slot_class, strength_reduce,
    uninit_alloc,
};

type XformEntry = PassEntry<HirProgram, (), TransformsToggle>;

/// One transform row with no ordering dependency: its label, the toggle
/// field that gates it, and the rewrite entry point. No `on_ran` hook.
fn xform(
    label: &'static str,
    gate: fn(&TransformsToggle) -> bool,
    run: fn(&mut HirProgram, &mut ()),
) -> XformEntry {
    xform_req(label, &[], gate, run)
}

/// A transform row that declares ordering `requires` — labels that must
/// run earlier in the **same** half. The dependencies documented in
/// [`super::pipeline`] as prose ("cse runs after licm", …) are encoded
/// here so [`Schedule::try_new`] rejects a reorder that violates them in
/// every build profile, instead of only reddening the pinned-label test.
fn xform_req(
    label: &'static str,
    requires: &'static [&'static str],
    gate: fn(&TransformsToggle) -> bool,
    run: fn(&mut HirProgram, &mut ()),
) -> XformEntry {
    PassEntry {
        label,
        requires,
        gate,
        run,
        on_ran: no_hook,
    }
}

/// Phase A + Phase B (allocation) — runs **before** the blocking checks.
///
/// # Errors
/// [`OrderError`] when the authored table violates its own `requires`
/// column — a table-authoring bug, unreachable while the pinned-order
/// tests hold.
fn pre_check_schedule() -> Result<Schedule<HirProgram, (), TransformsToggle>, OrderError> {
    Schedule::try_new(vec![
        xform(
            "const_fold",
            |t| t.const_fold,
            |p, _| const_fold::fold_program(p),
        ),
        // `peephole`, `abs_idiom` and `array_idioms` are sibling
        // canonicalisation passes sharing the `peephole` toggle.
        xform("peephole", |t| t.peephole, |p, _| peephole::run(p)),
        xform("abs_idiom", |t| t.peephole, |p, _| abs_idiom::run(p)),
        xform("array_idioms", |t| t.peephole, |p, _| array_idioms::run(p)),
        // Ctor inlining runs before `escape_promote`: the spliced
        // `p.field = new Child(...)` stores (local receiver) are what the
        // stack / arena promotion must see, turning an owned-object graph
        // the arena cannot otherwise reach into the intra-function pattern
        // it already promotes. (The trivial-call inliner stays in the
        // post-check half; only ctor inlining must precede the checks.)
        xform_req(
            "ctor_inline",
            &["array_idioms"],
            |t| t.ctor_inline,
            |p, _| ctor_inline::run(p),
        ),
        // The inliner itself moves to the post-check half so its
        // substituted bodies don't bypass the ownership / flow checks.
        xform_req(
            "escape_promote",
            &["ctor_inline"],
            |t| t.escape_promote,
            |p, _| escape::promote_stack_allocations(p),
        ),
    ])
}

/// Phase B (inlining) + Phase C/F — runs **after** the blocking checks.
///
/// # Errors
/// [`OrderError`] when the authored table violates its own `requires`
/// column — a table-authoring bug, unreachable while the pinned-order
/// tests hold.
fn post_check_schedule() -> Result<Schedule<HirProgram, (), TransformsToggle>, OrderError> {
    Schedule::try_new(vec![
        xform(
            "inline_trivial",
            |t| t.inline_trivial,
            |p, _| inline_trivial::run(p),
        ),
        // Runs after `inline_trivial` (sees the post-inline shape).
        xform_req(
            "self_tail_call",
            &["inline_trivial"],
            |t| t.self_tail_call,
            |p, _| self_tail_call::run(p),
        ),
        xform(
            "strength_reduce",
            |t| t.strength_reduce,
            |p, _| strength_reduce::run(p),
        ),
        // Runs after `strength_reduce` (hoists its rewritten form).
        xform_req(
            "licm",
            &["strength_reduce"],
            |t| t.licm,
            |p, _| licm::run(p),
        ),
        // Runs after `licm`.
        xform_req("cse", &["licm"], |t| t.cse, |p, _| cse::run(p)),
        // `cse`/`licm` both run before `dce` (a hoisted/CSE'd temp that ends
        // up single-use is then cleaned up).
        xform_req("dce", &["licm", "cse"], |t| t.dce, |p, _| dce::run(p)),
        // Runs after DCE (so an about-to-be-deleted bind isn't rewritten).
        xform_req(
            "uninit_alloc",
            &["dce"],
            |t| t.uninit_alloc,
            |p, _| uninit_alloc::run(p),
        ),
        // Runs after `inline_trivial` / `dce` (predicate not folded out).
        xform_req(
            "monotonic_break",
            &["inline_trivial", "dce"],
            |t| t.monotonic_break,
            |p, _| monotonic_break::run(p),
        ),
        // Runs after the restructuring passes (sees final loop shapes).
        xform_req(
            "auto_vectorize",
            &["dce", "monotonic_break"],
            |t| t.auto_vectorize,
            |p, _| auto_vectorize::run(p),
        ),
        // Final annotation: after `self_tail_call` / `auto_vectorize` so it
        // keeps their reassigned induction/shadow locals as `Alloca`.
        xform_req(
            "slot_class",
            &["self_tail_call", "auto_vectorize"],
            |t| t.slot_class,
            |p, _| slot_class::run(p),
        ),
    ])
}

/// Run the pre-check transform half in canonical order, gated by the
/// config's toggles. `prof` records per-pass timing under `--verbose`.
/// A malformed table surfaces as an internal diagnostic in `errors`
/// instead of running out of order.
pub(crate) fn run_pre_check(
    program: &mut HirProgram,
    config: &PipelineConfig,
    prof: Option<&Profiler>,
    errors: &mut Vec<SemanticError>,
) {
    match pre_check_schedule() {
        Ok(schedule) => schedule.run(program, &mut (), &config.transforms, prof),
        Err(e) => report_schedule_error(errors, &e),
    }
}

/// Run the post-check transform half in canonical order, gated by the
/// config's toggles. A malformed table surfaces as an internal
/// diagnostic in `errors` instead of running out of order.
pub(crate) fn run_post_check(
    program: &mut HirProgram,
    config: &PipelineConfig,
    prof: Option<&Profiler>,
    errors: &mut Vec<SemanticError>,
) {
    match post_check_schedule() {
        Ok(schedule) => schedule.run(program, &mut (), &config.transforms, prof),
        Err(e) => report_schedule_error(errors, &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pre_check_schedule_order_is_pinned() {
        let schedule = pre_check_schedule().expect("the authored pre-check table is well-ordered");
        let labels: Vec<&str> = schedule.labels().collect();
        assert_eq!(
            labels,
            vec![
                "const_fold",
                "peephole",
                "abs_idiom",
                "array_idioms",
                "ctor_inline",
                "escape_promote",
            ]
        );
    }

    #[test]
    fn test_pre_check_schedule_declared_order_satisfies_requires() {
        assert!(pre_check_schedule().is_ok());
    }

    #[test]
    fn test_post_check_schedule_declared_order_satisfies_requires() {
        // The encoded `requires` (self_tail_call after inline_trivial, cse
        // after licm, dce after cse, …) must hold under the pinned row
        // order — this is the semantic guard the pinned-label test lacks.
        assert!(post_check_schedule().is_ok());
    }

    #[test]
    fn test_post_check_schedule_order_is_pinned() {
        let schedule =
            post_check_schedule().expect("the authored post-check table is well-ordered");
        let labels: Vec<&str> = schedule.labels().collect();
        assert_eq!(
            labels,
            vec![
                "inline_trivial",
                "self_tail_call",
                "strength_reduce",
                "licm",
                "cse",
                "dce",
                "uninit_alloc",
                "monotonic_break",
                "auto_vectorize",
                "slot_class",
            ]
        );
    }
}
