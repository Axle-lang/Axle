//! The decision-journal lines the tail-call walk files: one per returned call it
//! reaches, the first argument each refusal names, and the guarantee that
//! recording moves no stamp.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::TailPosition;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirForLoopStmt, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::{compute, compute_after_rewrites, AFTER_REWRITES, FIRST_ROUND};

/// The node id the returned call carries in every fixture.
const CALL_NODE: u32 = 42;

fn expr(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
}

fn scalar_argument() -> HirExpr {
    expr(0, HirType::I64, HirExprKind::IntLiteral(0))
}

fn pointer_argument() -> HirExpr {
    expr(0, HirType::Ptr(None), HirExprKind::Local(LocalId::new(0)))
}

fn call_with(args: Vec<HirExpr>) -> HirExpr {
    expr(
        CALL_NODE,
        HirType::I32,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args,
            callee_span: Span::dummy(),
            effect: Default::default(),
        }),
    )
}

fn returning(value: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Return(Some(value)), Span::dummy())
}

fn calling(value: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(value), Span::dummy())
}

fn program_with(stmts: Vec<HirStmt>) -> HirProgram {
    let mut program = HirProgram::new();
    program.push_function(HirFunction {
        name: "f".into(),
        body: HirBlock::new(stmts, Span::dummy()),
        ..Default::default()
    });
    program
}

/// Run the walk with a recorder live and hand back what it filed.
fn journalled(program: &mut HirProgram) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    compute(program);
    recording.take()
}

/// The line a body of the single statement `stmt` files.
fn sole_line(stmt: HirStmt) -> Decision {
    let mut program = program_with(vec![stmt]);
    let mut log = journalled(&mut program);
    assert_eq!(log.len(), 1, "one returned call files one line: {log:?}");
    log.remove(0)
}

/// The stamp every call of the program carries, in visiting order.
fn stamps(program: &HirProgram) -> Vec<TailPosition> {
    struct Calls {
        stamps: Vec<TailPosition>,
    }
    impl HirVisit for Calls {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(call) = &e.kind {
                self.stamps.push(call.effect.tail_position);
            }
            walk_hir_expr(self, e);
        }
    }
    let mut calls = Calls { stamps: Vec::new() };
    for function in &program.functions {
        calls.visit_block(&function.body);
    }
    calls.stamps
}

#[test]
fn test_journal_returned_call_over_scalars_files_the_rule() {
    let line = sole_line(returning(call_with(vec![scalar_argument()])));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::ReturnedCallTakesOnlyScalars)
    );
    assert_eq!(line.subject, Subject::TailQualifier);
    assert_eq!(line.pass, FIRST_ROUND);
    assert_eq!(line.function, Some(FunctionId::new(0)));
    assert_eq!(line.node, Some(HirNodeId::new(CALL_NODE)));
}

#[test]
fn test_journal_returned_call_without_arguments_files_the_rule() {
    let line = sole_line(returning(call_with(vec![])));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::ReturnedCallTakesOnlyScalars)
    );
}

#[test]
fn test_journal_pointer_argument_names_its_position() {
    let line = sole_line(returning(call_with(vec![
        scalar_argument(),
        pointer_argument(),
    ])));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::ArgumentNotByValueScalar)
    );
    assert_eq!(line.node, Some(HirNodeId::new(CALL_NODE)));
    assert!(line.detail.contains("argument 2"), "{}", line.detail);
}

#[test]
fn test_journal_first_pointer_argument_is_the_one_filed() {
    let line = sole_line(returning(call_with(vec![
        pointer_argument(),
        pointer_argument(),
    ])));
    assert!(line.detail.contains("argument 1"), "{}", line.detail);
}

#[test]
fn test_journal_call_that_is_not_returned_files_nothing() {
    let mut program = program_with(vec![calling(call_with(vec![scalar_argument()]))]);
    assert!(journalled(&mut program).is_empty());
}

#[test]
fn test_journal_return_of_a_literal_files_nothing() {
    let mut program = program_with(vec![returning(scalar_argument())]);
    assert!(journalled(&mut program).is_empty());
}

/// A counted `for` is not descended into, so a `return` in it is no candidate.
#[test]
fn test_journal_return_in_a_counted_for_files_nothing() {
    let counted = HirStmt::new(
        HirStmtKind::ForLoop(HirForLoopStmt {
            init: None,
            condition: None,
            update: None,
            body: HirBlock::new(vec![returning(call_with(vec![]))], Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: Default::default(),
        }),
        Span::dummy(),
    );
    let mut program = program_with(vec![counted]);
    assert!(journalled(&mut program).is_empty());
}

/// The row that runs the walk after the rewrites files under its own name.
#[test]
fn test_journal_second_round_files_under_its_own_row() {
    let mut program = program_with(vec![returning(call_with(vec![]))]);
    let recording = recorder().expect("a fresh thread is not recording");
    compute_after_rewrites(&mut program);
    let log = recording.take();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].pass, AFTER_REWRITES);
}

/// The stamps are the same with a recorder open or not.
#[test]
fn test_journal_stamps_are_unchanged_by_recording() {
    let fixture = || {
        program_with(vec![
            returning(call_with(vec![scalar_argument()])),
            returning(call_with(vec![pointer_argument()])),
        ])
    };
    let mut silent = fixture();
    compute(&mut silent);
    let mut recorded = fixture();
    let log = journalled(&mut recorded);

    assert_eq!(stamps(&silent), stamps(&recorded));
    assert!(stamps(&silent).contains(&TailPosition::Tail));
    assert_eq!(log.len(), 2);
}
