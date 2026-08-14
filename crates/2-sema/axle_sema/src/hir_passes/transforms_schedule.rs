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

use crate::hir_analyses::pass_watch;
use crate::hir_shared::schedule_report::report_schedule_error;
use crate::SemanticError;
use axle_common::{Profiler, SimdCapabilities};
use axle_hir::HirProgram;
use axle_sema_kernel::pass::{no_hook, OrderError, PassEntry, Schedule};

use super::pipeline::{PipelineConfig, TransformsToggle};
use super::{
    abs_idiom, array_idioms, auto_vectorize, const_fold, cse, ctor_inline, dce, escape,
    inline_trivial, licm, monotonic_break, peephole, safe_field_narrow, self_tail_call, slot_class,
    strength_reduce, uninit_alloc,
};

/// Target facts a transform needs beyond the HIR itself. Threaded as the
/// schedule's sink because the kernel hands `run` the unit and the sink
/// but not the gating context; nothing here is ever written back.
pub(crate) struct XformInputs {
    /// What the target CPU executes natively — read by `auto_vectorize`
    /// to pick a lane count.
    pub(crate) simd: SimdCapabilities,
    /// Whether `const_fold` may propagate a provably-unwritten `let` the way it
    /// propagates a declared `const`. Off on the editor path, where an
    /// identifier substituted for its literal is one hover and go-to-definition
    /// can no longer resolve.
    pub(crate) const_propagate_let: bool,
}

type XformEntry = PassEntry<HirProgram, XformInputs, TransformsToggle>;

/// One transform row with no ordering dependency: its label, the toggle
/// field that gates it, and the rewrite entry point. No `on_ran` hook.
fn xform(
    label: &'static str,
    gate: fn(&TransformsToggle) -> bool,
    run: fn(&mut HirProgram, &mut XformInputs),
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
    run: fn(&mut HirProgram, &mut XformInputs),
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
fn pre_check_schedule() -> Result<Schedule<HirProgram, XformInputs, TransformsToggle>, OrderError> {
    Schedule::try_new(vec![
        xform(
            "const_fold",
            |t| t.const_fold,
            |p, i| const_fold::fold_program(p, i.const_propagate_let),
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
fn post_check_schedule() -> Result<Schedule<HirProgram, XformInputs, TransformsToggle>, OrderError>
{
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
        // The canonicalisation catalogue runs a second time here because
        // `inline_trivial` creates work for it after its pre-check turn is
        // over. Substituting an argument for its parameter is verbatim, so
        // inlining `addk(x, 0)` whose body is `a + k` yields `x + 0`, and a
        // callee body `2 + k` reached with a const-propagated `3` yields
        // `2 + 3`. Neither the pre-check `const_fold` nor the pre-check
        // `peephole` ever sees those shapes, and at -O0 LLVM runs no
        // instcombine to catch them, so they reach the emitted IR.
        xform_req(
            "const_fold_cleanup",
            &["inline_trivial"],
            |t| t.const_fold,
            |p, i| const_fold::fold_program(p, i.const_propagate_let),
        ),
        xform_req(
            "peephole_cleanup",
            &["const_fold_cleanup"],
            |t| t.peephole,
            |p, _| peephole::run(p),
        ),
        // Narrow `obj?.field` → `obj.field` on a proven-non-null receiver.
        // Runs after `inline_trivial` so a receiver substituted inline
        // (a `new T()` argument replacing a nullable parameter) is seen at
        // its post-inline type. Order-independent otherwise: it only flips
        // an access node's kind, leaving types and control flow untouched.
        xform_req(
            "safe_field_narrow",
            &["inline_trivial"],
            |t| t.safe_field_narrow,
            |p, _| safe_field_narrow::run(p),
        ),
        // Runs after the cleanup so it hoists the canonical shape.
        xform_req(
            "licm",
            &["peephole_cleanup"],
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
            |p, x| auto_vectorize::run(p, x.simd),
        ),
        // Last rewriter, and deliberately after `auto_vectorize`: it turns
        // `s[i] * 2` into `s[i] << 1`, and `build_vec` has no `BitBinary`
        // arm (nor does codegen's `ops::bit` have a vector path), so a
        // shift-reduced body cannot be vectorised. Reducing the scalar tail
        // afterwards costs nothing, and the Vec-typed nodes the rewrite
        // emitted are skipped by `strength_reduce`'s `I8..I64` type gate.
        xform_req(
            "strength_reduce",
            &["auto_vectorize"],
            |t| t.strength_reduce,
            |p, _| strength_reduce::run(p),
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
        Ok(schedule) => schedule.run_observed(
            program,
            &mut config.inputs(),
            &config.transforms,
            prof,
            pass_watch::observer(),
        ),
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
        Ok(schedule) => schedule.run_observed(
            program,
            &mut config.inputs(),
            &config.transforms,
            prof,
            pass_watch::observer(),
        ),
        Err(e) => report_schedule_error(errors, &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, HirArithBinary, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirStmt,
        HirStmtKind, HirType, LocalId,
    };

    /// `inline_trivial` substitutes a literal argument verbatim, so the
    /// post-check half is where `x + 0` first appears. The pre-check
    /// `peephole` has long finished; only the cleanup row can fold it.
    #[test]
    fn test_run_post_check_folds_an_identity_the_pre_check_half_never_saw() {
        let x = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(LocalId::new(0)),
        );
        let zero = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(0),
        );
        let add = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: axle_hir::ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(x),
                rhs: Box::new(zero),
                unified_ty: HirType::I64,
            }),
        );
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            return_type: HirType::I64,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(add)), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        });

        let config = PipelineConfig::for_opt_level(0);
        let mut errors = Vec::new();
        run_post_check(&mut program, &config, None, &mut errors);

        assert!(errors.is_empty(), "the authored table is well-ordered");
        let HirStmtKind::Return(Some(ret)) = &program.functions[0].body.stmts[0].kind else {
            panic!("expected a return");
        };
        assert!(
            matches!(ret.kind, HirExprKind::Local(_)),
            "`x + 0` must fold to `x`, got {:?}",
            ret.kind
        );
    }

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
                "const_fold_cleanup",
                "peephole_cleanup",
                "safe_field_narrow",
                "licm",
                "cse",
                "dce",
                "uninit_alloc",
                "monotonic_break",
                "auto_vectorize",
                "strength_reduce",
                "slot_class",
            ]
        );
    }
}
