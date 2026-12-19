//! Hand-built HIR for the nullability tests: the smallest bodies that pose one
//! question each. Paired with the front-end samples of `param_nullability`,
//! since a hand-built body only proves agreement with this module's own model.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::{GlobalId, HirNodeId, LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::FillElision;

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use super::value_needs::Needs;

/// The element count of the repeat a fixture allocates.
const REPEAT_COUNT: i128 = 8;

/// Needs naming exactly these locals and parameters.
pub(super) fn all_of(locals: &[u32], params: &[u32]) -> Needs {
    Needs::AllOf {
        locals: locals.iter().copied().map(LocalId::new).collect(),
        params: params.iter().copied().map(ParamId::new).collect(),
    }
}

pub(super) fn expr(kind: HirExprKind) -> HirExpr {
    HirExpr::new(HirNodeId::new(0), Span::new(0, 1), HirType::I64, kind)
}

pub(super) fn stmt(kind: HirStmtKind) -> HirStmt {
    HirStmt::new(kind, Span::new(0, 1))
}

pub(super) fn body(stmts: Vec<HirStmt>) -> HirBlock {
    HirBlock::new(stmts, Span::new(0, 1))
}

pub(super) fn read(id: u32) -> HirExpr {
    expr(HirExprKind::Local(LocalId::new(id)))
}

pub(super) fn null() -> HirExpr {
    expr(HirExprKind::NullLiteral)
}

pub(super) fn global() -> HirExpr {
    expr(HirExprKind::Global(GlobalId::new(0)))
}

/// A fresh array allocation, the producer a frame vouches for outright.
pub(super) fn fresh() -> HirExpr {
    expr(HirExprKind::ArrayRepeat {
        value: Box::new(expr(HirExprKind::IntLiteral(0))),
        count: Box::new(expr(HirExprKind::IntLiteral(REPEAT_COUNT))),
        fill_elision: FillElision::Written,
        strategy: Default::default(),
        fill_byte: None,
        headered: false,
        count_proof: Default::default(),
        data_init: Default::default(),
    })
}

pub(super) fn declare(id: u32, init: HirExpr) -> HirStmt {
    stmt(HirStmtKind::VariableDecl(HirVariableDecl {
        local: LocalId::new(id),
        name: format!("l{id}"),
        ty: HirType::I64,
        init: Some(init),
        mutability: Mutability::Mutable,
    }))
}

pub(super) fn assign(id: u32, value: HirExpr) -> HirStmt {
    stmt(HirStmtKind::Expression(expr(HirExprKind::Assign(
        HirAssignExpr {
            target: HirLValue::Local(LocalId::new(id)),
            value: Box::new(value),
        },
    ))))
}

pub(super) fn param(id: u32) -> HirExpr {
    expr(HirExprKind::Param(ParamId::new(id)))
}
