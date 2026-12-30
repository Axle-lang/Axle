//! The decision-journal lines `load_abi_attrs` files: one per field load that
//! materialises a pointer wrapper and one per pointer-typed local, with the
//! premise each refusal names, and the guarantee that recording moves no stamp.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AccessBytes, PointerNullability};

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::{HirFunction, HirLocal, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::run;

const ACCESS_NODE: HirNodeId = HirNodeId::new(41);
const CLASS: TypeId = TypeId::new(7);

fn owned_class() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(CLASS)))
}

fn field_load(ty: HirType) -> HirExpr {
    let receiver = HirExpr::new(
        HirNodeId::new(1),
        Span::dummy(),
        HirType::User(TypeId::new(0)),
        HirExprKind::IntLiteral(0),
    );
    HirExpr::new(
        ACCESS_NODE,
        Span::dummy(),
        ty,
        HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(receiver),
            index: FieldIndex::new(0),
            origin: TypeId::new(0),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }),
    )
}

fn program_with_result(expr: HirExpr) -> HirProgram {
    let mut function = HirFunction::default();
    function.body.result = Some(Box::new(expr));
    let mut program = HirProgram::new();
    program.push_function(function);
    program
}

fn program_with_local(ty: HirType, nullability: PointerNullability) -> HirProgram {
    let mut function = HirFunction::default();
    function.locals.push(HirLocal {
        id: LocalId::new(0),
        name: "slot".into(),
        ty,
        nullability,
        ..Default::default()
    });
    let mut program = HirProgram::new();
    program.push_function(function);
    program
}

fn journalled(program: &mut HirProgram) -> Vec<Decision> {
    let recording = recorder().expect("a fresh thread is not recording");
    run(program);
    recording.take()
}

fn only(log: Vec<Decision>) -> Decision {
    assert_eq!(log.len(), 1, "one load files one line: {log:?}");
    let line = log
        .into_iter()
        .next()
        .expect("the length was just asserted");
    assert_eq!(line.subject, Subject::LoadAssumption);
    assert_eq!(line.pass, "load_abi_attrs");
    line
}

fn field_log(ty: HirType) -> Vec<Decision> {
    journalled(&mut program_with_result(field_load(ty)))
}

#[test]
fn test_journal_owned_class_load_is_nonnull_and_dereferenceable() {
    let line = only(field_log(owned_class()));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::OwnedPointerLoadIsNonNull)
    );
    assert_eq!(line.node, Some(ACCESS_NODE));
    assert!(
        line.detail.contains("`!dereferenceable`"),
        "{}",
        line.detail
    );
}

#[test]
fn test_journal_weak_load_names_the_missing_dereferenceable() {
    let ty = HirType::HeapWeak(Box::new(HirType::User(CLASS)));
    let line = only(field_log(ty));
    assert_eq!(
        line.outcome,
        Outcome::Applied(Reason::OwnedPointerLoadIsNonNull)
    );
    assert!(line.detail.contains("weak"), "{}", line.detail);
}

#[test]
fn test_journal_nullable_pointer_load_names_the_nullable_slot() {
    let ty = HirType::Nullable(Box::new(owned_class()));
    let line = only(field_log(ty));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::LoadedPointerMayBeNull)
    );
}

#[test]
fn test_journal_scalar_load_files_nothing() {
    assert!(field_log(HirType::I32).is_empty());
}

#[test]
fn test_journal_teardown_read_names_the_raw_slot_and_stamps_nothing() {
    let free = HirStmt::new(HirStmtKind::Free(field_load(owned_class())), Span::dummy());
    let mut function = HirFunction::default();
    function.body.stmts.push(free);
    let mut program = HirProgram::new();
    program.push_function(function);

    let line = only(journalled(&mut program));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::LoadReadsTheRawSlot)
    );

    let HirStmtKind::Free(load) = &program.functions[0].body.stmts[0].kind else {
        panic!("the statement is still a free");
    };
    let HirExprKind::Field(access) = &load.kind else {
        panic!("the operand is still a field load");
    };
    assert!(
        !access.load_attrs.nonnull,
        "the raw read carries no `!nonnull`"
    );
}

#[test]
fn test_journal_proven_pointer_local_files_the_proof() {
    let mut program = program_with_local(owned_class(), PointerNullability::NonNull);
    let line = only(journalled(&mut program));
    assert_eq!(line.outcome, Outcome::Applied(Reason::BindingProvenNonNull));
    assert_eq!(line.function, Some(FunctionId::new(0)));
    assert_eq!(line.node, None);
    assert!(line.detail.contains("`slot`"), "{}", line.detail);
}

#[test]
fn test_journal_unproven_pointer_local_names_the_missing_proof() {
    let mut program = program_with_local(owned_class(), PointerNullability::MaybeNull);
    let line = only(journalled(&mut program));
    assert_eq!(
        line.outcome,
        Outcome::Declined(Blocker::BindingNullabilityNotProven)
    );
}

#[test]
fn test_journal_scalar_local_files_nothing() {
    let mut program = program_with_local(HirType::I32, PointerNullability::MaybeNull);
    assert!(journalled(&mut program).is_empty());
}

/// The stamps are the same with a recorder open or not.
#[test]
fn test_journal_stamps_are_unchanged_by_recording() {
    let mut silent = program_with_result(field_load(owned_class()));
    run(&mut silent);
    let mut recorded = program_with_result(field_load(owned_class()));
    let log = journalled(&mut recorded);
    assert_eq!(log.len(), 1);

    let attrs = |program: &HirProgram| match &program.functions[0]
        .body
        .result
        .as_ref()
        .expect("the result was set")
        .kind
    {
        HirExprKind::Field(access) => access.load_attrs,
        _ => panic!("the result is a field load"),
    };
    assert_eq!(attrs(&silent), attrs(&recorded));
    assert!(attrs(&silent).nonnull);
    assert_eq!(attrs(&silent).dereferenceable, Some(CLASS));
}
