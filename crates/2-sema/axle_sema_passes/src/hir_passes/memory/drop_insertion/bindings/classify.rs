//! Which cleanup shape a binding needs — the two classification hooks.
//!
//! # Pipeline role
//!
//! Split from `walk::walker_ops`, which *emits* cleanups: scope-exit decs,
//! loop-scope tracking, the return-temp minter. These two answer the question
//! that comes first — given a declaration, what kind of teardown does it owe?
//! One reads a `StackAlloc` of a destructor-bearing class, the other a local
//! `T[]`'s element type.
//!
//! # Entry / exit invariants
//!
//! Entry: the destructor registry is populated (`synth_destructors` has run and
//! `drop_insertion` rebuilt its table from `program.functions`). Exit: every
//! answer is a shape the emitters can lower, and a `None` means *no* cleanup is
//! owed here — never "one is owed but unclassified".

use axle_hir::expr::HirExprKind;
use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::ty::ElementClassFacts;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayElementCleanup, ElementOwnership, SlotOwnership};

use crate::hir_passes::memory::drop_insertion::program::owned_object::{self, OwnedObjectDrop};
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// `true` when `id` names a heap class — not an inline struct/enum and not
    /// a stdlib handle, whose value is a registry index.
    pub(in super::super) fn is_heap_class(&self, id: TypeId) -> bool {
        axle_hir::program::is_heap_class(self.tables.types, self.tables.handle_classes, id)
    }

    /// The release a single-heap-object binding owes, answered against this
    /// program's trait set — the one fact the binding's type cannot carry.
    pub(in super::super) fn owned_object_drop(&self, ty: &HirType) -> Option<OwnedObjectDrop> {
        owned_object::owned_object_drop(ty, |id| self.tables.trait_ids.contains(&id))
    }

    /// Returns the class [`TypeId`] if `decl.init` is a `StackAlloc` of a class
    /// that owns a user destructor. The cleanup pass pairs that binding with a
    /// `HirStmtKind::StackDtor` so the dtor runs before the frame pops —
    /// without this hook the dtor would never fire for stack-promoted objects.
    pub(in super::super) fn stack_alloc_class_with_dtor(
        &self,
        decl: &axle_hir::stmt::HirVariableDecl,
    ) -> Option<TypeId> {
        let init = decl.init.as_ref()?;
        // The widening to `T | null` a nullable local's initialiser carries is
        // the same storage under another type.
        let HirExprKind::StackAlloc(alloc) = &init.peel_casts().kind else {
            return None;
        };
        // A rebound local gets none: the registration names the *local* and
        // codegen runs the destructor over whatever it holds at scope exit — a
        // **double** teardown once the new storage runs its own. Withholding
        // only leaks, the safe direction.
        if self.rebound_locals.contains(&decl.local) {
            return None;
        }
        if self.tables.destructors.contains(&alloc.ty) {
            Some(alloc.ty)
        } else {
            None
        }
    }

    /// The struct [`TypeId`] if `decl` binds a **struct value** whose type owns
    /// heap fields, so the same `StackDtor` releases them before the frame
    /// pops.
    ///
    /// A struct has no header and no counter: nothing about the value says who
    /// frees the buffers its fields hold. So this answers only **which**
    /// cleanup shape the binding would take, and leaves *whether* it owes one
    /// to the release door — which asks `acquisition_of` for a stated origin
    /// and refuses the claim otherwise, without this function having to list
    /// the ways a binding can fail to own what it names. A copy of another
    /// local aliases onto its backing, a field read is the container's, a call
    /// nothing proves fresh is unproven, and a literal handed a buffer from
    /// elsewhere states no origin at all.
    ///
    /// Keying on the binding's **type** rather than on the shape of its
    /// initialiser is what lets a struct returned by value out of a call be
    /// released: the caller's binding is the value's only name, and
    /// `returns_fresh` is what proved it.
    ///
    /// A rebound local keeps its teardown here, where a class local loses
    /// one — and the difference is what a local of each *is*. A class local
    /// holds a **pointer**, so rebinding points it at storage this
    /// declaration never allocated and the teardown would run over somebody
    /// else's object. A struct local **is** the storage: rebinding overwrites
    /// its fields in place, so a teardown over its address releases whatever
    /// they hold at that moment, which is exactly what is owed.
    ///
    /// What the rebinding displaced is a separate release, owed at the store
    /// rather than at scope exit, and it is not this function's.
    pub(in super::super) fn struct_value_with_dtor(
        &self,
        decl: &axle_hir::stmt::HirVariableDecl,
    ) -> Option<TypeId> {
        let HirType::User(tid) = &decl.ty else {
            return None;
        };
        (self.tables.struct_values.contains(tid) && self.tables.destructors.contains(tid))
            .then_some(*tid)
    }

    /// Per-slot cleanup for a local `T[]`'s element type, resolved
    /// against this walker's destructor registry via the shared
    /// [`axle_hir_core::verdict::ArrayElementCleanup::classify`].
    ///
    /// Both faces of the evidence are answered here, and neither is answered
    /// by the element type.
    ///
    /// A local `string[]` is [`SlotOwnership::Borrowed`] — its elements may be
    /// literals, borrows, or aliased into a collection, and only a
    /// collection's stamped backing field owns them (see `synth_destructors`) —
    /// except the one an awaited join minted from children each proven to
    /// hand its string over.
    ///
    /// A local `T[]` of an owned class is `Owned` exactly when
    /// `elements::elem_ownership` proved this binding the only route to the
    /// objects its slots hold — the buffer's own initialiser, every store a
    /// fresh owner, and no appearance that could hand a slot on. The same set
    /// answers both: it holds a `string[]` only by the join.
    ///
    /// Which way it runs: withheld evidence abandons the elements at teardown
    /// (a leak); granted evidence that was wrong is two `free`s on one
    /// address. The `local` is therefore part of the question — the same
    /// element type answers differently for two bindings, because ownership is
    /// a fact about the binding and never about the type.
    pub(in super::super) fn classify_array_element(
        &self,
        elem: &HirType,
        local: LocalId,
    ) -> axle_hir_core::verdict::ArrayElementCleanup {
        let slots = if self.sole_object_owners.contains(&local) {
            SlotOwnership::Owned
        } else {
            SlotOwnership::Borrowed
        };
        ArrayElementCleanup::classify_with_facts(
            elem,
            ElementClassFacts {
                has_dtor: |class| self.tables.destructors.contains(&class),
                is_trait: |id| self.tables.trait_ids.contains(&id),
                is_heap_class: |id| self.is_heap_class(id),
                is_struct_value: |id| self.tables.struct_values.contains(&id),
            },
            ElementOwnership {
                strings: slots,
                objects: slots,
                buffers: slots,
            },
        )
    }
}
