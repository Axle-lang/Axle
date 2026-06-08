//! [`Walker`] helper operations shared by the statement dispatcher
//! ([`super::handle_stmt`]) and the per-binding emitter
//! ([`super::emit_dec`]): scope-exit dec emission (function exit, loop
//! exit), loop-body scope tracking, the stack-dtor / array-element
//! classification hooks, and the return-value temp minter.
//!
//! These are the cleanup-mechanics of the pass; the block-walk driver
//! and the owning-type predicates stay in [`super`].

use std::collections::HashSet;

use super::{collectors::collect_locals, Walker};
use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, HirStmtRewrite, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, HirType, HirVariableDecl,
    LocalId, TypeId,
};

impl Walker<'_> {
    pub(super) fn fresh_id(&mut self) -> HirNodeId {
        self.ids.fresh()
    }

    /// Emit decs for every shared binding in scope, LIFO, skipping
    /// any that the exit expression still reads — decrementing a
    /// binding the caller is about to read would free its storage
    /// while it's still live.
    pub(super) fn emit_exit_decs(
        &mut self,
        out: &mut Vec<HirStmt>,
        skip: &HashSet<LocalId>,
        span: Span,
    ) {
        let to_dec: Vec<LocalId> = self
            .scopes
            .iter()
            .rev()
            .flat_map(|s| s.iter().rev().copied())
            .filter(|id| !skip.contains(id))
            .collect();
        for local in to_dec {
            let dec = self.mk_dec_stmt(local, span);
            out.push(dec);
        }
    }

    /// Build (without emitting) the scope-exit cleanups for every owning
    /// binding currently in scope, in LIFO drop order — the exact list
    /// `emit_exit_decs` would push on a `Return`/`Throw`, with no skips.
    /// Used to snapshot the owned-local cleanups active at a call site so
    /// codegen's post-call unwind edge can re-run them when an exception
    /// propagates out of the frame (FINDING-003 / B-S2). Each call mints
    /// fresh node ids, so two call sites get independent statement copies.
    fn active_unwind_decs(&mut self, span: Span) -> Vec<HirStmt> {
        let to_dec: Vec<LocalId> = self
            .scopes
            .iter()
            .rev()
            .flat_map(|s| s.iter().rev().copied())
            .collect();
        to_dec
            .into_iter()
            .map(|local| self.mk_dec_stmt(local, span))
            .collect()
    }

    /// Stamp every `Call` expression reachable in `expr` (same owned-local
    /// scope) with the cleanups active here, keyed by the call's
    /// `HirNodeId`. Codegen's synthesized post-call unwind edge re-emits
    /// them when the call throws and the exception leaves the frame with
    /// no enclosing try-scope. A call with nothing to clean up is left
    /// unstamped (codegen's existing propagation already suffices).
    ///
    /// Conservative on nesting: a call buried inside a *block expression*
    /// is stamped with this outer scope, missing any binding that block
    /// introduced — that under-cleans (a possible leak on that rare path)
    /// but never double-frees, since the unwind edge only ever re-emits
    /// what is stamped here, never what the normal HIR decs already ran.
    pub(super) fn stamp_throwing_calls(&mut self, expr: &HirExpr, span: Span) {
        let mut collector = CallIdCollector { ids: Vec::new() };
        collector.visit_expr(expr);
        for id in collector.ids {
            if self.unwind_stamps.contains_key(&id) {
                continue;
            }
            let decs = self.active_unwind_decs(span);
            if !decs.is_empty() {
                self.unwind_stamps.insert(id, decs);
            }
        }
    }

    /// Walk a loop body : push the current scope depth so any
    /// `Break` / `Continue` inside the body knows where the loop
    /// frame starts, then walk normally. The pop runs even if the
    /// walk short-circuits because each loop kind owns its own
    /// `walk_loop_body` call.
    pub(super) fn walk_loop_body(&mut self, body: &mut HirBlock) {
        self.loop_scope_depth.push(self.scopes.len());
        self.rewrite_block(body);
        self.loop_scope_depth.pop();
    }

    /// Emit decs for every binding registered inside the enclosing
    /// loop body before a `Break` / `Continue` branches out. The
    /// floor is the scope depth recorded by `walk_loop_body` at
    /// loop entry ; bindings declared in outer scopes are released
    /// by their own scope's fall-through or by the function-exit
    /// chain on `Return` / `Throw`.
    pub(super) fn emit_loop_exit_decs(&mut self, out: &mut Vec<HirStmt>, span: Span) {
        let Some(&floor) = self.loop_scope_depth.last() else {
            return;
        };
        let to_dec: Vec<LocalId> = self
            .scopes
            .iter()
            .enumerate()
            .filter(|(idx, _)| *idx >= floor)
            .rev()
            .flat_map(|(_, s)| s.iter().rev().copied())
            .collect();
        for local in to_dec {
            let dec = self.mk_dec_stmt(local, span);
            out.push(dec);
        }
    }

    /// Returns the class `TypeId` if `decl.init` is a `StackAlloc`
    /// of a class that owns a user destructor. The cleanup pass
    /// pairs that binding with a `HirStmtKind::StackDtor` so the
    /// dtor runs before the frame pops — without this hook the
    /// dtor would never fire for stack-promoted objects.
    pub(super) fn stack_alloc_class_with_dtor(
        &self,
        decl: &axle_hir::HirVariableDecl,
    ) -> Option<TypeId> {
        let init = decl.init.as_ref()?;
        let HirExprKind::StackAlloc(alloc) = &init.kind else {
            return None;
        };
        if self.destructors.contains_key(&alloc.ty) {
            Some(alloc.ty)
        } else {
            None
        }
    }

    /// Per-slot cleanup for a local `T[]`'s element type, resolved
    /// against this walker's destructor registry via the shared
    /// [`axle_hir::ArrayElementCleanup::classify`].
    pub(super) fn classify_array_element(&self, elem: &HirType) -> axle_hir::ArrayElementCleanup {
        axle_hir::ArrayElementCleanup::classify(elem, |class| self.destructors.contains_key(&class))
    }

    /// Mint a fresh local of type `ty`, registering it for append to the
    /// function's `locals`. Used to hoist a return value before the
    /// scope-exit frees (F3).
    pub(super) fn fresh_local(&mut self, ty: HirType, span: Span) -> LocalId {
        let id = LocalId::new(self.next_local_id);
        self.next_local_id += 1;
        self.new_locals.push(axle_hir::HirLocal {
            id,
            name: format!("__ret{}", id.0),
            ty: ty.clone(),
            span,
            ..Default::default()
        });
        // Keep the type table in sync so a later emit that looks the
        // temp up resolves its type.
        self.local_tys.push((id, ty));
        id
    }

    /// Mint a fresh temp of `init`'s type and return its id together with
    /// a `VariableDecl` statement binding the temp to `init`. The temp's
    /// name is assigned once, by [`Self::fresh_local`]; the decl reuses it
    /// rather than re-spelling the `__ret{n}` convention. Shared by the
    /// `Return` POD-hoist ([`super::handle_stmt`]) and the block-result
    /// hoist ([`super::Walker::rewrite_block`]).
    pub(super) fn hoist_into_temp(&mut self, init: HirExpr, span: Span) -> (LocalId, HirStmt) {
        let ty = init.ty.clone();
        let tmp = self.fresh_local(ty.clone(), span);
        let name = self
            .new_locals
            .last()
            .map(|l| l.name.clone())
            .unwrap_or_default();
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: tmp,
                name,
                ty,
                init: Some(init),
                mutability: axle_common::Mutability::Mutable,
            }),
            span,
        );
        (tmp, decl)
    }

    /// `true` when `expr` reads at least one owning binding currently
    /// registered for cleanup — i.e. freeing the scope before the read
    /// would invalidate it. Drives the return-value hoist decision.
    pub(super) fn reads_owning_binding(&self, expr: &HirExpr) -> bool {
        let read = collect_locals(expr);
        self.scopes.iter().flatten().any(|id| read.contains(id))
    }

    /// `true` when `init` is a `Call` to a function that provably returns
    /// a freshly-allocated owned object (`returns_owned_fresh`). Gates the
    /// `Call`-init `DropOwnedObject` registration: a callee returning an
    /// alias (`return this` builder chaining, a returned parameter) is
    /// `false`, so its binding is never registered — registering it would
    /// double-free the shared backing (or `libc::free` a stack-promoted
    /// receiver).
    pub(super) fn call_returns_fresh_owned(&self, init: Option<&HirExpr>) -> bool {
        let Some(init) = init else {
            return false;
        };
        let HirExprKind::Call(call) = &init.kind else {
            return false;
        };
        let fid = crate::hir_passes::escape::resolve_call_fid(&call.target, self.method_fids);
        fid.is_some_and(|f| {
            self.returns_owned_fresh
                .get(f as usize)
                .is_some_and(|&fresh| fresh)
        })
    }
}

/// Collect the `HirNodeId` of every `Call` expression in a subtree.
/// Used by [`Walker::stamp_throwing_calls`] to key the per-call-site
/// unwind-cleanup snapshots. Descends through every expression node
/// (including block / lambda children) — over-collection is harmless:
/// an extra stamp is read only on a throwing call's unwind edge, and
/// at worst carries an outer-scope cleanup list (a leak, never a
/// double-free; see `stamp_throwing_calls`).
struct CallIdCollector {
    ids: Vec<HirNodeId>,
}

impl HirVisit for CallIdCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(expr.kind, HirExprKind::Call(_)) {
            self.ids.push(expr.id);
        }
        walk_hir_expr(self, expr);
    }
}
