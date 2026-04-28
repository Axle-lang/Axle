//! **E0280** `own<T>` parameter consumed more than once.
//!
//! Counter-based check: walk the function body, count every reference
//! to a `Param(id)` whose declaration carried `OwnershipKind::Owned`.
//! Counts > 1 fire E0280.
//!
//! ## Known limitations (audit P.1)
//!
//! The counter is **branch-blind**. `if (c) { consume(p); } else
//! { consume(p); }` resolves to count = 2 even though only one of
//! the two branches actually fires at runtime. The walker has no
//! way to discount the disjoint paths, so it surfaces a false
//! positive on this exact pattern. The audit notes this as P.1.
//!
//! The flow-sensitive tracker in [`super::flow`] (CFG-aware,
//! `meet`-at-join) handles this correctly via the `MaybeConsumed`
//! lattice meet rule, but it is gated behind
//! `--check-flow-ownership` (audit W1.2) until its loop fixpoint
//! lands. Until then, conditional-consume is silently accepted
//! by the counter check; once flow is enabled by default this
//! file goes away.
//!
//! Vague 4 of the rearchitecture (cf. `AXLE_REARCHITECTURE.md` §3.7,
//! P-18 / F-18) replaces this counting heuristic with that
//! flow-sensitive lattice tracker.

use crate::error::SemanticError;
use axle_common::OwnershipKind;
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirLValue};
use std::collections::HashMap;

/// Walk one function body and emit E0280 for every `own<T>` parameter
/// referenced more than once.
pub fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    let owned: Vec<_> = f
        .params
        .iter()
        .filter(|p| p.ownership == OwnershipKind::Owned)
        .collect();
    if owned.is_empty() {
        return;
    }
    let mut counter = ParamCounter::default();
    counter.visit_block(&f.body);

    for p in owned {
        let uses = counter.counts.get(&p.id.0).copied().unwrap_or(0);
        if uses > 1 {
            errors.push(SemanticError::own_param_multi_use(&p.name, uses, p.span));
        }
    }
}

#[derive(Default)]
struct ParamCounter {
    counts: HashMap<u32, usize>,
}

impl HirVisit for ParamCounter {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Param(id) = &expr.kind {
            *self.counts.entry(id.0).or_insert(0) += 1;
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Param(id) = lvalue {
            *self.counts.entry(id.0).or_insert(0) += 1;
        }
        walk_hir_lvalue(self, lvalue);
    }
}
