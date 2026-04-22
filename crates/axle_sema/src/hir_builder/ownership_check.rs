//! HIR-based ownership diagnostics (E0280 / E0281).
//!
//! Replaces the AST-walking `analyzer::pass5_ownership::move_analysis`
//! and `borrow_check` (audit V4 §18 Phase G.3). Runs after HIR
//! construction over each `HirFunction` in `HirProgram`:
//!
//! - **E0280 / move analysis**: `own<T>` parameters may be consumed
//!   at most once. We count `HirExprKind::Param(id)` references and
//!   `HirLValue::Param(id)` reads inside the body; if the count for
//!   any `Owned` param is > 1, emit E0280.
//!
//! - **E0281 / borrow check**: `mut<T>` parameters must actually be
//!   mutated in the body (otherwise the `mut<>` qualifier is
//!   misleading). We scan for assignments / compound / inc-dec
//!   whose `HirLValue::Param(id)` matches. Absence → E0281.
//!
//! Audit v5 Phase J / §17: the two passes used to open-code ~280
//! lines of exhaustive `match` cascades over every `HirStmtKind` /
//! `HirExprKind`. Each is now a 20-line `HirVisit` implementation
//! that overrides only the arms that matter and delegates recursion
//! to `walk_hir_*`.

use crate::error::{ErrorCode, SemanticError};
use axle_ast::OwnershipKind;
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram};
use std::collections::{HashMap, HashSet};

/// Entry point — called by `build_with_ctx` after the HIR is built.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        check_owned_params(f, errors);
        check_mut_params(f, errors);
    }
}

// ── E0280: own<T> consumed more than once ──────────────────────────────────

fn check_owned_params(f: &HirFunction, errors: &mut Vec<SemanticError>) {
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
            errors.push(SemanticError::new(
                ErrorCode::E0280,
                format!(
                    "own<{name}> parameter '{name}' used {uses} times; \
                     ownership may only be consumed once",
                    name = p.name,
                    uses = uses,
                ),
                p.span,
            ));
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

// ── E0281: mut<T> declared but never mutated ──────────────────────────────

fn check_mut_params(f: &HirFunction, errors: &mut Vec<SemanticError>) {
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
            errors.push(SemanticError::new(
                ErrorCode::E0281,
                format!(
                    "mut<> parameter '{name}' is never mutated; drop the 'mut<>' qualifier",
                    name = p.name,
                ),
                p.span,
            ));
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
            if let HirLValue::Param(id) = lv {
                self.mutated.insert(id.0);
            }
        }
        walk_hir_expr(self, expr);
    }
}
