//! `NodeBuilder` — the post-lowering twin of `hir_builder::ctx::LowerCtx`'s
//! node makers. A transform that mints HIR expressions repeats
//! `HirExpr::new(self.ids.fresh(), span, ty, kind)` at every site and
//! usually wraps it in a private `fresh` / `node` helper. This extension
//! trait gives any carrier that owns a `NodeIdAllocator` the one shared
//! `build_expr` (and `build_error`) instead — implement the single
//! [`NodeBuilder::node_ids`] accessor and the makers come for free.
//!
//! `HirStmt` carries no node id (`HirStmt::new(kind, span)` needs no
//! allocator), so statement construction stays a plain call — there is
//! nothing to centralise there.

use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType, NodeIdAllocator};

/// Mint fresh HIR expression nodes from a carrier that owns the id
/// allocator. Implementors supply only [`Self::node_ids`]; the maker
/// methods are shared defaults.
pub(crate) trait NodeBuilder {
    /// The carrier's node-id allocator — the single source of fresh ids.
    fn node_ids(&mut self) -> &mut NodeIdAllocator;

    /// A fresh expression node: `HirExpr::new(fresh_id, span, ty, kind)`.
    fn build_expr(&mut self, span: Span, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(self.node_ids().fresh(), span, ty, kind)
    }
}
