//! The decision-journal lines the unpredictable-branch walk files: one per
//! select-shaped `if`, the first premise each refusal names, and the guarantee
//! that recording moves no stamp.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
use axle_hir_core::ops::CmpOp;
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::BranchPredictability;

use axle_hir::expr::{HirAssignExpr, HirCmpBinary, HirExpr, HirExprKind, HirIndexExpr, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind, HirWhileStmt};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::run;

const BEST: u32 = 1;
const CANDIDATE: u32 = 2;
const BOUND: u32 = 3;
const ARRAY: u32 = 4;

/// The node id the choice's condition carries in every fixture.
const CONDITION_NODE: u32 = 9;

fn expr(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
}

fn local(id: u32) -> HirExpr {
    expr(0, HirType::I64, HirExprKind::Local(LocalId::new(id)))
}

fn load(at: u32) -> HirExpr {
    expr(
        0,
        HirType::I64,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(local(ARRAY)),
            idx: Box::new(local(at)),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: Default::default(),
        }),
    )
}

fn compare(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
    expr(
        CONDITION_NODE,
        HirType::Bool,
        HirExprKind::CmpBinary(HirCmpBinary {
            op: CmpOp::Less,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: Default::default(),
        }),
    )
}

/// `BEST = CANDIDATE`, the cheap scalar assignment a select's arm holds.
fn assign_best() -> HirStmt {
    let assignment = expr(
        0,
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(BEST)),
            value: Box::new(local(CANDIDATE)),
        }),
    );
    HirStmt::new(HirStmtKind::Expression(assignment), Span::dummy())
}

fn choice(condition: HirExpr, then: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::If(HirIfStmt {
            condition,
            then_block: HirBlock::new(then, Span::dummy()),
            else_arm: None,
        }),
        Span::dummy(),
    )
}

/// `if (a[CANDIDATE] < a[BOUND]) { BEST = CANDIDATE }`: the data decides.
fn data_dependent_choice() -> HirStmt {
    choice(compare(load(CANDIDATE), load(BOUND)), vec![assign_best()])
}

fn in_while(body: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: expr(0, HirType::Bool, HirExprKind::BoolLiteral(true)),
            body: HirBlock::new(body, Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::dummy(),
    )
}

fn program_with(body: Vec<HirStmt>) -> HirProgram {
    let mut program = HirProgram::new();
    program.push_function(HirFunction {
        name: "f".into(),
        body: HirBlock::new(body, Span::dummy()),
        ..Default::default()
    });
    program
}

/// Run the walk with a recorder live and hand back what it filed.
fn journalled(program: &mut HirProgram) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    run(program);
    recording.take()
}

fn sole_line(body: Vec<HirStmt>) -> Decision {
    let mut program = program_with(body);
    let mut log = journalled(&mut program);
    assert_eq!(
        log.len(),
        1,
        "one select-shaped `if` files one line: {log:?}"
    );
    log.remove(0)
}

fn declined_with(body: Vec<HirStmt>, blocker: Blocker) -> Decision {
    let line = sole_line(body);
    assert_eq!(line.outcome, Outcome::Declined(blocker), "{line:?}");
    assert_eq!(line.subject, Subject::BranchHint);
    assert_eq!(line.pass, "unpredictable_branch");
    assert_eq!(line.node, Some(HirNodeId::new(CONDITION_NODE)));
    line
}

#[test]
fn test_journal_data_dependent_choice_in_a_loop_files_the_rule() {
    let line = sole_line(vec![in_while(vec![data_dependent_choice()])]);
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::ChoiceFollowsLoadedData)
    );
    assert_eq!(line.subject, Subject::BranchHint);
    assert_eq!(line.function, Some(FunctionId::new(0)));
    assert_eq!(line.node, Some(HirNodeId::new(CONDITION_NODE)));
}

#[test]
fn test_journal_data_dependent_choice_outside_a_loop_names_the_missing_loop() {
    declined_with(vec![data_dependent_choice()], Blocker::BranchOutsideAnyLoop);
}

#[test]
fn test_journal_comparison_against_a_name_names_the_condition() {
    let against_name = choice(compare(load(CANDIDATE), local(BOUND)), vec![assign_best()]);
    declined_with(
        vec![in_while(vec![against_name])],
        Blocker::ConditionNotTwoLoadedValues,
    );
}

#[test]
fn test_journal_condition_fed_by_its_own_result_names_the_chain() {
    let running_minimum = choice(compare(load(CANDIDATE), load(BEST)), vec![assign_best()]);
    declined_with(
        vec![in_while(vec![running_minimum])],
        Blocker::ConditionFedByItsOwnResult,
    );
}

/// The shape premises are filed ahead of the loop: outside a loop, a refused
/// condition is still the condition's refusal.
#[test]
fn test_journal_shape_refusal_is_filed_before_the_loop() {
    let against_name = choice(compare(load(CANDIDATE), local(BOUND)), vec![assign_best()]);
    declined_with(vec![against_name], Blocker::ConditionNotTwoLoadedValues);
}

/// An `if` whose arm is not a plain scalar assignment is no select at all.
#[test]
fn test_journal_if_that_is_no_diamond_files_nothing() {
    let not_a_diamond = choice(compare(load(CANDIDATE), load(BOUND)), vec![]);
    let mut program = program_with(vec![in_while(vec![not_a_diamond])]);
    assert!(journalled(&mut program).is_empty());
}

#[test]
fn test_journal_program_without_an_if_files_nothing() {
    let mut program = program_with(vec![in_while(vec![])]);
    assert!(journalled(&mut program).is_empty());
}

/// The stamps are the same with a recorder open or not.
#[test]
fn test_journal_stamps_are_unchanged_by_recording() {
    let fixture = || {
        program_with(vec![
            in_while(vec![data_dependent_choice()]),
            data_dependent_choice(),
        ])
    };
    let mut silent = fixture();
    run(&mut silent);
    let mut recorded = fixture();
    let log = journalled(&mut recorded);

    let condition = HirNodeId::new(CONDITION_NODE);
    assert_eq!(
        silent.branch_predictability(condition),
        recorded.branch_predictability(condition)
    );
    assert_eq!(
        recorded.branch_predictability(condition),
        BranchPredictability::Unpredictable
    );
    assert_eq!(log.len(), 2);
}
