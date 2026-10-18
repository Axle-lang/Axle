//! Splicing + binding recognition for conditional-fault elision: the stateless
//! helpers that graft a bounded read's happy path into a call site and reduce an
//! actual to the binding it names. Kept apart from the guard-threading walk in
//! `lower` — these carry no state and are shared with the invalidation module.

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirExpr, HirExprKind};

use super::lower::Binding;

/// Substitute `self ↦ recv`, `Param(p) ↦ args[p]` throughout `e`. `args` is the
/// call's full argument list, receiver first, so `Param(0)` lands on `recv`.
pub(crate) fn substitute(e: &mut HirExpr, recv: &HirExpr, args: &[HirExpr]) {
    let mut actuals = Actuals { recv, args };
    actuals.visit_expr(e);
}

/// The call-site expressions that stand in for an accessor's `self` and
/// parameters.
struct Actuals<'a> {
    recv: &'a HirExpr,
    args: &'a [HirExpr],
}

impl Actuals<'_> {
    /// The actual an accessor-body leaf stands for, if it is `self` or a
    /// parameter the call supplies.
    fn actual_for(&self, kind: &HirExprKind) -> Option<&HirExpr> {
        match kind {
            HirExprKind::SelfExpr => Some(self.recv),
            HirExprKind::Param(param) => self.args.get(param.0 as usize),
            _ => None,
        }
    }
}

impl HirVisitMut for Actuals<'_> {
    fn visit_expr(&mut self, e: &mut HirExpr) {
        match self.actual_for(&e.kind) {
            Some(actual) => *e = actual.clone(),
            None => walk_hir_expr_mut(self, e),
        }
    }
}

/// The binding `e` names directly (`Local`/`Param`), if any.
///
/// A `SelfExpr` is deliberately **not** a `Binding`: the guard path keys a
/// receiver on a `Local` or a `Param` — the container a guard names is one the
/// caller bound or was handed. A method's own `self` reads as a `SelfExpr`, so a
/// same-class `self.get(i)` under `i < self.size()` matches neither the direct
/// nor the interprocedural guard and stays the checked call: a missed elision,
/// never a wrong one.
pub(super) fn binding(e: &HirExpr) -> Option<Binding> {
    match &e.kind {
        HirExprKind::Local(id) => Some(Binding::Local(*id)),
        HirExprKind::Param(id) => Some(Binding::Param(*id)),
        _ => None,
    }
}

/// The binding an index actual reduces to — a bare binding, or a binding under
/// exactly one cast (`i as TP`). A nested cast is rejected (returns `None`): its
/// inner conversion could change the value before the width gate can reason
/// about it, so it is never dischargeable.
pub(super) fn idx_binding(e: &HirExpr) -> Option<Binding> {
    match &e.kind {
        HirExprKind::Cast(cast) => binding(&cast.expr),
        _ => binding(e),
    }
}
