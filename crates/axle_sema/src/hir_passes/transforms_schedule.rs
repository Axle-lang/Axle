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

use axle_common::Profiler;
use axle_hir::HirProgram;
use axle_sema_kernel::pass::{no_hook, PassEntry, Schedule};

use super::pipeline::{PipelineConfig, TransformsToggle};
use super::{
    abs_idiom, array_idioms, auto_vectorize, const_fold, cse, dce, escape, inline_trivial, licm,
    monotonic_break, peephole, self_tail_call, slot_class, strength_reduce, uninit_alloc,
};

type XformEntry = PassEntry<HirProgram, (), TransformsToggle>;

/// One transform row: its label, the toggle field that gates it, and the
/// rewrite entry point. Transforms carry no `requires` (order is the row
/// order) and no `on_ran` hook.
fn xform(
    label: &'static str,
    gate: fn(&TransformsToggle) -> bool,
    run: fn(&mut HirProgram, &mut ()),
) -> XformEntry {
    PassEntry {
        label,
        requires: &[],
        gate,
        run,
        on_ran: no_hook,
    }
}

/// Phase A + Phase B (allocation) — runs **before** the blocking checks.
fn pre_check_schedule() -> Schedule<HirProgram, (), TransformsToggle> {
    Schedule::new(vec![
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
        // The inliner itself moves to the post-check half so its
        // substituted bodies don't bypass the ownership / flow checks.
        xform(
            "escape_promote",
            |t| t.escape_promote,
            |p, _| escape::promote_stack_allocations(p),
        ),
    ])
}

/// Phase B (inlining) + Phase C/F — runs **after** the blocking checks.
fn post_check_schedule() -> Schedule<HirProgram, (), TransformsToggle> {
    Schedule::new(vec![
        xform(
            "inline_trivial",
            |t| t.inline_trivial,
            |p, _| inline_trivial::run(p),
        ),
        xform(
            "self_tail_call",
            |t| t.self_tail_call,
            |p, _| self_tail_call::run(p),
        ),
        xform(
            "strength_reduce",
            |t| t.strength_reduce,
            |p, _| strength_reduce::run(p),
        ),
        xform("licm", |t| t.licm, |p, _| licm::run(p)),
        xform("cse", |t| t.cse, |p, _| cse::run(p)),
        xform("dce", |t| t.dce, |p, _| dce::run(p)),
        xform(
            "uninit_alloc",
            |t| t.uninit_alloc,
            |p, _| uninit_alloc::run(p),
        ),
        xform(
            "monotonic_break",
            |t| t.monotonic_break,
            |p, _| monotonic_break::run(p),
        ),
        xform(
            "auto_vectorize",
            |t| t.auto_vectorize,
            |p, _| auto_vectorize::run(p),
        ),
        xform("slot_class", |t| t.slot_class, |p, _| slot_class::run(p)),
    ])
}

/// Run the pre-check transform half in canonical order, gated by the
/// config's toggles. `prof` records per-pass timing under `--verbose`.
pub(crate) fn run_pre_check(
    program: &mut HirProgram,
    config: &PipelineConfig,
    prof: Option<&Profiler>,
) {
    pre_check_schedule().run(program, &mut (), &config.transforms, prof);
}

/// Run the post-check transform half in canonical order, gated by the
/// config's toggles.
pub(crate) fn run_post_check(
    program: &mut HirProgram,
    config: &PipelineConfig,
    prof: Option<&Profiler>,
) {
    post_check_schedule().run(program, &mut (), &config.transforms, prof);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pre_check_schedule_order_is_pinned() {
        let labels: Vec<&str> = pre_check_schedule().labels().collect();
        assert_eq!(
            labels,
            vec![
                "const_fold",
                "peephole",
                "abs_idiom",
                "array_idioms",
                "escape_promote",
            ]
        );
    }

    #[test]
    fn test_post_check_schedule_order_is_pinned() {
        let labels: Vec<&str> = post_check_schedule().labels().collect();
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
