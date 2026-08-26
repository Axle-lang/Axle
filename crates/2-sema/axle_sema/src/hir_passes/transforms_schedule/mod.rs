//! The transform tables — the pre-check and post-check HIR-rewrite tables as
//! data.
//!
//! The *mechanism* (run in order, time each, gate each) is
//! [`axle_sema_kernel::pass::Pipeline`]; the *policy* (which transforms, in
//! which order, and which [`TransformsToggle`] field gates each) is these two
//! tables. A transform lights up by adding its field to `TransformsToggle` (in
//! [`super::pipeline`]) and one row here.
//!
//! The split is load-bearing: `run_pre_check` runs **before** the
//! blocking sema checks (checks observe the post-fold / post-escape
//! HIR), `run_post_check` runs **after** them (an inlined body could
//! surface consume patterns the original `Call` never exposed). Order
//! within each half is authored as the row order — the kernel never
//! re-sorts.
//!
//! # The tier here answers a different question from `Transform::tier`
//!
//! A row's [`PassTier`] says what it may do **at this position**;
//! `Transform::tier` says whether the pass is **removable**. They coincide across
//! the post-check half and diverge across the pre-check half, where three
//! removable passes have a position that is not — `drop_insertion` reads the
//! allocation shape they rewrite. Those three declare
//! [`SemaFact::DropPlan`](crate::hir_shared::facts::SemaFact::DropPlan) so the
//! divergence is enforced rather than remembered. Full account:
//! `.claude/docs/sema/transforms/overview.md`.

mod post_check;
mod pre_check;

use post_check::post_check_schedule;
use pre_check::pre_check_schedule;

use crate::hir_analyses::pass_watch;
use crate::hir_shared::facts::{self, FactSet, SemaFact};
use crate::hir_shared::schedule_report::report_schedule_error;
use crate::SemanticError;
use axle_common::{Profiler, SimdCapabilities};
use axle_hir::HirProgram;
use axle_sema_kernel::error::KernelError;
use axle_sema_kernel::pass::{
    no_hook, Changed, FnPass, OrderSpec, PassTier, Pipeline, PipelineEntry, RewritePass,
};

use super::pipeline::{PipelineConfig, TransformsToggle};
use super::{
    abs_idiom, array_idioms, auto_vectorize, const_fold, cse, ctor_inline, dce, escape,
    factory_inline, gather_prefetch, inline_trivial, licm, monotonic_break, peephole,
    safe_field_narrow, self_tail_call, slot_class, strength_reduce, uninit_alloc,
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

type XformEntry = PipelineEntry<HirProgram, XformInputs, TransformsToggle, FactSet>;

/// The declaration of the three rows that move where a binding's storage lives.
///
/// Named once rather than spelled at each: they destroy the same fact for the
/// same reason, and a reader comparing them should see one answer, not three
/// that happen to match.
fn drops_plan() -> FactSet {
    FactSet::of(&[SemaFact::DropPlan])
}

/// One transform row with no ordering dependency: its label, the toggle
/// field that gates it, and the rewrite entry point. No `on_ran` hook.
fn xform(
    label: &'static str,
    tier: PassTier,
    destroys: FactSet,
    gate: fn(&TransformsToggle, &XformInputs) -> bool,
    run: fn(&mut HirProgram),
) -> XformEntry {
    xform_req(label, tier, destroys, &[], gate, run)
}

/// A transform row that declares ordering `requires` — labels that must
/// run earlier in the **same** half. The dependencies documented in
/// [`super::pipeline`] as prose ("cse runs after licm", …) are encoded
/// here so [`Pipeline::try_new`] rejects a reorder that violates them in
/// every build profile, instead of only reddening the pinned-label test.
fn xform_req(
    label: &'static str,
    tier: PassTier,
    destroys: FactSet,
    requires: &'static [&'static str],
    gate: fn(&TransformsToggle, &XformInputs) -> bool,
    run: fn(&mut HirProgram),
) -> XformEntry {
    with_pass(
        label,
        tier,
        requires,
        gate,
        Box::new(RewritePass::new(run, destroys)),
    )
}

/// A transform row whose body needs the target facts in [`XformInputs`], so it
/// reads the sink and cannot be a plain [`RewritePass`]. Three rows do.
fn xform_input(
    label: &'static str,
    tier: PassTier,
    destroys: FactSet,
    requires: &'static [&'static str],
    gate: fn(&TransformsToggle, &XformInputs) -> bool,
    run: fn(&mut HirProgram, &mut XformInputs) -> Changed,
) -> XformEntry {
    with_pass(
        label,
        tier,
        requires,
        gate,
        Box::new(FnPass::new(run, destroys)),
    )
}

/// The shared row skeleton: no re-exported labels, no negative edge, no
/// post-run hook.
fn with_pass(
    label: &'static str,
    tier: PassTier,
    requires: &'static [&'static str],
    gate: fn(&TransformsToggle, &XformInputs) -> bool,
    pass: Box<dyn axle_sema_kernel::pass::ScheduledPass<HirProgram, XformInputs, FactSet>>,
) -> XformEntry {
    PipelineEntry {
        label,
        tier,
        requires,
        provides: &[],
        forbids: &[],
        gate,
        pass,
        on_ran: no_hook,
    }
}

/// Build a transform table. No row declares an invalidation yet, so the driver's
/// hook has nothing to apply.
///
/// # Errors
/// A [`KernelError`] schedule variant when the authored rows violate their own
/// `requires` column.
fn table(
    rows: Vec<XformEntry>,
) -> Result<Pipeline<HirProgram, XformInputs, TransformsToggle, FactSet>, KernelError> {
    Pipeline::try_new(rows, Box::new(facts::apply))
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
        Ok(mut table) => {
            table.run_observed(
                program,
                &mut config.inputs(),
                &config.transforms,
                prof,
                pass_watch::observer(),
            );
        }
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
        Ok(mut table) => {
            table.run_observed(
                program,
                &mut config.inputs(),
                &config.transforms,
                prof,
                pass_watch::observer(),
            );
        }
        Err(e) => report_schedule_error(errors, &e),
    }
}

/// The order-relevant face of the pre-check rows, for the whole-pipeline order
/// check in `hir_builder::pipeline::whole_order`.
///
/// # Errors
/// Whatever [`pre_check_schedule`] refuses.
pub(crate) fn pre_check_order_specs() -> Result<Vec<OrderSpec>, KernelError> {
    Ok(pre_check_schedule()?.order_specs().collect())
}

/// The order-relevant face of the post-check rows.
///
/// # Errors
/// Whatever [`post_check_schedule`] refuses.
pub(crate) fn post_check_order_specs() -> Result<Vec<OrderSpec>, KernelError> {
    Ok(post_check_schedule()?.order_specs().collect())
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

        let config = PipelineConfig::for_optional(true);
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
        let table = pre_check_schedule().expect("the authored pre-check table is well-ordered");
        let labels: Vec<&str> = table.labels().collect();
        assert_eq!(
            labels,
            vec![
                "const_fold",
                "peephole",
                "abs_idiom",
                "array_idioms",
                "factory_inline",
                "ctor_inline",
                "escape_analyse",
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
        let table = post_check_schedule().expect("the authored post-check table is well-ordered");
        let labels: Vec<&str> = table.labels().collect();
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
                "gather_prefetch",
                "strength_reduce",
                "slot_class",
            ]
        );
    }
}
