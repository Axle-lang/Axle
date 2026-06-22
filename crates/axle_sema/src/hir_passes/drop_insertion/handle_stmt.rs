//! Per-statement dispatcher for the drop-insertion walker.
//!
//! `handle_stmt` routes each statement to the cleanup it contributes:
//! a `VariableDecl` may register an owning binding (`handle_variable_decl`),
//! a `Return` / `Throw` flushes the current chain skipping bindings the
//! exit value still reads (`handle_return`), control-flow statements
//! recurse into their bodies. Split into its own file because the
//! per-binding ownership reasoning is the densest part of the walker.

use super::{
    classify_array_buffer_init, collect_exit_escaping_locals, collect_locals, is_drop_owned_object,
    is_heap_array, is_returnable_pod, Walker,
};
use crate::error::SemanticError;
use axle_hir::visitor::walk_stmt_rewrite;
use axle_hir::{HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType, LocalId};
use std::collections::HashSet;

impl Walker<'_> {
    /// Push a binding onto the innermost cleanup scope, or record a
    /// scope-imbalance diagnostic when the walker drifted from the
    /// block structure (should be unreachable).
    fn register_cleanup(&mut self, local: LocalId) {
        match self.scopes.last_mut() {
            Some(scope) => scope.push(local),
            None => self
                .errors
                .push(SemanticError::drop_insertion_scope_imbalance(self.fn_span)),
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
        self.owned_enum_locals.remove(&local);
    }

    /// Enum analog of [`Self::drop_realiased_array_cleanup`]: a
    /// reassignment `a = b` between two owning-enum locals would otherwise
    /// free the same inline string twice at scope exit (both decs load the
    /// now-shared value). Drop `a`'s cleanup so the canonical owner `b`
    /// frees it once; `a`'s previous payload leaks (memory-safe, inherent
    /// to overwriting a value owner without a drop).
    fn drop_realiased_enum_cleanup(&mut self, e: &HirExpr) {
        let HirExprKind::Assign(assign) = &e.kind else {
            return;
        };
        let Some(target) = assign.target.as_local() else {
            return;
        };
        if !self.owned_enum_locals.contains(&target) {
            return;
        }
        let Some(src) = peel_to_local(&assign.value) else {
            return;
        };
        if src != target && self.owned_enum_locals.contains(&src) {
            self.deregister_cleanup(target);
        }
    }

    /// Defuse the array double-free that a reassignment `a = c` opens.
    ///
    /// Alias-collapse at `VariableDecl` only catches `let b = a`; a
    /// *reassignment* of an already-registered single-owner heap-array
    /// local to another owned array buffer (`a = c`, both dynamic `T[]`)
    /// would otherwise free that shared buffer twice at scope exit —
    /// `a`'s dec loads `a`'s current value (now `c`'s buffer) and `c`'s
    /// dec loads the same. (`OriginMap` cannot help here: `MallocArray` /
    /// `ArrayRepeat` are not alloc nodes it tracks, so it is blind to
    /// array buffers — `owned_array_locals`, keyed via `peel_to_local`,
    /// is the registry both the declaration alias and this reassignment
    /// consult.) When the RHS peels to another owned array local,
    /// drop `a`'s cleanup; the canonical owner `c` frees the shared
    /// buffer once. `a`'s previous backing becomes unreachable and leaks
    /// — memory-safe, and inherent to reassigning a single-owner buffer
    /// without an explicit free (a plain `a = malloc(...)` overwrite
    /// already orphans the old buffer the same way). `Shared<T>` is
    /// unaffected: it is never in `owned_array_locals` (each alias keeps
    /// its own refcount slot).
    fn drop_realiased_array_cleanup(&mut self, e: &HirExpr) {
        let HirExprKind::Assign(assign) = &e.kind else {
            return;
        };
        let Some(target) = assign.target.as_local() else {
            return;
        };
        if !self.owned_array_locals.contains(&target) {
            return;
        }
        let Some(src) = peel_to_local(&assign.value) else {
            return;
        };
        if src != target && self.owned_array_locals.contains(&src) {
            self.deregister_cleanup(target);
        }
    }

    /// Register the scope-exit cleanup a `let` binding owns, then re-emit
    /// the declaration. Each binding shape (stack class with dtor, `own ↔
    /// Shared` transition, `try_unwrap` recovery, heap array, owning enum,
    /// `Shared`/`Weak`) gets its own anti-double-free reasoning, documented
    /// inline at each gate.
    fn handle_variable_decl(
        &mut self,
        decl: axle_hir::HirVariableDecl,
        span: axle_diagnostics::Span,
        out: &mut Vec<HirStmt>,
    ) {
        // Snapshot the owned-local cleanups active while `init` runs —
        // before this binding is registered — so a throwing call in the
        // initialiser unwinds them on the synthesized post-call edge.
        if let Some(init) = &decl.init {
            self.stamp_throwing_calls(init, span);
        }
        // Track every binding whose type carries a heap allocation we own.
        // The emit-site looks the type back up to pick the right cleanup
        // shape (`RefcountDec` / `FreeArray` / `LibcFree`).
        if let Some(class) = self.stack_alloc_class_with_dtor(&decl) {
            self.stack_dtor_classes.insert(decl.local, class);
            self.register_cleanup(decl.local);
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }
        // A binding consumed by an `own ↔ Shared<T>` transition has its
        // storage reclaimed by the transition lowering itself; registering
        // a scope-exit release for it would double-free.
        if self.transition_consumed.contains(&decl.local) {
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }
        if is_drop_owned_object(&decl.ty) {
            self.register_owned_object_cleanup(decl, span, out);
            return;
        }
        // A local of an enum that owns a `string` payload needs a
        // tag-keyed scope-exit `DropEnumPayload`. The inline value is
        // a single owner: `let b = a` copies the same storage, so
        // register only the first owner and reuse every anti-double-
        // free skip (alias, moved-out, explicit free).
        if let HirType::User(enum_id) = &decl.ty {
            if self.owning_enums.contains(enum_id) {
                let aliases = decl
                    .init
                    .as_ref()
                    .and_then(peel_to_local)
                    .is_some_and(|src| self.owned_enum_locals.contains(&src));
                let skip = aliases
                    || self.moved_out.contains(&decl.local)
                    || self.explicit_freed.contains(&decl.local);
                if !skip {
                    self.owned_enum_locals.insert(decl.local);
                    self.register_cleanup(decl.local);
                }
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                return;
            }
        }
        // A `Weak<T>` local (`HeapWeak`) needs a scope-exit weak release; a
        // `Nullable<Shared<T>>` (the value `Weak.upgrade` recovers) needs a
        // null-safe strong refcount dec. Both ride the same registration as
        // `Shared<T>` — each alias is its own refcount slot, so no origin
        // collapse.
        let is_shared_like = matches!(decl.ty, HirType::HeapShared(_) | HirType::HeapWeak(_))
            || matches!(&decl.ty, HirType::Nullable(i) if matches!(i.as_ref(), HirType::HeapShared(_)));
        if is_heap_array(&decl.ty) {
            // A dynamic `T[]` buffer (the `FreeArray` path) is a single-owner
            // libc backing: freed once no matter how many local names reach
            // it. `OriginMap` is blind to array buffers (a `T[]` comes from a
            // `Call` or an alias, never an alloc node it tracks), so the
            // aliasing notion must be the same one the *reassignment* defuse
            // uses — `peel_to_local` + `owned_array_locals`. Apply the full
            // anti-double-free triplet, symmetric with the `DropArray` path
            // (`register_owned_object_cleanup`): an alias of an already-owned
            // buffer (`let a = b`), a `moved_out` local (passed `own`), and an
            // `explicit_freed` local (`free(a)`) all already free the buffer,
            // so a second `FreeArray` here would double-free.
            let is_alias = decl
                .init
                .as_ref()
                .and_then(peel_to_local)
                .is_some_and(|src| self.owned_array_locals.contains(&src));
            let skip = is_alias
                || self.moved_out.contains(&decl.local)
                || self.explicit_freed.contains(&decl.local);
            if !skip {
                self.owned_array_locals.insert(decl.local);
                self.register_cleanup(decl.local);
            }
        } else if is_shared_like {
            // The strong-refcount bindings are the opposite of a single-owner
            // buffer — a `HeapShared<T>` and a `Nullable<HeapShared<T>>` each
            // keep their own scope-exit dec, balanced one-for-one by the
            // matching `RefcountInc` that `transforms::refcount_balance`
            // prepends at every alias site (its `is_inc_balanced_shared` is
            // the exact dual of the strong half of `is_shared_like` here).
            // `HeapWeak<T>` carries no such inc; its alias balancing comes
            // from the weak-slot dec emitted here. None of `moved_out` /
            // `explicit_freed` may skip this dec: a `Shared` passed `own`
            // receives a balancing inc at the boundary, and `free()` is not
            // legal on a `Shared`.
            self.register_cleanup(decl.local);
        }
        out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
    }

    /// Register the scope-exit cleanup for an `is_drop_owned_object` binding
    /// — a `try_unwrap` recovery, a heap array buffer, or a fresh owned
    /// object from a call. A plain surviving `HeapAlloc` has ESCAPED
    /// (`escape_promote` would have rewritten a non-escaping `new T()` to
    /// `StackAlloc`), so it is left for its new owner to free.
    fn register_owned_object_cleanup(
        &mut self,
        decl: axle_hir::HirVariableDecl,
        span: axle_diagnostics::Span,
        out: &mut Vec<HirStmt>,
    ) {
        // The `Shared.try_unwrap` recovery (`Nullable<HeapOwned<T>>`) is a
        // fresh libc allocation the escape pass cannot stack-promote and
        // that this scope still owns — register it for a scope-exit
        // dtor-then-free. The `moved_out` skip covers a recovery that is
        // itself consumed (passed as an argument / stored), whose new owner
        // frees it; the `explicit_freed` skip mirrors the array-buffer path
        // below — should `free(recovered)` become expressible on this
        // `Nullable<HeapOwned>` shape, the explicit free already releases
        // it, so a scope-exit `DropOwnedObject` would double-free.
        let recovered = decl
            .init
            .as_ref()
            .is_some_and(|init| matches!(init.kind, HirExprKind::TryUnwrapShared(_)));
        if recovered {
            let skip =
                self.moved_out.contains(&decl.local) || self.explicit_freed.contains(&decl.local);
            if !skip {
                self.register_cleanup(decl.local);
            }
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }
        // A heap array buffer (`T[N](v)` / `malloc<T>(n)`, typed
        // `HeapOwned<T>` by `promote_array_size`) is a libc/mmap allocation
        // this scope owns — register it for a tier-aware scope-exit
        // `DropArray`. `classify_array_buffer_init` returns `None` for a
        // stack-promoted (alloca) or arena buffer, or an unknown-size huge
        // buffer — leave those un-freed. Reuse every anti-double-free skip:
        // alias collapse (`let b = a`), moved-out (arg / field-store /
        // spawn), and an explicit `free(local)`. Aliasing is decided on
        // `peel_to_local` + `owned_array_locals` — the single notion the
        // `FreeArray` path and the reassignment defuse share. `OriginMap`
        // cannot serve here (it does not track `ArrayRepeat` / `MallocArray`
        // alloc nodes, so `resolve` is always `None` for this init), and its
        // `Field`/`Index` peeling would over-collapse a `let a = obj.buf`
        // onto `obj`'s allocation.
        if let Some(plan) = decl.init.as_ref().and_then(classify_array_buffer_init) {
            let is_alias = decl
                .init
                .as_ref()
                .and_then(peel_to_local)
                .is_some_and(|src| self.owned_array_locals.contains(&src));
            let skip = is_alias
                || self.moved_out.contains(&decl.local)
                || self.explicit_freed.contains(&decl.local);
            if !skip {
                self.array_drops.insert(decl.local, plan);
                self.owned_array_locals.insert(decl.local);
                self.register_cleanup(decl.local);
            }
        } else if self.call_returns_fresh_owned(decl.init.as_ref()) {
            // `let m = make()` where `make` provably returns a FRESH owned
            // object (`returns_owned_fresh`): this scope is its sole owner,
            // so free it at scope exit. Skipped when moved out (passed to an
            // `own` param / stored / spawned) or explicitly freed; the
            // return-referenced skip fires at the `Return` site. The
            // fresh-return gate excludes a returned alias (`return this`),
            // so this never double-frees.
            let skip =
                self.moved_out.contains(&decl.local) || self.explicit_freed.contains(&decl.local);
            if !skip {
                self.register_cleanup(decl.local);
            }
        }
        out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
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
    fn handle_return(
        &mut self,
        expr: Option<HirExpr>,
        span: axle_diagnostics::Span,
        out: &mut Vec<HirStmt>,
    ) {
        // A throwing call in the returned expression (`return g();`)
        // unwinds the still-live owned locals.
        if let Some(e) = &expr {
            self.stamp_throwing_calls(e, span);
        }
        match expr {
            // POD value reading an owning binding: a scalar copy can't alias
            // freed storage — hoist it, free EVERY owning binding, return
            // the temp.
            Some(e) if is_returnable_pod(&e.ty) && self.reads_owning_binding(&e) => {
                let ty = e.ty.clone();
                let (tmp, decl) = self.hoist_into_temp(e, span);
                out.push(decl);
                self.emit_exit_decs(out, &HashSet::new(), span);
                let ret = HirExpr::new(self.fresh_id(), span, ty, HirExprKind::Local(tmp));
                out.push(HirStmt::new(HirStmtKind::Return(Some(ret)), span));
            }
            Some(e) => {
                // Locals that may alias the value (everything except a
                // scratch passed borrowed into the returned call, which
                // E0513 forbids the callee from handing back).
                let escaping =
                    collect_exit_escaping_locals(&e, self.callee_ownership, self.method_fids);
                if self.reads_freeable_owning_binding(&e, &escaping) {
                    // A freeable scratch hides in the value: hoist the value,
                    // free every owning binding except the ones it aliases,
                    // return the temp.
                    let ty = e.ty.clone();
                    let (tmp, decl) = self.hoist_into_temp(e, span);
                    out.push(decl);
                    self.emit_exit_decs(out, &escaping, span);
                    let ret = HirExpr::new(self.fresh_id(), span, ty, HirExprKind::Local(tmp));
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

    pub(super) fn handle_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::VariableDecl(decl) => self.handle_variable_decl(decl, span, out),
            HirStmtKind::Return(expr) => self.handle_return(expr, span, out),
            HirStmtKind::Throw(throw) => {
                self.stamp_throwing_calls(&throw.value, span);
                let referenced = collect_locals(&throw.value);
                self.emit_exit_decs(out, &referenced, span);
                out.push(HirStmt::new(HirStmtKind::Throw(throw), span));
            }
            HirStmtKind::While(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::While(s), span));
            }
            HirStmtKind::DoWhile(mut s) => {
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
                    let mut scratch = Vec::with_capacity(1);
                    self.handle_stmt(*init, &mut scratch);
                    s.init = scratch.into_iter().next().map(Box::new);
                }
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForLoop(s), span));
            }
            HirStmtKind::ForOf(mut s) => {
                self.walk_loop_body(&mut s.body);
                out.push(HirStmt::new(HirStmtKind::ForOf(s), span));
            }
            HirStmtKind::Break => {
                self.emit_loop_exit_decs(out, span);
                out.push(HirStmt::new(HirStmtKind::Break, span));
            }
            HirStmtKind::Continue => {
                self.emit_loop_exit_decs(out, span);
                out.push(HirStmt::new(HirStmtKind::Continue, span));
            }
            // If / Block / TryCatch / Synchronized recurse
            // into their sub-blocks (via the scope-managing
            // `rewrite_block`); TryResources / Defer / leaves re-emit
            // verbatim. Both are the exhaustive default walk — routing
            // them through it means a new `HirStmtKind` forces a
            // decision in `walk_stmt_rewrite` rather than landing in a
            // silent wildcard here.
            //
            // An expression statement that is an aliasing array
            // reassignment (`a = c`) drops the target's scope-exit free
            // first, then walks normally (preserving cleanup recursion
            // into any nested block expression).
            other => {
                match &other {
                    HirStmtKind::Expression(e) => {
                        self.stamp_throwing_calls(e, span);
                        self.drop_realiased_array_cleanup(e);
                        self.drop_realiased_enum_cleanup(e);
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

/// Peel `Cast` / `Local` wrappers to the bound local, when the
/// expression is ultimately a bare local read (`a = c`, `a = c as T`).
/// Anything else (an allocation, a call, a field read) returns `None`.
fn peel_to_local(expr: &HirExpr) -> Option<LocalId> {
    match &expr.kind {
        HirExprKind::Local(id) => Some(*id),
        HirExprKind::Cast(c) => peel_to_local(&c.expr),
        _ => None,
    }
}
