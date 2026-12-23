//! Per-binding ownership reasoning for the drop-insertion walker.
//!
//! `handle_variable_decl` decides, for each `let`, whether the binding owns a
//! heap allocation this scope must release at exit — and, if so, which cleanup
//! shape (`RefcountDec` / `FreeArray` / `DropArray` / `WeakDec` /
//! `DropEnumPayload` / `DropOwnedObject`). Split out of `walk::stmt` because
//! this per-binding reasoning is the densest part of the walker.
//!
//! Every single-owner shape files its release through the one door,
//! [`Walker::file_release`], which joins the backing the initialiser reaches
//! before it claims: an alias, a container projection, a moved-out or
//! explicitly-freed binding all come back refused, and only a granted claim
//! reaches the scope stack.
//!
//! Every shape goes through the same three ledger operations — see the
//! `ledger::release` module — rather than a per-shape skip list restated beside
//! each branch, which is how two branches come to disagree about what a claim
//! means.
//!
//! The exception is `HeapShared<T>`: its aliases are exactly-*balanced* by
//! `refcount_balance`, not exactly-*once*, so each keeps its own dec and it
//! registers directly.

use axle_common::Mutability;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayElementCleanup, PointerNullability};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_facts::ownership::rc::scope_exit_dec_due;

use super::walker::Walker;
use crate::error::SemanticError;
use crate::hir_analyses::alloc_routing::classify_array_buffer_init;
use crate::hir_analyses::alloc_routing::{
    classify_constant_libc_buffer, reclaimed_with_frame, ArrayBufferDrop,
};
use crate::hir_passes::memory::drop_insertion::bindings::drop_flags::FlagIntent;
use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;
use crate::hir_passes::memory::drop_insertion::PASS_NAME;

impl Walker<'_> {
    /// Register the scope-exit cleanup a `VariableDecl` contributes (if any)
    /// and re-emit the declaration. Routes each owning-binding shape to its
    /// cleanup; a non-owning binding is emitted verbatim.
    pub(super) fn handle_variable_decl(
        &mut self,
        mut decl: axle_hir::stmt::HirVariableDecl,
        span: axle_diagnostics::Span,
        flag: FlagIntent,
        out: &mut Vec<HirStmt>,
    ) {
        // The innermost open block is this binding's own. Recorded for every
        // `let`, before any ownership question is asked, because the binding
        // that later inherits an abandoned backing is the one that owed
        // nothing here — see `Walker::decl_scope`.
        self.decl_scope.insert(decl.local, self.current_scope());
        self.file_bound_heap_site(&decl, flag);

        // Snapshot the owned-local cleanups active while `init` runs —
        // before this binding is registered — so a throwing call in the
        // initialiser unwinds them on the synthesized post-call edge.
        if let Some(init) = &decl.init {
            self.stamp_throwing_calls(init, span);
            self.record_borrow_alias(decl.local, init);
        }

        // A value-less owning buffer starts at null. Its first store may sit in
        // a branch, so a path that exits before one must still release the
        // slot, and null releases nothing; the store itself files the release.
        if decl.init.is_none() && decl.ty.is_dynamic_array() {
            self.awaiting_store_release.insert(decl.local);
            self.local_nullability
                .insert(decl.local, PointerNullability::MaybeNull);
            let null = self.build_expr(span, decl.ty.clone(), HirExprKind::NullLiteral);
            decl.init = Some(null);
        }
        // An abandoned `Future<T>` handle (see `handles::abandoned`).
        if self.file_abandoned_handle_release(decl.local) {
            let mut decl = decl;

            // A tracked handle is handed over by a store, which clears the local
            // after it, so the local is written after its declaration whatever
            // the source said.
            if self.handle_stores.tracks(decl.local) {
                decl.mutability = Mutability::Mutable;
            }
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }

        // Track every binding whose type carries a heap allocation we own.
        // The emit-site looks the type back up to pick the right cleanup
        // shape (`RefcountDec` / `FreeArray` / `LibcFree`).
        if let Some(class) = self.stack_alloc_class_with_dtor(&decl) {
            self.file_frame_site(decl.init.as_ref(), span);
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

        // A struct value whose fields own heap storage: the frame reclaims the
        // value, so the `StackDtor` releases only the fields' buffers — those
        // its literal took, when it carries others (`walk::carried_fields`).
        // Filed through the one door, so a copy of another struct comes back
        // `Held` rather than freed twice.
        if let Some(struct_id) = self.struct_value_with_dtor(&decl) {
            let flags = self.file_struct_value_release(&decl, struct_id, span);
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            out.extend(flags);
            return;
        }

        // A `T[N]` in the frame whose struct elements hold storage, proven the
        // only route to it. The proof is the acquisition: the literal that
        // filled the slots has no backing of its own to derive one from.
        if self.sole_object_owners.contains(&decl.local)
            && self.inline_value_elements(&decl.ty).is_some()
        {
            self.file_release_acquired(decl.local, ReleasePlan::ByType);
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }

        // `let g = make(...)` returning a fresh heap-env closure: this binding
        // is the environment's sole owner, so it files a scope-exit
        // `DropClosureEnv`, whose stamped layout names each co-owned `Shared<T>`
        // field the teardown drops.
        //
        // A directly-bound `Closure` literal is NOT filed: a heap-env literal
        // has escaped (`env_tier` is `Heap` only when non-escape could not be
        // proven), so freeing it here could dangle — the `Return` handler's
        // escape-skip covers `return g`.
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
        // `let a = c ? new A() : new B()`: one release, filed against whichever
        // arm ran. An initialiser no single release serves falls through to the
        // shapes below, which file nothing for it.
        if let Some((plan, exits)) = self.branch_release_plan(&decl) {
            self.file_frame_site(decl.init.as_ref(), span);
            self.file_release_on(decl.local, decl.init.as_ref(), plan, exits);
            out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
            return;
        }
        if self.owned_object_drop(&decl.ty).is_some() {
            self.register_owned_object_cleanup(decl, span, out);
            return;
        }

        // An owning-payload enum local needs a tag-keyed `DropEnumPayload`,
        // but the inline value is a single owner: a re-bind or a projection
        // must not register a second drop of the same payload.
        if let HirType::User(enum_id) = &decl.ty {
            if self.tables.owning_enums.contains(enum_id) {
                self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                return;
            }
        }

        // A stdlib handle-class local is a shared `i64` registry index, so
        // `let m2 = m` makes two locals name one slot; a per-local `close`
        // would `Box`-reconstruct and free it twice. A handle moved out (an
        // `own` param, a store, a return) is the withheld case.
        if let HirType::User(handle_id) = &decl.ty {
            if self.tables.handle_teardowns.contains_key(handle_id) {
                // A task may still read the slot where a raise skips its await.
                let exits = match self.joined_locals.contains(&decl.local) {
                    true => ExitPaths::NormalExitsOnly,
                    false => ExitPaths::EveryExit,
                };
                self.file_release_on(decl.local, decl.init.as_ref(), ReleasePlan::ByType, exits);
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                return;
            }
        }

        // A strong `Shared` binding needs a null-safe dec, balanced by
        // `refcount_balance`'s inc at every alias site, so each alias keeps
        // its own. A `Weak<T>` is different: its `WeakDec` has no `WeakInc`
        // counterpart, so alias balancing is a collapse, handled below.
        let is_strong_shared = decl.ty.is_strong_refcounted();
        let is_weak = matches!(decl.ty, HirType::HeapWeak(_));
        if decl.ty.peel_nullable().is_dynamic_array() {
            // A buffer in a frame slot or in the frame's arena is reclaimed by
            // the frame: filing the dispatcher free would hand a stack or
            // arena address to `libc::free`. Asked of the classifier the
            // allocation site reads, so the two cannot disagree.
            if decl.init.as_ref().is_some_and(reclaimed_with_frame) {
                out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
                return;
            }

            // A dynamic `T[]` buffer (the `FreeArray` path) is a single-owner
            // libc backing: freed once however many local names reach it, and a
            // projection or re-bind reaches storage another owner already
            // releases.
            let plan = self
                .constant_libc_buffer(&decl)
                .map_or(ReleasePlan::ByType, ReleasePlan::Buffer);
            self.file_release(decl.local, decl.init.as_ref(), plan);
        } else if is_strong_shared {
            self.file_counted_site(decl.init.as_ref(), span);
            // Each strong binding keeps its own scope-exit dec, balanced by the
            // inc `refcount_balance` prepends at every alias site — no inc, no
            // dec. A call argument is a borrow, so a moved-out skip would still
            // own its count. A binding `refcount_balance` stamped net-zero took
            // no share, so it owes no release either.
            if !self.net_zero_pairs.contains(&decl.local)
                && scope_exit_dec_due(decl.init.as_ref(), &self.local_tys)
                && !self.consumed_by_transition(decl.local)
            {
                self.register_cleanup(decl.local);
            }
        } else if is_weak {
            // A `WeakDec` has no `WeakInc` counterpart, so a naive per-alias dec
            // would double-decrement (`let w2 = w1` over a count `downgrade`
            // raised once) and underflow. A weak local moved into a container
            // slot surrenders its reference to that slot's teardown instead.
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
        }
        out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
    }

    /// The buffer plan of a `T[]` local initialised by a constant-count libc
    /// `new T[k]`, never re-bound and only ever indexed or measured, whose
    /// elements need no per-slot walk.
    ///
    /// Such a local's tier is its initialiser's, so its release is the libc
    /// `free` that pairs with the `malloc`. Any other `T[]` may hold a buffer of
    /// either tier and is released through the dispatcher that reads the header,
    /// and an owning element type is released by the `FreeArray` walk.
    fn constant_libc_buffer(
        &self,
        decl: &axle_hir::stmt::HirVariableDecl,
    ) -> Option<ArrayBufferDrop> {
        let element = decl.ty.array_element()?;
        let plain_elements = matches!(
            self.classify_array_element(element, decl.local),
            ArrayElementCleanup::None
        );
        if !self.index_only.holds(decl.local) || !plain_elements {
            return None;
        }
        classify_constant_libc_buffer(decl.init.as_ref()?)
    }

    /// Register the scope-exit cleanup for an `is_drop_owned_object` binding
    /// — a `try_unwrap` recovery, a heap array buffer, an awaited result, or a
    /// fresh owned object from a call.
    ///
    /// A plain surviving `HeapAlloc` has ESCAPED (`escape_promote` would have
    /// rewritten a non-escaping `new T()` to `StackAlloc`), so it is left for
    /// its new owner to free — except one whose every escape is a launch the
    /// frame awaits, which the frame releases at its normal exits only
    /// (`ExitPaths::NormalExitsOnly`).
    fn register_owned_object_cleanup(
        &mut self,
        decl: axle_hir::stmt::HirVariableDecl,
        span: axle_diagnostics::Span,
        out: &mut Vec<HirStmt>,
    ) {
        // `Shared.try_unwrap` recovers a fresh libc allocation this scope still
        // owns — a dtor-then-free. Join the backing first, or a bare `let c =
        // b` (matching no provenance) misses the ledger and double-releases.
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
        // `promote_array_size`) is a libc/mmap allocation this scope owns — file
        // a tier-aware `DropArray`. A stack/arena or unknown-size huge buffer
        // classifies `None` and is left un-freed.
        if let Some(plan) = decl.init.as_ref().and_then(classify_array_buffer_init) {
            // The plan reaches the ledger even when the claim is refused: it
            // describes the allocation, not the releaser, and a hand-`drop a`
            // needs it most — without it the free aims at the payload, not the
            // `[capacity|length]` base.
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::Buffer(plan));
        } else if self.adopted_params.contains(&decl.local) {
            // The entry binding of a solely-owned `own` parameter: its
            // provenance is the convention, not the initialiser — `own`
            // transferred the object and `sole_owned_params` proved this body
            // hands it on to no one.
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
        } else if decl
            .init
            .as_ref()
            .is_some_and(|init| self.awaited.awaited_owned(init))
        {
            // `let o = await f;` where `f`'s launch is proven to hand its value
            // over — the proof a `let o = target(args)` is released under. A
            // target that may return an alias leaves `o` to its real owner.
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
        } else if self.call_returns_fresh_owned(decl.init.as_ref()) {
            // `let m = make()` where `make` provably returns a FRESH owned
            // object (`returns_owned_fresh`): this scope frees it at exit. A
            // returned alias (`return this`) is excluded here and skipped at the
            // `Return` site.
            self.file_release(decl.local, decl.init.as_ref(), ReleasePlan::ByType);
        } else if let Some((init, alloc)) = heap_alloc_of(decl.init.as_ref()) {
            // A bare `new T()` still on the heap: whether this scope owes its
            // release is the decision its facts earn, never the shape — a
            // confined allocation is a `HeapAlloc` too, so reading the shape
            // leaks confined ones and double-frees escaping ones. An escaping
            // allocation is still the frame's until it leaves its block
            // (`bindings::departing`), which takes the release off there.
            if alloc.escape.is_unproven() {
                self.errors.push(SemanticError::lowering_invariant_broken(
                    PASS_NAME,
                    "this allocation carries no escape verdict",
                    init.span,
                ));
            }
            if let Some(paths) = self.exits_owed_at(init.id) {
                self.file_release_on(decl.local, decl.init.as_ref(), ReleasePlan::ByType, paths);
            }
        }
        out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
    }

    /// A store into a value-less owning buffer is where that binding
    /// **acquires** its value: file the release the declaration could not, in
    /// the block that owns the binding. Every path that exits before the store
    /// releases the null the declaration wrote, so one cleanup serves them all.
    pub(super) fn claim_store_release(&mut self, e: &axle_hir::expr::HirExpr) {
        let HirExprKind::Assign(a) = &e.kind else {
            return;
        };
        let HirLValue::Local(local) = &a.target else {
            return;
        };
        if !self.awaiting_store_release.remove(local) {
            return;
        }
        let Some(scope) = self.decl_scope.get(local).copied() else {
            return;
        };
        self.file_release_in(*local, Some(&a.value), ReleasePlan::ByType, scope);
    }

    /// Record what a `let`'s initialiser may hand storage back from, so an
    /// exit reading this binding keeps that storage's owner alive
    /// (`bindings::borrow_alias`).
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
    fn record_borrow_alias(&mut self, local: LocalId, init: &axle_hir::expr::HirExpr) {
        if init.ty.is_value_primitive() || self.call_returns_fresh_owned(Some(init)) {
            return;
        }
        let sources: Vec<LocalId> = self
            .tables
            .exit_retention
            .locals_kept_by(init)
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
    ///
    /// Withholding the decrement would not protect the result, it would keep
    /// an object alive the program let die: `let w = downgrade s;
    /// return w;` must still drop `s`, or `upgrade` recovers a payload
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
fn heap_alloc_of(
    init: Option<&axle_hir::expr::HirExpr>,
) -> Option<(&axle_hir::expr::HirExpr, &axle_hir::expr::HirAllocation)> {
    let init = init?;
    match &init.kind {
        HirExprKind::HeapAlloc(alloc) => Some((init, alloc)),
        _ => None,
    }
}
