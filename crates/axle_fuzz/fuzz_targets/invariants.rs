//! Post-sema HIR well-formedness oracle shared by the fuzz harnesses
//! (`#[path]`-included, like `common.rs`).
//!
//! When `analyze_with_opts` returns `Ok`, the produced `HirProgram`
//! must satisfy the structural invariants downstream consumers assume:
//!
//! - **I-SEMA-3** — no `HirType::Error` survives on a function
//!   signature, local, or expression node (an `Ok` analysis reported
//!   zero errors, so every placeholder must have been resolved);
//! - **I-SEMA-5** — `HirNodeId`s are unique program-wide (codegen
//!   caches, `SpanIndex`, and the unwind-cleanup stamps key on them).
//!
//! Violations panic with a named invariant so libFuzzer reports them
//! as distinct crashes.

use axle_hir::{HirExpr, HirProgram, HirType, HirVisit};
use std::collections::HashSet;

/// Walk the whole program and panic on the first violated invariant.
pub fn assert_hir_well_formed(hir: &HirProgram) {
    let mut walker = WellFormed {
        seen_ids: HashSet::new(),
    };
    for f in &hir.functions {
        for p in &f.params {
            assert!(
                !contains_error_type(&p.ty),
                "I-SEMA-3: HirType::Error on param `{}` of `{}` after Ok analysis",
                p.name,
                f.name,
            );
        }
        assert!(
            !contains_error_type(&f.return_type),
            "I-SEMA-3: HirType::Error on return type of `{}` after Ok analysis",
            f.name,
        );
        axle_hir::walk_hir_function(&mut walker, f);
    }
    for lambda in &hir.lambdas {
        axle_hir::walk_hir_lambda(&mut walker, lambda);
    }
}

/// `true` when `ty` is or wraps `HirType::Error`.
fn contains_error_type(ty: &HirType) -> bool {
    match ty {
        HirType::Error => true,
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Future(inner)
        | HirType::AsyncFuture(inner)
        | HirType::Range(inner) => contains_error_type(inner),
        HirType::ArenaRef(inner, _) => contains_error_type(inner),
        _ => false,
    }
}

struct WellFormed {
    seen_ids: HashSet<u32>,
}

impl HirVisit for WellFormed {
    fn visit_expr(&mut self, expr: &HirExpr) {
        assert!(
            self.seen_ids.insert(expr.id.0),
            "I-SEMA-5: duplicate HirNodeId {:?} after Ok analysis",
            expr.id,
        );
        assert!(
            !contains_error_type(&expr.ty),
            "I-SEMA-3: HirType::Error on expression {:?} after Ok analysis",
            expr.id,
        );
        axle_hir::walk_hir_expr(self, expr);
    }
}
