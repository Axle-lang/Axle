//! Shared HIR-walk collectors — the reusable "walk a subtree, gather the
//! locals" helpers that retire per-consumer bespoke `impl HirVisit`
//! structs. A consumer wanting the set of locals a value reads calls
//! [`collect_local_reads`] instead of re-declaring a one-off visitor.
//!
//! Lives in `axle_hir` (L1): a pure HIR walk over `HirExpr` / `HirBlock`,
//! usable by any HIR consumer.

use crate::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use crate::{HirBlock, HirExpr, HirExprKind, HirLValue, LocalId, ParamId};
use std::collections::HashSet;

/// Every `LocalId` that appears as a read (a `Local(id)` expression)
/// anywhere in `expr`'s subtree. Write targets are *not* included — a
/// consumer that also needs assignment lvalues wants a different walk.
pub fn collect_local_reads(expr: &HirExpr) -> HashSet<LocalId> {
    struct Reads(HashSet<LocalId>);
    impl HirVisit for Reads {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Local(id) = expr.kind {
                self.0.insert(id);
            }
            walk_hir_expr(self, expr);
        }
        fn visit_capture_source(&mut self, source: &crate::CaptureSource) {
            // A closure captures its source binding by reading it in the
            // creating frame — count a captured local as a read.
            if let crate::CaptureSource::Local(id) = source {
                self.0.insert(*id);
            }
        }
    }
    let mut r = Reads(HashSet::new());
    r.visit_expr(expr);
    r.0
}

/// Every `LocalId` written (an assignment target whose root resolves to a
/// bare local) anywhere in `block`. A `Field` / `Index` / `Deref` write
/// reaches its root through a receiver the canonical descent visits as a
/// read, so only a direct `Local` write target lands here.
pub fn collect_local_writes(block: &HirBlock) -> HashSet<LocalId> {
    struct Writes(HashSet<LocalId>);
    impl HirVisit for Writes {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let Some(id) = expr.lvalue_write_target().and_then(HirLValue::as_local) {
                self.0.insert(id);
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut w = Writes(HashSet::new());
    walk_hir_block(&mut w, block);
    w.0
}

/// Record into `locals` / `params` any *binding* reassignment or address-of
/// `expr` performs at its own node (`x = …`, `x += …`, `x++`, `&x`). A write
/// *through* a binding (`obj.f = …`, `arr[i] = …`, `*p = …`) leaves the
/// binding's own value intact and is ignored; an address-taken local IS a
/// write, since the pointer may store through it.
///
/// This is the "binding-write" set — DISTINCT from [`collect_local_writes`],
/// which tracks only bare `Local` targets (no params, no `AddrOf`). Keep
/// them apart: a caller wanting the invariance/stability write-set needs the
/// params + address-of; one wanting definite-assignment locals does not.
pub fn record_binding_write(
    expr: &HirExpr,
    locals: &mut HashSet<LocalId>,
    params: &mut HashSet<ParamId>,
) {
    if let Some(target) = expr.lvalue_write_target() {
        match target {
            HirLValue::Local(l) => {
                locals.insert(*l);
            }
            HirLValue::Param(p) => {
                params.insert(*p);
            }
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => {}
        }
    }
    if let HirExprKind::AddrOf(inner) = &expr.kind {
        if let HirExprKind::Local(l) = inner.kind {
            locals.insert(l);
        }
    }
}

/// The `(locals, params)` binding-write set of a whole `block` — one walk
/// applying [`record_binding_write`] at every node. Retires the per-pass
/// bespoke write-collector visitors (cse / licm).
pub fn collect_binding_writes(block: &HirBlock) -> (HashSet<LocalId>, HashSet<ParamId>) {
    struct Writes {
        locals: HashSet<LocalId>,
        params: HashSet<ParamId>,
    }
    impl HirVisit for Writes {
        fn visit_expr(&mut self, expr: &HirExpr) {
            record_binding_write(expr, &mut self.locals, &mut self.params);
            walk_hir_expr(self, expr);
        }
    }
    let mut w = Writes {
        locals: HashSet::new(),
        params: HashSet::new(),
    };
    walk_hir_block(&mut w, block);
    (w.locals, w.params)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HirNodeId, HirType};
    use axle_diagnostics::Span;

    fn expr(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I32, kind)
    }

    #[test]
    fn a_local_leaf_collects_its_id() {
        let e = expr(5, HirExprKind::Local(LocalId::new(5)));
        assert_eq!(collect_local_reads(&e), HashSet::from([LocalId::new(5)]));
    }

    #[test]
    fn a_non_local_leaf_collects_nothing() {
        let lit = expr(1, HirExprKind::IntLiteral(0));
        assert!(collect_local_reads(&lit).is_empty());
    }
}
