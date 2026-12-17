//! The decision-journal lines `cold_fn` files: the function verdicts, the arm
//! verdicts, what files nothing, and the guarantee that recording moves no stamp.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::Heat;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind, HirThrowStmt};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::run;
use super::PASS_NAME;

/// The node the tests give the condition of the `if` under examination.
const CONDITION_NODE: u32 = 17;

fn condition() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(CONDITION_NODE),
        Span::dummy(),
        HirType::Bool,
        HirExprKind::BoolLiteral(true),
    )
}

fn throw() -> HirStmt {
    let value = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::NullLiteral,
    );
    HirStmt::new(
        HirStmtKind::Throw(HirThrowStmt {
            value,
            thrown_class: None,
            value_owned: false,
            withheld: Vec::new(),
        }),
        Span::dummy(),
    )
}

fn ret() -> HirStmt {
    HirStmt::new(HirStmtKind::Return(None), Span::dummy())
}

fn block(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::dummy())
}

/// A statement that exits nowhere. Put first, it keeps the `if` after it from
/// being the function's leading fault guard, which would take the arm's rule.
fn fallthrough() -> HirStmt {
    HirStmt::new(HirStmtKind::Block(block(vec![])), Span::dummy())
}

fn if_stmt(then: Vec<HirStmt>, otherwise: Option<Vec<HirStmt>>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition: condition(),
            then_block: block(then),
            else_arm: otherwise.map(|stmts| HirElse::Block(block(stmts))),
        }),
        Span::dummy(),
    )
}

fn function_with(stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        name: "subject".into(),
        body: block(stmts),
        ..Default::default()
    }
}

/// Run the pass over the single function `f` with a recorder live.
fn journalled(f: HirFunction) -> Vec<Decision> {
    let mut program = HirProgram::new();
    program.push_function(f);
    let recording = recorder().expect("a fresh thread is not recording");
    run(&mut program);
    recording.take()
}

fn lines_about(log: Vec<Decision>, subject: Subject) -> Vec<Decision> {
    log.into_iter()
        .filter(|line| line.subject == subject)
        .collect()
}

/// The one line of `subject` the body files.
fn sole_line(f: HirFunction, subject: Subject) -> Decision {
    let mut lines = lines_about(journalled(f), subject);
    assert_eq!(lines.len(), 1, "one {subject:?} line expected: {lines:?}");
    lines.remove(0)
}

fn function_line(stmts: Vec<HirStmt>) -> Decision {
    sole_line(function_with(stmts), Subject::ColdFunction)
}

fn arm_line(stmts: Vec<HirStmt>) -> Decision {
    sole_line(function_with(stmts), Subject::ColdBranchArm)
}

#[test]
fn test_journal_declared_cold_function_files_the_annotation() {
    let declared = HirFunction {
        heat: Heat::Cold,
        ..function_with(vec![ret()])
    };
    let line = sole_line(declared, Subject::ColdFunction);
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::SourceAnnotationDecides)
    );
    assert_eq!(line.function, Some(FunctionId::new(0)));
    assert_eq!(line.pass, PASS_NAME);
}

#[test]
fn test_journal_function_that_always_throws_files_the_rule() {
    let line = function_line(vec![throw()]);
    assert_eq!(line.outcome, Outcome::Applied(Reason::EveryPathThrows));
}

#[test]
fn test_journal_function_that_throws_then_returns_names_the_normal_exit() {
    let line = function_line(vec![if_stmt(vec![throw()], None), ret()]);
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::SomePathLeavesNormally)
    );
    assert!(
        line.detail.contains("`return`, `break` or `continue`"),
        "{}",
        line.detail
    );
}

#[test]
fn test_journal_function_that_throws_then_falls_through_names_the_end() {
    let line = function_line(vec![if_stmt(vec![throw()], None)]);
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::SomePathLeavesNormally)
    );
    assert!(line.detail.contains("reach its end"), "{}", line.detail);
}

#[test]
fn test_journal_function_that_never_throws_files_nothing() {
    let log = journalled(function_with(vec![ret()]));
    assert!(lines_about(log, Subject::ColdFunction).is_empty());
}

#[test]
fn test_journal_arm_that_throws_files_the_rule_under_the_condition() {
    let line = arm_line(vec![fallthrough(), if_stmt(vec![throw()], None), ret()]);
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::ArmAlwaysLeavesByThrow)
    );
    assert_eq!(line.node, Some(HirNodeId::new(CONDITION_NODE)));
    assert_eq!(line.function, Some(FunctionId::new(0)));
    assert!(line.detail.contains("the then arm"), "{}", line.detail);
}

#[test]
fn test_journal_else_arm_that_throws_names_the_else_arm() {
    let line = arm_line(vec![if_stmt(vec![ret()], Some(vec![throw()]))]);
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::ArmAlwaysLeavesByThrow)
    );
    assert!(line.detail.contains("the else arm"), "{}", line.detail);
}

#[test]
fn test_journal_leading_throw_guard_files_the_fault_guard_rule() {
    let line = arm_line(vec![if_stmt(vec![throw()], None), ret()]);
    assert_eq!(line.outcome, Outcome::Applied(Reason::LeadingFaultGuardArm));
    assert!(line.detail.contains("fault guard"), "{}", line.detail);
}

#[test]
fn test_journal_leading_null_return_files_the_fault_guard_rule() {
    let null = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        HirType::Nullable(Box::new(HirType::I32)),
        HirExprKind::NullLiteral,
    );
    let guard = if_stmt(
        vec![HirStmt::new(HirStmtKind::Return(Some(null)), Span::dummy())],
        None,
    );
    let f = HirFunction {
        return_type: HirType::Nullable(Box::new(HirType::I32)),
        ..function_with(vec![guard, ret()])
    };
    let line = sole_line(f, Subject::ColdBranchArm);
    assert_eq!(line.outcome, Outcome::Applied(Reason::LeadingFaultGuardArm));
}

#[test]
fn test_journal_if_with_two_throwing_arms_names_the_missing_weight() {
    let line = arm_line(vec![
        fallthrough(),
        if_stmt(vec![throw()], Some(vec![throw()])),
    ]);
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::BothArmsLeaveColdly)
    );
    assert_eq!(line.node, Some(HirNodeId::new(CONDITION_NODE)));
}

#[test]
fn test_journal_if_with_no_cold_arm_files_nothing() {
    let log = journalled(function_with(vec![if_stmt(vec![ret()], Some(vec![ret()]))]));
    assert!(lines_about(log, Subject::ColdBranchArm).is_empty());
}

/// The hints stamped are the same with a recorder open or not.
#[test]
fn test_journal_stamps_are_unchanged_by_recording() {
    let fixture = || {
        let mut program = HirProgram::new();
        program.push_function(function_with(vec![throw()]));
        program.push_function(function_with(vec![if_stmt(vec![throw()], None), ret()]));
        program.push_function(function_with(vec![ret()]));
        program
    };
    let mut silent = fixture();
    run(&mut silent);
    let mut recorded = fixture();
    let recording = recorder().expect("a fresh thread is not recording");
    run(&mut recorded);
    let log = recording.take();

    assert_eq!(silent.cold_functions, recorded.cold_functions);
    assert_eq!(silent.cold_if_arms, recorded.cold_if_arms);
    assert!(!silent.cold_functions.is_empty());
    assert!(!silent.cold_if_arms.is_empty());
    assert!(!log.is_empty());
}
