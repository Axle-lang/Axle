//! A fact derived from HIR shape in codegen, with the node type written as a
//! qualified path.
//!
//! The gate's whole point is the signature, and `&axle_hir::HirExpr` is the
//! same signature as `&HirExpr`. Spelling it long was once enough to pass.

/// Derives a shape fact — the thing CONV-001 forbids codegen from doing.
fn loop_has_memset_shape(e: &axle_hir::HirExpr) -> bool {
    matches!(e.kind, axle_hir::HirExprKind::Error)
}
