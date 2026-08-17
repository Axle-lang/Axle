//! Per-binding ownership reasoning for the drop-insertion walker.
//!
//! `handle_variable_decl` decides, for each `let`, whether the binding owns
//! a heap allocation this scope must release at exit — and, if so, which
//! cleanup shape (`RefcountDec` / `FreeArray` / `DropArray` / `WeakDec` /
//! `DropEnumPayload` / `DropOwnedObject`) — applying the anti-double-free
//! skips (alias collapse, moved-out, explicit-freed) that keep a single
//! owner freeing a given buffer exactly once. Split out of `handle_stmt`
//! because this per-binding reasoning is the densest part of the walker.

use super::collectors::{init_reads_projection, peel_to_local, projection_field_key};
use super::{classify_array_buffer_init, is_drop_owned_object, is_heap_array, Walker};
use crate::hir_shared::rc_coownership::scope_exit_dec_due;
use axle_hir::{HirExprKind, HirStmt, HirStmtKind, HirType};

impl Walker<'_> {
    /// Register the scope-exit cleanup a `VariableDecl` contributes (if any)
    /// and re-emit the declaration. Routes each owning-binding shape to its
    /// cleanup; a non-owning binding is emitted verbatim.
    pub(super) fn handle_variable_decl(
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
            // The escape passes promoted this container's whole owned graph
            // off the heap (its children are now `StackAlloc`): its synth dtor
            // would `libc::free` each stack child, corrupting the frame, so it
            // is elided — the frame reclaims the children. Push the decl with
            // no scope-exit `StackDtor`.
            if self.dtor_elided_containers.contains(&decl.local) {
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                return;
            }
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
        // `let g = make(...)` where `make` returns a fresh heap-env closure:
        // this binding is the environment's sole owner, so it frees it once
        // at scope exit via `DropClosureEnv`. Skipped when moved out (passed
        // to a callee / stored) or aliased onto an already-owned closure
        // local — the same anti-double-free discipline the array path uses.
        // The `Return` handler's escape-skip handles a `return g` that hands
        // the closure back to the caller. A directly-bound `Closure` literal
        // is NOT registered here: a heap-env literal has escaped (env_tier is
        // `Heap` only when escape analysis could not prove non-escape), so its
        // owner is whoever it escaped to — freeing it here could dangle.
        if matches!(decl.ty, HirType::Function(_))
            && self.call_returns_owned_closure(decl.init.as_ref())
        {
            let is_alias = decl
                .init
                .as_ref()
                .and_then(peel_to_local)
                .is_some_and(|src| self.owned_closure_env_locals.contains(&src));
            let skip = is_alias
                || self.moved_out.contains(&decl.local)
                || self.explicit_freed.contains(&decl.local);
            if !skip {
                // Record the callee's env-teardown layout so the scope-exit
                // `DropClosureEnv` releases each co-owned `Shared<T>` field
                // before freeing the buffer (empty for a scalar-only env).
                if let Some(drop) = self.closure_env_drop_of(decl.init.as_ref()) {
                    self.owned_closure_env_drops.insert(decl.local, drop);
                }
                self.owned_closure_env_locals.insert(decl.local);
                self.register_cleanup(decl.local);
            }
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }
        if is_drop_owned_object(&decl.ty) {
            self.register_owned_object_cleanup(decl, span, out);
            return;
        }
        // A local of an enum that owns a `string` payload needs a
        // tag-keyed scope-exit `DropEnumPayload`. The inline value is a
        // single owner, so two shapes must NOT register a second drop of
        // the same payload (both `DropEnumPayload`s would free the active
        // variant's owned fields twice — a double-free), symmetric with the
        // `FreeArray` / `WeakDec` collapse:
        //   - a bare `let b = a` re-bind of an already-owned enum local
        //     (`peel_to_local` + `owned_enum_locals`),
        //   - a projection `let e = obj.enumField` reading a
        //     container-owned enum field (released by the container's
        //     synthesised `DropEnumPayload`; `peel_to_local` returns `None`
        //     for a `Field`, so without the projection check `e` was
        //     wrongly a fresh owner).
        // Plus the `moved_out` / `explicit_freed` skips.
        if let HirType::User(enum_id) = &decl.ty {
            if self.owning_enums.contains(enum_id) {
                let init = decl.init.as_ref();
                let is_alias = init
                    .and_then(peel_to_local)
                    .is_some_and(|src| self.owned_enum_locals.contains(&src))
                    || init.is_some_and(init_reads_projection);
                let moved_or_freed = self.moved_out.contains(&decl.local)
                    || self.explicit_freed.contains(&decl.local);
                if !is_alias && !moved_or_freed {
                    self.owned_enum_locals.insert(decl.local);
                    self.register_cleanup(decl.local);
                } else if init.is_some_and(init_reads_projection) && !moved_or_freed {
                    // A projection alias still claims the slot (no drop) so a
                    // downstream `let f = e` re-bind collapses onto it rather
                    // than re-registering its own drop of the container-owned
                    // payload.
                    self.owned_enum_locals.insert(decl.local);
                }
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                return;
            }
        }
        // A stdlib handle-class local (`HirType::User(id)`, `id` a key of
        // `handle_teardowns`) is a shared scalar `i64` registry index. A
        // `let m2 = m` copies the handle, so two locals name one registry
        // slot; a naive per-local `close` releases it twice
        // (`handles::release` reconstructs a `Box` — a double-free / SIGSEGV,
        // never a silent no-op). Collapse it like a `Weak<T>` slot, keyed on
        // the backing local via `peel_to_local` + `owned_handle_locals`, so
        // the handle is `close`d exactly once:
        //   - a bare `let m2 = m` re-bind of an already-owned handle, or
        //   - a projection `let m2 = obj.handleField` reading a
        //     container-owned handle,
        // registers NO second teardown. Plus the `moved_out` / `explicit_freed`
        // skips: a handle passed to an `own` param / stored / returned
        // surrenders ownership to its new holder, so a scope-exit `close` here
        // too could double-release it — leave it to the new owner (a leak at
        // worst, the memory-safe direction). Only handle classes that declare
        // a `close` teardown are tracked; the rest are never auto-closed.
        if let HirType::User(handle_id) = &decl.ty {
            if self.handle_teardowns.contains_key(handle_id) {
                let init = decl.init.as_ref();
                let is_alias = init
                    .and_then(peel_to_local)
                    .is_some_and(|src| self.owned_handle_locals.contains(&src))
                    || init.is_some_and(init_reads_projection);
                let moved_or_freed = self.moved_out.contains(&decl.local)
                    || self.explicit_freed.contains(&decl.local);
                if !is_alias && !moved_or_freed {
                    self.owned_handle_locals.insert(decl.local);
                    self.register_cleanup(decl.local);
                } else if !moved_or_freed {
                    // Any alias (a bare re-bind OR a container-field
                    // projection) claims the slot WITHOUT a teardown, so a
                    // deeper `let m3 = m2` chain collapses onto it too — the
                    // handle is `close`d exactly once however long the chain.
                    self.owned_handle_locals.insert(decl.local);
                }
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                return;
            }
        }
        // A `HeapShared<T>` and a `Nullable<Shared<T>>` (the value
        // `Weak.upgrade` recovers) each need a null-safe strong refcount
        // dec, balanced one-for-one by `refcount_balance`'s `RefcountInc`
        // at every alias site — so each alias keeps its own dec (no
        // collapse). A `Weak<T>` (`HeapWeak`) is different: it is released
        // with a `WeakDec` that has NO `WeakInc` counterpart in the HIR,
        // so `refcount_balance` cannot raise the weak count at an alias.
        // Its alias balancing is therefore a *collapse* — like an array
        // buffer — handled separately just below.
        let is_strong_shared = decl.ty.is_strong_refcounted();
        let is_weak = matches!(decl.ty, HirType::HeapWeak(_));
        if is_heap_array(&decl.ty) {
            // A dynamic `T[]` buffer (the `FreeArray` path) is a single-owner
            // libc backing: freed once no matter how many local names reach it.
            // Skip a binding that does not own the backing — a second
            // `FreeArray` of a buffer another owner already frees would
            // double-free. Four such shapes, symmetric with the `DropArray`
            // path (`register_owned_object_cleanup`):
            //   - a bare `let b = a` re-bind of an already-owned local
            //     (`peel_to_local` + `owned_array_locals`; `OriginMap` is blind
            //     to array buffers, so this is the notion the reassignment
            //     defuse shares),
            //   - a projection `let b = obj.buf` / `arr[i]` reading a
            //     container-owned `T[]` field/element (freed by the container's
            //     synthesised destructor — `peel_to_local` returns `None` here,
            //     so without the projection check `b` was wrongly a fresh owner),
            //   - a `moved_out` local (passed `own` — the callee frees it),
            //   - an `explicit_freed` local (`free(a)`).
            let init = decl.init.as_ref();
            let is_alias = init
                .and_then(peel_to_local)
                .is_some_and(|src| self.owned_array_locals.contains(&src))
                || init.is_some_and(init_reads_projection);
            let moved_or_freed =
                self.moved_out.contains(&decl.local) || self.explicit_freed.contains(&decl.local);
            if !is_alias && !moved_or_freed {
                self.owned_array_locals.insert(decl.local);
                self.register_cleanup(decl.local);
            } else if init.is_some_and(init_reads_projection) && !moved_or_freed {
                // A projection alias still claims the slot (no cleanup) so a
                // downstream `let c = b` re-bind collapses onto it rather than
                // re-registering its own free of the container-owned buffer.
                self.owned_array_locals.insert(decl.local);
                // Record a field-projection alias (`let oldBuf = self.f`) so
                // that when `self.f` is later reassigned — abandoning this
                // buffer — the alias is promoted to its sole owner and freed
                // at scope exit (`promote_field_aliases`).
                if let Some(key) = init.and_then(projection_field_key) {
                    self.field_aliases.entry(key).or_default().push(decl.local);
                }
            }
        } else if is_strong_shared {
            // The strong-refcount bindings are the opposite of a single-owner
            // buffer — a `HeapShared<T>` and a `Nullable<HeapShared<T>>` each
            // keep their own scope-exit dec, balanced one-for-one by the
            // matching `RefcountInc` that `refcount_balance` prepends at
            // every alias site. Which is why the dec is *not* unconditional:
            // both halves read the one co-ownership verdict
            // (`hir_shared::rc_coownership`), so a binding whose inc could
            // not be emitted — an alias reached through an effectful chain,
            // `make().sharedField` — gets no dec either. Emitting it anyway
            // decrements a count this binding never raised, freeing the
            // object out from under the field it still lives in.
            //
            // None of `moved_out` / `explicit_freed` may skip the dec when it
            // IS due: passing a `Shared` as a call argument is a borrow — the
            // callee never decs a parameter — so this binding still owns its
            // own strong count. Should the callee retain the value (store it
            // into a field), that field store raises the count on the codegen
            // side, so the two owners stay balanced. `free()` is not legal on
            // a `Shared`.
            if scope_exit_dec_due(decl.init.as_ref(), &self.local_tys) {
                self.register_cleanup(decl.local);
            }
        } else if is_weak {
            // A `Weak<T>` is released with a `WeakDec` that has no `WeakInc`
            // counterpart, so `refcount_balance` cannot raise the weak count
            // at an alias. A naive per-alias `WeakDec` would therefore
            // double-decrement: `let w2 = w1` produces two `WeakDec`s over a
            // weak count that `downgrade` raised only once → the second dec
            // underflows (release: wrap to u32::MAX leak; debug: the runtime
            // tripwire aborts). Collapse the weak slot exactly like an array
            // buffer — `peel_to_local` + `owned_weak_locals` — so an alias of
            // an already-owned weak reuses the existing `WeakDec` and the
            // slot is decremented exactly once.
            let init = decl.init.as_ref();
            // A bare `let w2 = w1` re-bind of an already-owned weak, or a
            // projection `let w2 = obj.weakField` reading a container-owned
            // `Weak<T>` field (released by the container's synthesised
            // `WeakDec`): neither owns the weak slot, so neither emits a
            // second `WeakDec` — a per-alias dec has no `WeakInc` to balance
            // it, so a second would underflow the weak count (double-free).
            let is_alias = init
                .and_then(peel_to_local)
                .is_some_and(|src| self.owned_weak_locals.contains(&src))
                || init.is_some_and(init_reads_projection);
            // A weak local moved into a container slot (`arr[i] = w`, or a
            // generic `list.add(w)`) surrenders its weak reference to that slot,
            // whose teardown emits the matching `WeakDec` (the array-element
            // `ArrayElementCleanup::WeakDec` path). Keeping this binding's own
            // scope-exit `WeakDec` too would decrement one `downgrade` twice →
            // weak underflow / double-free. Skip on `moved_out` exactly like the
            // owned-array / enum / owned-object branches above.
            let moved_or_freed =
                self.moved_out.contains(&decl.local) || self.explicit_freed.contains(&decl.local);
            if !is_alias && !moved_or_freed {
                self.owned_weak_locals.insert(decl.local);
                self.register_cleanup(decl.local);
            } else if init.is_some_and(init_reads_projection) && !moved_or_freed {
                // Claim the slot (no dec) so a downstream `let w3 = w2`
                // re-bind collapses onto it instead of re-registering.
                self.owned_weak_locals.insert(decl.local);
            }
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
            // Recorded before the skips, not after. The skips decide who owes
            // the release; the plan describes the allocation, and a binding
            // the user frees by hand needs it most — that `free(a)` is the
            // only release the buffer will get, and without the plan it aims
            // at the payload instead of the `[capacity|length]` base.
            self.buffer_plans.insert(decl.local, plan);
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
        } else if self.escape_unproven
            && decl
                .init
                .as_ref()
                .is_some_and(|init| matches!(init.kind, HirExprKind::HeapAlloc(_)))
        {
            // A bare `new T()` that stayed `HeapAlloc`. Where escape promotion
            // *did* cover this body, that shape means "escaped, some other owner
            // frees it": a non-escaping `new T()` would already have become a
            // `StackAlloc` and taken the `stack_alloc_class_with_dtor` branch
            // above. Where it did not, the shape proves nothing and this scope
            // may still be the sole owner — so the same scope-exit release a
            // factory-return local gets is registered, filtered by the ordinary
            // `moved_out` / `explicit_freed` skips.
            //
            // Two bodies are uncovered, and the second is why this is not spelled
            // `is_async`: `promote_stack_allocations` skips an `async fn`
            // wholesale (a promotion would die at every suspend-return), and it
            // does not run at all at `-O0`. Reading the absence of an optional
            // pass as a proof is what made a user's `drop()` silently not fire
            // and its object leak (ledger §0.0.4).
            let skip =
                self.moved_out.contains(&decl.local) || self.explicit_freed.contains(&decl.local);
            if !skip {
                self.register_cleanup(decl.local);
            }
        }
        out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
    }
}
