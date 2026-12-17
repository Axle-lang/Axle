//! The decision-journal lines `nofree` files: one per user function, the
//! premise each refusal names, and the guarantee that recording moves no stamp.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::Reach;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};
use axle_sema_kernel::graph::cfg::CfgError;

use super::journal::file_call_graph_refusal;
use super::run;
use super::PASS_NAME;

/// The node count a refused graph reports in the tests.
const PUSHED_NODES: usize = 2;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
}

fn statement(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, Span::dummy())
}

fn free_statement() -> HirStmt {
    statement(HirStmtKind::Free(expr(HirExprKind::IntLiteral(0))))
}

fn call_statement(target: HirCallTarget) -> HirStmt {
    statement(HirStmtKind::Expression(expr(HirExprKind::Call(
        HirCallExpr {
            target,
            args: vec![],
            callee_span: Span::dummy(),
            effect: Default::default(),
        },
    ))))
}

fn call_to(callee: u32) -> HirStmt {
    call_statement(HirCallTarget::Function(FunctionId::new(callee)))
}

fn function_with(id: u32, stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        id: FunctionId::new(id),
        body: HirBlock::new(stmts, Span::dummy()),
        ..Default::default()
    }
}

fn native(id: u32) -> HirFunction {
    HirFunction {
        id: FunctionId::new(id),
        name: "opaque_native".into(),
        is_native: true,
        ..Default::default()
    }
}

fn program_of(functions: Vec<HirFunction>) -> HirProgram {
    let mut program = HirProgram::new();
    for function in functions {
        program.push_function(function);
    }
    program
}

/// Run the pass with a recorder live and hand back what it filed.
fn journalled(program: &mut HirProgram) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    run(program);
    recording.take()
}

/// The line filed under function `id`.
fn line_of(log: &[Decision], id: u32) -> &Decision {
    log.iter()
        .find(|line| line.function == Some(FunctionId::new(id)))
        .expect("the function files a line")
}

/// The line a program of the single body `stmts` files.
fn sole_line(stmts: Vec<HirStmt>) -> Decision {
    let mut program = program_of(vec![function_with(0, stmts)]);
    let mut log = journalled(&mut program);
    assert_eq!(log.len(), 1, "one body files one line: {log:?}");
    log.remove(0)
}

fn declined_with(stmts: Vec<HirStmt>, blocker: Blocker) -> Decision {
    let line = sole_line(stmts);
    assert_eq!(line.outcome, Outcome::Declined(blocker), "{line:?}");
    assert_eq!(line.subject, Subject::NoFree);
    assert_eq!(line.pass, PASS_NAME);
    line
}

#[test]
fn test_journal_body_that_frees_nothing_files_the_rule() {
    let line = sole_line(vec![statement(HirStmtKind::Return(None))]);
    assert_eq!(line.outcome, Outcome::Applied(Reason::NoPathFrees));
    assert_eq!(line.function, Some(FunctionId::new(0)));
    assert_eq!(line.subject, Subject::NoFree);
}

#[test]
fn test_journal_teardown_statement_names_the_release() {
    declined_with(vec![free_statement()], Blocker::BodyReleasesStorage);
}

#[test]
fn test_journal_arena_reset_names_the_arena() {
    let mut function = function_with(0, vec![statement(HirStmtKind::Return(None))]);
    function.uses_arena = true;
    let mut program = program_of(vec![function]);
    let log = journalled(&mut program);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].outcome, Outcome::Declined(Blocker::BodyResetsArena));
}

#[test]
fn test_journal_async_block_names_the_opaque_code() {
    let opaque = statement(HirStmtKind::Expression(expr(HirExprKind::AsyncBlock(
        Box::new(HirBlock::new(vec![], Span::dummy())),
    ))));
    declined_with(vec![opaque], Blocker::BodyRunsOpaqueCode);
}

#[test]
fn test_journal_call_through_a_function_value_names_the_unresolved_site() {
    let target = HirCallTarget::Indirect(Box::new(expr(HirExprKind::IntLiteral(0))));
    declined_with(
        vec![call_statement(target)],
        Blocker::CalleeTargetUnresolved,
    );
}

#[test]
fn test_journal_caller_of_a_freeing_function_names_the_callee() {
    let mut program = program_of(vec![
        function_with(0, vec![free_statement()]),
        function_with(1, vec![call_to(0)]),
    ]);
    let log = journalled(&mut program);
    assert_eq!(
        line_of(&log, 0).outcome,
        Outcome::Declined(Blocker::BodyReleasesStorage)
    );
    let caller = line_of(&log, 1);
    assert_eq!(caller.outcome, Outcome::Declined(Blocker::CalleeMayFree));
    assert!(caller.detail.contains("fn#0"), "{}", caller.detail);
}

#[test]
fn test_journal_caller_of_an_unproven_native_names_the_native() {
    let mut program = program_of(vec![native(0), function_with(1, vec![call_to(0)])]);
    let log = journalled(&mut program);
    assert_eq!(log.len(), 1, "a native is no candidate: {log:?}");
    let caller = line_of(&log, 1);
    assert_eq!(caller.outcome, Outcome::Declined(Blocker::CalleeMayFree));
    assert!(caller.detail.contains("fn#0"), "{}", caller.detail);
}

#[test]
fn test_journal_the_taint_names_the_direct_callee_two_levels_up() {
    let mut program = program_of(vec![
        function_with(0, vec![free_statement()]),
        function_with(1, vec![call_to(0)]),
        function_with(2, vec![call_to(1)]),
    ]);
    let log = journalled(&mut program);
    assert!(line_of(&log, 2).detail.contains("fn#1"));
}

#[test]
fn test_journal_the_first_cause_a_function_has_is_the_one_filed() {
    let mut function = function_with(0, vec![free_statement()]);
    function.uses_arena = true;
    let mut program = program_of(vec![function]);
    let log = journalled(&mut program);
    assert_eq!(log[0].outcome, Outcome::Declined(Blocker::BodyResetsArena));
}

#[test]
fn test_journal_function_no_run_can_reach_files_nothing() {
    let unreached = HirFunction {
        reach: Reach::Unreached,
        ..function_with(0, vec![statement(HirStmtKind::Return(None))])
    };
    let mut program = program_of(vec![unreached]);
    assert!(journalled(&mut program).is_empty());
}

#[test]
fn test_journal_refused_call_graph_files_one_line_for_the_program() {
    let recording = recorder().expect("a fresh thread is not recording");
    file_call_graph_refusal(&CfgError::EdgeNodeOutOfRange {
        node: PUSHED_NODES,
        node_count: PUSHED_NODES,
    });
    let log = recording.take();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].subject, Subject::NoFree);
    assert_eq!(log[0].function, None);
    assert_eq!(
        log[0].outcome,
        Outcome::Declined(Blocker::CallGraphNotBuilt)
    );
}

/// The stamps are the same with a recorder open or not.
#[test]
fn test_journal_stamps_are_unchanged_by_recording() {
    let fixture = || {
        program_of(vec![
            function_with(0, vec![free_statement()]),
            function_with(1, vec![call_to(0)]),
            function_with(2, vec![statement(HirStmtKind::Return(None))]),
            native(3),
            function_with(4, vec![call_to(3)]),
        ])
    };
    let mut silent = fixture();
    run(&mut silent);
    let mut recorded = fixture();
    let log = journalled(&mut recorded);

    assert_eq!(silent.purity, recorded.purity);
    assert!(!silent.purity.is_empty());
    assert_eq!(log.len(), 4);
}
