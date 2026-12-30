//! The decision-journal lines `purity` files: one per distinct verdict, the
//! premise each refusal names, and the guarantee that recording moves no stamp.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::Reach;

use axle_hir::expr::{
    HirAssignExpr, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFieldExpr, HirLValue,
    HirMatch, HirMatchArm,
};
use axle_hir::pattern::HirPattern;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{
    HirBlock, HirLoopMeta, HirStmt, HirStmtKind, HirSynchronizedStmt, HirThrowStmt, HirWhileStmt,
};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::run;
use super::PASS_NAME;

/// The node the tests give the expression a refusal points at.
const SITE_NODE: u32 = 41;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
}

fn param(id: u32) -> HirExpr {
    expr(HirExprKind::Param(ParamId::new(id)))
}

fn literal(value: i128) -> HirExpr {
    expr(HirExprKind::IntLiteral(value))
}

fn statement(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, Span::dummy())
}

fn returning(value: HirExpr) -> HirStmt {
    statement(HirStmtKind::Return(Some(value)))
}

fn empty_block() -> HirBlock {
    HirBlock::new(vec![], Span::dummy())
}

fn function_with(stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        body: HirBlock::new(stmts, Span::dummy()),
        ..Default::default()
    }
}

fn native(symbol: &str) -> HirFunction {
    HirFunction {
        name: symbol.into(),
        link_symbol: Some(symbol.into()),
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

fn call_to(callee: u32) -> HirExpr {
    expr(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Function(FunctionId::new(callee)),
        args: vec![],
        callee_span: Span::dummy(),
        effect: Default::default(),
    }))
}

/// Run the pass with a recorder live and hand back what it filed.
fn journalled(program: &mut HirProgram) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    run(program);
    recording.take()
}

/// The one line a program of a single body files.
fn sole_line(stmts: Vec<HirStmt>) -> Decision {
    let mut program = program_of(vec![function_with(stmts)]);
    let mut log = journalled(&mut program);
    assert_eq!(log.len(), 1, "one body files one line: {log:?}");
    log.remove(0)
}

fn declined_with(stmts: Vec<HirStmt>, blocker: Blocker) -> Decision {
    let line = sole_line(stmts);
    assert_eq!(line.outcome, Outcome::Declined(blocker), "{line:?}");
    assert_eq!(line.subject, Subject::MemoryEffect);
    assert_eq!(line.pass, PASS_NAME);
    line
}

fn applied_with(stmts: Vec<HirStmt>, reason: Reason) -> Decision {
    let line = sole_line(stmts);
    assert_eq!(line.outcome, Outcome::Applied(reason), "{line:?}");
    assert_eq!(line.function, Some(FunctionId::new(0)));
    assert_eq!(line.node, None);
    line
}

fn local_field() -> HirExpr {
    expr(HirExprKind::Field(HirFieldExpr::new(
        Box::new(expr(HirExprKind::Local(LocalId::new(0)))),
        FieldIndex::new(0),
        TypeId::new(1),
    )))
}

fn write_to_param(id: u32) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(id),
        Span::dummy(),
        HirType::I32,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Param(ParamId::new(0)),
            value: Box::new(literal(1)),
        }),
    )
}

#[test]
fn test_journal_body_over_literals_files_the_no_memory_rule() {
    let line = applied_with(vec![returning(literal(1))], Reason::BodyTouchesNoMemory);
    assert!(line.detail.contains("`memory(none)`"), "{}", line.detail);
    assert!(line.detail.contains("`nofree` and `nosync` claimed"));
}

#[test]
fn test_journal_read_through_a_parameter_files_the_parameter_rule() {
    let read = expr(HirExprKind::Deref(Box::new(param(0))));
    let line = applied_with(
        vec![returning(read)],
        Reason::BodyReadsOnlyThroughParameters,
    );
    assert!(line.detail.contains("`memory(argmem: read)`"));
}

#[test]
fn test_journal_read_through_a_local_files_the_other_memory_rule() {
    let line = applied_with(vec![returning(local_field())], Reason::BodyReadsOtherMemory);
    assert!(line.detail.contains("`memory(read)`"));
}

#[test]
fn test_journal_assignment_names_the_write_and_its_node() {
    let line = declined_with(
        vec![returning(write_to_param(SITE_NODE))],
        Blocker::BodyWritesMemory,
    );
    assert_eq!(line.node, Some(HirNodeId::new(SITE_NODE)));
    assert_eq!(line.function, Some(FunctionId::new(0)));
}

#[test]
fn test_journal_call_to_an_unclassified_function_names_the_callee() {
    let spinning = function_with(vec![statement(HirStmtKind::Break)]);
    let caller = function_with(vec![returning(call_to(0))]);
    let mut program = program_of(vec![spinning, caller]);
    let log = journalled(&mut program);
    let line = log
        .iter()
        .find(|line| line.function == Some(FunctionId::new(1)))
        .expect("the caller files a line");
    assert_eq!(line.outcome, Outcome::Declined(Blocker::CalleeHasNoSummary));
    assert!(line.detail.contains("fn#0"), "{}", line.detail);
}

#[test]
fn test_journal_call_through_a_function_value_names_the_shape() {
    let indirect = expr(HirExprKind::Call(HirCallExpr {
        target: HirCallTarget::Indirect(Box::new(param(0))),
        args: vec![],
        callee_span: Span::dummy(),
        effect: Default::default(),
    }));
    let line = declined_with(vec![returning(indirect)], Blocker::CalleeHasNoSummary);
    assert!(line.detail.contains("not a direct call"), "{}", line.detail);
}

#[test]
fn test_journal_expression_outside_every_shape_names_the_shape_the_pass_reads() {
    let line = declined_with(
        vec![returning(expr(HirExprKind::Error))],
        Blocker::ExpressionNotEffectFree,
    );
    assert!(line.node.is_some());
}

#[test]
fn test_journal_loop_names_the_loop() {
    let spin = statement(HirStmtKind::While(HirWhileStmt {
        condition: expr(HirExprKind::BoolLiteral(true)),
        body: empty_block(),
        bounds_prechecks: Vec::new(),
        meta: HirLoopMeta::default(),
    }));
    declined_with(vec![spin], Blocker::BodyHoldsLoop);
}

#[test]
fn test_journal_throw_names_the_unwind() {
    let throw = statement(HirStmtKind::Throw(HirThrowStmt {
        value: expr(HirExprKind::NullLiteral),
        thrown_class: None,
        value_owned: false,
        withheld: Vec::new(),
    }));
    declined_with(vec![throw], Blocker::BodyMayUnwind);
}

#[test]
fn test_journal_release_names_the_storage_freed() {
    let release = statement(HirStmtKind::StringFree(param(0)));
    declined_with(vec![release], Blocker::BodyReleasesStorage);
}

#[test]
fn test_journal_synchronized_region_names_the_lock() {
    let region = statement(HirStmtKind::Synchronized(HirSynchronizedStmt {
        lock: param(0),
        body: empty_block(),
        exclusion: Default::default(),
    }));
    declined_with(vec![region], Blocker::BodySynchronizes);
}

#[test]
fn test_journal_nested_block_names_the_opaque_statement() {
    let nested = statement(HirStmtKind::Block(empty_block()));
    declined_with(vec![nested], Blocker::BodyHoldsOpaqueStatement);
}

#[test]
fn test_journal_match_on_a_constant_pattern_names_the_pattern() {
    let matched = expr(HirExprKind::Match(HirMatch {
        scrutinee: Box::new(param(0)),
        arms: vec![HirMatchArm {
            pattern: HirPattern::ConstEq {
                value: Box::new(literal(3)),
                scrutinee_nullable: false,
            },
            guard: None,
            body: literal(1),
            span: Span::dummy(),
        }],
    }));
    declined_with(vec![returning(matched)], Blocker::PatternReadsMemory);
}

#[test]
fn test_journal_the_first_premise_a_body_lacks_is_the_one_filed() {
    let release = statement(HirStmtKind::StringFree(param(0)));
    let throw = statement(HirStmtKind::Throw(HirThrowStmt {
        value: expr(HirExprKind::NullLiteral),
        thrown_class: None,
        value_owned: false,
        withheld: Vec::new(),
    }));
    declined_with(vec![release, throw], Blocker::BodyReleasesStorage);
}

#[test]
fn test_journal_whitelisted_native_files_the_libm_rule() {
    let mut program = program_of(vec![native("sin")]);
    let log = journalled(&mut program);
    assert_eq!(log.len(), 1);
    assert_eq!(
        log[0].outcome,
        Outcome::Applied(Reason::NativeLibmHasNoMemoryEffect)
    );
    assert!(log[0].detail.contains("`sin`"), "{}", log[0].detail);
}

#[test]
fn test_journal_native_outside_the_whitelist_names_the_symbol() {
    let mut program = program_of(vec![native("strtod")]);
    let log = journalled(&mut program);
    assert_eq!(log.len(), 1);
    assert_eq!(
        log[0].outcome,
        Outcome::Declined(Blocker::NativeNotWhitelisted)
    );
    assert!(log[0].detail.contains("`strtod`"), "{}", log[0].detail);
}

#[test]
fn test_journal_function_no_run_can_reach_files_nothing() {
    let unreached = HirFunction {
        reach: Reach::Unreached,
        ..function_with(vec![returning(literal(1))])
    };
    let mut program = program_of(vec![unreached]);
    assert!(journalled(&mut program).is_empty());
}

/// The summaries stamped are the same with a recorder open or not.
#[test]
fn test_journal_stamps_are_unchanged_by_recording() {
    let fixture = || {
        program_of(vec![
            function_with(vec![returning(literal(1))]),
            function_with(vec![returning(expr(HirExprKind::Deref(Box::new(param(
                0,
            )))))]),
            function_with(vec![returning(write_to_param(SITE_NODE))]),
            function_with(vec![returning(call_to(0))]),
            native("sin"),
            native("strtod"),
        ])
    };
    let mut silent = fixture();
    run(&mut silent);
    let mut recorded = fixture();
    let log = journalled(&mut recorded);

    assert_eq!(silent.purity, recorded.purity);
    assert!(!silent.purity.is_empty());
    assert_eq!(log.len(), 6);
}
