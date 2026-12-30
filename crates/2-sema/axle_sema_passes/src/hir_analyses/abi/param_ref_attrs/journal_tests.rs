//! The decision-journal lines `param_ref_attrs` files: one per attribute asked
//! of a pointer parameter, the premise each refusal names, and the guarantee
//! that recording moves no stamp.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId, TypeId};
use axle_hir_core::ops::IncDecOp;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{AccessBytes, HirLenSource, ParamPassing};

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirFieldExpr, HirIncDecExpr, HirLValue};
use axle_hir::program::{HirFunction, HirParameter, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::run;

const CLASS: TypeId = TypeId::new(1);
const STORED: i128 = 5;

fn span() -> Span {
    Span::new(0, 1)
}

fn pointer_type() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(CLASS)))
}

fn dynamic_array_type() -> HirType {
    HirType::Array {
        elem: Box::new(HirType::I32),
        size: ArraySize::Dynamic,
    }
}

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), span(), pointer_type(), kind)
}

fn parameter() -> HirExpr {
    expr(HirExprKind::Param(ParamId::new(0)))
}

fn integer() -> HirExpr {
    HirExpr::new(
        HirNodeId::new(0),
        span(),
        HirType::I32,
        HirExprKind::IntLiteral(STORED),
    )
}

fn field_of_parameter() -> HirExpr {
    expr(HirExprKind::Field(HirFieldExpr {
        receiver: Box::new(parameter()),
        index: FieldIndex::new(0),
        origin: CLASS,
        load_attrs: Default::default(),
        bytes: AccessBytes::default(),
        receiver_storage: Default::default(),
    }))
}

fn field_target() -> HirLValue {
    HirLValue::Field {
        receiver: Box::new(parameter()),
        index: FieldIndex::new(0),
        origin: CLASS,
        bytes: AccessBytes::default(),
    }
}

fn index_target() -> HirLValue {
    HirLValue::Index {
        receiver: Box::new(parameter()),
        idx: Box::new(integer()),
        idx_signedness: Default::default(),
        check: Default::default(),
        len_source: HirLenSource::Unknown,
        bytes: AccessBytes::default(),
    }
}

fn read_field() -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(field_of_parameter()), span())
}

fn store_into(target: HirLValue) -> HirStmt {
    let store = expr(HirExprKind::Assign(HirAssignExpr {
        target,
        value: Box::new(integer()),
    }));
    HirStmt::new(HirStmtKind::Expression(store), span())
}

fn increment_field() -> HirStmt {
    let increment = expr(HirExprKind::IncDec(HirIncDecExpr {
        exactness: Default::default(),
        target: field_target(),
        op: IncDecOp::PostInc,
    }));
    HirStmt::new(HirStmtKind::Expression(increment), span())
}

fn return_parameter() -> HirStmt {
    HirStmt::new(HirStmtKind::Return(Some(parameter())), span())
}

fn function_with(param_type: HirType, passing: ParamPassing, body: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        name: "f".into(),
        params: vec![HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: param_type,
            passing,
            ..Default::default()
        }],
        body: HirBlock::new(body, span()),
        ..Default::default()
    }
}

fn program_of(function: HirFunction) -> HirProgram {
    let mut program = HirProgram::new();
    program.push_function(function);
    program
}

/// Run the pass with a recorder live and hand back what it filed.
fn journalled(program: &mut HirProgram) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    run(program);
    recording.take()
}

/// The log of a pointer parameter passed by value over `body`.
fn log_of(body: Vec<HirStmt>) -> Vec<Decision> {
    let function = function_with(pointer_type(), ParamPassing::ByValue, body);
    journalled(&mut program_of(function))
}

/// The one line filed for `attribute`.
fn line_about<'a>(log: &'a [Decision], attribute: &str) -> &'a Decision {
    let marker = format!("parameter `p` {attribute}:");
    let mut about = log.iter().filter(|line| line.detail.contains(&marker));
    let line = about
        .next()
        .unwrap_or_else(|| panic!("no line about `{attribute}` in {log:?}"));
    assert!(about.next().is_none(), "two lines about `{attribute}`");
    assert_eq!(line.subject, Subject::ParameterAbi);
    assert_eq!(line.pass, "param_ref_attrs");
    assert_eq!(line.function, Some(FunctionId::new(0)));
    line
}

fn assert_declined(log: &[Decision], attribute: &str, blocker: Blocker) -> Decision {
    let line = line_about(log, attribute);
    assert_eq!(line.outcome, Outcome::Declined(blocker), "{line:?}");
    line.clone()
}

#[test]
fn test_journal_read_only_pointer_files_readonly_and_nocapture() {
    let log = log_of(vec![read_field()]);
    assert_eq!(
        log.len(),
        2,
        "writeonly is not asked of an unwritten pointer: {log:?}"
    );
    assert_eq!(
        line_about(&log, "readonly").outcome,
        Outcome::Applied(Reason::NoWriteThroughAndNoEscape)
    );
    assert_eq!(
        line_about(&log, "nocapture").outcome,
        Outcome::Applied(Reason::ProvenNonEscaping)
    );
}

#[test]
fn test_journal_direct_store_names_the_write_and_files_writeonly() {
    let log = log_of(vec![store_into(field_target())]);
    assert_declined(&log, "readonly", Blocker::ParameterWrittenInBody);
    assert_eq!(
        line_about(&log, "writeonly").outcome,
        Outcome::Applied(Reason::WriteOnlyNoRead)
    );
}

#[test]
fn test_journal_read_modify_write_names_the_read() {
    let log = log_of(vec![increment_field()]);
    assert_declined(&log, "writeonly", Blocker::ParameterReadInBody);
}

#[test]
fn test_journal_returned_pointer_names_the_channel() {
    let log = log_of(vec![return_parameter()]);
    let readonly = assert_declined(&log, "readonly", Blocker::ParameterRetainsReference);
    assert!(readonly.detail.contains("returned"), "{}", readonly.detail);
    let nocapture = assert_declined(&log, "nocapture", Blocker::ParameterRetainsReference);
    assert!(
        nocapture.detail.contains("returned"),
        "{}",
        nocapture.detail
    );
}

#[test]
fn test_journal_mut_parameter_names_the_passing() {
    let function = function_with(pointer_type(), ParamPassing::ByAddress, vec![read_field()]);
    let log = journalled(&mut program_of(function));
    assert_declined(&log, "readonly", Blocker::ParameterPassedMutable);
    assert_eq!(
        line_about(&log, "nocapture").outcome,
        Outcome::Applied(Reason::ProvenNonEscaping)
    );
    assert_eq!(
        log.len(),
        2,
        "writeonly is not asked of a `mut` parameter: {log:?}"
    );
}

#[test]
fn test_journal_dynamic_array_writer_names_the_length_header() {
    let function = function_with(
        dynamic_array_type(),
        ParamPassing::ByValue,
        vec![store_into(index_target())],
    );
    let log = journalled(&mut program_of(function));
    assert_declined(&log, "writeonly", Blocker::DynamicArrayLengthHeaderIsRead);
    assert_declined(
        &log,
        "nocapture",
        Blocker::ParameterTypeHasNoCaptureGuarantee,
    );
}

#[test]
fn test_journal_scalar_parameter_files_nothing() {
    let function = function_with(HirType::I32, ParamPassing::ByValue, vec![read_field()]);
    assert!(journalled(&mut program_of(function)).is_empty());
}

#[test]
fn test_journal_native_function_files_nothing() {
    let native = HirFunction {
        is_native: true,
        ..function_with(pointer_type(), ParamPassing::ByValue, vec![])
    };
    assert!(journalled(&mut program_of(native)).is_empty());
}

/// The stamps are the same with a recorder open or not.
#[test]
fn test_journal_stamps_are_unchanged_by_recording() {
    let fixture = || {
        program_of(function_with(
            pointer_type(),
            ParamPassing::ByValue,
            vec![store_into(field_target())],
        ))
    };
    let attrs_of = |program: &HirProgram| program.functions[0].params[0].abi_attrs;
    let mut silent = fixture();
    run(&mut silent);
    let mut recorded = fixture();
    let log = journalled(&mut recorded);

    assert_eq!(attrs_of(&silent), attrs_of(&recorded));
    assert!(attrs_of(&silent).writeonly);
    assert_eq!(log.len(), 3);
}
