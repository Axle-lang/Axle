//! `NodeBuilder` — the shared fresh-HIR-node maker.
//!
//! Any carrier that owns a [`NodeIdAllocator`] (a sema lowering context, a
//! post-lowering transform) mints expressions by repeating
//! `HirExpr::new(self.ids.fresh(), span, ty, kind)` at every site. This
//! extension trait replaces that with one shared [`Self::build_expr`] /
//! [`Self::build_error`]: implement the single [`Self::node_ids`] accessor
//! and the makers come for free, so a dropped `fresh()` can't leave a node
//! with a stale id.
//!
//! Lives in `axle_hir` (L1) rather than in a back-end: it is a pure
//! HIR-construction helper, usable by any HIR producer (sema today).
//!
//! `HirStmt` carries no node id (`HirStmt::new(kind, span)` needs no
//! allocator), so statement construction stays a plain call — there is
//! nothing to centralise there.

use crate::{HirExpr, HirExprKind, HirType, NodeIdAllocator};
use axle_diagnostics::Span;

/// Mint fresh HIR expression nodes from a carrier that owns the id
/// allocator. Implementors supply only [`Self::node_ids`]; the maker
/// methods are shared defaults.
pub trait NodeBuilder {
    /// The carrier's node-id allocator — the single source of fresh ids.
    fn node_ids(&mut self) -> &mut NodeIdAllocator;

    /// A fresh expression node: `HirExpr::new(fresh_id, span, ty, kind)`.
    fn build_expr(&mut self, span: Span, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(self.node_ids().fresh(), span, ty, kind)
    }

    /// A fresh error-recovery node carrying a real span and type but the
    /// `HirExprKind::Error` payload — the maker the lowering context uses
    /// when a sub-expression failed to lower but analysis must continue.
    fn build_error(&mut self, span: Span, ty: HirType) -> HirExpr {
        HirExpr::error(self.node_ids().fresh(), span, ty)
    }
}
