//! Which release a `let` owes its scope, and the filing of it.
//!
//! ```text
//!  let x = init;
//!    │
//!    ├─ before    the block of x, the releases a call of init that raises
//!    │            owes, and what x may be a view of
//!    ├─ what does x hold?     walk::bound_storage
//!    ├─ file its release      one line per kind, below
//!    └─ emit the declaration, then the flags its release reads
//! ```
//!
//! A release is filed through one door, [`Walker::file_release`]. It joins the storage
//! the initialiser reaches before it claims, so an alias, a projection, a moved-out or
//! an explicitly freed name all come back refused.
//!
//! Two kinds have no claim behind them. A strong count is *balanced*, one release per
//! name, where a claim is *once* per storage. A task handle is a scalar, not storage.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayElementCleanup, PointerNullability};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_facts::ownership::rc::scope_exit_dec_due;

use super::bound_storage::BoundStorage;
use super::walker::Walker;
use crate::error::SemanticError;
use crate::hir_analyses::alloc_routing::{
    classify_array_buffer_init, classify_constant_libc_buffer, ArrayBufferDrop,
};
use crate::hir_passes::memory::drop_insertion::bindings::flag_minting::FlagIntent;
use crate::hir_passes::memory::drop_insertion::ledger::release::ReleasePlan;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;
use crate::hir_passes::memory::drop_insertion::PASS_NAME;

impl Walker<'_> {
    /// File the release `decl` owes, and emit it.
    pub(super) fn handle_variable_decl(
        &mut self,
        mut decl: HirVariableDecl,
        span: Span,
        flag: FlagIntent,
        out: &mut Vec<HirStmt>,
    ) {
        self.note_declaration(&decl, span, flag);
        self.make_ready_for_later_stores(&mut decl, span);
        let flags = self.file_release_of_declaration(&decl, span);

        out.push(HirStmt::new(HirStmtKind::VariableDecl(decl), span));
        out.extend(flags);
    }

    /// Record what the walk needs of every `let`, whether or not it owns anything.
    ///
    /// Read before the name is registered: a call of the initialiser that raises
    /// releases what was owned until then, and not the name it was about to fill.
    fn note_declaration(&mut self, decl: &HirVariableDecl, span: Span, flag: FlagIntent) {
        self.decl_scope.insert(decl.local, self.current_scope());
        self.file_bound_heap_site(decl, flag);
        if let Some(init) = &decl.init {
            self.stamp_throwing_calls(init, span);
            self.record_borrow_alias(decl.local, init);
        }
    }

    /// Shape a declaration some later statement writes again.
    ///
    /// - A buffer declared with no value is given the null: a path that leaves before the
    ///   store runs the release too, over a slot that must be written. The store files
    ///   that release ([`Self::claim_store_release`]).
    /// - A task handle a store hands over is cleared after that store.
    fn make_ready_for_later_stores(&mut self, decl: &mut HirVariableDecl, span: Span) {
        if decl.init.is_none() && decl.ty.is_dynamic_array() {
            self.awaiting_store_release.insert(decl.local);
            self.local_nullability
                .insert(decl.local, PointerNullability::MaybeNull);
            let null = self.build_expr(span, decl.ty.clone(), HirExprKind::NullLiteral);
            decl.init = Some(null);
        }
        if self.handle_stores.tracks(decl.local) {
            decl.mutability = Mutability::Mutable;
        }
    }

    /// File the release of what `decl` holds. The answer is the flags that release
    /// reads, declared after the `let`.
    fn file_release_of_declaration(&mut self, decl: &HirVariableDecl, span: Span) -> Vec<HirStmt> {
        let local = decl.local;
        let init = decl.init.as_ref();
        let mut flags = Vec::new();
        match self.storage_bound_by(decl) {
            BoundStorage::TaskHandle => self.register_cleanup(local),
            BoundStorage::FrameObject(class) => {
                self.file_frame_site(init, span);
                // The object of an elided container has its children in the frame too, and
                // its destructor would hand each of them to the allocator.
                if !self.dtor_elided_containers.contains(&local) {
                    self.file_release(local, init, ReleasePlan::StackDtor(class));
                }
            }
            BoundStorage::StructValue(class) => {
                flags = self.file_struct_value_release(decl, class, span);
            }
            BoundStorage::InlineElements => {
                self.file_release_acquired(local, ReleasePlan::ByType);
            }
            BoundStorage::ClosureEnvironment(environment) => {
                self.file_release(local, init, ReleasePlan::ClosureEnv(environment));
            }
            BoundStorage::Choice { plan, exits } => {
                self.file_frame_site(init, span);
                self.file_release_on(local, init, plan, exits);
            }
            BoundStorage::Object => self.file_object_release(decl),
            BoundStorage::StdlibHandle => {
                let exits = self.exits_closing_a_handle(local);
                self.file_release_on(local, init, ReleasePlan::ByType, exits);
            }
            BoundStorage::Buffer => {
                let plan = self
                    .constant_libc_buffer(decl)
                    .map_or(ReleasePlan::ByType, ReleasePlan::Buffer);
                self.file_release(local, init, plan);
            }
            BoundStorage::StrongCount => {
                self.file_counted_site(init, span);
                if self.owes_its_count(decl) {
                    self.register_cleanup(local);
                }
            }
            BoundStorage::OwningEnum | BoundStorage::WeakCount => {
                self.file_release(local, init, ReleasePlan::ByType);
            }
            BoundStorage::Nothing => {}
        }
        flags
    }

    /// A handle a task was lent is closed at the normal exits only: where a raise skips
    /// the await, the task may still read the slot.
    fn exits_closing_a_handle(&self, local: LocalId) -> ExitPaths {
        match self.joined_locals.contains(&local) {
            true => ExitPaths::NormalExitsOnly,
            false => ExitPaths::EveryExit,
        }
    }

    /// Whether the strong count `decl` names is its own to give back.
    ///
    /// `refcount_balance` takes one for each name it cannot do without. A name it proved
    /// to need none, or whose count a transition consumed, has none to return.
    fn owes_its_count(&self, decl: &HirVariableDecl) -> bool {
        !self.net_zero_pairs.contains(&decl.local)
            && scope_exit_dec_due(decl.init.as_ref(), &self.local_tys)
            && !self.consumed_by_transition(decl.local)
    }

    /// The buffer plan of a `T[]` local initialised by a constant-count libc
    /// `new T[k]`, never re-bound and only ever indexed or measured, whose
    /// elements need no per-slot walk.
    ///
    /// Such a local's tier is its initialiser's, so its release is the libc
    /// `free` that pairs with the `malloc`. Any other `T[]` may hold a buffer of
    /// either tier and is released through the dispatcher that reads the header,
    /// and an owning element type is released by the `FreeArray` walk.
    fn constant_libc_buffer(&self, decl: &HirVariableDecl) -> Option<ArrayBufferDrop> {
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

    /// File the release of the object `decl` points at, when this scope obtained it.
    ///
    /// The storage is joined first, owed or not: `let c = b` states no origin of its
    /// own, and a name missing from the ledger is one that could release `b` again.
    fn file_object_release(&mut self, decl: &HirVariableDecl) {
        let init = decl.init.as_ref();
        self.join_backing(decl.local, init);

        if self.is_handed_an_object(decl) {
            self.file_release(decl.local, init, ReleasePlan::ByType);
        } else if let Some(buffer) = init.and_then(classify_array_buffer_init) {
            // Filed even where the claim will be refused: a hand-written `drop a` reads
            // the plan to find the base of the allocation.
            self.file_release(decl.local, init, ReleasePlan::Buffer(buffer));
        } else if let Some(exits) = init.and_then(|init| self.exits_owed_by_allocation(init)) {
            self.file_release_on(decl.local, init, ReleasePlan::ByType, exits);
        }
    }

    /// Whether the object `decl` names came to this scope as its sole owner.
    ///
    /// | Its initialiser is | The proof |
    /// |---|---|
    /// | `try_unwrap` | the last count gave the object back |
    /// | the `own` parameter it stands for | the caller gave it, and this body hands it on to nobody |
    /// | `await f` | the launch of `f` hands its value over |
    /// | a call | the callee returns a fresh object, never an alias |
    fn is_handed_an_object(&self, decl: &HirVariableDecl) -> bool {
        let Some(init) = &decl.init else {
            return false;
        };
        matches!(init.kind, HirExprKind::TryUnwrapShared(_))
            || self.adopted_params.contains(&decl.local)
            || self.awaited.awaited_owned(init)
            || self.callee_returns().hands_over_value(init)
    }

    /// The exits that release the object a bare `new T()` makes.
    ///
    /// Read off the decision filed for the site, never off the shape: a confined object
    /// and one that escapes are both allocated this way.
    fn exits_owed_by_allocation(&mut self, init: &HirExpr) -> Option<ExitPaths> {
        let HirExprKind::HeapAlloc(alloc) = &init.kind else {
            return None;
        };
        if alloc.escape.is_unproven() {
            self.errors.push(SemanticError::lowering_invariant_broken(
                PASS_NAME,
                "this allocation carries no escape verdict",
                init.span,
            ));
        }
        self.exits_owed_at(init.id)
    }

    /// A store into a value-less owning buffer is where that binding
    /// **acquires** its value: file the release the declaration could not, in
    /// the block that owns the binding. Every path that exits before the store
    /// releases the null the declaration wrote, so one cleanup serves them all.
    pub(super) fn claim_store_release(&mut self, e: &HirExpr) {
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
    /// Two refusals. **Plain data** is excluded for the reason the exit
    /// excludes it: its copy cannot alias freed storage. A call **proven**
    /// to hand the caller sole ownership is excluded because its result aliases
    /// nothing that existed before it, and recording against it would keep a
    /// receiver alive for a buffer it never owned.
    fn record_borrow_alias(&mut self, local: LocalId, init: &HirExpr) {
        let is_plain_data = self.tables.exit_retention.leaves_as_plain_data(init);
        if is_plain_data || self.callee_returns().hands_over_value(init) {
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
