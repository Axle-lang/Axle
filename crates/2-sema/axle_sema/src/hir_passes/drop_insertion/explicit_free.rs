//! The release a user writes by hand — `free(x)`.
//!
//! Entry invariant: the operand type passed `is_freeable` at lowering. Exit
//! invariant: the storage is released exactly once, whoever else also names it.
//!
//! Two questions, and the pass answers both here because they are the same
//! question asked of the two ends of one allocation:
//!
//! * **what shape is the release** — a `T[N](v)` buffer is headerless and, on
//!   the huge tier, must be unmapped at its exact original size rather than
//!   handed to `libc::free`. Neither fact is recoverable from the operand's
//!   type, so the release reads the plan the declaration filed;
//! * **who else releases it** — a field a container's teardown also releases
//!   is *cleared* by the free, so the teardown finds nothing. A destructor is
//!   written once per class and cannot know that one instance's field was
//!   released by hand; the slot is where that fact can live.

use axle_diagnostics::Span;
use axle_hir::{
    AccessBytes, HirAssignExpr, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, LocalId,
    NodeBuilder,
};

use super::collectors::{peel_to_local, projection_field_key, PlaceRoot};
use super::release::{Backed, ContainerSlot, Withheld};
use super::Walker;

impl Walker<'_> {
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
    /// Freeing a **place** a container also releases clears that place, so the
    /// container's teardown finds nothing left to release — see
    /// [`Self::clear_freed_place`].
    pub(super) fn free_stmt(&mut self, ptr: HirExpr, span: Span, out: &mut Vec<HirStmt>) {
        let clear = self.clear_freed_place(&ptr, span);
        let plan = peel_to_local(&ptr).and_then(|l| self.buffer_plan(l));
        out.push(match plan {
            Some(plan) => HirStmt::new(
                HirStmtKind::DropArray {
                    has_header: plan.has_header,
                    free_size: plan.huge_size,
                    ptr,
                },
                span,
            ),
            None => HirStmt::new(HirStmtKind::Free(ptr), span),
        });
        out.extend(clear);
    }

    /// The store that empties the place a user's `free` just released, when
    /// that place is a field a container's teardown releases too.
    ///
    /// `free(bx.data)` releases the buffer; `bx`'s destructor then releases
    /// `bx.data` again, because a destructor is written once per *class* and
    /// cannot know that one instance's field was freed by hand. Nothing in
    /// this pass can teach it — so the store itself carries the fact: the
    /// field is set to null, and every field release the destructor
    /// synthesiser emits is null-safe by construction (`FreeArray` and
    /// `DropOwnedObject { nullable: true }` guard on it, `libc::free(NULL)`
    /// and the refcount/weak decrements are no-ops on null). The release
    /// stays synchronised with the allocation through the slot that holds it.
    ///
    /// Only a place with a **simple** receiver is cleared — `self.f`, `x.f` —
    /// which is what [`projection_field_key`] resolving means. A complex
    /// receiver (`make().f`) is left alone rather than re-evaluated: the store
    /// would run the receiver's side effects a second time, and a leak is the
    /// side to err on.
    fn clear_freed_place(&mut self, ptr: &HirExpr, span: Span) -> Option<HirStmt> {
        let slot = self.freed_container_slot(ptr)?;
        // Clearing works because every field release the destructor
        // synthesiser emits skips a null slot: `FreeArray` guards on the buffer
        // pointer, `DropOwnedObject` is emitted `nullable: true`, a class-less
        // `HeapOwned` field is a plain `libc::free`, and the refcount / weak
        // decrements carry `PointerNullability::MaybeNull`. A new
        // `FieldCleanup` variant carries its null-skip or it is not one.
        //
        // The place is spoken for: nothing else in this scope may file a
        // release against the storage it held. This one runs *during* the walk,
        // so a local that had already claimed the field's backing — `let old =
        // self.buf;` before the `free` — stops holding the release here, and
        // must leave the emission stack with it.
        let displaced = self.releases.withhold(
            Backed::Field(slot.root, slot.index),
            Withheld::ReleasedByHand,
        );
        self.honour(displaced);
        // The receiver is rebuilt from its root rather than cloned, for two
        // reasons that point the same way: a clone would duplicate the
        // subtree's `HirNodeId`s, which every id-keyed side table reads as one
        // node, and it would re-evaluate whatever the receiver expression
        // does. A root is a `self` or a bare local — neither.
        let receiver_kind = match slot.root {
            PlaceRoot::SelfRecv => HirExprKind::SelfExpr,
            PlaceRoot::Local(id) => HirExprKind::Local(LocalId::new(id)),
        };
        let receiver = self.build_expr(span, slot.receiver_ty.clone(), receiver_kind);
        let null = self.build_expr(span, slot.field_ty.clone(), HirExprKind::NullLiteral);
        let store = self.build_expr(
            span,
            slot.field_ty.clone(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(receiver),
                    index: slot.index,
                    origin: slot.origin,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(null),
            }),
        );
        Some(HirStmt::new(HirStmtKind::Expression(store), span))
    }

    /// The container place the storage this `free` releases is *also* reached
    /// through, whichever way the operand spells it.
    ///
    /// Two spellings, one fact. `free(bx.data)` names the place outright.
    /// `let a = bx.data; free(a);` names a local — and the local reaches the
    /// same storage, which the ledger knows because the declaration merged the
    /// two names onto one backing. Deciding from the *spelling* is exactly the
    /// drift that made three ways of writing the same free behave three ways.
    fn freed_container_slot(&self, ptr: &HirExpr) -> Option<ContainerSlot> {
        if let HirExprKind::Field(field) = &ptr.kind {
            let (root, index) = projection_field_key(ptr)?;
            return Some(ContainerSlot {
                root,
                index,
                origin: field.origin,
                receiver_ty: field.receiver.ty.clone(),
                field_ty: ptr.ty.clone(),
            });
        }
        self.container_slot_of(peel_to_local(ptr)?)
    }
}
