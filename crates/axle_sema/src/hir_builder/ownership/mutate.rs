//! **E0281** `mut<T>` parameter declared but never mutated.
//!
//! Walks the function body for assignments / compound-assigns /
//! inc-dec whose target is a `HirLValue::Param(id)`. Any `mut<T>`
//! parameter whose id never appears as such surfaces as E0281.

use crate::error::SemanticError;
use axle_common::OwnershipKind;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirLValue};
use std::collections::HashSet;

/// Walk one function body and emit E0281 for every `mut<T>`
/// parameter whose binding is never on the LHS of a write.
pub fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let muts: Vec<_> = f
        .params
        .iter()
        .filter(|p| p.ownership == OwnershipKind::Mutable)
        .collect();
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
        if let Some(HirLValue::Param(id)) = target {
            self.mutated.insert(id.0);
        }
        walk_hir_expr(self, expr);
    }
}
