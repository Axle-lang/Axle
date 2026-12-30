//! Pruning the candidate enum teardowns of a destructor body, and checking what
//! is left against the plan's proven fields, both ways.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{HirFunctionKind, LocalRole};

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::{
    HirEnumVariant, HirField, HirFunction, HirLocal, HirParameter, HirProgram, HirTypeDef,
};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl, ReleasedStorage};

use axle_sema_ownership::decide::{FieldClaimCheck, FieldClaims};

use super::{prune, TeardownClaims};
use crate::hir_analyses::ffi_string_ownership::OwnedStringFacts;

/// The one field of the holder, and the one local of a destructor body.
const FIELD_INDEX: FieldIndex = FieldIndex::new(0);
const COPY_LOCAL: LocalId = LocalId::new(0);

fn span() -> Span {
    Span::new(0, 1)
}

/// An enum `Slot` whose payload owns a string, and a class `Holder` with one
/// field of that enum.
pub(crate) fn holder_of_an_owning_enum(program: &mut HirProgram) -> (TypeId, TypeId) {
    let slot = program.push_type(HirTypeDef::Enum {
        name: "Slot".to_string(),
        backing: HirType::I32,
        variants: vec![HirEnumVariant {
            name: "Full".to_string(),
            fields: vec![HirType::String],
            discriminant: 0,
            span: span(),
        }],
        traits: Vec::new(),
        methods: Vec::new(),
        span: span(),
    });
    let holder = program.push_type(HirTypeDef::Class {
        name: "Holder".to_string(),
        base: None,
        traits: Vec::new(),
        fields: vec![HirField {
            name: "slot".to_string(),
            ty: HirType::User(slot),
            span: span(),
            visibility: Visibility::Public,
        }],
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: span(),
        facts: Default::default(),
    });
    (slot, holder)
}

fn field_of_self(holder: TypeId, slot: TypeId) -> HirExpr {
    let receiver = HirExpr::new(
        HirNodeId::new(0),
        span(),
        HirType::heap_owned_class(holder),
        HirExprKind::Param(ParamId::new(0)),
    );
    HirExpr::new(
        HirNodeId::new(0),
        span(),
        HirType::User(slot),
        HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), FIELD_INDEX, holder)),
    )
}

/// `let copy = self.slot;`
fn copy_of_the_field(holder: TypeId, slot: TypeId) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: COPY_LOCAL,
            name: "copy".to_string(),
            ty: HirType::User(slot),
            init: Some(field_of_self(holder, slot)),
            mutability: Mutability::Immutable,
        }),
        span(),
    )
}

/// A destructor of `holder` whose body binds a copy of the field in `role` and,
/// when `releases`, drops its payload: the candidate `synth_destructors` writes.
pub(crate) fn destructor_binding_the_field(
    holder: TypeId,
    slot: TypeId,
    role: LocalRole,
    releases: bool,
) -> HirFunction {
    let mut stmts = vec![copy_of_the_field(holder, slot)];
    if releases {
        stmts.push(HirStmt::new(
            HirStmtKind::DropEnumPayload {
                storage: ReleasedStorage::Local(COPY_LOCAL),
                enum_ty: slot,
            },
            span(),
        ));
    }
    let mut local = HirLocal {
        id: COPY_LOCAL,
        name: "copy".to_string(),
        ty: HirType::User(slot),
        span: span(),
        ..HirLocal::default()
    };
    local.set_role(role);
    HirFunction {
        name: "Holder::__dtor".to_string(),
        kind: HirFunctionKind::Destructor {
            class: holder,
            self_param: ParamId::new(0),
        },
        params: vec![HirParameter::self_ptr(holder, span())],
        body: HirBlock::new(stmts, span()),
        locals: vec![local],
        span: span(),
        ..Default::default()
    }
}

fn proven_fields(holder: TypeId) -> FieldClaims<TypeId, FieldIndex> {
    let mut proven = FieldClaims::new();
    proven.claim_field(holder, FIELD_INDEX);
    proven
}

fn program_with_candidate() -> (HirProgram, TypeId) {
    let mut program = HirProgram::new();
    let (slot, holder) = holder_of_an_owning_enum(&mut program);
    program.push_function(destructor_binding_the_field(
        holder,
        slot,
        LocalRole::FieldReleaseCopy,
        true,
    ));
    (program, holder)
}

fn body_len(program: &HirProgram) -> usize {
    program.functions[0].body.stmts.len()
}

fn check_of(
    program: &HirProgram,
    proven: &FieldClaims<TypeId, FieldIndex>,
) -> FieldClaimCheck<TypeId, FieldIndex> {
    let facts = OwnedStringFacts::build(program);
    TeardownClaims::of(program, facts.ownership(), proven).verify(proven)
}

#[test]
fn test_prune_deletes_a_candidate_the_plan_does_not_prove() {
    let (mut program, _) = program_with_candidate();
    prune(&mut program, &FieldClaims::new());
    assert_eq!(body_len(&program), 0, "the copy and the release both go");
    assert_eq!(
        program.functions[0].locals.len(),
        1,
        "the local stays: ids are append-only"
    );
}

#[test]
fn test_prune_keeps_a_candidate_the_plan_proves() {
    let (mut program, holder) = program_with_candidate();
    prune(&mut program, &proven_fields(holder));
    assert_eq!(body_len(&program), 2);
}

#[test]
fn test_prune_ignores_a_copy_the_author_wrote() {
    let mut program = HirProgram::new();
    let (slot, holder) = holder_of_an_owning_enum(&mut program);
    program.push_function(destructor_binding_the_field(
        holder,
        slot,
        LocalRole::Binding,
        true,
    ));
    prune(&mut program, &FieldClaims::new());
    assert_eq!(
        body_len(&program),
        2,
        "the role is the property, a binding of the same shape is the author's"
    );
}

#[test]
fn test_prune_leaves_a_carried_body_alone() {
    let (mut program, _) = program_with_candidate();
    program.functions[0].carried_body = true;
    prune(&mut program, &FieldClaims::new());
    assert_eq!(body_len(&program), 2);
}

#[test]
fn test_verify_leaves_a_carried_bodys_unproven_teardown_to_its_own_compilation() {
    let (mut program, _) = program_with_candidate();
    program.functions[0].carried_body = true;
    let unproven = FieldClaims::new();
    prune(&mut program, &unproven);
    assert!(
        check_of(&program, &unproven).is_consistent(),
        "prune keeps the carried teardown, so verify must not hold it against this plan"
    );
}

#[test]
fn test_verify_accepts_a_surviving_candidate_the_plan_proves() {
    let (program, holder) = program_with_candidate();
    assert!(check_of(&program, &proven_fields(holder)).is_consistent());
}

#[test]
fn test_verify_refuses_a_teardown_left_where_the_plan_refutes_it() {
    let (program, holder) = program_with_candidate();
    let check = check_of(&program, &FieldClaims::new());
    assert_eq!(check.claimed_not_sole.len(), 1);
    assert_eq!(check.claimed_not_sole[0].class, holder);
    assert!(check.sole_not_torn_down.is_empty());
}

#[test]
fn test_verify_refuses_a_proven_field_no_destructor_tears_down() {
    let mut program = HirProgram::new();
    let (slot, holder) = holder_of_an_owning_enum(&mut program);
    program.push_function(destructor_binding_the_field(
        holder,
        slot,
        LocalRole::FieldReleaseCopy,
        true,
    ));
    prune(&mut program, &FieldClaims::new());
    let check = check_of(&program, &proven_fields(holder));
    assert!(check.claimed_not_sole.is_empty());
    assert_eq!(check.sole_not_torn_down.len(), 1);
}

#[test]
fn test_verify_leaves_a_proven_field_the_authors_body_keeps_to_the_author() {
    let mut program = HirProgram::new();
    let (slot, holder) = holder_of_an_owning_enum(&mut program);
    program.push_function(destructor_binding_the_field(
        holder,
        slot,
        LocalRole::Binding,
        false,
    ));
    assert!(check_of(&program, &proven_fields(holder)).is_consistent());
}
