//! Pre-walk collectors for drop-insertion.
//!
//! Scope-exit cleanup must know, *before* the rewrite walk, three facts
//! about each local so it can decide which scope-exit release to emit
//! (and which to skip to avoid a double-free):
//!
//! - [`collect_locals`] — every local an exit value reads (so a
//!   returned binding is not freed under it).
//! - [`collect_transition_consumed`] — locals consumed by an `own ↔
//!   Shared<T>` transition (the transition lowering frees them itself).
//! - [`collect_moved_out`] — locals moved out of the scope (passed as a
//!   call argument, stored into a field, or spawned) whose new owner
//!   frees them.
//!
//! Each is a small `HirVisit` pass over the function body.

use crate::hir_passes::escape::{
    callee_retains_arg, resolve_call_fid, CalleeOwnershipMap, MethodFidMap,
};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId};
use std::collections::HashSet;

/// Collect every `LocalId` referenced (read) anywhere inside `expr`.
pub(super) fn collect_locals(expr: &HirExpr) -> HashSet<LocalId> {
    let mut v = LocalCollector::default();
    v.visit_expr(expr);
    v.locals
}

/// Collect every local that is the direct operand of an `own ↔
/// Shared<T>` transition (`ShareOwned` / `TryUnwrapShared`). The
/// transition lowering frees / drops that operand itself, so the
/// cleanup walker must skip its scope-exit release to avoid a
/// double-free.
pub(super) fn collect_transition_consumed(body: &HirBlock) -> HashSet<LocalId> {
    let mut v = TransitionConsumedCollector::default();
    v.visit_block(body);
    v.consumed
}

/// Collect every local that is *moved out* of its scope — passed to an
/// `own` parameter of a call, stored into a field / array slot / through
/// a pointer, or spawned. Its new owner is responsible for freeing it, so
/// a `Shared.try_unwrap` recovery, a heap array buffer, or a `Call`-init
/// owned object in this set must be skipped by the scope-exit drop to
/// avoid a double-free.
///
/// Move vs borrow is read off the callee's parameter ownership
/// (`callee_ownership` / `method_fids`): an argument to an **`own`** param
/// is a move; to a **borrowed** param or method receiver it is not — so a
/// `let m = make(); m.use();` binding stays freeable here. An unknown
/// callee (constructor / builtin / lambda / import — no param list) is
/// conservatively treated as a move, which at worst leaks (memory-safe).
pub(super) fn collect_moved_out(
    body: &HirBlock,
    callee_ownership: &CalleeOwnershipMap,
    method_fids: &MethodFidMap,
) -> HashSet<LocalId> {
    let mut v = MovedOutCollector {
        moved: HashSet::new(),
        callee_ownership,
        method_fids,
    };
    v.visit_block(body);
    v.moved
}

/// Collect every local released by an explicit `free(local)` statement.
/// `handle_stmt` does not consume `HirStmtKind::Free`, so a binding the
/// user frees by hand must be skipped by the scope-exit array drop —
/// registering it too would double-free.
pub(super) fn collect_explicit_freed(body: &HirBlock) -> HashSet<LocalId> {
    let mut v = ExplicitFreeCollector::default();
    v.visit_block(body);
    v.freed
}

#[derive(Default)]
struct LocalCollector {
    locals: HashSet<LocalId>,
}

impl HirVisit for LocalCollector {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = expr.kind {
            self.locals.insert(id);
        }
    }
}

#[derive(Default)]
struct TransitionConsumedCollector {
    consumed: HashSet<LocalId>,
}

impl HirVisit for TransitionConsumedCollector {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        if let HirExprKind::ShareOwned(inner) | HirExprKind::TryUnwrapShared(inner) = &expr.kind {
            if let HirExprKind::Local(id) = inner.kind {
                self.consumed.insert(id);
            }
        }
    }
}

#[derive(Default)]
struct ExplicitFreeCollector {
    freed: HashSet<LocalId>,
}

impl HirVisit for ExplicitFreeCollector {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Free(e) = &stmt.kind {
            if let HirExprKind::Local(id) = e.kind {
                self.freed.insert(id);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

struct MovedOutCollector<'a> {
    moved: HashSet<LocalId>,
    callee_ownership: &'a CalleeOwnershipMap,
    method_fids: &'a MethodFidMap,
}

impl HirVisit for MovedOutCollector<'_> {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Call(c) => {
                // An argument is moved only when the callee keeps it (an
                // `own` param); a borrowed param / method receiver does not
                // move it. The resolution is shared with the escape passes.
                let fid = resolve_call_fid(&c.target, self.method_fids);
                for (i, a) in c.args.iter().enumerate() {
                    if let HirExprKind::Local(id) = a.kind {
                        if callee_retains_arg(fid, i, self.callee_ownership) {
                            self.moved.insert(id);
                        }
                    }
                }
            }
            HirExprKind::Spawn(inner) => {
                if let HirExprKind::Local(id) = inner.kind {
                    self.moved.insert(id);
                }
            }
            // A local stored into a place that outlives the binding — a
            // field, an array slot, or through a pointer — is moved into
            // that location's owner. The escape pass keeps such a value
            // heap-resident (`escape::arena::escape::handle_assign` marks
            // the same `Field` / `Index` / `Deref` targets), so the
            // destination owns it; a scope-exit free here too would
            // double-free.
            HirExprKind::Assign(a)
                if matches!(
                    a.target,
                    HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_)
                ) =>
            {
                if let HirExprKind::Local(id) = a.value.kind {
                    self.moved.insert(id);
                }
            }
            _ => {}
        }
    }
}
