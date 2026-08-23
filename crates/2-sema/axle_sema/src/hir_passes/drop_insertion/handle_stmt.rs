//! Per-statement dispatcher for the drop-insertion walker.
//!
//! `handle_stmt` routes each statement to the cleanup it contributes:
//! a `VariableDecl` may register an owning binding (`handle_variable_decl`),
//! a `Return` / `Throw` flushes the current chain skipping bindings the
//! exit value still reads (`handle_return`), control-flow statements
//! recurse into their bodies. Split into its own file because the
//! per-binding ownership reasoning is the densest part of the walker.

use super::collectors::{lvalue_field_key, AssignPairs};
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
        match self.scopes.last_mut() {
            Some(scope) => scope.push(local),
            None => self
                .errors
                .push(SemanticError::drop_insertion_scope_imbalance(self.fn_span)),
        }
    }

    /// Lower a user-written `free(x)` to the release its operand actually
    /// needs.
    ///
    /// A `T[N](v)` buffer is headerless, and on the huge tier must be
    /// unmapped at its exact original size rather than handed to `libc::free`.
    /// Neither fact is recoverable from the operand: `promote_array_size`
    /// types such a local `HeapOwned<T>`, indistinguishable from a single
    /// object, so a free that reads the type releases the wrong address with
    /// the wrong deallocator.
    ///
    /// The plan that answers both is the one the declaration already
    /// classified. Emitting the same `DropArray` the scope-exit drop would
    /// have emitted is what makes an explicit free and an implicit one the
    /// same release — the two cannot drift, because there is one plan.
    ///
    /// Every other operand keeps `Free`, because its own type is the fact: a
    /// dynamic `T[]` — a `malloc<T>(n)` binding, a field read — says a
    /// `[ capacity | length ]` header precedes the data, and codegen releases
    /// it through the same header-reading, tier-dispatching free the
    /// scope-exit `FreeArray` uses. A single `HeapOwned<T>` object and a raw
    /// `ptr<T>` say no header precedes them at all.
    fn free_stmt(&mut self, ptr: HirExpr, span: Span) -> HirStmt {
        let plan = super::collectors::peel_to_local(&ptr).and_then(|l| self.buffer_plans.get(&l));
        match plan {
            Some(plan) => HirStmt::new(
                HirStmtKind::DropArray {
                    has_header: plan.has_header,
                    free_size: plan.huge_size,
                    ptr,
                },
                span,
            ),
            None => HirStmt::new(HirStmtKind::Free(ptr), span),
        }
    }

    /// Drop every scope-exit cleanup registered for `local`, wherever it
    /// sits in the open scope stack. Used when a reassignment makes the
    /// binding alias a backing another binding already owns — the
    /// canonical owner keeps its cleanup, this one is dropped so the
    /// shared buffer is freed exactly once.
    fn deregister_cleanup(&mut self, local: LocalId) {
        for scope in &mut self.scopes {
            scope.retain(|&l| l != local);
        }
        self.array_drops.remove(&local);
        self.stack_dtor_classes.remove(&local);
        self.owned_array_locals.remove(&local);
        self.owned_weak_locals.remove(&local);
        self.owned_handle_locals.remove(&local);
        self.owned_enum_locals.remove(&local);
        self.owned_closure_env_locals.remove(&local);
    }

    /// Defuse every single-owner double-free a reassignment opens, for
    /// every `Assign` node in `e` — not only a top-level `a = c`, but one
    /// nested in a compound expression (`(a = c) + d`), an argument
    /// (`f(a = c)`), or a value-position block arm. The aliasing notion for
    /// the four single-owner backings is identical (`peel_to_local` over
    /// the owning registry), so a reassignment `a = c` between two locals of
    /// the same backing kind drops `a`'s cleanup and lets the canonical
    /// owner `c` release the shared backing once. `a`'s previous backing
    /// leaks (memory-safe, inherent to overwriting a single owner without a
    /// drop). `Shared<T>` / `Nullable<Shared<T>>` are unaffected: each alias
    /// keeps its own refcount slot, balanced by `refcount_balance`.
    fn defuse_realiased_assigns(&mut self, e: &HirExpr) {
        let mut collector = AssignPairs::default();
        collector.visit_expr(e);
        for (target, src) in collector.pairs {
            if src == target {
                continue;
            }
            // A dynamic `T[]` buffer: `a`'s dec would load `c`'s now-shared
            // buffer (`OriginMap` is blind to array buffers, so
            // `owned_array_locals` is the only notion both the declaration
            // alias and this reassignment consult).
            if self.owned_array_locals.contains(&target) && self.owned_array_locals.contains(&src) {
                self.deregister_cleanup(target);
            }
            // An owning (`string`-payload) enum: both `DropEnumPayload`s
            // would load the now-shared inline value.
            if self.owned_enum_locals.contains(&target) && self.owned_enum_locals.contains(&src) {
                self.deregister_cleanup(target);
            }
            // A `Weak<T>` slot: both `WeakDec`s would decrement the same
            // weak count (no `WeakInc` to balance an alias).
            if self.owned_weak_locals.contains(&target) && self.owned_weak_locals.contains(&src) {
                self.deregister_cleanup(target);
            }
            // A stdlib handle: both `close`s would release the same `i64`
            // registry slot (`handles::release` reconstructs a `Box`, so a
            // second call double-frees). Collapse onto the canonical owner
            // `src` so the handle is `close`d exactly once; `target`'s prior
            // handle leaks (memory-safe, inherent to overwriting a single
            // owner without a reclaim).
            if self.owned_handle_locals.contains(&target) && self.owned_handle_locals.contains(&src)
            {
                self.deregister_cleanup(target);
            }
            // A stack-promoted class value with a synthesized destructor:
            // both scope-exit `StackDtor`s would run the destructor on the
            // now-shared storage, freeing its owned fields twice. Collapse
            // onto the canonical owner `src` so the object is dtor'd once.
            if self.stack_dtor_classes.contains_key(&target)
                && self.stack_dtor_classes.contains_key(&src)
            {
                self.deregister_cleanup(target);
            }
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
                    && !collect_locals(&e).is_empty() =>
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
                let escaping = collect_exit_escaping_locals(&e, self.facts);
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
                    let referenced = collect_locals(&e);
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

    /// Promote a field-projection alias to owner when its field is
    /// reassigned. `self.f = <new>` abandons the buffer the field held, so a
    /// live non-escaping local that captured it (`let oldBuf = self.f`,
    /// recorded in `field_aliases`) becomes its sole owner and must free it
    /// at scope exit. Complementary to `field_reclaim`, which reclaims the
    /// old value directly only when it is NOT aliased — so the old buffer is
    /// freed by exactly one of the two, never both.
    fn promote_field_aliases(&mut self, e: &HirExpr) {
        let HirExprKind::Assign(a) = &e.kind else {
            return;
        };
        let Some(key) = lvalue_field_key(&a.target) else {
            return;
        };
        let Some(aliases) = self.field_aliases.remove(&key) else {
            return;
        };
        for local in aliases {
            // An alias that escapes (moved `own` into a callee, returned) has
            // its new owner free it; a second free here would double-free.
            if !self.released_elsewhere(local) {
                self.register_cleanup(local);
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
            HirStmtKind::Free(ptr) => {
                out.push(self.free_stmt(ptr, span));
            }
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
        let returns_owned_fresh: Vec<bool> = Vec::new();
        let returns_owned_closure: Vec<Option<crate::hir_passes::drop_insertion::ClosureEnvDrop>> =
            Vec::new();
        let mut unwind_stamps = HashMap::new();
        let handle_teardowns: HashMap<axle_hir::TypeId, axle_hir::FunctionId> = HashMap::new();
        let mut walker = Walker {
            ids: &mut ids,
            scopes: Vec::new(),
            local_tys: HashMap::new(),
            errors: &mut errors,
            fn_span: Span::new(0, 1),
            loop_scope_depth: Vec::new(),
            owned_array_locals: HashSet::new(),
            field_aliases: std::collections::HashMap::new(),
            owned_weak_locals: HashSet::new(),
            owned_handle_locals: HashSet::new(),
            handle_teardowns: &handle_teardowns,
            destructors: &destructors,
            stack_dtor_classes: HashMap::new(),
            rebound_locals: HashSet::new(),
            dtor_elided_containers: HashSet::new(),
            minter: crate::hir_passes::LocalMinter::from_seed(0),
            transition_consumed: HashSet::new(),
            moved_out: HashSet::new(),
            explicit_freed: HashSet::new(),
            array_drops: HashMap::new(),
            buffer_plans: HashMap::new(),
            owned_closure_env_locals: HashSet::new(),
            owned_closure_env_drops: HashMap::new(),
            owning_enums: &owning_enums,
            owned_enum_locals: HashSet::new(),
            facts: &facts,
            returns_owned_fresh: &returns_owned_fresh,
            returns_owned_closure: &returns_owned_closure,
            unwind_stamps: &mut unwind_stamps,
            reclaim_locals: HashSet::new(),
            reclaim_flow_sites: HashSet::new(),
            escape_unproven: false,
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
            w.buffer_plans.insert(
                LocalId::new(0),
                crate::hir_analyses::alloc_routing::ArrayBufferDrop {
                    has_header: true,
                    huge_size: Some(4096),
                },
            );
            let stmt = w.free_stmt(local_operand(0), Span::new(0, 1));
            match stmt.kind {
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
            let stmt = w.free_stmt(local_operand(7), Span::new(0, 1));
            assert!(
                matches!(stmt.kind, HirStmtKind::Free(_)),
                "an operand with no buffer plan must not gain a header offset"
            );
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
