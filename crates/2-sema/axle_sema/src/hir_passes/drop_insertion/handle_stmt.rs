//! Per-statement dispatcher for the drop-insertion walker.
//!
//! `handle_stmt` routes each statement to the cleanup it contributes:
//! a `VariableDecl` may register an owning binding (`handle_variable_decl`),
//! a `Return` / `Throw` flushes the current chain skipping bindings the
//! exit value still reads (`handle_return`), control-flow statements
//! recurse into their bodies. Split into its own file because the
//! per-binding ownership reasoning is the densest part of the walker.

use super::collectors::{lvalue_field_key, AssignPairs};
use super::release::{Backed, ReleasePlan};
use super::{collect_exit_escaping_locals, collect_locals, Walker};
use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::visitor::{walk_stmt_rewrite, HirVisit};
use axle_hir::NodeBuilder;
use axle_hir::{HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId};
use std::collections::HashSet;

impl Walker<'_> {
    /// Push a binding onto the innermost cleanup scope, or record a
    /// scope-imbalance diagnostic when the walker drifted from the
    /// block structure (should be unreachable). `pub(super)` so the
    /// per-binding handlers in `handle_decl` register through it.
    pub(super) fn register_cleanup(&mut self, local: LocalId) {
        match self.scopes.last_mut().map(|s| &mut s.entries) {
            Some(scope) => scope.push(local),
            None => self
                .errors
                .push(SemanticError::drop_insertion_scope_imbalance(self.fn_span)),
        }
    }

    /// Collapse every alias a reassignment creates onto the backing it now
    /// reaches, for every `Assign` node in `e` — not only a top-level `a = c`,
    /// but one nested in a compound expression (`(a = c) + d`), an argument
    /// (`f(a = c)`), or a value-position block arm.
    ///
    /// One operation, no per-shape list. `a = c` makes `a` reach `c`'s storage,
    /// so the ledger merges the two names and the release filed against `a`
    /// gives way to `c`'s — a dynamic `T[]` buffer, an owning enum's inline
    /// value, a `Weak<T>` slot, a handle's registry index and a stack object's
    /// destructor all collapse the same way, because they are the same fact.
    /// `a`'s previous backing leaks (memory-safe, inherent to overwriting a
    /// single owner without a reclaim), and `local_reclaim` is what recovers it
    /// where it can be proven safe.
    ///
    /// `Shared<T>` / `Nullable<Shared<T>>` are unaffected: they file no
    /// release, so merging their names moves nothing, and each alias keeps the
    /// dec `refcount_balance` balanced.
    fn defuse_realiased_assigns(&mut self, e: &HirExpr) {
        let mut collector = AssignPairs::default();
        collector.visit_expr(e);
        for (target, src) in collector.pairs {
            if src == target {
                continue;
            }
            let displaced = self
                .releases
                .alias(Backed::Local(target), Backed::Local(src));
            // A binding that stops holding a release also stops owing a
            // scope-exit cleanup — the scope stack is the emission order, and
            // an entry with no filing behind it would emit a second free.
            if let Some(Backed::Local(dropped)) = displaced.superseded {
                self.drop_scope_entry(dropped);
            }
        }
    }

    /// `true` when the block that serial names is still on the stack.
    fn scope_is_open(&self, serial: u32) -> bool {
        self.scopes.iter().any(|s| s.serial == serial)
    }

    /// Register `local`'s cleanup in the block that serial names, rather than
    /// in the innermost one.
    ///
    /// The two callers differ in where the *decision* is taken.
    /// [`Self::register_cleanup`] is called from the declaration, where the
    /// innermost block is the binding's own. This one is called from a field
    /// store that hands an abandoned buffer to a local declared elsewhere — the
    /// release is owed when *that* local's block exits, and nowhere else.
    fn register_cleanup_in(&mut self, local: LocalId, serial: u32) {
        match self.scopes.iter_mut().find(|s| s.serial == serial) {
            Some(scope) => scope.entries.push(local),
            None => self
                .errors
                .push(crate::error::SemanticError::drop_insertion_scope_imbalance(
                    self.fn_span,
                )),
        }
    }

    /// Remove `local` from every open cleanup scope. Called only where the
    /// ledger reports that `local` stopped holding its backing's release, so
    /// the scope stack and the ledger cannot disagree about what will be
    /// emitted.
    pub(super) fn drop_scope_entry(&mut self, local: LocalId) {
        for scope in &mut self.scopes {
            scope.entries.retain(|&l| l != local);
        }
    }

    /// Flush the cleanup chain at a `return`. The returned value is
    /// evaluated *after* the scope-exit frees, so a binding it reads must
    /// either outlive the frees (it aliases the result) or be hoisted into
    /// a temp computed *before* them. Three cases, freeing as much as is
    /// provably safe.
    ///
    /// The block-tail mirror is `walker_ops::hoist_result_past_decs`: same
    /// rules (`is_returnable_pod` ⇒ free every owning binding, since a
    /// scalar copy cannot alias freed storage; else keep the
    /// `collect_exit_escaping_locals` set alive), but applied to the single
    /// block frame rather than the whole scope stack — a `return` flushes
    /// every frame, a fall-through tail flushes only its own.
    fn handle_return(&mut self, expr: Option<HirExpr>, span: Span, out: &mut Vec<HirStmt>) {
        // A throwing call in the returned expression (`return g();`)
        // unwinds the still-live owned locals.
        if let Some(e) = &expr {
            self.stamp_throwing_calls(e, span);
        }
        match expr {
            // POD value reading through a local while owning bindings are
            // live: a scalar copy can't alias freed storage — hoist it, free
            // EVERY owning binding, return the temp. This fires not only for
            // a direct read of an owning binding (`return c.n;`) but also for
            // a read through a local that may *borrow-alias* one
            // (`let p = b.get(); return p.x;`, where `p` shares `b`'s owned
            // field) — a relation this conservative pass does not track, so
            // hoisting the scalar before the frees is the sound default.
            Some(e)
                if e.ty.is_value_primitive()
                    && self.has_owning_binding_in_scope()
                    && (!collect_locals(&e).is_empty() || self.exit_may_read_adopted()) =>
            {
                let ty = e.ty.clone();
                let (tmp, decl) = self.hoist_into_temp(e, span);
                out.push(decl);
                self.emit_exit_decs(out, &HashSet::new(), span);
                let ret = self.build_expr(span, ty, HirExprKind::Local(tmp));
                out.push(HirStmt::new(HirStmtKind::Return(Some(ret)), span));
            }
            Some(e) => {
                // Locals that may alias the value (everything except a
                // scratch passed borrowed into the returned call, which
                // E0513 forbids the callee from handing back).
                let mut escaping = collect_exit_escaping_locals(&e, self.facts);
                // Not a scalar, so the value may carry a pointer read through
                // an adopted `own` parameter — a relation no `LocalId`-keyed
                // test can see. Keep those bindings (see
                // [`Walker::exit_may_read_adopted`]).
                escaping.extend(self.adopted_params.iter().copied());
                if self.reads_freeable_owning_binding(&e, &escaping) {
                    // A freeable scratch hides in the value: hoist the value,
                    // free every owning binding except the ones it aliases,
                    // return the temp.
                    let ty = e.ty.clone();
                    let (tmp, decl) = self.hoist_into_temp(e, span);
                    out.push(decl);
                    self.emit_exit_decs(out, &escaping, span);
                    let ret = self.build_expr(span, ty, HirExprKind::Local(tmp));
                    out.push(HirStmt::new(HirStmtKind::Return(Some(ret)), span));
                } else {
                    // Every read may alias the result: skip it and return the
                    // value directly.
                    let mut referenced = collect_locals(&e);
                    referenced.extend(self.adopted_params.iter().copied());
                    self.emit_exit_decs(out, &referenced, span);
                    out.push(HirStmt::new(HirStmtKind::Return(Some(e)), span));
                }
            }
            None => {
                self.emit_exit_decs(out, &HashSet::new(), span);
                out.push(HirStmt::new(HirStmtKind::Return(None), span));
            }
        }
    }

    /// Prepend the old-value cleanup before an eligible owned-local
    /// reassignment `s = V` (a top-level `Expression` assign to a
    /// `Local` target in the [`Walker::reclaim_locals`] set). The cleanup
    /// is `mk_dec_stmt(s)` — the identical origin-aware shape scope-exit
    /// uses — so the superseded buffer is freed with the same
    /// `DropArray`/`FreeArray`/`DropOwnedObject` its final value gets. It runs
    /// immediately before the store (`out` is flushed in execution order, the
    /// reclaim first).
    ///
    /// Being the single owner is not enough to make the reclaim safe: the
    /// binding may hold a buffer it no longer owns because the author already
    /// released it. `free(s); s = <new>;` reclaims a block that went back to
    /// the allocator on the line before — a double free, and the shape every
    /// hand-rolled `resize()` is written in. So the same
    /// [`Walker::released_elsewhere`] question the scope-exit registration
    /// asks is asked here.
    ///
    /// It is flow-insensitive, and the direction it errs in is the one to
    /// state: a binding freed *anywhere* in the body loses the reclaim at
    /// *every* reassignment, so `s = a; free(s);` written in that order leaks
    /// `a` instead of double-freeing it.
    pub(super) fn reclaim_reassigned_local(
        &mut self,
        e: &HirExpr,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        if let HirExprKind::Assign(a) = &e.kind {
            if let HirLValue::Local(local) = &a.target {
                // The flow-insensitive floor (`reclaim_locals`) OR the
                // flow-sensitive per-store refinement (`reclaim_flow_sites`,
                // keyed by this assignment's id). Either fires one reclaim.
                let eligible =
                    self.reclaim_locals.contains(local) || self.reclaim_flow_sites.contains(&e.id);
                if eligible && !self.released_elsewhere(*local) {
                    let dec = self.mk_dec_stmt(*local, span);
                    out.push(dec);
                }
            }
        }
    }

    /// Hand an abandoned field buffer to the alias that still reaches it.
    ///
    /// `self.f = <new>` makes the field name reach fresh storage, and the
    /// container's destructor will release *that*. The buffer the field held
    /// is abandoned — nothing releases it — unless a local captured it
    /// (`let oldBuf = self.f`, recorded in `field_aliases`). So the container's
    /// filing on the old backing is withdrawn while the field name still
    /// resolves to it, the field is rebound to its new storage, and the
    /// abandoned backing is offered to each alias in turn.
    ///
    /// Offered, not given: only the first alias's claim is granted. Two locals
    /// reading the same field before the store (`let a = self.f; let b = self.f;`)
    /// reach one buffer, and a per-alias promotion list would free it twice.
    ///
    /// Complementary to `field_reclaim`, which reclaims the old value directly
    /// only when it is NOT aliased — so the old buffer is freed by exactly one
    /// of the two, never both.
    fn promote_field_aliases(&mut self, e: &HirExpr) {
        let HirExprKind::Assign(a) = &e.kind else {
            return;
        };
        let Some(key) = lvalue_field_key(&a.target) else {
            return;
        };
        let field = Backed::Field(key.0, key.1);
        let readers = self.field_aliases.remove(&key).unwrap_or_default();
        self.releases.withdraw(&field);
        self.releases.rebind(field);
        for reader in readers.locals {
            // The release belongs to the reader's **own** block, not to the one
            // this store sits in. Offering it to a reader whose block has
            // already closed would emit the free here — for a binding the
            // source no longer names, and on the path where that block never
            // ran, over a slot nothing ever wrote. A closed block declines, and
            // the abandoned buffer leaks instead, which is the side to be wrong
            // on.
            if !self.scope_is_open(reader.scope) {
                continue;
            }
            // An alias that escapes (moved `own` into a callee, returned) is
            // withheld, and its claim comes back refused — its new owner frees
            // the buffer.
            if self
                .releases
                .claim(Backed::Local(reader.local), ReleasePlan::ByType)
                .is_granted()
            {
                self.register_cleanup_in(reader.local, reader.scope);
            }
        }
    }

    pub(super) fn handle_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::VariableDecl(decl) => self.handle_variable_decl(decl, span, out),
            HirStmtKind::Return(expr) => self.handle_return(expr, span, out),
            HirStmtKind::Throw(throw) => {
                // Deliberately more conservative than `handle_return`: the
                // skip-set is EVERY local the thrown value reads, with no
                // scratch-freeable hoist (`reads_freeable_owning_binding`).
                // A `throw makeError(scratch)` therefore keeps `scratch`
                // alive across the throw (a leak on the rare exception path),
                // rather than risk hoisting a binding the exception object may
                // alias. The thrown value is an exception object that escapes
                // the frame, so — unlike a returnable POD — a copy cannot be
                // proven non-aliasing here; keeping the reads alive is the
                // memory-safe default.
                self.stamp_throwing_calls(&throw.value, span);
                let referenced = collect_locals(&throw.value);
                self.emit_exit_decs(out, &referenced, span);
                out.push(HirStmt::new(HirStmtKind::Throw(throw), span));
            }
            HirStmtKind::While(mut s) => {
                // A throwing call in the loop condition (`while (g())`) runs
                // with the owned locals live; snapshot them on its unwind
                // edge, in mirror of the `If` condition, so an exception with
                // no enclosing `try` still releases them (else they leak).
                self.stamp_throwing_calls(&s.condition, span);
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::While(s), span));
            }
            HirStmtKind::DoWhile(mut s) => {
                self.stamp_throwing_calls(&s.condition, span);
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::DoWhile(s), span));
            }
            HirStmtKind::ForLoop(mut s) => {
                // The C-style `for` init binding (`for (let s = …; …)`)
                // shares the body's scope and lives across every
                // iteration, freed once when control leaves the loop.
                // Route it through `handle_stmt` in the *enclosing* frame
                // — not the per-iteration body frame — so its scope-exit
                // cleanup is registered once (emitted after the loop, not
                // re-run each turn). The slot holds exactly one statement.
                if let Some(init) = s.init.take() {
                    let mut init = *init;
                    // Mirror `rewrite_block`'s per-statement pre-pass
                    // (mod.rs): a value-position block in the init
                    // (`for (let n = match k { …owned… }; …; …)`) hosts owning
                    // bindings that `handle_stmt` alone never descends into —
                    // only this pre-walk reaches them and inserts their
                    // scope-exit cleanup. Without it such a binding is never
                    // dropped and leaks (memory-safe). The direction is
                    // add-only: each inner block is rewritten through its own
                    // pushed scope frame, so cleanup fires exactly on the path
                    // the binding is allocated on — no free is emitted in
                    // excess, no double-free.
                    axle_hir::visitor::rewrite_value_blocks_in_stmt(self, &mut init);
                    let mut scratch = Vec::with_capacity(1);
                    self.handle_stmt(init, &mut scratch);
                    s.init = scratch.into_iter().next().map(Box::new);
                }
                // The condition and update expressions run each iteration
                // with the owned locals live; a throwing call in either needs
                // its unwind-edge snapshot, in mirror of the `If` condition.
                if let Some(cond) = &s.condition {
                    self.stamp_throwing_calls(cond, span);
                }
                if let Some(update) = &s.update {
                    self.stamp_throwing_calls(update, span);
                }
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForLoop(s), span));
            }
            HirStmtKind::ForOf(mut s) => {
                // The iterable is evaluated with the owned locals live; a
                // throwing call in it needs its unwind-edge snapshot too.
                self.stamp_throwing_calls(&s.iterable, span);
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForOf(s), span));
            }
            HirStmtKind::Break => {
                self.emit_loop_exit_decs(out, span);
                out.push(HirStmt::new(HirStmtKind::Break, span));
            }
            HirStmtKind::Free(ptr) => self.free_stmt(ptr, span, out),
            HirStmtKind::Continue => {
                self.emit_loop_exit_decs(out, span);
                out.push(HirStmt::new(HirStmtKind::Continue, span));
            }
            // If / Block / TryCatch / Synchronized recurse into their
            // sub-blocks (via the scope-managing `rewrite_block`);
            // TryResources / Defer / leaves re-emit verbatim through the
            // exhaustive default walk (`walk_stmt_rewrite`).
            //
            // An expression statement holding an aliasing reassignment
            // (`a = c`, anywhere inside it) drops the target's scope-exit
            // free first, then walks normally (preserving cleanup recursion
            // into any nested block expression).
            //
            // Enumerated (not a bare `other =>`) so a NEW loop-bearing
            // `HirStmtKind` cannot land here and skip `walk_loop_body` — which
            // would omit the per-iteration / loop-exit refcount decrements and
            // corrupt the drop schedule. A new variant breaks this match and
            // forces the loop-vs-straight-line decision.
            //
            // Invariant: `VariableDecl` is the ONLY statement that introduces
            // an owning binding this pass must clean up. Everything routed
            // here descends via `walk_stmt_rewrite` (which re-emits verbatim)
            // but registers no cleanup. A future `HirStmtKind` that binds an
            // owning local must be handled by an explicit arm above (as
            // `VariableDecl` is), not left to this default walk — else the
            // binding leaks / is never dropped.
            other @ (HirStmtKind::Expression(_)
            | HirStmtKind::If(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::TryResources(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Error) => {
                match &other {
                    HirStmtKind::Expression(e) => {
                        self.stamp_throwing_calls(e, span);
                        self.defuse_realiased_assigns(e);
                        self.reclaim_reassigned_local(e, span, out);
                        self.promote_field_aliases(e);
                    }
                    // An `if (g()) { … }` condition runs with the
                    // current owned locals live; the branches are
                    // recursed (with their own scopes) by `rewrite_block`.
                    HirStmtKind::If(ifs) => self.stamp_throwing_calls(&ifs.condition, span),
                    _ => {}
                }
                walk_stmt_rewrite(self, HirStmt::new(other, span), out)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::NodeIdAllocator;
    use std::collections::HashMap;

    /// Build a bare walker over owned scratch state, hand it to `body`, and
    /// return whatever diagnostics it recorded. The walker borrows half a
    /// dozen tables, so they have to outlive it — which a closure gives and a
    /// returned walker could not.
    fn with_walker(body: impl FnOnce(&mut Walker<'_>)) -> Vec<SemanticError> {
        let mut ids = NodeIdAllocator::new(0);
        let mut errors = Vec::new();
        let destructors = HashSet::new();
        let owning_enums = HashSet::new();
        let facts =
            crate::hir_shared::ownership_facts::OwnershipFacts::from_tables(Vec::new(), Vec::new());
        let returns_owned_fresh: Vec<
            crate::hir_passes::drop_insertion::returns_fresh::ReturnedStorage,
        > = Vec::new();
        let returns_owned_closure: Vec<Option<crate::hir_passes::drop_insertion::ClosureEnvDrop>> =
            Vec::new();
        let mut unwind_stamps = HashMap::new();
        let handle_teardowns: HashMap<axle_hir::TypeId, axle_hir::FunctionId> = HashMap::new();
        let mut walker = Walker {
            self_param: None,
            next_scope_serial: 0,
            adopted_params: HashSet::new(),
            ids: &mut ids,
            scopes: Vec::new(),
            local_tys: HashMap::new(),
            errors: &mut errors,
            fn_span: Span::new(0, 1),
            loop_scope_depth: Vec::new(),
            field_aliases: std::collections::HashMap::new(),
            handle_teardowns: &handle_teardowns,
            destructors: &destructors,
            rebound_locals: HashSet::new(),
            dtor_elided_containers: HashSet::new(),
            minter: crate::hir_passes::LocalMinter::from_seed(0),
            releases: axle_sema_kernel::ownership::ReleaseLedger::new(),
            owning_enums: &owning_enums,
            facts: &facts,
            returns_owned_fresh: &returns_owned_fresh,
            returns_owned_closure: &returns_owned_closure,
            unwind_stamps: &mut unwind_stamps,
            reclaim_locals: HashSet::new(),
            reclaim_flow_sites: HashSet::new(),
        };
        body(&mut walker);
        drop(walker);
        errors
    }

    /// A `Local` operand, the shape a `free(a)` carries.
    fn local_operand(slot: u32) -> HirExpr {
        HirExpr::new(
            axle_hir::HirNodeId::new(slot),
            Span::new(0, 1),
            axle_hir::HirType::HeapOwned(Box::new(axle_hir::HirType::I8)),
            HirExprKind::Local(LocalId::new(slot)),
        )
    }

    /// A hand-written `free(a)` on a `malloc<T>(n)` binding becomes the same
    /// `DropArray` the scope-exit drop would have emitted — header offset and
    /// tier size included. The operand's own type cannot say either
    /// (`HeapOwned<i8>` is what a single object carries too), so a free that
    /// read the type released `base + ARRAY_HEADER_SIZE`.
    #[test]
    fn test_free_stmt_on_a_buffer_local_becomes_a_tier_correct_drop_array() {
        with_walker(|w| {
            // Filed through the ledger, as the declaration path does — the
            // plan lives on the backing, so there is no second table to seed.
            w.releases.claim(
                crate::hir_passes::drop_insertion::release::Backed::Local(LocalId::new(0)),
                crate::hir_passes::drop_insertion::release::ReleasePlan::Buffer(
                    crate::hir_analyses::alloc_routing::ArrayBufferDrop {
                        has_header: true,
                        huge_size: Some(4096),
                    },
                ),
            );
            let mut out = Vec::new();
            w.free_stmt(local_operand(0), Span::new(0, 1), &mut out);
            assert_eq!(out.len(), 1, "a local operand names no place to clear");
            match out.remove(0).kind {
                HirStmtKind::DropArray {
                    has_header,
                    free_size,
                    ..
                } => {
                    assert!(has_header, "a malloc<T>(n) buffer frees at its header base");
                    assert_eq!(
                        free_size,
                        Some(4096),
                        "an mmap'd buffer is unmapped at its exact size, not libc-freed"
                    );
                }
                other => panic!("expected a DropArray, got {other:?}"),
            }
        });
    }

    /// An operand with no registered buffer plan — a single `HeapOwned<T>`
    /// object, a raw `ptr<T>` — keeps `Free`. No header precedes it, and
    /// aiming a free 16 bytes earlier would be the mirror of the bug above.
    #[test]
    fn test_free_stmt_on_a_plain_pointer_stays_a_free() {
        with_walker(|w| {
            let mut out = Vec::new();
            w.free_stmt(local_operand(7), Span::new(0, 1), &mut out);
            assert!(
                matches!(out.first().map(|s| &s.kind), Some(HirStmtKind::Free(_))),
                "an operand with no buffer plan must not gain a header offset"
            );
            assert_eq!(out.len(), 1, "a local operand names no place to clear");
        });
    }

    /// `register_cleanup` with no open scope frame (the scope stack drifted
    /// from the block structure — unreachable in a sema-clean compilation)
    /// must push a typed `drop_insertion_scope_imbalance` diagnostic, never
    /// panic on an empty-stack index. CONV-023: an "impossible" case is data,
    /// not a crash.
    #[test]
    fn test_register_cleanup_empty_scope_pushes_imbalance_error() {
        // No scope pushed: the stack is empty.
        let errors = with_walker(|w| w.register_cleanup(LocalId::new(0)));
        assert_eq!(
            errors.len(),
            1,
            "register_cleanup on an empty scope stack must record a diagnostic, not panic"
        );
    }
}
