//! HIR nodes built by hand, shared by the unit tests of each step of the
//! lowering. A test of what a whole program becomes reads [`super::test_programs`].

use axle_diagnostics::Span;
use axle_hir_core::ids::{CleanupSetId, FunctionId, HirNodeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{
    HirAssignExpr, HirAwait, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue,
    UnwindEdge,
};
use axle_hir::stmt::{HirStmt, HirStmtKind};

pub(super) fn sp() -> Span {
    Span::new(0, 1)
}

pub(super) fn node() -> HirNodeId {
    HirNodeId::new(0)
}

pub(super) fn expr(kind: HirExprKind, ty: HirType) -> HirExpr {
    HirExpr::new(node(), sp(), ty, kind)
}

pub(super) fn int_expr(value: i128) -> HirExpr {
    expr(HirExprKind::IntLiteral(value), HirType::I32)
}

pub(super) fn bool_expr(value: bool) -> HirExpr {
    expr(HirExprKind::BoolLiteral(value), HirType::Bool)
}

/// A call to function number `callee` with `args`, typed `ty`.
pub(super) fn call_expr(callee: u32, args: Vec<HirExpr>, ty: HirType) -> HirExpr {
    let call = HirCallExpr {
        target: HirCallTarget::Function(FunctionId::new(callee)),
        args,
        callee_span: sp(),
        effect: Default::default(),
    };
    expr(HirExprKind::Call(call), ty)
}

/// `g()` typed as the `Future<i32>` an `await` consumes.
pub(super) fn future_call(callee: u32) -> HirExpr {
    call_expr(callee, Vec::new(), HirType::Future(Box::new(HirType::I32)))
}

pub(super) fn await_of(future: HirExpr) -> HirExpr {
    await_carrying(future, UnwindEdge::default())
}

/// An `await` whose node carries `unwind`, as `drop_insertion` stamps it.
pub(super) fn await_carrying(future: HirExpr, unwind: UnwindEdge) -> HirExpr {
    let wait = HirAwait {
        future: Box::new(future),
        unwind,
    };
    expr(HirExprKind::Await(wait), HirType::I32)
}

/// An unwind edge with one cleanup to replay.
pub(super) fn one_cleanup() -> UnwindEdge {
    let mut unwind = UnwindEdge::default();
    unwind.set(
        vec![HirStmt::new(HirStmtKind::Break, sp())],
        CleanupSetId::UNSHAREABLE,
    );
    unwind
}

pub(super) fn assign(target: HirLValue, value: HirExpr) -> HirExpr {
    let store = HirAssignExpr {
        target,
        value: Box::new(value),
    };
    expr(HirExprKind::Assign(store), HirType::Unit)
}

pub(super) fn expr_stmt(e: HirExpr) -> HirStmt {
    HirStmt::new(HirStmtKind::Expression(e), sp())
}
