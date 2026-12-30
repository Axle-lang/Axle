//! The enum constructor a slot's store builds takes its payload locals over:
//! a clean temp moved once into it stays clean, and any second sight of it does
//! not.

use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
use axle_hir_core::positions::{FieldIndex, VariantIndex};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayCountCheck, ArrayCountProof, HirAllocStrategy};

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue, HirNewArray};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use super::clean_move_in_locals;
use crate::ownership::provenance::NoPremises;
use crate::ownership::retention::OwnershipFacts;

const PAYLOAD: LocalId = LocalId::new(0);
const HOLDER_TYPE: TypeId = TypeId::new(1);
const FIELD_INDEX: u32 = 0;
const BUFFER_LENGTH: i128 = 4;

fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I8, kind)
}

/// `let l0 = new i8[4];`
fn fresh_payload() -> HirStmt {
    let buffer = expr(HirExprKind::NewArray(HirNewArray {
        elem: HirType::I8,
        count: Box::new(expr(HirExprKind::IntLiteral(BUFFER_LENGTH))),
        strategy: HirAllocStrategy::LibcUnzeroed,
        count_proof: Box::new(ArrayCountProof {
            check: ArrayCountCheck::None,
            ..Default::default()
        }),
        data_init: DataInit::default(),
        supersedes: None,
        confinement: Default::default(),
    }));
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: PAYLOAD,
            name: "payload".to_string(),
            ty: HirType::I8,
            init: Some(buffer),
            mutability: axle_common::Mutability::Immutable,
        }),
        Span::dummy(),
    )
}

/// `self.f = Enum::V(l0);`
fn store_into_the_field() -> HirExpr {
    let constructor = expr(HirExprKind::EnumCtor {
        enum_ty: HOLDER_TYPE,
        variant_index: VariantIndex::new(0),
        discriminant: 0,
        payload: vec![expr(HirExprKind::Local(PAYLOAD))],
    });
    let receiver = expr(HirExprKind::SelfExpr);
    expr(HirExprKind::Assign(HirAssignExpr {
        target: HirLValue::Field {
            receiver: Box::new(receiver),
            index: FieldIndex::new(FIELD_INDEX),
            origin: HOLDER_TYPE,
            bytes: Default::default(),
        },
        value: Box::new(constructor),
    }))
}

fn statement(value: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(value), Span::dummy())
}

fn clean_after(stmts: Vec<HirStmt>) -> bool {
    let function = HirFunction {
        body: HirBlock::new(stmts, Span::dummy()),
        ..Default::default()
    };
    let program = HirProgram::new();
    let ownership = OwnershipFacts::build(&program);
    clean_move_in_locals(&function, &ownership, &NoPremises).contains(&PAYLOAD)
}

#[test]
fn test_clean_move_ins_keeps_a_temp_moved_once_into_an_enum_stored_in_a_field() {
    assert!(clean_after(vec![
        fresh_payload(),
        statement(store_into_the_field()),
    ]));
}

#[test]
fn test_clean_move_ins_refuses_a_temp_an_enum_stored_in_a_field_takes_twice() {
    assert!(!clean_after(vec![
        fresh_payload(),
        statement(store_into_the_field()),
        statement(store_into_the_field()),
    ]));
}

#[test]
fn test_clean_move_ins_refuses_a_temp_read_after_an_enum_took_it() {
    let read_again = expr(HirExprKind::Local(PAYLOAD));
    assert!(!clean_after(vec![
        fresh_payload(),
        statement(store_into_the_field()),
        statement(read_again),
    ]));
}

#[test]
fn test_clean_move_ins_refuses_a_temp_an_enum_outside_a_slot_takes() {
    let constructor = expr(HirExprKind::EnumCtor {
        enum_ty: HOLDER_TYPE,
        variant_index: VariantIndex::new(0),
        discriminant: 0,
        payload: vec![expr(HirExprKind::Local(PAYLOAD))],
    });
    assert!(!clean_after(vec![fresh_payload(), statement(constructor)]));
}
