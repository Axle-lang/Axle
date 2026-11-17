//! The locals that hold a proven value at every `return`, found by walking a
//! body: the half of the returns-fresh analysis that follows a name from its
//! declaration through the stores that rewrite it.
//!
//! Entry invariant: a [`PathCtx`] whose `fresh_locals` is empty. Exit: after
//! [`FreshLocals::settle`], `fresh_locals` holds a local only when its
//! initialiser and every plain store to it prove, and never one a pointer may
//! store through.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    collect_local_reads, record_binding_write, HirExpr, HirExprKind, HirLValue, HirStmt,
    HirStmtKind, LocalId, MutationRef,
};

use super::returns_fresh::{path_storage, PathCtx, ReturnedStorage};

/// Collects the locals that hold a proven value at every `return`:
/// `let a = new i64[4];`, `let b = make();`, `let c = a;` never written again,
/// and a local whose every later write is a plain store of a proven value
/// (`a = new Node(2);`).
///
/// A rewritten local is settled once the walk has seen all its writes
/// ([`FreshLocals::settle`]): the verdict is the weakest of its initialiser and
/// each store, and any other write — compound, `++`, address taken — leaves it
/// unproven, since a pointer may store through it.
pub(super) struct FreshLocals<'a, 'b> {
    ctx: &'a mut PathCtx<'b>,
    /// The verdict of the initialiser of each rewritten local.
    declared: HashMap<LocalId, ReturnedStorage>,
    /// The weakest verdict among the plain stores to each local.
    stores: HashMap<LocalId, ReturnedStorage>,
    /// The locals written by something other than a plain store.
    opaque: HashSet<LocalId>,
}

impl<'a, 'b> FreshLocals<'a, 'b> {
    pub(super) fn new(ctx: &'a mut PathCtx<'b>) -> Self {
        Self {
            ctx,
            declared: HashMap::new(),
            stores: HashMap::new(),
            opaque: HashSet::new(),
        }
    }

    /// Records the verdict of `local = value;`.
    fn note_store(&mut self, local: LocalId, value: &HirExpr) {
        let verdict = store_storage(value, local, self.ctx);
        let slot = self
            .stores
            .entry(local)
            .or_insert(ReturnedStorage::FreshAlloc);
        *slot = slot.meet(verdict);
    }

    /// Publishes every rewritten local whose initialiser and stores all prove.
    pub(super) fn settle(self) {
        let Self {
            ctx,
            declared,
            stores,
            opaque,
        } = self;
        for (local, initial) in declared {
            if opaque.contains(&local) {
                continue;
            }
            let stored = stores
                .get(&local)
                .copied()
                .unwrap_or(ReturnedStorage::FreshAlloc);
            let verdict = initial.meet(stored);
            if verdict.caller_solely_owns() {
                ctx.fresh_locals.insert(local, verdict);
            }
        }
    }
}

/// What `local = value;` leaves in `local`.
///
/// A value that is itself a name (`a = b;`, a parameter, a `match` over one) is
/// refused: the store would share storage another binding still releases. A
/// value that reads `local` (`a = a.next;`) is refused too, since the old
/// object is still reachable from the new one.
fn store_storage(value: &HirExpr, local: LocalId, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let leaf = value.peel_transparent();
    let names_storage = matches!(
        &leaf.kind,
        HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::SelfExpr
            | HirExprKind::Match(_)
    );
    if names_storage || collect_local_reads(value).contains(&local) {
        return ReturnedStorage::Unproven;
    }
    path_storage(value, ctx)
}

/// The local and value of a plain `local = value;`, when `expr` is one.
fn plain_store_to_local(expr: &HirExpr) -> Option<(LocalId, &HirExpr)> {
    let Some(MutationRef::Assign(assign)) = expr.as_mutation() else {
        return None;
    };
    match &assign.target {
        HirLValue::Local(local) => Some((*local, assign.value.as_ref())),
        HirLValue::Param(_)
        | HirLValue::Field { .. }
        | HirLValue::Index { .. }
        | HirLValue::Deref(_)
        | HirLValue::Error => None,
    }
}

impl HirVisit for FreshLocals<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = &d.init {
                if !self.ctx.parked.contains(d.local) {
                    let v = path_storage(init, self.ctx);
                    if v.caller_solely_owns() {
                        if self.ctx.written.contains(&d.local) {
                            self.declared.insert(d.local, v);
                        } else {
                            self.ctx.fresh_locals.insert(d.local, v);
                        }
                    }
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match plain_store_to_local(expr) {
            Some((local, value)) => self.note_store(local, value),
            None => {
                // Params are not tracked here; the scratch set only absorbs them.
                let mut params = HashSet::new();
                record_binding_write(expr, &mut self.opaque, &mut params);
            }
        }
        walk_hir_expr(self, expr);
    }
}
