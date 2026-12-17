//! Unit tests of `read_only_forwarding`: which call arguments are stamped as the
//! caller's own incoming storage, that a stale stamp is replaced, and the journal
//! line a forwarded argument files.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ParamPassing, ReadOnlyArgSource};

use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_decisions::{recorder, Decision, Outcome, Subject};

use super::journal::PASS;
use super::run;

const STRUCT_TYPE: u32 = 1;
const INCOMING: ParamId = ParamId::new(0);
const SPARE: ParamId = ParamId::new(1);
const ARGUMENT_NODE: u32 = 7;
const CALL_NODE: u32 = 8;

fn struct_type() -> HirType {
    HirType::User(TypeId::new(STRUCT_TYPE))
}

fn parameter(id: ParamId, passing: ParamPassing) -> HirParameter {
    let mut param = HirParameter {
        id,
        ty: struct_type(),
        ..Default::default()
    };
    param.set_passing(passing);
    param
}

/// A function whose parameter `INCOMING` is taken as `passing`, beside a
/// read-only `SPARE` so the pass reaches it whatever `passing` is: the
/// decision under test is then the parameter's, not the function's being skipped.
fn function(name: &str, passing: ParamPassing, body: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        name: name.into(),
        params: vec![
            parameter(INCOMING, passing),
            parameter(SPARE, ParamPassing::ByReadOnlyAddress),
        ],
        body: HirBlock::new(body, Span::dummy()),
        ..Default::default()
    }
}

fn read_of_incoming_param() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(ARGUMENT_NODE),
        Span::dummy(),
        struct_type(),
        HirExprKind::Param(INCOMING),
    )
}

fn read_of_local() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(ARGUMENT_NODE),
        Span::dummy(),
        struct_type(),
        HirExprKind::Local(LocalId::new(0)),
    )
}

fn call_statement(callee: FunctionId, argument: HirExpr, effect: CallEffect) -> HirStmt {
    let call = HirExpr::new(
        HirNodeId::new(CALL_NODE),
        Span::dummy(),
        HirType::Unit,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(callee),
            args: vec![argument],
            callee_span: Span::dummy(),
            effect,
        }),
    );
    HirStmt::new(HirStmtKind::Expression(call), Span::dummy())
}

/// A program of `callee(p)` taking `callee_passing`, and a caller taking
/// `caller_passing` that calls it with `argument`. Returns the program and the
/// caller's id.
fn program_calling(
    callee_passing: ParamPassing,
    caller_passing: ParamPassing,
    argument: HirExpr,
    effect: CallEffect,
) -> (HirProgram, FunctionId) {
    let mut program = HirProgram::new();
    let callee = program.push_function(function("callee", callee_passing, Vec::new()));
    let body = vec![call_statement(callee, argument, effect)];
    let caller = program.push_function(function("caller", caller_passing, body));
    (program, caller)
}

/// The stamp the single call of `caller` carries on its first argument.
fn stamped_source(program: &HirProgram, caller: FunctionId) -> ReadOnlyArgSource {
    let HirStmtKind::Expression(expr) = &program.function(caller).body.stmts[0].kind else {
        panic!("the fixture body is one call statement");
    };
    let HirExprKind::Call(call) = &expr.kind else {
        panic!("the fixture statement is a call");
    };
    call.effect.read_only_arg_source(0)
}

fn source_after_run(
    callee_passing: ParamPassing,
    caller_passing: ParamPassing,
    argument: HirExpr,
) -> ReadOnlyArgSource {
    let (mut program, caller) = program_calling(
        callee_passing,
        caller_passing,
        argument,
        CallEffect::default(),
    );
    run(&mut program);
    stamped_source(&program, caller)
}

#[test]
fn test_run_own_read_only_parameter_to_a_read_only_callee_is_forwarded() {
    let source = source_after_run(
        ParamPassing::ByReadOnlyAddress,
        ParamPassing::ByReadOnlyAddress,
        read_of_incoming_param(),
    );
    assert_eq!(source, ReadOnlyArgSource::CallersIncomingCopy(INCOMING));
}

/// The callee takes its parameter by value: there is no pointer to hand on.
#[test]
fn test_run_by_value_callee_parameter_is_not_forwarded() {
    let source = source_after_run(
        ParamPassing::ByValue,
        ParamPassing::ByReadOnlyAddress,
        read_of_incoming_param(),
    );
    assert_eq!(source, ReadOnlyArgSource::FreshCopy);
}

/// A by-value parameter of the caller is a slot of the caller's own frame.
#[test]
fn test_run_by_value_caller_parameter_is_not_forwarded() {
    let source = source_after_run(
        ParamPassing::ByReadOnlyAddress,
        ParamPassing::ByValue,
        read_of_incoming_param(),
    );
    assert_eq!(source, ReadOnlyArgSource::FreshCopy);
}

#[test]
fn test_run_a_local_argument_is_not_forwarded() {
    let source = source_after_run(
        ParamPassing::ByReadOnlyAddress,
        ParamPassing::ByReadOnlyAddress,
        read_of_local(),
    );
    assert_eq!(source, ReadOnlyArgSource::FreshCopy);
}

/// A stamp from an earlier run whose argument has since been replaced is
/// overwritten, not left for a reader to disbelieve.
#[test]
fn test_run_replaces_a_stamp_its_argument_no_longer_earns() {
    let mut stale = CallEffect::default();
    stale.set_read_only_arg_sources(vec![ReadOnlyArgSource::CallersIncomingCopy(INCOMING)]);
    let (mut program, caller) = program_calling(
        ParamPassing::ByReadOnlyAddress,
        ParamPassing::ByReadOnlyAddress,
        read_of_local(),
        stale,
    );
    run(&mut program);
    assert_eq!(
        stamped_source(&program, caller),
        ReadOnlyArgSource::FreshCopy
    );
}

fn log_of_forwarding() -> Vec<Decision> {
    let (mut program, _) = program_calling(
        ParamPassing::ByReadOnlyAddress,
        ParamPassing::ByReadOnlyAddress,
        read_of_incoming_param(),
        CallEffect::default(),
    );
    let recording = recorder().expect("a fresh thread is not recording");
    run(&mut program);
    recording.take()
}

#[test]
fn test_journal_forwarded_argument_files_one_applied_line() {
    let log = log_of_forwarding();
    assert_eq!(
        log.len(),
        1,
        "one forwarded argument files one line: {log:?}"
    );
    let line = &log[0];
    assert_eq!(line.pass, PASS);
    assert_eq!(line.subject, Subject::ParameterAbi);
    assert_eq!(line.node, Some(HirNodeId::new(ARGUMENT_NODE)));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::ArgumentForwardedWithoutCopy)
    );
}

#[test]
fn test_journal_unforwarded_argument_files_nothing() {
    let (mut program, _) = program_calling(
        ParamPassing::ByReadOnlyAddress,
        ParamPassing::ByReadOnlyAddress,
        read_of_local(),
        CallEffect::default(),
    );
    let recording = recorder().expect("a fresh thread is not recording");
    run(&mut program);
    assert!(recording.take().is_empty());
}

/// Recording observes the pass and changes no stamp.
#[test]
fn test_run_recording_leaves_the_same_stamp_as_not_recording() {
    let (mut program, caller) = program_calling(
        ParamPassing::ByReadOnlyAddress,
        ParamPassing::ByReadOnlyAddress,
        read_of_incoming_param(),
        CallEffect::default(),
    );
    let recording = recorder().expect("a fresh thread is not recording");
    run(&mut program);
    drop(recording.take());
    assert_eq!(
        stamped_source(&program, caller),
        ReadOnlyArgSource::CallersIncomingCopy(INCOMING)
    );
}
