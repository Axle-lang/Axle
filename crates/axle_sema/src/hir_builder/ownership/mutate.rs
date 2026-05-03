//! **E0281** `mut<T>` parameter declared but never mutated.
//!
//! Walks the function body for assignments / compound-assigns /
//! inc-dec whose target is a `HirLValue::Param(id)`. Any `mut<T>`
//! parameter whose id never appears as such surfaces as E0281.

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirLValue};
use std::collections::HashSet;

/// Walk one function body and emit E0281 for every `mut<T>`
/// parameter whose binding is never on the LHS of a write.
pub fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let muts: Vec<_> = f.mut_params().collect();
    if muts.is_empty() {
        return;
    }
    let mut tracker = MutationTracker::default();
    tracker.visit_block(&f.body);

    for p in muts {
        if !tracker.mutated.contains(&p.id.0) {
            errors.push(SemanticError::mut_param_never_mutated(&p.name, p.span));
        }
    }
}

#[derive(Default)]
struct MutationTracker {
    mutated: HashSet<u32>,
}

impl HirVisit for MutationTracker {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let target = match &expr.kind {
            HirExprKind::Assign(a) => Some(&a.target),
            HirExprKind::Compound(c) => Some(&c.target),
            HirExprKind::IncDec(d) => Some(&d.target),
            _ => None,
        };
        if let Some(lv) = target {
            if let Some(root) = root_param(lv) {
                self.mutated.insert(root);
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Peel `Field` / `Index` / `Deref` chains down to a root
/// `Param(id)` so that `p.x = …`, `arr[i] = …`, and `*p = …`
/// register the parameter as mutated. Anything that bottoms out
/// on a `Local` / `Error` returns `None` (the local case is not
/// covered by E0281, which is parameter-only).
fn root_param(lv: &HirLValue) -> Option<u32> {
    match lv {
        HirLValue::Param(id) => Some(id.0),
        HirLValue::Local(_) | HirLValue::Error => None,
        HirLValue::Field { receiver, .. } => root_param_in_expr(receiver),
        HirLValue::Index { receiver, .. } => root_param_in_expr(receiver),
        HirLValue::Deref(inner) => root_param_in_expr(inner),
    }
}

fn root_param_in_expr(expr: &HirExpr) -> Option<u32> {
    match &expr.kind {
        HirExprKind::Param(id) => Some(id.0),
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => root_param_in_expr(&f.receiver),
        HirExprKind::Index(i) => root_param_in_expr(&i.receiver),
        HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => root_param_in_expr(inner),
        _ => None,
    }
}
