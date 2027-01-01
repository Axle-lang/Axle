//! What the two element proofs share in their tests: an object, an array of them, and the
//! expressions that read and write one of its slots.

use axle_common::DataInit;
use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, TypeId};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{AccessBytes, FrameConfinement, HirAllocStrategy};

use axle_hir::expr::{
    HirAllocation, HirAssignExpr, HirExpr, HirExprKind, HirIndexExpr, HirLValue, HirNewArray,
};
use axle_hir::stmt::{HirStmt, HirStmtKind};

mod field_owners_tests;
mod local_owners_tests;

pub(super) fn sp() -> Span {
    Span::new(0, 1)
}

pub(super) fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
}

pub(super) fn big() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
}

/// `elem[]`
pub(super) fn array_of(elem: HirType) -> HirType {
    HirType::Array {
        size: ArraySize::Dynamic,
        elem: Box::new(elem),
    }
}

/// `new elem[count]`
pub(super) fn new_array(elem: HirType, count: i128) -> HirExpr {
    expr(
        array_of(elem.clone()),
        HirExprKind::NewArray(HirNewArray {
            elem,
            count: Box::new(int(count)),
            strategy: HirAllocStrategy::default(),
            count_proof: Box::default(),
            data_init: DataInit::Zeroed,
            supersedes: None,
            confinement: FrameConfinement::default(),
        }),
    )
}

/// `target = value;`
pub(super) fn store(target: HirLValue, value: HirExpr) -> HirStmt {
    let value = Box::new(value);
    let assign = HirAssignExpr { target, value };
    statement(expr(HirType::Unit, HirExprKind::Assign(assign)))
}

/// `receiver[idx]`, as a place to store into.
pub(super) fn slot_of(receiver: HirExpr, idx: HirExpr) -> HirLValue {
    HirLValue::Index {
        receiver: Box::new(receiver),
        idx: Box::new(idx),
        idx_signedness: Default::default(),
        check: Default::default(),
        len_source: Default::default(),
        bytes: AccessBytes::default(),
    }
}

pub(super) fn fresh_object() -> HirExpr {
    expr(
        big(),
        HirExprKind::HeapAlloc(HirAllocation {
            ty: TypeId::new(1),
            args: Vec::new(),
            strategy: HirAllocStrategy::default(),
            ctor: Default::default(),
            escape: Default::default(),
            unwind: Default::default(),
            ctor_fid: None,
        }),
    )
}

pub(super) fn int(value: i128) -> HirExpr {
    expr(HirType::I64, HirExprKind::IntLiteral(value))
}

pub(super) fn index(receiver: HirExpr, idx: HirExpr, ty: HirType) -> HirExpr {
    expr(
        ty,
        HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(receiver),
            idx: Box::new(idx),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: AccessBytes::default(),
        }),
    )
}

pub(super) fn statement(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), sp())
}
