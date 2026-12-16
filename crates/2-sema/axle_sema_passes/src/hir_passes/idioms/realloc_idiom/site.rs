//! Which blocks are candidates for the grow, and where their verdict is filed.
//!
//! Entry: a block. Exit: the node of the first array allocation in a block that
//! also releases an array, the only shape a hand-written grow can take.

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::verdict::ArrayElementCleanup;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

/// The node of the allocation a verdict about `block` is filed under, when the
/// block both allocates an array and releases one.
pub(crate) fn candidate_allocation(block: &HirBlock) -> Option<HirNodeId> {
    let releases = block
        .stmts
        .iter()
        .any(|st| matches!(st.kind, HirStmtKind::FreeArray { .. }));
    if !releases {
        return None;
    }
    block
        .stmts
        .iter()
        .find_map(allocation_expr)
        .map(|alloc| alloc.id)
}

/// The array allocation a statement performs, whichever way it binds the
/// result — a store into a place or a fresh binding.
pub(crate) fn allocation_expr(st: &HirStmt) -> Option<&HirExpr> {
    let value = match &st.kind {
        HirStmtKind::Expression(e) => match &e.kind {
            HirExprKind::Assign(a) => a.value.as_ref(),
            _ => return None,
        },
        HirStmtKind::VariableDecl(d) => d.init.as_ref()?,
        _ => return None,
    };
    matches!(value.kind, HirExprKind::NewArray(_)).then_some(value)
}

/// The array allocation a statement performs, mutably — the same shape
/// [`allocation_expr`] reads.
pub(crate) fn allocation_expr_mut(st: &mut HirStmt) -> Option<&mut HirExpr> {
    let value = match &mut st.kind {
        HirStmtKind::Expression(e) => match &mut e.kind {
            HirExprKind::Assign(a) => a.value.as_mut(),
            _ => return None,
        },
        HirStmtKind::VariableDecl(d) => d.init.as_mut()?,
        _ => return None,
    };
    matches!(value.kind, HirExprKind::NewArray(_)).then_some(value)
}

/// Whether the block releases an array whose elements are torn down one by one.
pub(crate) fn releases_with_element_cleanup(block: &HirBlock) -> bool {
    block.stmts.iter().any(|st| {
        matches!(
            &st.kind,
            HirStmtKind::FreeArray { element_cleanup, .. }
                if !matches!(element_cleanup, ArrayElementCleanup::None)
        )
    })
}
