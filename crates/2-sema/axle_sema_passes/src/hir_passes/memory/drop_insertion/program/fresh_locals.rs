//! The locals that hold a proven value at every `return`, found by walking a
//! body: the half of the returns-fresh analysis that follows a name from its
//! declaration through the stores that rewrite it.
//!
//! Entry invariant: a [`PathCtx`] whose `fresh_locals` is empty. Exit: after
//! [`FreshLocals::settle`], `fresh_locals` holds a local only when its
//! initialiser and every plain store to it prove, and never one a pointer may
//! store through.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::ReturnedStorage;

use axle_hir::expr::HirExpr;
use axle_hir::query::record_binding_write;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::path_verdict::PathCtx;

/// Collects the locals that hold a proven value at every `return`:
/// `let a = new i64[4];`, `let b = make();`, `let c = a;` never written again,
/// and a local whose every later write is a plain store of a proven value
/// (`a = new Node(2);`, `a = b;` over a proven `b`). A `let` with no value holds a null
/// until its first store, so only its stores count.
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

    /// Records what `decl` starts with, when the caller could come to own it alone.
    fn note_declaration(&mut self, decl: &HirVariableDecl) {
        if self.ctx.parked.contains(decl.local) {
            return;
        }
        let is_rewritten = self.ctx.written.contains(&decl.local);
        let starts_with = match &decl.init {
            Some(init) => self.ctx.storage_of(init),
            None if is_rewritten => ReturnedStorage::FreshAlloc,
            None => ReturnedStorage::Unproven,
        };
        if !starts_with.caller_solely_owns() {
            return;
        }
        match is_rewritten {
            true => self.declared.insert(decl.local, starts_with),
            false => self.ctx.fresh_locals.insert(decl.local, starts_with),
        };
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
/// A name (`a = b;`) is judged like the initialiser `let a = b;`: both names
/// reach one storage, and an exit that hands `a` out keeps it, whichever name
/// holds its release. A value that reads `local` (`a = a.next;`) is refused, since
/// the new value is part of the old one, unless the value is a new object that
/// takes the old one in ([`moves_itself_into_a_new_object`]).
fn store_storage(value: &HirExpr, local: LocalId, ctx: &PathCtx<'_>) -> ReturnedStorage {
    let leaf = value.peel_transparent();
    let reads_itself = value.local_reads().contains(&local);
    if reads_itself && !moves_itself_into_a_new_object(leaf, local, ctx) {
        return ReturnedStorage::Unproven;
    }
    ctx.storage_of(value)
}

/// `true` when `allocation` builds a new object and every read of `local` in it
/// is a bare argument its constructor consumes: `head = new Cell(t, head)`.
///
/// The old value then belongs to the new object, reachable only through it, and
/// the binding is dead once the constructor returns, so the store leaves `local`
/// holding one object nothing else names. A read anywhere else (`new Cell(t,
/// head.next)`, `new Cell(head.t, head)`) keeps the refusal.
fn moves_itself_into_a_new_object(allocation: &HirExpr, local: LocalId, ctx: &PathCtx<'_>) -> bool {
    let arguments = ctx.callees.facts.allocation_ctor_args(allocation);
    let mut takes_it = false;
    for argument in arguments {
        let reads_it = argument.value.local_reads().contains(&local);
        match (reads_it, argument.consumes_local(local)) {
            (false, _) => {}
            (true, true) => takes_it = true,
            (true, false) => return false,
        }
    }
    takes_it
}

impl HirVisit for FreshLocals<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.note_declaration(decl);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr.stored_into_local() {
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
