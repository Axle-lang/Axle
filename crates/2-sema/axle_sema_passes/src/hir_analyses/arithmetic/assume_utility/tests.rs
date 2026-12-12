//! The assume-utility filter on hand-built HIR (what the pass reads) and on HIR the
//! real front end built (what sema actually emits for the shapes the stdlib uses).

use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId};
use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ProvenRange;
use axle_interval::Interval;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirCmpBinary, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::run;
use super::tested::param_uses;
use super::verdict::ParamUse;
use crate::tests::analyze_code;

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

/// `if`-free body that merely compares the parameter — enough to make a range fact
/// actionable.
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

/// The same comparison against a **runtime value** instead of a literal. An interval
/// on the parameter decides nothing about this branch, so the caller's announcement
/// buys nothing — the distinction the graded verdict exists for.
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

/// A body that only returns the parameter — nothing to fold a bound against.
fn returns_param() -> Vec<HirStmt> {
    vec![HirStmt::new(
        HirStmtKind::Return(Some(param_read(20, 0))),
        sp(),
    )]
}

/// `main` calling `target` with one argument that carries a proven interval, seeded
/// the way `range` leaves it: in `nonneg_values` and as a `Proven` call range.
fn program_calling(target: HirCallTarget, callees: Vec<HirFunction>) -> HirProgram {
    let arg = expr(ARG, HirExprKind::IntLiteral(7));
    let mut call = HirCallExpr {
        target,
        args: vec![arg],
        callee_span: sp(),
        effect: Default::default(),
    };
    call.effect.site_mut().arg_ranges = vec![ProvenRange::Proven(Interval::range(0, 7))];
    let call = expr(800, HirExprKind::Call(call));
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

fn arg_range(p: &HirProgram) -> ProvenRange {
    let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
        panic!("the fixture body is one expression statement");
    };
    let HirExprKind::Call(c) = &e.kind else {
        panic!("the fixture expression is a call");
    };
    c.effect.arg_range(0)
}

/// Run the pass and report whether the argument's announcement was withheld.
fn withheld(p: &mut HirProgram) -> bool {
    run(p);
    matches!(arg_range(p), ProvenRange::ProvenButInert(_))
}

/// The verdict for the first parameter of the function whose name ends in `name`,
/// on HIR built from `source`.
fn first_param_use(source: &str, name: &str) -> ParamUse {
    let hir = analyze_code(source).expect("fixture must analyse");
    let f = hir
        .functions
        .iter()
        .find(|f| f.name.ends_with(name))
        .expect("the fixture declares the function");
    param_uses(&hir).of(f.id, ParamId::new(0))
}

/// An inert argument keeps its bound and drops only the announcement.
#[test]
fn test_assume_utility_inert_argument_keeps_the_bound_and_withholds_the_announcement() {
    let mut p = program_calling(
        HirCallTarget::Function(FunctionId::new(1)),
        vec![callee(1, returns_param())],
    );
    assert!(withheld(&mut p));
    assert_eq!(
        arg_range(&p).interval(),
        Some(Interval::range(0, 7)),
        "an inert bound is still a proven bound"
    );
}

/// An argument the callee can act on keeps its announcement — the direction that
/// loses no elision. A narrowing that swept every argument would fail here and cost
/// a real bounds fold with nothing reporting it.
#[test]
fn test_assume_utility_param_compared_to_a_literal_keeps_the_argument() {
    let mut p = program_calling(
        HirCallTarget::Function(FunctionId::new(1)),
        vec![callee(1, compares_param())],
    );
    assert!(!withheld(&mut p));
    assert_eq!(
        arg_range(&p),
        ProvenRange::Proven(Interval::range(0, 7)),
        "a callee that compares the parameter can fold the bound"
    );
}

/// The other half of the pair, and the one that gives the first its meaning: the
/// same comparison against a runtime value decides nothing, so the announcement is
/// withheld. Without the distinction both tests pass on a rule that keeps every
/// comparison.
#[test]
fn test_assume_utility_param_compared_to_a_runtime_value_withholds_the_announcement() {
    let mut p = program_calling(
        HirCallTarget::Function(FunctionId::new(1)),
        vec![callee(1, compares_param_to_runtime_value())],
    );
    assert!(
        withheld(&mut p),
        "an interval cannot decide a comparison against a value only known at run time"
    );
}

/// No resolvable body means nothing has been shown to be inert, so the assume
/// stands.
#[test]
fn test_assume_utility_indirect_callee_keeps_the_argument() {
    let callee_expr = expr(700, HirExprKind::IntLiteral(0));
    let mut p = program_calling(HirCallTarget::Indirect(Box::new(callee_expr)), vec![]);
    assert!(
        !withheld(&mut p),
        "an indirect call exposes no body, so no parameter is provably inert"
    );
}

/// A native shim has no body to read. Its assume also dominates the caller's code
/// after the call, so "the callee never reads it" would not show the bound unused.
#[test]
fn test_assume_utility_native_callee_keeps_the_argument() {
    let mut native = callee(1, vec![]);
    native.is_native = true;
    let mut p = program_calling(HirCallTarget::Function(FunctionId::new(1)), vec![native]);
    assert!(
        !withheld(&mut p),
        "a bodiless native callee proves nothing about its parameters"
    );
}

/// A parameter used as a range bound (`for (i of 0..n)`) sizes the loop the
/// induction variable is proven against — every guard in that body folds against it,
/// so the caller's assume pays.
#[test]
fn test_assume_utility_range_bound_param_keeps_the_argument() {
    let range = expr(
        40,
        HirExprKind::RangeBinary(axle_hir::expr::HirRangeBinary {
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
    assert!(!withheld(&mut p));
}

/// The mirror on the same shape: a parameter that only lands in an aggregate is
/// genuinely inert and its assume is dropped.
#[test]
fn test_assume_utility_tuple_stored_param_withholds_the_announcement() {
    let tuple = expr(50, HirExprKind::TupleInit(vec![param_read(51, 0)]));
    let mut p = program_calling(
        HirCallTarget::Function(FunctionId::new(1)),
        vec![callee(
            1,
            vec![HirStmt::new(HirStmtKind::Expression(tuple), sp())],
        )],
    );
    assert!(withheld(&mut p));
}

/// A call through the wrapper position `callee_id` with the caller's own parameter.
fn forwards_param_to(callee_id: u32) -> HirFunction {
    let forward = expr(
        30,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(callee_id)),
            args: vec![param_read(31, 0)],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    callee(
        1,
        vec![HirStmt::new(HirStmtKind::Expression(forward), sp())],
    )
}

/// Testability composes: a wrapper that only forwards its parameter to a comparing
/// callee can use the bound just as well.
#[test]
fn test_assume_utility_forwarding_wrapper_keeps_the_argument() {
    let mut p = program_calling(
        HirCallTarget::Function(FunctionId::new(1)),
        vec![forwards_param_to(2), callee(2, compares_param())],
    );
    assert!(!withheld(&mut p));
}

/// A wrapper forwarding to a callee that only stores the value is inert end to end,
/// so the pair above is not a rule that keeps every forwarder.
#[test]
fn test_assume_utility_forwarding_wrapper_to_a_storing_callee_withholds_the_announcement() {
    let mut p = program_calling(
        HirCallTarget::Function(FunctionId::new(1)),
        vec![forwards_param_to(2), callee(2, returns_param())],
    );
    assert!(withheld(&mut p));
}

/// A wrapper forwarding to a callee with no readable body: the callee may compare the
/// value against a constant for all the pass can tell, so the wrapper's parameter is
/// unknown and keeps its assume.
#[test]
fn test_assume_utility_forwarding_wrapper_to_a_native_keeps_the_argument() {
    let mut native = callee(2, vec![]);
    native.is_native = true;
    let mut p = program_calling(
        HirCallTarget::Function(FunctionId::new(1)),
        vec![forwards_param_to(2), native],
    );
    assert!(!withheld(&mut p));
}

/// A wrapper forwarding to an unresolvable target: no edge exists to follow, and
/// that absence must not read as "inert".
#[test]
fn test_assume_utility_forwarding_wrapper_to_an_indirect_call_keeps_the_argument() {
    let forward = expr(
        30,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Indirect(Box::new(expr(32, HirExprKind::IntLiteral(0)))),
            args: vec![param_read(31, 0)],
            callee_span: sp(),
            effect: Default::default(),
        }),
    );
    let wrapper = callee(
        1,
        vec![HirStmt::new(HirStmtKind::Expression(forward), sp())],
    );
    let mut p = program_calling(HirCallTarget::Function(FunctionId::new(1)), vec![wrapper]);
    assert!(!withheld(&mut p));
}

/// A parameter copied into a local before the comparison is consumed as much as the
/// parameter itself.
#[test]
fn test_assume_utility_param_copied_to_a_local_then_compared_is_consumed() {
    assert_eq!(
        first_param_use(
            "fn copyThenCompare(n : i64) : i64 {\n\
             let m : i64 = n;\n\
             if (m < 5) { return 1; }\n\
             return 0;\n\
             }\n\
             fn main() : i32 { return copyThenCompare(3) as i32; }",
            "copyThenCompare",
        ),
        ParamUse::Consumes
    );
}

/// A copy that indexes is a consumer too: the alias is kept while the local is
/// never written.
#[test]
fn test_assume_utility_param_copied_to_a_local_then_indexed_is_consumed() {
    assert_eq!(
        first_param_use(
            "fn at(idx : i64, arr : i64[]) : i64 {\n\
             let k : i64 = idx;\n\
             return arr[k];\n\
             }\n\
             fn main() : i32 { let a : i64[] = [1, 2, 3]; return at(1, a) as i32; }",
            "at",
        ),
        ParamUse::Consumes
    );
}

/// The collatz shape: the parameter seeds a mutable local that is reassigned in the
/// loop, so the comparison and the division read other values and say nothing about
/// the argument. The control for the copy test above.
#[test]
fn test_assume_utility_param_seeding_a_reassigned_local_is_inert() {
    assert_eq!(
        first_param_use(
            "fn steps(start : i64) : i64 {\n\
             var n : i64 = start;\n\
             var count : i64 = 0;\n\
             while (n > 1) { n = n / 2; count = count + 1; }\n\
             return count;\n\
             }\n\
             fn main() : i32 { return steps(40) as i32; }",
            "steps",
        ),
        ParamUse::Inert
    );
}

/// A local overwritten before the consuming use holds a constant, not the parameter.
#[test]
fn test_assume_utility_local_overwritten_before_the_division_is_not_an_alias() {
    assert_eq!(
        first_param_use(
            "fn overwritten(start : i64) : i64 {\n\
             var n : i64 = start;\n\
             n = 5;\n\
             return 100 / n;\n\
             }\n\
             fn main() : i32 { return overwritten(3) as i32; }",
            "overwritten",
        ),
        ParamUse::Inert
    );
}

/// The real stdlib wrapper shape: a narrow value widened and forwarded to a callee
/// that compares it (`appendI32` → `_writeI64`).
#[test]
fn test_assume_utility_widening_wrapper_to_a_comparing_callee_is_consumed() {
    assert_eq!(
        first_param_use(
            "fn writeWide(v : i64) : i64 {\n\
             if (v == 0) { return 1; }\n\
             return v;\n\
             }\n\
             fn narrowWrapper(v : i32) : i64 { return writeWide(v as i64); }\n\
             fn main() : i32 { return narrowWrapper(3) as i32; }",
            "narrowWrapper",
        ),
        ParamUse::Consumes
    );
}

/// A parameter only returned is the one shape shown inert — the control that keeps
/// the other verdicts from being a pass that never withholds.
#[test]
fn test_assume_utility_returned_param_is_inert() {
    assert_eq!(
        first_param_use(
            "fn returnsIt(n : i64) : i64 { return n; }\n\
             fn main() : i32 { return returnsIt(3) as i32; }",
            "returnsIt",
        ),
        ParamUse::Inert
    );
}
