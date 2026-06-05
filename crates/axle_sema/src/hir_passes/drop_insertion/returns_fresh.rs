//! Per-function "returns a freshly-allocated owned object" analysis.
//!
//! A `let m = make();` binding whose `make()` returns an `own T` heap
//! object is the caller's to free — unless `make` returns an **alias**
//! (`return this;` builder chaining, a returned parameter, a borrow):
//! then `m` shares storage the callee's owner already frees, and a
//! scope-exit teardown of `m` would double-free (or, for a stack-promoted
//! receiver, `libc::free` a stack pointer — a crash).
//!
//! This analysis stamps, per `FunctionId`, whether **every** return path
//! yields a *fresh* owned allocation (a `new T()` the caller now solely
//! owns), so the drop-insertion pass can register the `Call`-inited
//! binding only when that is proven. It is deliberately conservative:
//! anything it cannot prove fresh (a returned `this` / parameter / field,
//! a native body with no visible `new`) classifies as **not** fresh, so
//! the binding is left un-freed (a memory-safe leak) rather than risk a
//! double-free.

use crate::hir_passes::escape::{OriginMap, OriginVariants};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind, HirType};

/// `true` at index `fid.0` when that function provably returns a freshly
/// allocated owned heap object on every return path. Consumed by
/// `handle_stmt` to decide whether a `let m = f()` binding owns its
/// result and must free it at scope exit.
pub(super) fn compute(program: &HirProgram) -> Vec<bool> {
    program
        .functions
        .iter()
        .map(returns_only_fresh_owned)
        .collect()
}

/// `true` when `f`'s declared return is an `own T` heap object and every
/// `return` (plus the body tail) yields a fresh allocation. A function
/// with no return at all (e.g. a `native` declaration) is **not** fresh.
fn returns_only_fresh_owned(f: &HirFunction) -> bool {
    if !matches!(f.return_type, HirType::HeapOwned(_)) {
        return false;
    }
    // `HeapOnly` origins: `lookup_local` answers Some *iff* the local was
    // initialised from a `HeapAlloc` — exactly the "returns a local that
    // is a fresh heap object" case, excluding stack / arena / shared
    // backings (which a returned binding can never legally be anyway).
    let origins = OriginMap::build(&f.body, OriginVariants::HeapOnly);
    let mut v = FreshReturnVisitor {
        origins: &origins,
        all_fresh: true,
        saw_return: false,
    };
    axle_hir::visitor::walk_hir_block(&mut v, &f.body);
    // The function body's own tail expression is a return value too;
    // nested block tails are intermediate values and are not.
    if let Some(tail) = &f.body.result {
        v.saw_return = true;
        if !is_fresh_owned(tail, &origins) {
            v.all_fresh = false;
        }
    }
    v.saw_return && v.all_fresh
}

/// `true` when `e` is a freshly-allocated owned object: a `new T()`
/// (`HeapAlloc`), or a local whose origin is one. A `this` / parameter /
/// field / any other shape is an alias or a derived value — not fresh.
fn is_fresh_owned(e: &HirExpr, origins: &OriginMap) -> bool {
    match &e.kind {
        HirExprKind::HeapAlloc(_) => true,
        HirExprKind::Cast(c) => is_fresh_owned(&c.expr, origins),
        HirExprKind::Local(id) => origins.lookup_local(id.0).is_some(),
        _ => false,
    }
}

struct FreshReturnVisitor<'a> {
    origins: &'a OriginMap,
    all_fresh: bool,
    saw_return: bool,
}

impl HirVisit for FreshReturnVisitor<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.saw_return = true;
            if !is_fresh_owned(e, self.origins) {
                self.all_fresh = false;
            }
        }
        walk_hir_stmt(self, stmt);
    }
}
