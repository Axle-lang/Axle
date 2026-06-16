//! Borrow-escape check (**E0513**).
//!
//! A `borrowed` / `mut` reference is a **second-class** reference: it
//! is valid only for the duration of the call that lent it. The flow
//! lattice tracks consume / use-after-free *within* a function but,
//! deliberately, does no region inference — so a borrow that is
//! *returned* or *stored into a field* would outlive the owner with no
//! diagnostic — the dangling-borrow hole.
//!
//! This check closes that hole without lifetimes by forbidding the
//! escape positions outright: only `own` and `Shared<T>` may outlive
//! the call. A borrow that needs to escape must be received as one of
//! those instead.
//!
//! Entry invariant: the HIR is built and ownership-annotated.
//! Exit invariant: every escape of a reference-typed `borrowed`/`mut`
//! binding to a location that outlives the call — `return <borrow>`, or
//! a store into a field / array element / through a pointer
//! (`obj.f = b`, `arr[i] = b`, `*p = b`) — has surfaced E0513. (`spawn`
//! capture is the same class of escape but is rejected upstream as
//! E0509.)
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
use axle_hir::{
    HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind, HirType, PlaceRef,
};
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
    /// `LocalId.0` → name for locals directly aliasing a borrow, via
    /// either the `let r = p;` initialiser or a later `r = p;`
    /// assignment; a `r = <non-borrow>;` clears the alias. Grown as
    /// declarations and assignments are walked in source order, which
    /// guarantees an alias is seen before any escape that uses it.
    borrow_locals: HashMap<u32, String>,
    errors: &'a mut Vec<SemanticError>,
}

impl BorrowEscapeVisitor<'_> {
    /// `Some(name)` when `expr` *is* a tracked borrow binding directly
    /// (a bare `Param`/`Local` reference). A value read out of the
    /// borrow (`p.field`, `p.method()`, `p as T`) is NOT a binding —
    /// copying a value out of a borrow is always legal.
    fn borrow_name(&self, place: PlaceRef) -> Option<&str> {
        match place {
            PlaceRef::Param(id) => self.borrow_params.get(&id.0).map(String::as_str),
            PlaceRef::Local(id) => self.borrow_locals.get(&id.0).map(String::as_str),
            _ => None,
        }
    }

    /// Push E0513 when `expr` is a tracked borrow binding escaping
    /// through `via` (the escape position, phrased for the diagnostic).
    fn flag_if_borrow(&mut self, expr: &HirExpr, via: &'static str) {
        if let Some(name) = expr.as_place().and_then(|p| self.borrow_name(p)) {
            self.errors
                .push(SemanticError::borrow_escapes_owner(name, via, expr.span));
        }
    }
}

/// The escape phrasing for an assignment target that outlives the call,
/// or `None` for a target that does not (a bare `Local`/`Param` rebind
/// stays inside the frame, so storing a borrow there cannot dangle).
fn escape_via(target: &HirLValue) -> Option<&'static str> {
    match target {
        HirLValue::Field { .. } => Some("stored in a field"),
        HirLValue::Index { .. } => Some("stored in an array element"),
        HirLValue::Deref(_) => Some("stored through a pointer"),
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => None,
    }
}

impl HirVisit for BorrowEscapeVisitor<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            // `let r = p;` — a local that directly aliases a borrow
            // binding joins the tracked set, so escaping `r` is caught.
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = &decl.init {
                    if let Some(name) = init.as_place().and_then(|p| self.borrow_name(p)) {
                        let name = name.to_string();
                        self.borrow_locals.insert(decl.local.0, name);
                    }
                }
            }
            // `return <borrow>` — the borrow outlives the call.
            HirStmtKind::Return(Some(e)) => self.flag_if_borrow(e, "returned"),
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // `obj.field = <borrow>` / `arr[i] = <borrow>` / `*p = <borrow>`
        // — storing the borrow into a location that outlives the call
        // persists it past the owner's lifetime. (`spawn f(<borrow>)` is
        // a sibling escape, but it is already rejected upstream as E0509
        // by `dispatch::concurrency::check_spawn_borrow_capture`, so it
        // is not re-checked here. Throwing a borrow would escape via the
        // unwind path, but exceptions are not first-class values that a
        // `borrowed` parameter can hold today, so that position is
        // unreachable in surface syntax.)
        if let HirExprKind::Assign(a) = &expr.kind {
            if let Some(via) = escape_via(&a.target) {
                self.flag_if_borrow(&a.value, via);
            }
            // `r = p;` — an assignment (alongside the `let r = p`
            // initialiser) of a tracked borrow into a bare local aliases
            // the borrow, so escaping `r` afterwards is caught. The dual
            // `r = <non-borrow>;` clears any stale alias so a freshly
            // re-bound `r` reads as an ordinary owned local, not a borrow.
            if let HirLValue::Local(id) = &a.target {
                let aliased = a
                    .value
                    .as_place()
                    .and_then(|p| self.borrow_name(p))
                    .map(str::to_owned);
                match aliased {
                    Some(name) => {
                        self.borrow_locals.insert(id.0, name);
                    }
                    None => {
                        self.borrow_locals.remove(&id.0);
                    }
                }
            }
        }
        // `obj.f += <borrow>` / `arr[i] += <borrow>` / `*p += <borrow>`
        // — a compound assignment is a read-modify-write that stores
        // the combined value back into a location outliving the call,
        // so the borrow on the right-hand side escapes exactly as in the
        // plain-assign case. A compound into a bare local stays in-frame
        // (`escape_via` returns `None`) and never establishes a clean
        // alias, so no alias-tracking is needed here.
        if let HirExprKind::Compound(c) = &expr.kind {
            if let Some(via) = escape_via(&c.target) {
                self.flag_if_borrow(&c.value, via);
            }
        }
        walk_hir_expr(self, expr);
    }
}
