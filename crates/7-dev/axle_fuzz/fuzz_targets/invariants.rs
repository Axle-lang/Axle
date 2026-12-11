//! Post-sema HIR well-formedness oracle shared by the fuzz harnesses
//! (`#[path]`-included, like `common.rs`).
//!
//! When `analyze_with_opts` returns `Ok`, the produced `HirProgram`
//! must satisfy the structural invariants downstream consumers assume:
//!
//! - **I-SEMA-3** — no `HirType::Error` survives on a function
//!   signature, local, or expression node (an `Ok` analysis reported
//!   zero errors, so every placeholder must have been resolved). Scoped to
//!   the bodies codegen emits: a generic class template's body is skipped at
//!   pass 3 (`HirFunction::is_template_body`), and `match type` deliberately
//!   parks an `Error` placeholder on an `unsupported "msg"` arm there —
//!   selecting that arm is the diagnostic, and the placeholder is what makes
//!   an unfolded selection loud instead of emittable. Id uniqueness still
//!   covers those bodies: an id is program-global, and an analysis keyed on
//!   one would otherwise stamp an emitted node through a template's;
//! - **I-SEMA-5** — `HirNodeId`s are unique program-wide (codegen
//!   caches, `SpanIndex`, and the unwind-cleanup stamps key on them).
//!
//! Violations panic with a named invariant so libFuzzer reports them
//! as distinct crashes.

use std::collections::HashSet;

use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;
use axle_hir::visitor::HirVisit;

/// Walk the whole program and panic on the first violated invariant.
pub fn assert_hir_well_formed(hir: &HirProgram) {
    let mut walker = WellFormed {
        seen_ids: HashSet::new(),
        check_error_types: true,
    };
    for f in &hir.functions {
        // The signature halves stay unconditional even on a template body: a
        // template method's annotations carry `TypeParam(i)`, never `Error`.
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
        walker.enter(!f.is_template_body);
        axle_hir::visitor::walk_hir_function(&mut walker, f);
    }
    for lambda in &hir.lambdas {
        walker.enter(true);
        axle_hir::visitor::walk_hir_lambda(&mut walker, lambda);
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
        | HirType::Range(inner) => contains_error_type(inner),
        HirType::ArenaRef(inner, _) => contains_error_type(inner),
        _ => false,
    }
}

struct WellFormed {
    seen_ids: HashSet<u32>,
    /// `false` while walking a body codegen never emits — see the I-SEMA-3
    /// scope in the module docs. Ids are checked either way.
    check_error_types: bool,
}

impl WellFormed {
    /// Begin a body, saying whether its expression types are in I-SEMA-3's
    /// scope. The single writer of the field, so a new walk loop cannot inherit
    /// the previous body's answer by omission.
    fn enter(&mut self, check_error_types: bool) {
        self.check_error_types = check_error_types;
    }
}

impl HirVisit for WellFormed {
    fn visit_expr(&mut self, expr: &HirExpr) {
        assert!(
            self.seen_ids.insert(expr.id.0),
            "I-SEMA-5: duplicate HirNodeId {:?} after Ok analysis",
            expr.id,
        );
        assert!(
            !self.check_error_types || !contains_error_type(&expr.ty),
            "I-SEMA-3: HirType::Error on expression {:?} after Ok analysis",
            expr.id,
        );
        axle_hir::visitor::walk_hir_expr(self, expr);
    }
}
