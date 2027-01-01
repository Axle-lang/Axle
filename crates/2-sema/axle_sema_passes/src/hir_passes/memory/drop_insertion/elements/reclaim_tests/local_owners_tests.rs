//! The proof asked of a local array: its own body is walked, and nothing else.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirFieldExpr};
use axle_hir::program::{HirFunction, HirLocal, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_facts::ownership::clean_move_ins::clean_move_in_locals;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::{
    LocalElementOwners, LocalProofInputs,
};
use crate::hir_passes::memory::drop_insertion::elements::lent_array_params::LentArrayParams;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
    CalleeReturns, TraitDispatch,
};

use super::{
    array_of, big, expr, fresh_object, index, int, new_array, slot_of, sp, statement, store,
};

/// The array of every body here.
const ARR: LocalId = LocalId::new(0);
/// How many numbers a row of an array of arrays has.
const ROW_LEN: i128 = 4;

fn arr() -> HirExpr {
    expr(array_of(big()), HirExprKind::Local(ARR))
}

/// `arr[slot]`, read as a `ty`.
fn slot(slot: i128, ty: HirType) -> HirExpr {
    index(arr(), int(slot), ty)
}

/// `arr[slot] = value;`
fn store_in(slot: i128, value: HirExpr) -> HirStmt {
    store(slot_of(arr(), int(slot)), value)
}

/// `arr[0].f`, a field of type `ty`.
fn field_of_an_object(ty: HirType) -> HirExpr {
    let object = Box::new(slot(0, big()));
    let field = HirFieldExpr::new(object, FieldIndex::new(0), TypeId::new(1));
    expr(ty, HirExprKind::Field(field))
}

fn numbers() -> HirType {
    array_of(HirType::I32)
}

fn body(stmts: Vec<HirStmt>) -> HirFunction {
    HirFunction {
        name: "f".to_string(),
        body: HirBlock::new(stmts, sp()),
        locals: vec![HirLocal {
            id: ARR,
            name: "arr".to_string(),
            ty: array_of(big()),
            span: sp(),
            ..Default::default()
        }],
        span: sp(),
        ..Default::default()
    }
}

/// Whether a store into `arr` may release the object it displaces, among the `seeds` the
/// teardown proof cleared. No callee is proven.
fn owned_among(seeds: HashSet<LocalId>, stmts: Vec<HirStmt>) -> bool {
    let function = body(stmts);
    let ownership = OwnershipFacts::build(&HirProgram::new());
    let callees = CalleeReturns {
        facts: &ownership,
        proven: &[],
        dispatch: &TraitDispatch::default(),
    };
    let clean_temps = clean_move_in_locals(&function, &ownership, &callees);
    let inputs = LocalProofInputs {
        callees,
        lent_arrays: &LentArrayParams::default(),
        clean_temps: &clean_temps,
    };
    LocalElementOwners::of(&function, &seeds, inputs).owns(ARR)
}

fn owned(stmts: Vec<HirStmt>) -> bool {
    owned_among(HashSet::from([ARR]), stmts)
}

/// Stores of new objects are the shape the reclaim is for: every slot is written, none
/// is read.
#[test]
fn test_element_reclaim_store_only_body_is_reclaimable() {
    assert!(owned(vec![
        store_in(0, fresh_object()),
        store_in(1, fresh_object()),
    ]));
}

/// The rows refine the teardown proof's seeds and never add one.
#[test]
fn test_element_reclaim_unseeded_body_owns_nothing() {
    let stores = vec![store_in(0, fresh_object())];
    assert!(!owned_among(HashSet::new(), stores));
}

/// An element read is a second name for one object, which a later store would dangle.
#[test]
fn test_element_reclaim_element_read_disqualifies() {
    assert!(!owned(vec![
        store_in(0, fresh_object()),
        statement(slot(0, big())),
    ]));
}

/// A number read from a slot's object is a copy, not a second name.
#[test]
fn test_element_reclaim_scalar_projection_is_reclaimable() {
    assert!(owned(vec![
        store_in(0, fresh_object()),
        statement(field_of_an_object(HirType::I64)),
    ]));
}

/// A field that names storage hands out a view of the object, which the release would
/// dangle.
#[test]
fn test_element_reclaim_storage_projection_disqualifies() {
    assert!(!owned(vec![
        store_in(0, fresh_object()),
        statement(field_of_an_object(numbers())),
    ]));
}

/// What another name holds may be an alias.
#[test]
fn test_element_reclaim_alias_value_disqualifies() {
    let held_elsewhere = expr(big(), HirExprKind::Local(LocalId::new(9)));
    assert!(!owned(vec![store_in(0, held_elsewhere)]));
}

/// A number written and read through the rows two slots hold: each use spends the row
/// inside one expression, so the slot keeps its one name.
#[test]
fn test_element_reclaim_scalar_through_a_slot_buffer_is_reclaimable() {
    let write = store(slot_of(slot(1, numbers()), int(2)), int(0));
    let read = index(slot(0, numbers()), int(1), HirType::I32);
    assert!(owned(vec![
        store_in(0, new_array(HirType::I32, ROW_LEN)),
        write,
        statement(read),
    ]));
}

/// A row read whole has a second name.
#[test]
fn test_element_reclaim_slot_buffer_read_whole_disqualifies() {
    assert!(!owned(vec![
        store_in(0, new_array(HirType::I32, ROW_LEN)),
        statement(slot(0, numbers())),
    ]));
}

#[test]
fn test_element_reclaim_dropped_slot_is_reclaimable() {
    let drop_it = HirStmt::new(HirStmtKind::Free(slot(0, big())), sp());
    assert!(owned(vec![store_in(0, fresh_object()), drop_it]));
}
