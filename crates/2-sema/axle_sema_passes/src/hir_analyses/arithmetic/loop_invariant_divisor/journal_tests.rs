//! The decision-journal lines the loop-invariant-divisor gate files: one per
//! `i64` division inside a loop, the first premise each refusal names, and the
//! guarantee that recording moves no stamp.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, CastKind};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::DivGuard;

use axle_hir::expr::{HirArithBinary, HirAssignExpr, HirCastExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirLoopMeta, HirStmt, HirStmtKind, HirWhileStmt};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::run;

/// The node id the division carries in every fixture.
const DIVISION_NODE: u32 = 10;

/// The local a divisor reads in the fixtures that read one.
const DIVISOR_LOCAL: u32 = 5;

fn expr(id: u32, ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(id), Span::dummy(), ty, kind)
}

fn parameter_divisor() -> HirExpr {
    expr(2, HirType::I64, HirExprKind::Param(ParamId::new(0)))
}

fn local_divisor() -> HirExpr {
    expr(
        2,
        HirType::I64,
        HirExprKind::Local(LocalId::new(DIVISOR_LOCAL)),
    )
}

/// `100 / divisor` typed `ty`, the shape the gate weighs when `ty` is `i64`.
fn division(ty: HirType, divisor: HirExpr) -> HirExpr {
    expr(
        DIVISION_NODE,
        ty.clone(),
        HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op: ArithOp::Div,
            lhs: Box::new(expr(110, ty.clone(), HirExprKind::IntLiteral(100))),
            rhs: Box::new(divisor),
            unified_ty: ty,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }),
    )
}

fn statement(value: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(value), Span::dummy())
}

/// `DIVISOR_LOCAL = 7`, a write that makes the local change between iterations.
fn assign_divisor_local() -> HirStmt {
    statement(expr(
        3,
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(DIVISOR_LOCAL)),
            value: Box::new(expr(4, HirType::I64, HirExprKind::IntLiteral(7))),
        }),
    ))
}

/// `&DIVISOR_LOCAL`, the address-of that makes the local unsafe to hoist.
fn address_of_divisor_local() -> HirStmt {
    statement(expr(
        7,
        HirType::Ptr(None),
        HirExprKind::AddrOf(Box::new(local_divisor())),
    ))
}

/// `(quotient) as i32`, the narrowing the array-index idiom wraps a division in.
fn truncated(quotient: HirExpr) -> HirExpr {
    expr(
        20,
        HirType::I32,
        HirExprKind::Cast(HirCastExpr {
            signedness: Default::default(),
            expr: Box::new(quotient),
            to: HirType::I32,
            kind: CastKind::IntTruncation,
            narrowing_fit: Default::default(),
        }),
    )
}

fn in_loop(body: Vec<HirStmt>) -> HirStmt {
    HirStmt::new(
        HirStmtKind::While(HirWhileStmt {
            condition: expr(999, HirType::Bool, HirExprKind::BoolLiteral(true)),
            body: HirBlock::new(body, Span::dummy()),
            bounds_prechecks: Vec::new(),
            meta: HirLoopMeta::default(),
        }),
        Span::dummy(),
    )
}

fn program_with(stmts: Vec<HirStmt>) -> HirProgram {
    let mut program = HirProgram::new();
    program.push_function(HirFunction {
        name: "f".into(),
        body: HirBlock::new(stmts, Span::dummy()),
        span: Span::dummy(),
        ..Default::default()
    });
    program
}

/// Run the gate with a recorder live and hand back what it filed.
fn journalled(program: &mut HirProgram) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    run(program);
    recording.take()
}

/// The line a program of the single statement list `stmts` files.
fn sole_line(stmts: Vec<HirStmt>) -> Decision {
    let mut program = program_with(stmts);
    let mut log = journalled(&mut program);
    assert_eq!(log.len(), 1, "one division files one line: {log:?}");
    log.remove(0)
}

fn declined_with(stmts: Vec<HirStmt>, blocker: Blocker) -> Decision {
    let line = sole_line(stmts);
    assert_eq!(line.outcome, Outcome::Declined(blocker), "{line:?}");
    assert_eq!(line.subject, Subject::DivGuard);
    assert_eq!(line.pass, "loop_invariant_divisor");
    assert_eq!(line.node, Some(HirNodeId::new(DIVISION_NODE)));
    line
}

/// The plan the division carries after the gate ran.
fn guard_of(program: &HirProgram) -> DivGuard {
    struct Probe {
        found: Option<DivGuard>,
    }
    impl HirVisit for Probe {
        fn visit_expr(&mut self, e: &HirExpr) {
            if e.id == HirNodeId::new(DIVISION_NODE) {
                if let HirExprKind::ArithBinary(a) = &e.kind {
                    self.found = Some(*a.div_facts().guard);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut probe = Probe { found: None };
    for function in &program.functions {
        probe.visit_block(&function.body);
    }
    probe.found.expect("the fixture division is in the body")
}

#[test]
fn test_journal_invariant_divisor_files_the_rule() {
    let line = sole_line(vec![in_loop(vec![statement(division(
        HirType::I64,
        parameter_divisor(),
    ))])]);
    assert_eq!(line.outcome, Outcome::Applied(Reason::DivisorLoopInvariant));
    assert_eq!(line.subject, Subject::DivGuard);
    assert_eq!(line.function, Some(FunctionId::new(0)));
    assert_eq!(line.node, Some(HirNodeId::new(DIVISION_NODE)));
}

#[test]
fn test_journal_local_the_loop_assigns_names_the_assignment() {
    let body = vec![
        assign_divisor_local(),
        statement(division(HirType::I64, local_divisor())),
    ];
    let line = declined_with(vec![in_loop(body)], Blocker::DivisorNotLoopInvariant);
    assert!(line.detail.contains("assigns"), "{}", line.detail);
}

#[test]
fn test_journal_address_taken_local_names_the_address() {
    let loop_body = vec![statement(division(HirType::I64, local_divisor()))];
    let body = vec![address_of_divisor_local(), in_loop(loop_body)];
    let line = declined_with(body, Blocker::DivisorNotLoopInvariant);
    assert!(line.detail.contains("address"), "{}", line.detail);
}

#[test]
fn test_journal_divisor_that_is_no_name_names_the_shape() {
    let not_a_name = expr(2, HirType::I64, HirExprKind::IntLiteral(3));
    let line = declined_with(
        vec![in_loop(vec![statement(division(HirType::I64, not_a_name))])],
        Blocker::DivisorNotLoopInvariant,
    );
    assert!(line.detail.contains("neither"), "{}", line.detail);
}

#[test]
fn test_journal_truncated_quotient_files_the_index_idiom() {
    let quotient = division(HirType::I64, parameter_divisor());
    declined_with(
        vec![in_loop(vec![statement(truncated(quotient))])],
        Blocker::QuotientTruncatedToIndex,
    );
}

/// The divisor's variance is the premise a reader can repair, so it is filed
/// ahead of the truncation that would refuse the node anyway.
#[test]
fn test_journal_variance_is_filed_before_the_truncation() {
    let quotient = division(HirType::I64, local_divisor());
    let body = vec![assign_divisor_local(), statement(truncated(quotient))];
    declined_with(vec![in_loop(body)], Blocker::DivisorNotLoopInvariant);
}

#[test]
fn test_journal_division_outside_a_loop_files_nothing() {
    let mut program = program_with(vec![statement(division(HirType::I64, parameter_divisor()))]);
    assert!(journalled(&mut program).is_empty());
}

#[test]
fn test_journal_narrow_division_files_nothing() {
    let narrow_divisor = expr(2, HirType::I32, HirExprKind::Param(ParamId::new(0)));
    let mut program = program_with(vec![in_loop(vec![statement(division(
        HirType::I32,
        narrow_divisor,
    ))])]);
    assert!(journalled(&mut program).is_empty());
}

/// The stamps are the same with a recorder open or not.
#[test]
fn test_journal_stamps_are_unchanged_by_recording() {
    let fixture = || {
        program_with(vec![in_loop(vec![statement(division(
            HirType::I64,
            parameter_divisor(),
        ))])])
    };
    let mut silent = fixture();
    run(&mut silent);
    let mut recorded = fixture();
    let log = journalled(&mut recorded);

    assert_eq!(guard_of(&silent), guard_of(&recorded));
    assert_eq!(guard_of(&silent), DivGuard::MagicMultiplyInvariant);
    assert_eq!(log.len(), 1);
}
