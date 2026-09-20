//! Per-binding ownership reasoning for the drop-insertion walker.
//!
//! `handle_variable_decl` decides, for each `let`, whether the binding owns a
//! heap allocation this scope must release at exit — and, if so, which cleanup
//! shape (`RefcountDec` / `FreeArray` / `DropArray` / `WeakDec` /
//! `DropEnumPayload` / `DropOwnedObject`). Split out of `handle_stmt` because
//! this per-binding reasoning is the densest part of the walker.
//!
//! Every single-owner shape files its release through the one door,
//! [`Walker::file_release`], which joins the backing the initialiser reaches
//! before it claims: an alias, a container projection, a moved-out or
//! explicitly-freed binding all come back refused, and only a granted claim
//! reaches the scope stack. Every shape goes through the same three ledger
//! operations — see the [`super::release`] module — rather than a per-shape
//! skip list restated beside each branch, which is how two branches come to
//! disagree about what a claim means.
//!
//! The exception is `HeapShared<T>`: its aliases are exactly-*balanced* by
//! `refcount_balance`, not exactly-*once*, so each keeps its own dec and it
//! registers directly.

use axle_hir::{HirExprKind, HirStmt, HirStmtKind, HirType, LocalId};

use axle_hir_facts::ownership::rc::scope_exit_dec_due;

use super::collectors::collect_exit_escaping_locals;
use super::release::ReleasePlan;
use super::{classify_array_buffer_init, is_drop_owned_object, Walker};
use crate::error::SemanticError;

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
        // The innermost open block is this binding's own. Recorded for every
        // `let`, before any ownership question is asked, because the binding
        // that later inherits an abandoned backing is the one that owed
        // nothing here — see `Walker::decl_scope`.
        self.decl_scope.insert(decl.local, self.current_scope());
        // Snapshot the owned-local cleanups active while `init` runs —
        // before this binding is registered — so a throwing call in the
        // initialiser unwinds them on the synthesized post-call edge.
        if let Some(init) = &decl.init {
            self.stamp_throwing_calls(init, span);
            self.record_borrow_alias(decl.local, init);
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
            if !self.dtor_elided_containers.contains(&decl.local) {
                // Two names on one stack object (`let b = a`, `a = c`) would
                // otherwise each run the destructor over the now-shared
                // storage, freeing its owned fields twice.
                self.file_release(
                    decl.local,
                    decl.init.as_ref(),
                    ReleasePlan::StackDtor(class),
                );
            }
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }
        // A struct value whose fields own heap storage. Same `StackDtor` as a
        // stack-promoted class, and the same reason: the frame reclaims the
        // value itself, the fields' buffers are what needs releasing. Filed
        // through the one door, so a copy of another struct lands on that
        // backing and comes back `Held` rather than freeing it twice.
        if let Some(struct_id) = self.struct_value_with_dtor(&decl) {
            self.file_release(
                decl.local,
                decl.init.as_ref(),
                ReleasePlan::StackDtor(struct_id),
            );
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }
        // `let g = make(...)` where `make` returns a fresh heap-env closure:
        // this binding is the environment's sole owner, so it frees it once
        // at scope exit via `DropClosureEnv`. The stamped layout names each
        // co-owned `Shared<T>` field whose strong count the teardown drops
        // before freeing the buffer (empty for a scalar-only env).
        //
        // A directly-bound `Closure` literal is NOT filed here: a heap-env
        // literal has escaped (`env_tier` is `Heap` only when escape analysis
        // could not prove non-escape), so its owner is whoever it escaped to
        // and freeing it here could dangle. The `Return` handler's escape-skip
        // covers a `return g` that hands the closure back to the caller.
        if matches!(decl.ty, HirType::Function(_))
            && self.call_returns_owned_closure(decl.init.as_ref())
        {
            let layout = self
                .closure_env_drop_of(decl.init.as_ref())
                .unwrap_or_default();
            self.file_release(
                decl.local,
                decl.init.as_ref(),
                ReleasePlan::ClosureEnv(layout),
            );
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }
        if is_drop_owned_object(&decl.ty) {
            self.register_owned_object_cleanup(decl, span, out);
            return;
        }
        // A local of an enum that owns a `string` payload needs a tag-keyed
        // scope-exit `DropEnumPayload`. The inline value is a single owner, so
        // a second name reaching it — a `let b = a` re-bind, a projection
        // `let e = obj.enumField` whose payload the container's own
        // `DropEnumPayload` already releases — must not register a second drop
        // of the same payload.
        if let HirType::User(enum_id) = &decl.ty {
            if self.owning_enums.contains(enum_id) {
                self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                return;
            }
        }
        // A stdlib handle-class local is a shared scalar `i64` registry index.
        // `let m2 = m` copies the handle, so two locals name one registry slot,
        // and a per-local `close` releases it twice — `handles::release`
        // reconstructs a `Box`, so that is a double free / SIGSEGV, never a
        // silent no-op. A handle moved out (an `own` param, a store, a return)
        // surrenders ownership to its new holder, which is the withheld case.
        // Only handle classes that declare a `close` teardown are tracked; the
        // rest are never auto-closed.
        if let HirType::User(handle_id) = &decl.ty {
            if self.handle_teardowns.contains_key(handle_id) {
                self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                return;
            }
        }
        // A `HeapShared<T>` and a `Nullable<Shared<T>>` (the value
        // `Weak.upgrade` recovers) each need a null-safe strong refcount
        // dec, balanced one-for-one by `refcount_balance`'s `RefcountInc`
        // at every alias site — so each alias keeps its own dec (no
        // collapse, and no ledger). A `Weak<T>` (`HeapWeak`) is different: it
        // is released with a `WeakDec` that has NO `WeakInc` counterpart in
        // the HIR, so `refcount_balance` cannot raise the weak count at an
        // alias. Its alias balancing is therefore a *collapse* — like an array
        // buffer — handled just below.
        let is_strong_shared = decl.ty.is_strong_refcounted();
        let is_weak = matches!(decl.ty, HirType::HeapWeak(_));
        if decl.ty.is_dynamic_array() {
            // A dynamic `T[]` buffer (the `FreeArray` path) is a single-owner
            // libc backing: freed once no matter how many local names reach
            // it. A projection `let b = obj.buf` / `arr[i]` reads storage the
            // container's synthesised destructor frees; a re-bind `let b = a`
            // reaches a buffer another binding already releases.
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
        } else if is_strong_shared {
            // The strong-refcount bindings are the opposite of a single-owner
            // buffer — each keeps its own scope-exit dec, balanced one-for-one
            // by the matching `RefcountInc` that `refcount_balance` prepends at
            // every alias site. Which is why the dec is *not* unconditional:
            // both halves read the one co-ownership verdict
            // (`axle_hir_facts::ownership::rc`), so a binding whose inc could not
            // be emitted — an alias reached through an effectful chain,
            // `make().sharedField` — gets no dec either. Emitting it anyway
            // decrements a count this binding never raised, freeing the object
            // out from under the field it still lives in.
            //
            // A moved-out / explicitly-freed skip would be wrong here: passing
            // a `Shared` as a call argument is a borrow — the callee never decs
            // a parameter — so this binding still owns its own strong count.
            // Should the callee retain the value, that field store raises the
            // count on the codegen side and the two owners stay balanced.
            // `free()` is not legal on a `Shared`.
            if scope_exit_dec_due(decl.init.as_ref(), &self.local_tys)
                && !self.consumed_by_transition(decl.local)
            {
                self.register_cleanup(decl.local);
            }
        } else if is_weak {
            // A `Weak<T>` is released with a `WeakDec` that has no `WeakInc`
            // counterpart, so `refcount_balance` cannot raise the weak count at
            // an alias. A naive per-alias `WeakDec` would therefore
            // double-decrement: `let w2 = w1` produces two `WeakDec`s over a
            // weak count that `downgrade` raised only once → the second dec
            // underflows (release: wrap to u32::MAX leak; debug: the runtime
            // tripwire aborts). A weak local moved into a container slot
            // (`arr[i] = w`, `list.add(w)`) surrenders its weak reference to
            // that slot, whose teardown emits the matching `WeakDec` — the
            // withheld case.
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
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
        // fresh libc allocation the escape pass cannot stack-promote and that
        // this scope still owns — file a scope-exit dtor-then-free. A recovery
        // that is itself consumed (passed as an argument, stored) is withheld,
        // and its new owner frees it.
        // Join first, decide after. Every other single-owner shape files
        // unconditionally, so `file_release` joins the backing for it; this one
        // files on a *provenance* — an allocation, a call proven to hand back
        // storage the caller owns — and a bare `let c = b` matches none of them.
        // Leaving the join behind the decision is what let `c` stay outside the
        // ledger entirely: the withholding filed against `b`'s backing never
        // reached it, and both names released the same object.
        self.join_backing(decl.local, decl.init.as_ref());
        let recovered = decl
            .init
            .as_ref()
            .is_some_and(|init| matches!(init.kind, HirExprKind::TryUnwrapShared(_)));
        if recovered {
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }
        // A headerless heap array buffer (`T[N](v)`, typed `HeapOwned<T>` by
        // `promote_array_size`) is a libc/mmap allocation this scope owns —
        // file a tier-aware scope-exit `DropArray`, carrying the plan the
        // allocation determined. `classify_array_buffer_init` returns `None`
        // for a stack-promoted (alloca) or arena buffer, or an unknown-size
        // huge buffer — leave those un-freed.
        if let Some(plan) = decl.init.as_ref().and_then(classify_array_buffer_init) {
            // The plan reaches the ledger even when the claim is refused: it
            // describes the allocation, not the releaser, and a binding the
            // author frees by hand needs it most — that `free(a)` is the only
            // release the buffer will get, and without the plan it aims at the
            // payload instead of the `[capacity|length]` base.
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::Buffer(plan));
        } else if self.adopted_params.contains(&decl.local) {
            // The entry binding of a solely-owned `own` parameter. Its
            // provenance is not in the initialiser — a bare parameter is
            // neither an allocation nor a call — it is the convention:
            // `own` transferred the object, and `sole_owned_params` proved
            // nothing in this body hands it on. This scope is its only owner.
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
        } else if self.call_returns_fresh_owned(decl.init.as_ref()) {
            // `let m = make()` where `make` provably returns a FRESH owned
            // object (`returns_owned_fresh`): this scope is its sole owner, so
            // free it at scope exit. The fresh-return gate excludes a returned
            // alias (`return this`), so this never double-frees; the
            // return-referenced skip fires at the `Return` site.
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
        } else if let Some(alloc) = heap_alloc_of(decl.init.as_ref()) {
            // A bare `new T()` still on the heap. Whether this scope owes its
            // release is the **stamp**, never the shape: a confined allocation
            // is a `HeapAlloc` too until the promotion rewrites it, and the
            // promotion is optional and skips an `async fn` body wholesale.
            // Reading the shape leaks every confined allocation the promotion
            // did not rewrite, and double-frees every escaping one if read the
            // other way.
            if alloc.escape.is_unproven() {
                self.errors.push(SemanticError::pass_schedule_invalid(
                    "drop_insertion: this allocation carries no escape verdict",
                    decl.init.as_ref().map_or(self.fn_span, |i| i.span),
                ));
            }
            if alloc.escape.is_confined() {
                self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
            }
        }
        out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
    }

    /// Record what a `let`'s initialiser may hand storage back from, so an
    /// exit reading this binding keeps that storage's owner alive
    /// ([`super::borrow_alias`]).
    ///
    /// The set is the one the exit would compute had the initialiser been
    /// written inside the `return`, which is the point: the two spellings must
    /// not answer differently. A fresh allocation names no local and records
    /// nothing, so the walk over every declaration costs only the shapes that
    /// do reach one.
    ///
    /// Two refusals. A **value primitive** is excluded for the reason the exit
    /// excludes it — a scalar copy cannot alias freed storage. A call **proven**
    /// to hand the caller sole ownership is excluded because its result aliases
    /// nothing that existed before it, and recording against it would keep a
    /// receiver alive for a buffer it never owned.
    fn record_borrow_alias(&mut self, local: LocalId, init: &axle_hir::HirExpr) {
        if init.ty.is_value_primitive() || self.call_returns_fresh_owned(Some(init)) {
            return;
        }
        let sources = collect_exit_escaping_locals(init, self.facts, self.strings)
            .into_iter()
            .filter(|source| !self.release_is_a_count(*source))
            .collect();
        self.borrow_aliases.record(local, sources);
    }

    /// Is `local`'s scope-exit release a **count** operation rather than a
    /// release of the block?
    ///
    /// A `Shared<T>` decrements and a `Weak<T>` collapses its slot; the block
    /// goes back to the allocator only once the count reaches zero, which is
    /// what already makes an alias of one safe — `refcount_balance` paired it.
    /// Withholding the decrement would not protect the result, it would keep
    /// an object alive the program let die: `let w = Shared::downgrade(s);
    /// return w;` must still drop `s`, or `Weak::upgrade` recovers a payload
    /// that is supposed to be gone.
    fn release_is_a_count(&self, local: LocalId) -> bool {
        self.local_tys
            .get(&local)
            .is_some_and(|ty| ty.is_strong_refcounted() || matches!(ty, HirType::HeapWeak(_)))
    }
}

/// The allocation an initialiser makes on the heap, when it makes one.
///
/// Peels nothing: only a bare `new T()` in initialiser position carries the
/// verdict this scope reads. A value reached through a call, a field or a cast
/// was allocated elsewhere and its release is decided elsewhere.
fn heap_alloc_of(init: Option<&axle_hir::HirExpr>) -> Option<&axle_hir::HirAllocation> {
    match &init?.kind {
        HirExprKind::HeapAlloc(alloc) => Some(alloc),
        _ => None,
    }
}
