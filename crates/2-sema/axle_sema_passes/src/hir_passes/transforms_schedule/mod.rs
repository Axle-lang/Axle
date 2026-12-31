//! The transform tables — the pre-check and post-check HIR-rewrite tables as data.
//!
//! The *mechanism* (run in order, time each, gate each) is
//! [`axle_sema_kernel::pass::Pipeline`]; the *policy* (which transforms, in which
//! order, which [`TransformsToggle`] field gates each) is these two tables. A
//! transform lights up by adding its field to `TransformsToggle` (in
//! [`super::config`]) and one row here. A row no toggle reaches runs on every
//! path the row's own gate admits, and may be a stamp: the pre-check half opens
//! on eight such rows and closes on four more.
//!
//! The split is load-bearing: `run_pre_check` runs **before** the blocking sema
//! checks (which then observe the post-fold / post-escape HIR), `run_post_check`
//! **after** them (an inlined body could surface consume patterns the original
//! `Call` never exposed). Order within each half is the row order — the kernel
//! never re-sorts.
//!
//! A row's [`PassTier`] says what it may do **at this position**;
//! `Transform::tier` says whether the pass is **removable**. Post-check the two
//! must agree, because nothing verifies after it. Pre-check they diverge by
//! design for the four canonicalisers, and `pre_check` states why.

mod post_check;
mod pre_check;

use std::rc::Rc;

use axle_common::{Profiler, SimdCapabilities};

use axle_hir::program::HirProgram;

use axle_sema_core::options::HirDestination;
use axle_sema_kernel::error::KernelError;
use axle_sema_kernel::pass::{
    no_hook, Changed, Drive, FnPass, OrderSpec, PassTier, Pipeline, PipelineEntry, RewritePass,
    ScheduledPass, StampPass,
};

use super::config::{PipelineConfig, TransformsToggle};
use super::const_fold::{self, AllocationOperands, LetPropagation};
use super::{
    abs_idiom, array_idioms, auto_vectorize, bound_dispatch, branch_outline, cse, ctor_inline, dce,
    escape, factory_inline, for_of_range_end, gather_addresses, gather_literal, gather_prefetch,
    inline_trivial, launched_parts, lent_arguments, licm, machine_clone, materialize_temps,
    monotonic_break, native_launch, owning_tuples, param_keeps, param_passing, peephole,
    ptr_offset, result_alias, retention, returned_choice, safe_field_narrow, self_tail_call,
    slot_class, strength_reduce, string_acquire, synth_destructors, unzeroed_alloc, upsert_idiom,
};
use crate::hir_analyses::crate_symbols::CrateSymbols;
use crate::hir_analyses::{div_guard, object_sharing, returns_owned_string, site_constructor};
use crate::pass::facts::{self, FactSet, SemaFact};
use crate::pass::report::report_schedule_error;
use crate::pass::watch;
use crate::SemanticError;
use post_check::post_check_schedule;
use pre_check::pre_check_schedule;

/// Target facts a transform needs beyond the HIR itself. Threaded as the
/// schedule's sink because the kernel hands `run` the unit and the sink
/// but not the gating context; nothing here is written back.
pub(crate) struct XformInputs {
    /// What the machine compiling the program executes natively — read by
    /// `auto_vectorize` to pick a lane count.
    pub(crate) simd: SimdCapabilities,
    /// How far `const_fold`'s local substitution reaches.
    pub(crate) lets: LetPropagation,
    /// Who reads the result: a launch is rewritten only for codegen.
    pub(crate) destination: HirDestination,
    /// The crates of a workspace build; `None` when one crate is compiled
    /// alone and no symbol needs a crate's name in it.
    pub(crate) crate_symbols: Option<Rc<CrateSymbols>>,
    /// Internal errors a row reports; the driver moves them into the
    /// pipeline's diagnostics once the table has run.
    pub(crate) faults: Vec<SemanticError>,
}

type XformEntry = PipelineEntry<HirProgram, XformInputs, TransformsToggle, FactSet>;

/// The declaration of the six rows that move where a binding's storage lives.
///
/// Named once rather than spelled at each: they destroy the same fact for the
/// same reason, and a reader comparing them should see one answer, not six
/// that happen to match.
fn drops_plan() -> FactSet {
    FactSet::of(&[SemaFact::DropPlan])
}

/// What a row runs, which decides whether it can answer [`Changed`] itself.
enum RowBody {
    /// A plain rewrite of the program; the kernel treats it as having changed
    /// whatever it `destroys`.
    Rewrite(fn(&mut HirProgram)),
    /// A fact derived onto the program: it only adds an answer, so it has
    /// nothing to destroy and the row's `destroys` stays empty.
    Stamp(fn(&mut HirProgram)),
    /// A rewrite that reads the target facts in [`XformInputs`] and reports
    /// whether it changed anything.
    WithInputs(fn(&mut HirProgram, &mut XformInputs) -> Changed),
}

/// One authored row of a transform table, before it becomes a
/// [`PipelineEntry`].
///
/// `requires` carries the ordering dependencies the kernel's `Pipeline::try_new`
/// validates in every build profile; a position that is not a dependency is
/// stated by the authored row order alone.
struct Row {
    label: &'static str,
    tier: PassTier,
    destroys: FactSet,
    requires: &'static [&'static str],
    gate: fn(&TransformsToggle, &XformInputs) -> bool,
    body: RowBody,
}

impl Row {
    /// The kernel entry for this row, with no re-exported labels, no negative
    /// edge and no post-run hook.
    fn into_entry(self) -> XformEntry {
        let pass: Box<dyn ScheduledPass<HirProgram, XformInputs, FactSet>> = match self.body {
            RowBody::Rewrite(run) => Box::new(RewritePass::new(run, self.destroys)),
            RowBody::Stamp(run) => Box::new(StampPass::new(run)),
            RowBody::WithInputs(run) => Box::new(FnPass::new(run, self.destroys)),
        };
        PipelineEntry {
            label: self.label,
            tier: self.tier,
            requires: self.requires,
            provides: &[],
            forbids: &[],
            gate: self.gate,
            pass,
            on_ran: no_hook,
        }
    }
}

/// Build a transform table from authored rows.
///
/// # Errors
/// [`KernelError`] when the authored rows violate their own `requires` column.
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
    run_schedule(pre_check_schedule(), program, config, prof, errors);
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
    run_schedule(post_check_schedule(), program, config, prof, errors);
}

/// Run one authored `schedule` over `program`, or report why it could not be
/// built. The faults the rows reported move into `errors` once the table has run.
fn run_schedule(
    schedule: Result<Pipeline<HirProgram, XformInputs, TransformsToggle, FactSet>, KernelError>,
    program: &mut HirProgram,
    config: &PipelineConfig,
    prof: Option<&Profiler>,
    errors: &mut Vec<SemanticError>,
) {
    match schedule {
        Ok(mut table) => {
            let mut inputs = config.inputs();
            table.run_observed(
                program,
                Drive {
                    sink: &mut inputs,
                    ctx: &config.transforms,
                    prof,
                    observer: watch::observer(),
                },
            );
            errors.append(&mut inputs.faults);
        }
        Err(e) => report_schedule_error(errors, &e),
    }
}

/// The order-relevant face of the pre-check rows, for the whole-pipeline order
/// check in `pipeline::whole_order`.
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
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use axle_hir::expr::{HirArithBinary, HirExpr, HirExprKind};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;
    use crate::hir_passes::transform::Transform;

    /// Nothing verifies after the post-check half, so a row there has no
    /// position to defend and its tier IS its removability — the same question
    /// `Transform::tier` answers. The two must give the same answer.
    ///
    /// Held mechanically because a disagreement is invisible from either side:
    /// the row's tier is read by `check_order`, `Transform::tier` by
    /// `TransformsToggle::floor` and `try_disable`, and neither reader can see
    /// the other's. `self_tail_call` is the one that slipped — declared
    /// removable by its row while the floor enabled it at `-O0`, because a
    /// self-recursive tail call left as a call exhausts the stack.
    #[test]
    fn test_post_check_row_tiers_agree_with_the_transform_verdict() {
        let table = post_check_schedule().expect("the authored post-check table is well-ordered");
        let mut compared = 0;
        for spec in table.order_specs() {
            let Some(transform) = Transform::from_label(spec.label) else {
                panic!("post-check row `{}` names no `Transform`", spec.label);
            };
            assert_eq!(
                spec.tier,
                transform.tier(),
                "post-check row `{}` declares {:?} while `Transform::tier` says {:?}",
                spec.label,
                spec.tier,
                transform.tier()
            );
            compared += 1;
        }
        assert!(
            compared >= 14,
            "only {compared} rows compared — a table that shrank to nothing would pass vacuously"
        );
    }

    /// Every pre-check row is [`PassTier::Lower`], whatever its toggle says.
    ///
    /// This half runs upstream of every verifier, and `check_order`'s first
    /// tier rule refuses an optional row there. Pinned rather than left to that
    /// rule alone: the rule only has something to say once the four tables are
    /// concatenated in `whole_order`, so a row authored `Optimise` here passes
    /// this table's own `try_new` and fails somewhere a reader has to go
    /// looking for.
    #[test]
    fn test_every_pre_check_row_is_mandatory_by_position() {
        let table = pre_check_schedule().expect("the authored pre-check table is well-ordered");
        let mut compared = 0;
        for spec in table.order_specs() {
            assert_eq!(
                spec.tier,
                PassTier::Lower,
                "pre-check row `{}` runs before every verifier, so it cannot declare {:?}",
                spec.label,
                spec.tier
            );
            compared += 1;
        }
        assert!(
            compared >= 8,
            "only {compared} rows compared — a table that shrank to nothing would pass vacuously"
        );
    }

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
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(x),
                rhs: Box::new(zero),
                unified_ty: HirType::I64,
                exactness: Default::default(),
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

        let config = PipelineConfig::full();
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
                "owning_tuples",
                "native_launch",
                "machine_clone",
                "lent_arguments",
                "site_constructor",
                "returned_choice",
                "synth_destructors",
                "bound_dispatch",
                "param_keeps",
                "object_sharing",
                "crate_symbols",
                "param_passing",
                "for_of_range_end",
                "const_fold",
                "peephole",
                "abs_idiom",
                "array_idioms",
                "retention",
                "result_alias",
                "factory_inline",
                "ctor_inline",
                "returns_owned_string",
                "launched_parts",
                "escape_analyse",
                "escape_promote",
                "upsert_idiom",
                "string_acquire",
                "returns_owned_string_after_acquire",
                "param_keeps_after_acquire",
                "materialize_temps",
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

    /// Where the body stamps stand when the post-check half starts.
    #[derive(Clone, Copy)]
    enum StampsAtStart {
        Fresh,
        Stale,
    }

    /// Whether the body stamps are fresh after the post-check half ran an empty
    /// program with exactly `enabled` turned on.
    fn stamps_fresh_after(start: StampsAtStart, enabled: &[Transform]) -> bool {
        let mut program = HirProgram::new();
        if matches!(start, StampsAtStart::Fresh) {
            program.record_body_stamps_fresh();
        }
        let mut transforms = TransformsToggle::default();
        for transform in enabled {
            transforms.enable(*transform);
        }
        let config = PipelineConfig {
            transforms,
            ..PipelineConfig::default()
        };
        let mut errors = Vec::new();
        run_post_check(&mut program, &config, None, &mut errors);
        assert!(errors.is_empty(), "the authored table is well-ordered");
        program.body_stamps_are_fresh()
    }

    /// The two rows between the row that derives the stamps and the row that
    /// reads them restructure control flow and an allocation's initialisation,
    /// nothing the stamps read, and declare it.
    #[test]
    fn test_rows_between_the_stamps_and_their_reader_keep_them() {
        for transform in [Transform::UnzeroedAlloc, Transform::MonotonicBreak] {
            assert!(
                stamps_fresh_after(StampsAtStart::Fresh, &[transform]),
                "{transform:?} sits in the window and must keep the stamps"
            );
        }
    }

    /// A row that rewrites bodies and declares nothing spoils the stamps: the
    /// driver clears them, and the reader derives them again.
    #[test]
    fn test_a_rewrite_row_that_declares_nothing_clears_the_stamps() {
        for transform in [
            Transform::InlineTrivial,
            Transform::Dce,
            Transform::Licm,
            Transform::Cse,
        ] {
            assert!(
                !stamps_fresh_after(StampsAtStart::Fresh, &[transform]),
                "{transform:?} rewrites bodies and declares nothing, so it must clear the stamps"
            );
        }
    }

    /// The row that derives the stamps leaves them fresh whatever it found.
    #[test]
    fn test_branch_outline_leaves_the_stamps_it_derived_fresh() {
        assert!(stamps_fresh_after(
            StampsAtStart::Stale,
            &[Transform::BranchOutline]
        ));
    }

    /// Nothing derived them, so nothing may report them current.
    #[test]
    fn test_stamps_stay_stale_when_no_row_derives_them() {
        assert!(!stamps_fresh_after(
            StampsAtStart::Stale,
            &[Transform::UnzeroedAlloc, Transform::MonotonicBreak]
        ));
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
                "div_guard",
                "gather_literal",
                "gather_addresses",
                "licm",
                "cse",
                "dce",
                "branch_outline",
                "unzeroed_alloc",
                "monotonic_break",
                "auto_vectorize",
                "gather_prefetch",
                "strength_reduce",
                "ptr_offset",
                "slot_class",
            ]
        );
    }
}
