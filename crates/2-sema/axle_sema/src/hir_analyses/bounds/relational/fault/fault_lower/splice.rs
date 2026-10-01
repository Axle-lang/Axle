//! Splicing + binding recognition for conditional-fault elision: the stateless
//! helpers that graft a bounded read's happy path into a call site and reduce an
//! actual to the binding it names. Kept apart from the guard-threading walk in
//! [`super`] — these carry no state and are shared with the invalidation module.

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{FunctionId, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};

use crate::hir_analyses::relational::fault_lower::Binding;
use crate::hir_analyses::relational::grow::MethodTable;

/// Substitute `self ↦ recv`, `Param(p) ↦ args[p]` throughout `e`.
pub(super) fn substitute(e: &mut HirExpr, recv: &HirExpr, args: &[HirExpr]) {
    struct S<'a> {
        recv: &'a HirExpr,
        args: &'a [HirExpr],
    }
    impl HirVisitMut for S<'_> {
        fn visit_expr(&mut self, e: &mut HirExpr) {
            let replacement = if matches!(&e.kind, HirExprKind::SelfExpr) {
                Some(self.recv.clone())
            } else if let HirExprKind::Param(p) = &e.kind {
                if p.0 == 0 {
                    Some(self.recv.clone())
                } else {
                    self.args.get(p.0 as usize).cloned()
                }
            } else {
                None
            };
            if let Some(r) = replacement {
                *e = r;
            } else {
                walk_hir_expr_mut(self, e);
            }
        }
    }
    let mut s = S { recv, args };
    s.visit_expr(e);
}

/// The direct `FunctionId` a call resolves to (a grafted stdlib helper), or
/// `None` for a virtual `Method` / indirect target — the accessor tables are
/// keyed by the monomorphised `FunctionId`, which is what `Function` carries.
pub(super) fn call_fid(c: &HirCallExpr, table: &MethodTable) -> Option<FunctionId> {
    if let HirCallTarget::Function(fid) = &c.target {
        Some(*fid)
    } else if let HirCallTarget::Method { class, method } = &c.target {
        table.get(&(*class, *method)).copied()
    } else {
        None
    }
}

/// The binding `e` names directly (`Local`/`Param`), if any.
pub(super) fn binding(e: &HirExpr) -> Option<Binding> {
    if let HirExprKind::Local(id) = &e.kind {
        Some(Binding::Local(id.0))
    } else if let HirExprKind::Param(id) = &e.kind {
        Some(Binding::Param(id.0))
    } else {
        None
    }
}

/// The binding an index actual reduces to — a bare binding, or a binding under
/// exactly one cast (`i as TP`). A nested cast is rejected (returns `None`): its
/// inner conversion could change the value before the width gate can reason
/// about it, so it is never dischargeable.
pub(super) fn idx_binding(e: &HirExpr) -> Option<Binding> {
    if let Some(b) = binding(e) {
        Some(b)
    } else if let HirExprKind::Cast(c) = &e.kind {
        binding(&c.expr)
    } else {
        None
    }
}
