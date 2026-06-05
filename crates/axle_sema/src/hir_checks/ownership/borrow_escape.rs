//! Borrow-escape check (**E0513**).
//!
//! A `borrowed` / `mut` reference is a **second-class** reference: it
//! is valid only for the duration of the call that lent it. The flow
//! lattice tracks consume / use-after-free *within* a function but,
//! deliberately, does no region inference — so a borrow that is
//! *returned* or *stored into a field* would outlive the owner with no
//! diagnostic (the dangling-borrow hole, audit T-1 / soundness-001).
//!
//! This check closes that hole without lifetimes by forbidding the
//! escape positions outright: only `own` and `Shared<T>` may outlive
//! the call. A borrow that needs to escape must be received as one of
//! those instead.
//!
//! Entry invariant: the HIR is built and ownership-annotated.
//! Exit invariant: every `return <borrow>` / `field = <borrow>` of a
//! reference-typed `borrowed`/`mut` binding has surfaced E0513.
//!
//! Two deliberate exemptions keep the rule non-breaking:
//! - **The receiver `self` is never a borrow binding here.** Returning
//!   `this` for method chaining (the builder pattern, pervasive in the
//!   stdlib) is sound — the caller owns the receiver and gets back a
//!   reference to its own live object.
//! - **Only reference-typed borrows are tracked.** A `borrowed i32`
//!   (or any primitive / `TypeParam` / `string`) is passed by value;
//!   returning or storing it copies the value, never a dangling
//!   pointer.

use crate::error::SemanticError;
use axle_common::OwnershipKind;
use axle_hir::naming::SELF_PARAM_NAME;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind, HirType};
use std::collections::HashMap;

/// Run the borrow-escape check on one user function.
pub(crate) fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    // Reference-typed `borrowed`/`mut` params (the receiver `self`
    // exempted). Empty → no borrow can escape, nothing to walk.
    let mut borrow_params: HashMap<u32, String> = HashMap::new();
    for p in &f.params {
        let is_borrow = matches!(
            p.ownership,
            OwnershipKind::Borrowed | OwnershipKind::Mutable
        );
        if is_borrow && p.name != SELF_PARAM_NAME && is_escapable_ref(&p.ty) {
            borrow_params.insert(p.id.0, p.name.clone());
        }
    }
    if borrow_params.is_empty() {
        return;
    }

    let mut visitor = BorrowEscapeVisitor {
        borrow_params,
        borrow_locals: HashMap::new(),
        errors,
    };
    axle_hir::visitor::walk_hir_block(&mut visitor, &f.body);
}

/// A type whose value carries a borrowable pointer — escaping it can
/// dangle. Primitives, `string`, `TypeParam`, raw `ptr<T>` (already
/// `unsafe`-gated), tuples, ranges, and SIMD vectors are passed by
/// value and are excluded.
fn is_escapable_ref(ty: &HirType) -> bool {
    match ty {
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::ArenaRef(_, _)
        | HirType::User(_) => true,
        // A nullable reference is still a reference once non-null.
        HirType::Nullable(inner) => is_escapable_ref(inner),
        _ => false,
    }
}

struct BorrowEscapeVisitor<'a> {
    /// `ParamId.0` → name for every tracked borrow parameter.
    borrow_params: HashMap<u32, String>,
    /// `LocalId.0` → name for locals directly aliasing a borrow
    /// (`let r = p;`), grown as declarations are walked. Source order
    /// guarantees a declaration is seen before any escape that uses it.
    borrow_locals: HashMap<u32, String>,
    errors: &'a mut Vec<SemanticError>,
}

impl BorrowEscapeVisitor<'_> {
    /// `Some(name)` when `expr` *is* a tracked borrow binding directly
    /// (a bare `Param`/`Local` reference). A value read out of the
    /// borrow (`p.field`, `p.method()`, `p as T`) is NOT a binding —
    /// copying a value out of a borrow is always legal.
    fn borrow_name(&self, expr: &HirExpr) -> Option<&str> {
        match &expr.kind {
            HirExprKind::Param(id) => self.borrow_params.get(&id.0).map(String::as_str),
            HirExprKind::Local(id) => self.borrow_locals.get(&id.0).map(String::as_str),
            _ => None,
        }
    }
}

impl HirVisit for BorrowEscapeVisitor<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            // `let r = p;` — a local that directly aliases a borrow
            // binding joins the tracked set, so escaping `r` is caught.
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = &decl.init {
                    if let Some(name) = self.borrow_name(init) {
                        let name = name.to_string();
                        self.borrow_locals.insert(decl.local.0, name);
                    }
                }
            }
            // `return <borrow>` — the borrow outlives the call.
            HirStmtKind::Return(Some(e)) => {
                if let Some(name) = self.borrow_name(e) {
                    self.errors.push(SemanticError::borrow_escapes_owner(
                        name, "returned", e.span,
                    ));
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // `obj.field = <borrow>` — storing the borrow into a field
        // persists it past the call.
        if let HirExprKind::Assign(a) = &expr.kind {
            if matches!(a.target, HirLValue::Field { .. }) {
                if let Some(name) = self.borrow_name(&a.value) {
                    self.errors.push(SemanticError::borrow_escapes_owner(
                        name,
                        "stored in a field",
                        a.value.span,
                    ));
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}
