//! The proof asked of a field: every body of the program is walked.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::naming::Visibility;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AccessBytes, FillElision, HirAllocStrategy};

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr, HirLValue};
use axle_hir::program::{HirField, HirFunction, HirProgram, HirTypeDef};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_facts::ownership::clean_move_ins::CleanMoveIns;
use axle_sema_facts::ownership::provenance::NoPremises;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_passes::memory::caller_reach::FieldWriters;
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::{
    ElementProofInputs, FieldElementOwners,
};
use crate::hir_passes::memory::drop_insertion::elements::lent_array_params::LentArrayParams;
use crate::hir_passes::memory::drop_insertion::elements::owned_array_producers::OwnedArrayProducers;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::TraitDispatch;

use super::{
    array_of, big, expr, fresh_object, index, int, new_array, slot_of, sp, statement, store,
};

/// The one field of `Holder`.
const CELLS: FieldIndex = FieldIndex::new(0);
/// How many slots the arrays of `cells` have.
const CELL_COUNT: i128 = 8;

/// `class name extends base { pub cells : Big[]; }`
fn class_with_cells(program: &mut HirProgram, name: &str, base: Option<TypeId>) -> TypeId {
    program.push_type(HirTypeDef::Class {
        name: name.to_string(),
        base,
        traits: Vec::new(),
        fields: vec![HirField {
            name: "cells".to_string(),
            ty: array_of(big()),
            span: sp(),
            visibility: Visibility::Public,
        }],
        methods: Vec::new(),
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span: sp(),
        facts: Default::default(),
    })
}

fn self_expr() -> Box<HirExpr> {
    Box::new(expr(HirType::Unit, HirExprKind::SelfExpr))
}

/// `self.cells`
fn cells(class: TypeId) -> HirExpr {
    let field = HirFieldExpr::new(self_expr(), CELLS, class);
    expr(array_of(big()), HirExprKind::Field(field))
}

/// `self.cells[0] = new Big();`
fn store_an_object(class: TypeId) -> HirStmt {
    store(slot_of(cells(class), int(0)), fresh_object())
}

/// `self.cells = array;`
fn store_the_array(class: TypeId, array: HirExpr) -> HirStmt {
    let target = HirLValue::Field {
        receiver: self_expr(),
        index: CELLS,
        origin: class,
        bytes: AccessBytes::default(),
    };
    store(target, array)
}

/// `self.cells = new Big[CELL_COUNT]; self.cells[0] = new Big();`
fn fill(class: TypeId) -> HirFunction {
    method(vec![
        store_the_array(class, new_array(big(), CELL_COUNT)),
        store_an_object(class),
    ])
}

fn method(stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        name: "Holder::fill".to_string(),
        body: HirBlock::new(stmts, sp()),
        span: sp(),
        ..Default::default()
    }
}

/// Whether a store into a slot of `class.cells` may release the object it displaces.
fn cells_are_owned(program: &HirProgram, class: TypeId) -> bool {
    let ownership = OwnershipFacts::build(program);
    let inputs = ElementProofInputs {
        program,
        ownership: &ownership,
        returns_fresh: &[],
        dispatch: &TraitDispatch::default(),
        owned_arrays: &OwnedArrayProducers::default(),
        lent_arrays: &LentArrayParams::default(),
        clean_move_ins: &CleanMoveIns::of(program, &ownership, &NoPremises),
        writers: &FieldWriters::of(program, &ownership),
    };
    let destructors = HashSet::from([TypeId::new(1)]);
    FieldElementOwners::of(inputs, &destructors).owns_field(class, CELLS)
}

/// Whether `Holder.cells` keeps its element release beside a method that runs `stmt`.
fn owned_beside(stmt: impl FnOnce(TypeId) -> HirStmt) -> bool {
    let mut program = HirProgram::new();
    let class = class_with_cells(&mut program, "Holder", None);
    program.push_function(fill(class));
    program.push_function(method(vec![stmt(class)]));
    cells_are_owned(&program, class)
}

/// `drop self.cells[idx];`
fn drop_slot(class: TypeId, idx: HirExpr) -> HirStmt {
    let slot = index(cells(class), idx, big());
    HirStmt::new(HirStmtKind::Free(slot), sp())
}

/// A field whose array is allocated once and whose slots are only written is the field
/// half of the claim.
#[test]
fn test_field_element_owners_buffer_then_stores_is_owned() {
    let mut program = HirProgram::new();
    let class = class_with_cells(&mut program, "Holder", None);
    program.push_function(fill(class));
    assert!(cells_are_owned(&program, class));
}

/// The array read anywhere in the program keeps the field out: an object it names may
/// outlive the store that would release it.
#[test]
fn test_field_element_owners_element_read_disqualifies() {
    assert!(!owned_beside(|class| statement(cells(class))));
}

/// An array whose slots alias each other (`Big[8](v)`) is refused even though it is an
/// allocation: a release per slot would free one object eight times.
#[test]
fn test_field_element_owners_aliasing_buffer_disqualifies() {
    let one_object_everywhere = expr(
        array_of(big()),
        HirExprKind::ArrayRepeat {
            value: Box::new(fresh_object()),
            count: Box::new(int(CELL_COUNT)),
            fill_elision: FillElision::Written,
            strategy: HirAllocStrategy::default(),
            fill_byte: None,
            headered: true,
            count_proof: Default::default(),
            data_init: Default::default(),
        },
    );
    let mut program = HirProgram::new();
    let class = class_with_cells(&mut program, "Holder", None);
    program.push_function(method(vec![
        store_the_array(class, one_object_everywhere),
        store_an_object(class),
    ]));
    assert!(!cells_are_owned(&program, class));
}

/// A field a subclass inherits is proved once, under the base that declares it.
#[test]
fn test_field_element_owners_inherited_field_is_proved_under_its_base() {
    let mut program = HirProgram::new();
    let base = class_with_cells(&mut program, "Holder", None);
    let derived = class_with_cells(&mut program, "Derived", Some(base));
    program.push_function(fill(base));
    assert!(cells_are_owned(&program, base));
    assert!(!cells_are_owned(&program, derived));
}

/// A hand `drop` releases one object and empties its slot: it reads no element out, so
/// the walk still owes the others theirs.
#[test]
fn test_field_element_owners_dropped_slot_keeps_the_field() {
    let named = expr(HirType::I64, HirExprKind::Local(LocalId::new(3)));
    for idx in [int(0), named] {
        assert!(owned_beside(|class| drop_slot(class, idx)));
    }
}

/// The slot of a computed index is not emptied after the `drop`, so the walk would
/// release the object again.
#[test]
fn test_field_element_owners_dropped_slot_at_a_computed_index_disqualifies() {
    let indices = expr(array_of(big()), HirExprKind::Local(LocalId::new(4)));
    let computed = index(indices, int(0), HirType::I64);
    assert!(!owned_beside(|class| drop_slot(class, computed)));
}
