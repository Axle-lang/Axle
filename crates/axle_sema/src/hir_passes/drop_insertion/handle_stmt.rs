//! Per-statement dispatcher for the drop-insertion walker.
//!
//! `handle_stmt` decides what each statement contributes to the
//! cleanup chain : a `VariableDecl` may register an owning binding,
//! a `Return` / `Throw` flushes the current chain (skipping bindings
//! the exit value still reads), control-flow statements recurse into
//! their bodies. Split into its own file because the method is by
//! far the biggest in the walker (one arm per `HirStmtKind` variant).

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
    /// Origin-collapse at `VariableDecl` only catches `let b = a`; a
    /// *reassignment* of an already-registered single-owner heap-array
    /// local to another owned array buffer (`a = c`, both dynamic `T[]`)
    /// would otherwise free that shared buffer twice at scope exit —
    /// `a`'s dec loads `a`'s current value (now `c`'s buffer) and `c`'s
    /// dec loads the same. (`OriginMap` cannot help here: `MallocArray` /
    /// `ArrayRepeat` are not alloc nodes it tracks, so `owned_origins`
    /// is empty for array buffers — `owned_array_locals` is the registry
    /// to consult.) When the RHS peels to another owned array local,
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

    pub(super) fn handle_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                // Snapshot the owned-local cleanups active while `init`
                // runs — before this binding is registered — so a
                // throwing call in the initialiser unwinds them on the
                // synthesized post-call edge.
                if let Some(init) = &decl.init {
                    self.stamp_throwing_calls(init, span);
                }
                // Track every binding whose type carries a heap
                // allocation we own. The emit-site looks the type
                // back up to pick the right cleanup shape
                // (`RefcountDec` / `FreeArray` / `LibcFree`).
                if let Some(class) = self.stack_alloc_class_with_dtor(&decl) {
                    self.stack_dtor_classes.insert(decl.local, class);
                    self.register_cleanup(decl.local);
                    out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                    return;
                }
                // A binding consumed by an `own ↔ Shared<T>` transition
                // has its storage reclaimed by the transition lowering
                // itself; registering a scope-exit release for it would
                // double-free.
                if self.transition_consumed.contains(&decl.local) {
                    out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                    return;
                }
                // The `Shared.try_unwrap` recovery (`Nullable<HeapOwned<T>>`)
                // is a fresh libc allocation the escape pass cannot
                // stack-promote and that this scope still owns — register
                // it for a scope-exit dtor-then-free.
                //
                // Crucially we gate on `TryUnwrapShared` *only*. A plain
                // `HeapOwned<T>` whose init is still a `HeapAlloc` here has
                // ESCAPED — `escape_promote` rewrites a non-escaping
                // `new T()` to `StackAlloc`, so a surviving `HeapAlloc`
                // binding was passed out (returned, consumed as an `own`
                // argument, stored, spawned). Its new owner frees it;
                // freeing it here too would double-free. The `moved_out`
                // skip covers a recovery that is itself consumed (passed
                // as an argument / stored), whose new owner frees it.
                if is_drop_owned_object(&decl.ty) {
                    let recovered = decl
                        .init
                        .as_ref()
                        .is_some_and(|init| matches!(init.kind, HirExprKind::TryUnwrapShared(_)));
                    if recovered {
                        if !self.moved_out.contains(&decl.local) {
                            self.register_cleanup(decl.local);
                        }
                        out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                        return;
                    }
                    // A heap array buffer (`T[N](v)` / `malloc<T>(n)`,
                    // typed `HeapOwned<T>` by `promote_array_size`) is a
                    // libc/mmap allocation this scope owns — register it
                    // for a tier-aware scope-exit `DropArray` (covers all
                    // heap array locals). `classify_array_buffer_init`
                    // returns `None` for a stack-promoted (alloca) or
                    // arena buffer, or an unknown-size huge buffer — leave
                    // those un-freed. Reuse every anti-double-free skip:
                    // origin collapse (`let b = a`), moved-out (arg /
                    // field-store / spawn), and an explicit `free(local)`.
                    if let Some(plan) = decl.init.as_ref().and_then(classify_array_buffer_init) {
                        let origin = decl
                            .init
                            .as_ref()
                            .and_then(|init| self.origins.resolve(init));
                        let is_alias = matches!(origin, Some(o) if self.owned_origins.contains(&o));
                        let skip = is_alias
                            || self.moved_out.contains(&decl.local)
                            || self.explicit_freed.contains(&decl.local);
                        if !skip {
                            if let Some(o) = origin {
                                self.owned_origins.insert(o);
                            }
                            self.array_drops.insert(decl.local, plan);
                            self.owned_array_locals.insert(decl.local);
                            self.register_cleanup(decl.local);
                        }
                    } else if self.call_returns_fresh_owned(decl.init.as_ref()) {
                        // `let m = make()` where `make` provably returns a
                        // FRESH owned object (`returns_owned_fresh`): this
                        // scope is its sole owner, so free it at scope exit
                        // (the `HeapOwned<class>`-received-from-a-`Call`
                        // leak). Skipped when moved out (passed to an `own`
                        // param / stored / spawned) or explicitly freed; the
                        // return-referenced skip fires at the `Return` site.
                        // The fresh-return gate excludes a returned alias
                        // (`return this`), so this never double-frees.
                        let skip = self.moved_out.contains(&decl.local)
                            || self.explicit_freed.contains(&decl.local);
                        if !skip {
                            self.register_cleanup(decl.local);
                        }
                    }
                    out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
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
                // A `Weak<T>` local (`HeapWeak`) needs a scope-exit weak
                // release; a `Nullable<Shared<T>>` (the value `Weak.upgrade`
                // recovers) needs a null-safe strong refcount dec. Both
                // ride the same registration as `Shared<T>` — each alias
                // is its own refcount slot, so no origin collapse.
                let is_shared_like = matches!(
                    decl.ty,
                    HirType::HeapShared(_) | HirType::HeapWeak(_)
                ) || matches!(&decl.ty, HirType::Nullable(i) if matches!(i.as_ref(), HirType::HeapShared(_)));
                if is_shared_like || is_heap_array(&decl.ty) {
                    // Origin collapse only applies to single-owner
                    // backings : a `T[]` libc buffer is freed once
                    // regardless of how many local names reach it,
                    // so aliasing must not multiply the `free`. A
                    // `Shared<T>` binding is the opposite — each
                    // alias is a distinct refcount slot tracked by
                    // `transforms::refcount_balance`, so every
                    // alias keeps its own scope-exit dec.
                    let collapse_eligible = is_heap_array(&decl.ty);
                    let origin = if collapse_eligible {
                        decl.init
                            .as_ref()
                            .and_then(|init| self.origins.resolve(init))
                    } else {
                        None
                    };
                    let is_alias = matches!(origin, Some(o) if self.owned_origins.contains(&o));
                    if !is_alias {
                        if let Some(o) = origin {
                            self.owned_origins.insert(o);
                        }
                        if is_heap_array(&decl.ty) {
                            self.owned_array_locals.insert(decl.local);
                        }
                        self.register_cleanup(decl.local);
                    }
                }
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            }
            HirStmtKind::Return(expr) => {
                // A throwing call in the returned expression (`return
                // g();`) unwinds the still-live owned locals.
                if let Some(e) = &expr {
                    self.stamp_throwing_calls(e, span);
                }
                // The returned value is evaluated *after* the scope-exit
                // frees this pushes, so any owning binding the value reads
                // must either outlive the frees (it aliases the result) or
                // be hoisted into a temp computed *before* them. Three
                // cases, freeing as much as is provably safe.
                //
                // The block-tail mirror lives in
                // `walker_ops::hoist_result_past_decs`: same two rules —
                // `is_returnable_pod` ⇒ free every owning binding (a scalar
                // copy cannot alias freed storage), else keep the
                // `collect_exit_escaping_locals` set alive — but applied to
                // the single block frame rather than the whole scope stack
                // (a `return` flushes every frame; a fall-through tail flushes
                // only its own). The two stay coherent on the shared rules;
                // they differ only in which frames they flush.
                match expr {
                    // POD value reading an owning binding: a scalar copy
                    // can't alias freed storage — hoist it, free EVERY
                    // owning binding, return the temp.
                    Some(e) if is_returnable_pod(&e.ty) && self.reads_owning_binding(&e) => {
                        let ty = e.ty.clone();
                        let (tmp, decl) = self.hoist_into_temp(e, span);
                        out.push(decl);
                        self.emit_exit_decs(out, &HashSet::new(), span);
                        let ret = HirExpr::new(self.fresh_id(), span, ty, HirExprKind::Local(tmp));
                        out.push(HirStmt::new(HirStmtKind::Return(Some(ret)), span));
                    }
                    Some(e) => {
                        // Locals that may alias the value (everything except
                        // a scratch passed borrowed into the returned call,
                        // which E0513 forbids the callee from handing back).
                        let escaping = collect_exit_escaping_locals(
                            &e,
                            self.callee_ownership,
                            self.method_fids,
                        );
                        if self.reads_freeable_owning_binding(&e, &escaping) {
                            // A freeable scratch hides in the value: hoist
                            // the value, free every owning binding except
                            // the ones it aliases, return the temp.
                            let ty = e.ty.clone();
                            let (tmp, decl) = self.hoist_into_temp(e, span);
                            out.push(decl);
                            self.emit_exit_decs(out, &escaping, span);
                            let ret =
                                HirExpr::new(self.fresh_id(), span, ty, HirExprKind::Local(tmp));
                            out.push(HirStmt::new(HirStmtKind::Return(Some(ret)), span));
                        } else {
                            // Every read may alias the result: skip it and
                            // return the value directly.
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
