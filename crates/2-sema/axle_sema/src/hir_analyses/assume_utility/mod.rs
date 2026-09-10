//! Assume-utility filter — withhold the `llvm.assume` a callee cannot act on.
//!
//! Entry: a whole [`HirProgram`] with [`HirProgram::nonneg_values`] filled
//! (`range`, then `nonneg_params`). Exit: [`HirProgram::assume_suppressed`],
//! the subset of those call-argument nodes whose fact is inert, and the same
//! verdict on each argument's own stamped range
//! ([`ProvenRange::ProvenButInert`]).
//!
//! # What the fact is
//!
//! `range` proves an interval for a call argument and codegen turns it into
//! `assume(arg >= lo)` — plus `assume(arg <= hi)` for a finite `hi` — right
//! before the call. Every entry in [`HirProgram::nonneg_values`] is a bound the
//! single reader (`hir_analyses::nonneg_facts`) accepted at the deposit site in
//! `range::carry`, never one it refused, so an argument named here carries a
//! bound about values that can exist: this pass decides whether to *announce* a
//! proof, and never has to decide whether the entry is one. After inlining, those dominate the callee's guards and
//! fold them away. That is worth four instructions per call *when the callee
//! has a guard to fold*. When it has none, the four instructions are the whole
//! result. In `arraylist_intensive` the same stamp lands on
//! `add(list, value)`'s stored element, which the callee only writes to a
//! slot, and on `get(index)` twenty lines down, where it deletes the bounds
//! branch and the nullable box.
//!
//! So the question is not "is this argument an index" but the weaker and more
//! honest one: **can the callee do anything with a bound on this parameter?**
//! A parameter that is indexed with, divided by, allocated by, or compared
//! **against a constant** can; one that is only stored, returned, added to, or
//! compared against another runtime value cannot. That last clause is the one
//! that separates a fold from a wish: an interval decides `key < 0`, and decides
//! nothing whatever about `key == self.keys[slot]`.
//!
//! # Why not the recognisers that already exist
//!
//! Two stamps look like they answer this and do not.
//! [`super::relational::fault_summary`] summarises only a function whose
//! *leading* statement is `if (P) { return null }` / `if (P) { throw … }`, and
//! `HirAccessor::BoundedRead` additionally requires the exact
//! `i < 0 || i >= self.<field>` shape.
//! `optimize/nonneg_interval_upper_bound.axle` — the sample that pins these
//! assumes as load-bearing — calls a function that returns `i32`, faults with
//! `return -1`, tests against a literal, and indexes nothing. Neither
//! recogniser sees it, so keying on either would delete a fact that
//! demonstrably folds a guard.
//!
//! # Which way "conservative" runs
//!
//! Towards emitting. Withholding a fact LLVM needed loses a real bounds
//! elision and shows up as a slower binary, never as a failure, so nothing
//! downstream would report the mistake. This pass therefore only ever names
//! arguments it has positively shown to be inert: everything unresolved keeps
//! its assume — an indirect or trait-dispatched call, a builtin, a
//! constructor, a native function with no body to read. An un-run pass leaves
//! the set empty, which is the emit-everything behaviour exactly.

mod inert;
mod narrow;
mod tested;

use inert::inert_arguments;
use narrow::narrow_inert_arg_ranges;
use tested::tested_params;

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram};

/// Fill [`HirProgram::assume_suppressed`].
pub(crate) fn run(program: &mut HirProgram) {
    let tested = tested_params(program);
    let inert = inert_arguments(program, &tested);
    // The same verdict on the argument's own stamped range: the bound stays,
    // the announcement is withheld. Narrowing `Proven` to `ProvenButInert`
    // keeps a reader able to tell "nothing was proved here" from "a bound was
    // proved and deliberately not announced", which a second set cannot.
    narrow_inert_arg_ranges(program, &inert);
    // A withheld assume is the one refusal this compiler already distinguished
    // structurally, through the negative set below. The journal makes it
    // answerable without knowing the set exists — and states that it is a
    // *choice*, not a gap: the bound holds, no consumer would read it.
    for node in &inert {
        let id = *node;
        record(move || Decision {
            pass: "assume_utility",
            function: None,
            node: Some(id),
            subject: Subject::Assume,
            outcome: Outcome::Declined(Blocker::ProvenButNothingWouldUseIt),
            detail: "bound proven; no consumer compares, branches on or indexes with it"
                .to_string(),
        });
    }
    program.assume_suppressed = inert;
}

/// The statically known body behind a call target, or `None` when the callee
/// is not resolvable at compile time.
pub(super) fn resolve_callee<'a>(
    program: &'a HirProgram,
    target: &HirCallTarget,
) -> Option<&'a HirFunction> {
    match target {
        HirCallTarget::Function(fid) => program.functions.get(fid.0 as usize),
        HirCallTarget::Method { class, method } => program.resolve_method(*class, *method),
        HirCallTarget::TraitMethod { .. }
        | HirCallTarget::Builtin(_)
        | HirCallTarget::Constructor(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Indirect(_)
        | HirCallTarget::Import(_) => None,
    }
}

/// Strip value-carrying casts so `(index as i64)` still reads as `index`.
pub(super) fn peel_casts(e: &HirExpr) -> &HirExpr {
    match &e.kind {
        HirExprKind::Cast(c) => peel_casts(&c.expr),
        _ => e,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::LocalId;
    use axle_hir::Stamped;

    use super::*;
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        CmpOp, HirBlock, HirCmpBinary, HirParameter, HirStmt, HirStmtKind, HirType, ParamId,
    };
    use axle_hir::{FunctionId, HirCallExpr, HirNodeId};
    use axle_hir::{PassId, ProvenRange, Reason};
    use axle_sema_kernel::interval::Interval;

    const ARG: u32 = 900;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn expr(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), sp(), HirType::I64, kind)
    }

    fn param_read(id: u32, pos: u32) -> HirExpr {
        expr(id, HirExprKind::Param(ParamId::new(pos)))
    }

    /// A callee with one `i64` parameter whose body is `stmts`.
    fn callee(id: u32, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: format!("callee{id}"),
            params: vec![HirParameter::new(
                ParamId::new(0),
                "n".into(),
                HirType::I64,
                OwnershipKind::Borrowed,
                sp(),
            )],
            return_type: HirType::I64,
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// `if`-free body that merely compares the parameter — enough to make a
    /// range fact actionable.
    fn compares_param() -> Vec<HirStmt> {
        let cmp = expr(
            10,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(param_read(11, 0)),
                rhs: Box::new(expr(12, HirExprKind::IntLiteral(0))),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
        );
        vec![HirStmt::new(HirStmtKind::Expression(cmp), sp())]
    }

    /// The same comparison against a **runtime value** instead of a literal.
    /// An interval on the parameter decides nothing about this branch, so the
    /// caller's announcement buys nothing — the distinction the graded verdict
    /// exists for.
    fn compares_param_to_runtime_value() -> Vec<HirStmt> {
        let cmp = expr(
            10,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(param_read(11, 0)),
                rhs: Box::new(expr(12, HirExprKind::Local(LocalId::new(3)))),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
        );
        vec![HirStmt::new(HirStmtKind::Expression(cmp), sp())]
    }

    /// A body that only returns the parameter — nothing to fold a bound
    /// against.
    fn returns_param() -> Vec<HirStmt> {
        vec![HirStmt::new(
            HirStmtKind::Return(Some(param_read(20, 0))),
            sp(),
        )]
    }

    /// `main` calling `target` with one argument that carries a proven
    /// interval.
    fn program_calling(target: HirCallTarget, callees: Vec<HirFunction>) -> HirProgram {
        let arg = expr(ARG, HirExprKind::IntLiteral(7));
        let call = expr(
            800,
            HirExprKind::Call(HirCallExpr {
                target,
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        for c in callees {
            p.push_function(c);
        }
        p.nonneg_values
            .insert(HirNodeId::new(ARG), Interval::range(0, 7));
        p
    }

    fn suppressed(p: &mut HirProgram) -> bool {
        run(p);
        p.assume_suppressed.contains(&HirNodeId::new(ARG))
    }

    /// Seed the call's argument range as `range` would, so the narrowing has
    /// something to withhold.
    fn seed_arg_range(p: &mut HirProgram) {
        let HirStmtKind::Expression(e) = &mut p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::Call(c) = &mut e.kind else {
            unreachable!("the fixture expression is a call");
        };
        c.effect.site_mut().arg_ranges = vec![Stamped::new(
            ProvenRange::Proven(Interval::range(0, 7)),
            PassId::Range,
            Reason::ProvenNonNegativeCount,
        )];
    }

    fn arg_range(p: &HirProgram) -> ProvenRange {
        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("the fixture expression is a call");
        };
        c.effect.arg_range(0)
    }

    /// The node and the suppression set must say the same thing: an argument
    /// named by the set carries the bound *and* withholds the announcement.
    #[test]
    fn test_assume_utility_node_range_agrees_with_the_suppressed_set() {
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(1, returns_param())],
        );
        seed_arg_range(&mut p);
        assert!(suppressed(&mut p));
        assert_eq!(
            arg_range(&p),
            ProvenRange::ProvenButInert(Interval::range(0, 7)),
            "the bound survives; only the announcement is withheld"
        );
        assert_eq!(
            arg_range(&p).interval(),
            Some(Interval::range(0, 7)),
            "an inert bound is still a proven bound"
        );
    }

    /// An argument the callee can act on keeps its announcement — the
    /// direction that loses no elision. A narrowing that swept every argument
    /// would fail here and cost a real bounds fold with nothing reporting it.
    #[test]
    fn test_assume_utility_actionable_argument_keeps_its_announcement() {
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(1, compares_param())],
        );
        seed_arg_range(&mut p);
        assert!(!suppressed(&mut p));
        assert_eq!(
            arg_range(&p),
            ProvenRange::Proven(Interval::range(0, 7)),
            "a callee that compares the parameter can fold the bound"
        );
    }

    #[test]
    fn test_assume_utility_stored_param_suppresses_the_argument() {
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(1, returns_param())],
        );
        assert!(
            suppressed(&mut p),
            "a parameter the callee only returns cannot consume a bound"
        );
    }

    #[test]
    fn test_assume_utility_param_compared_to_a_literal_keeps_the_argument() {
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(1, compares_param())],
        );
        assert!(
            !suppressed(&mut p),
            "a parameter compared against a literal is exactly what an assume folds against"
        );
    }

    /// The other half of the pair, and the one that gives the first its meaning:
    /// the same comparison against a runtime value decides nothing, so the
    /// announcement is withheld. Without the distinction both tests pass on a
    /// rule that keeps every comparison.
    #[test]
    fn test_assume_utility_param_compared_to_a_runtime_value_suppresses_the_argument() {
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(1, compares_param_to_runtime_value())],
        );
        assert!(
            suppressed(&mut p),
            "an interval cannot decide a comparison against a value only known at run time"
        );
    }

    /// The conservative direction: no resolvable body means nothing has been
    /// shown to be inert, so the assume stands.
    #[test]
    fn test_assume_utility_indirect_callee_keeps_the_argument() {
        let callee_expr = expr(700, HirExprKind::IntLiteral(0));
        let mut p = program_calling(HirCallTarget::Indirect(Box::new(callee_expr)), vec![]);
        assert!(
            !suppressed(&mut p),
            "an indirect call exposes no body, so no parameter is provably inert"
        );
    }

    /// A native shim has no body to read — same conservative answer.
    #[test]
    fn test_assume_utility_native_callee_keeps_the_argument() {
        let mut native = callee(1, vec![]);
        native.is_native = true;
        let mut p = program_calling(HirCallTarget::Function(FunctionId::new(1)), vec![native]);
        assert!(
            !suppressed(&mut p),
            "a bodiless native callee proves nothing about its parameters"
        );
    }

    /// A parameter used as a range bound (`for (i of 0..n)`) sizes the loop the
    /// induction variable is proven against — every guard in that body folds
    /// against it, so the caller's assume pays. The wildcard classified this
    /// position as inert and deleted the fact.
    #[test]
    fn test_assume_utility_range_bound_param_keeps_the_argument() {
        let range = expr(
            40,
            HirExprKind::RangeBinary(axle_hir::HirRangeBinary {
                inclusive: false,
                lo: Box::new(expr(41, HirExprKind::IntLiteral(0))),
                hi: Box::new(param_read(42, 0)),
                signedness: Default::default(),
            }),
        );
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(
                1,
                vec![HirStmt::new(HirStmtKind::Expression(range), sp())],
            )],
        );
        assert!(
            !suppressed(&mut p),
            "a range bound is a consuming position, so the bound must survive"
        );
    }

    /// The mirror on the same shape: a parameter that only lands in an
    /// aggregate is genuinely inert and its assume is dropped.
    #[test]
    fn test_assume_utility_tuple_stored_param_suppresses_the_argument() {
        let tuple = expr(50, HirExprKind::TupleInit(vec![param_read(51, 0)]));
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(
                1,
                vec![HirStmt::new(HirStmtKind::Expression(tuple), sp())],
            )],
        );
        assert!(suppressed(&mut p));
    }

    /// Testability composes: a wrapper that only forwards its parameter to a
    /// comparing callee can use the bound just as well.
    #[test]
    fn test_assume_utility_forwarding_wrapper_keeps_the_argument() {
        let forward = expr(
            30,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(2)),
                args: vec![param_read(31, 0)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let wrapper = callee(
            1,
            vec![HirStmt::new(HirStmtKind::Expression(forward), sp())],
        );
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![wrapper, callee(2, compares_param())],
        );
        assert!(
            !suppressed(&mut p),
            "the wrapper forwards to a comparing position, so the bound still pays"
        );
    }
}
