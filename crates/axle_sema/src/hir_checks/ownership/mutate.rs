//! **E0281** `mut<T>` parameter declared but never mutated.
//!
//! Walks the function body for assignments / compound-assigns /
//! inc-dec whose target is a `HirLValue::Param(id)`. Any `mut<T>`
//! parameter whose id never appears as such surfaces as E0281.

use crate::error::SemanticError;
use crate::hir_builder::util::root_binding::{root_binding_of_lvalue, RootBinding};
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirFunction};
use std::collections::HashSet;

/// Walk one function body and emit E0281 for every `mut<T>`
/// parameter whose binding is never on the LHS of a write.
pub(super) fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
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
        if let Some(lv) = expr.lvalue_write_target() {
            // E0281 is parameter-only; ignore root bindings that
            // bottom out on a `Local`.
            if let Some(RootBinding::Param(root)) = root_binding_of_lvalue(lv) {
                self.mutated.insert(root);
            }
        }
        walk_hir_expr(self, expr);
    }
}
