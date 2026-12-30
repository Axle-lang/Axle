//! The release a user writes by hand — `drop x`.
//!
//! Entry invariant: the operand type passed `is_freeable` at lowering. Exit
//! invariant: the storage is released exactly once, whoever else also names it.
//!
//! Two questions, and the pass answers both here because they are the same
//! question asked of the two ends of one allocation:
//!
//! * **what shape is the release** — a `T[N](v)` buffer is headerless and, on
//!   the huge tier, must be unmapped at its exact original size rather than
//!   handed to `libc::free`; an owned object runs its destructor first. The
//!   first is not recoverable from the operand's type, so a local's release is
//!   the one its scope exit would have taken;
//! * **who else releases it** — a field a container's teardown also releases
//!   is *cleared* by the free, so the teardown finds nothing. A destructor is
//!   written once per class and cannot know that one instance's field was
//!   released by hand; the slot is where that fact can live.

use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::AccessBytes;

use axle_hir::build::{refresh_subtree_ids, NodeBuilder};
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirTryCatchStmt};

use axle_sema_decisions::{Blocker, Outcome};

use super::drop_flags::FlagState;
use crate::hir_passes::memory::drop_insertion::decision::journal::{
    note_name_release, ReleaseSite,
};
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ContainerSlot, Withheld};
use crate::hir_passes::memory::drop_insertion::program::collectors::{FieldHolder, RootedField};
use crate::hir_passes::memory::drop_insertion::program::owned_object::OwnedObjectKind;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Lower a user-written `drop x` to the release its operand actually
    /// needs.
    ///
    /// The operand's *type* is not enough to pick the deallocator: a `T[N](v)`
    /// buffer is headerless and, on the huge tier, must be unmapped at its
    /// exact original size, yet `promote_array_size` types it `HeapOwned<T>`,
    /// indistinguishable from a single object; an owning-element array must
    /// walk its slots before the buffer goes. So a **local** operand takes the
    /// very statement its scope exit would have taken ([`Self::mk_dec_stmt`]),
    /// which is what makes an explicit release and an implicit one the same
    /// release — there is one chooser, and the two cannot drift.
    ///
    /// Any other operand is released by what its own type says. An owned
    /// object (class or trait) runs its destructor before its block goes, under
    /// a null guard because a projection may already have been emptied; a
    /// dynamic `T[]` field keeps the header-reading `Free`, whose element walk
    /// belongs to the container's teardown; a raw `ptr<T>` is the libc
    /// allocation itself.
    ///
    /// Freeing a **place** a container also releases clears that place, so the
    /// container's teardown finds nothing left to release — see
    /// [`Self::clear_freed_place`].
    pub(in super::super) fn free_stmt(&mut self, ptr: HirExpr, span: Span, out: &mut Vec<HirStmt>) {
        let ptr_local = ptr.peel_to_local();
        let clear = self
            .clear_freed_place(&ptr, span)
            .or_else(|| self.clear_freed_slot(&ptr, span));
        let release = match self.local_release(&ptr, span) {
            Some(stmt) => stmt,
            None => self.operand_release(ptr, span),
        };
        // From here on the backing a hand-written `drop local` released is spoken
        // for, unless a drop flag answers which path ran it.
        match ptr_local.and_then(|local| self.flag_of(local)) {
            Some(flag) => out.push(self.departure_mark(flag, span)),
            None => {
                if let Some(local) = ptr_local {
                    self.withdraw_release(local, Withheld::ReleasedByHand);
                }
            }
        }
        out.push(release);
        out.extend(clear);
    }

    /// The body of a `defer`, with each `drop local` written directly in it
    /// lowered here, where the `defer` registers.
    ///
    /// From that point every exit of the frame runs the body, so the drop
    /// takes effect there for the exit chain: the local's own scope release
    /// is withdrawn (or its flag set) exactly as a `drop` written at that
    /// statement would do, and an exit taken before the `defer` still
    /// releases the local. A drop nested deeper in the body runs on some
    /// exits only; the pre-walk withholds its local outright
    /// (`ReleasedElsewhere::freed_by_deferred_body`) and it is left as written.
    pub(in super::super) fn lower_deferred_drops(&mut self, body: HirStmt) -> HirStmt {
        let span = body.span;
        match body.kind {
            HirStmtKind::Free(ptr) if ptr.peel_to_local().is_some() => {
                let mut out = Vec::new();
                self.free_stmt(ptr, span, &mut out);
                HirStmt::new(HirStmtKind::Block(HirBlock::new(out, span)), span)
            }
            HirStmtKind::Block(mut block) => {
                for stmt in mem::take(&mut block.stmts) {
                    match stmt.kind {
                        HirStmtKind::Free(ptr) if ptr.peel_to_local().is_some() => {
                            self.free_stmt(ptr, stmt.span, &mut block.stmts);
                        }
                        kind => block.stmts.push(HirStmt::new(kind, stmt.span)),
                    }
                }
                HirStmt::new(HirStmtKind::Block(block), span)
            }
            kind => HirStmt::new(kind, span),
        }
    }

    /// Settle, ahead of a `try`, each `drop local` written directly in its
    /// `finally` whose local the pre-walk left to this walk.
    ///
    /// The `finally` runs on every way out of the `try`, and the exit that
    /// copies it releases the local right behind that copy. The local's scope
    /// release must be gone before the `try` body is walked: withdrawn, or its
    /// flag set. An exit
    /// taken before the `try` still releases the local. The drop itself is
    /// lowered where the walk meets it, inside the `finally`.
    pub(in super::super) fn settle_finally_drops(
        &mut self,
        tc: &HirTryCatchStmt,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let Some(finally_block) = &tc.finally_block else {
            return;
        };
        let dropped = finally_block
            .stmts
            .iter()
            .filter_map(|stmt| stmt.kind.dropped_by_hand())
            .filter_map(HirExpr::peel_to_local);
        let unsettled: Vec<LocalId> = dropped
            .filter(|local| !self.releases.is_withheld(&Backed::Local(*local)))
            .collect();
        for local in unsettled {
            match self.flag_of(local) {
                Some(flag) => out.push(self.flag_assignment(flag, FlagState::Set, span)),
                None => self.withdraw_release(local, Withheld::ReleasedByHand),
            }
        }
    }

    /// The scope-exit statement for the local `ptr` names, when it is a type a
    /// `drop` can release and the pass tracks the binding.
    fn local_release(&mut self, ptr: &HirExpr, span: Span) -> Option<HirStmt> {
        let local = ptr.peel_to_local()?;
        let ty = self.local_tys.get(&local)?;
        let releasable = ty.is_dynamic_array() || self.owned_object_drop(ty).is_some();
        releasable.then(|| self.mk_dec_stmt(local, span).guarded_against_null())
    }

    /// The release for a `drop` whose operand is not a tracked local, read off
    /// the operand's own type.
    fn operand_release(&mut self, ptr: HirExpr, span: Span) -> HirStmt {
        let Some(owned) = self.owned_object_drop(&ptr.ty) else {
            return HirStmt::new(HirStmtKind::Free(ptr), span);
        };
        let kind = match owned.kind {
            OwnedObjectKind::Class => HirStmtKind::DropOwnedObject {
                class_id: ptr.ty.peel_class_id(),
                ptr,
                nullable: true,
            },
            OwnedObjectKind::Trait(trait_id) => HirStmtKind::DropTraitObject {
                trait_id,
                ptr,
                nullable: true,
            },
        };
        HirStmt::new(kind, span)
    }

    /// The store that empties the slot a `drop a[i]` just released.
    ///
    /// The array's own teardown walks every non-null slot, so a slot released
    /// by hand and left set would be released again, and the author would have
    /// to give the whole walk up to avoid it. Emptying the slot keeps the walk
    /// for the siblings and makes a second release of the same slot a no-op
    /// (a null operand is released under a guard). Only a slot that can be
    /// spelled twice is emptied (`HirIndexExpr::names_a_stable_slot`).
    pub(in super::super) fn clear_freed_slot(
        &mut self,
        ptr: &HirExpr,
        span: Span,
    ) -> Option<HirStmt> {
        let HirExprKind::Index(slot) = &ptr.kind else {
            return None;
        };
        if !slot.names_a_stable_slot() {
            self.note_slot_left_set(ptr);
            return None;
        }
        let receiver = self.named_again(&slot.receiver);
        let idx = self.named_again(&slot.idx);
        let null = self.build_expr(span, ptr.ty.clone(), HirExprKind::NullLiteral);
        let store = self.build_expr(
            span,
            ptr.ty.clone(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(receiver),
                    idx: Box::new(idx),
                    idx_signedness: slot.idx_signedness,
                    check: slot.check,
                    len_source: slot.len_source,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(null),
            }),
        );
        Some(HirStmt::new(HirStmtKind::Expression(store), span))
    }

    /// File that the slot `dropped` reads keeps the address it released.
    fn note_slot_left_set(&self, dropped: &HirExpr) {
        let site = ReleaseSite::Node {
            function: self.function,
            node: dropped.id,
        };
        let outcome = Outcome::Declined(Blocker::TemporaryHasNoName);
        note_name_release(site, outcome, "the slot of a `drop` is not emptied");
    }

    /// A second reading of `place`, with node ids of its own.
    fn named_again(&mut self, place: &HirExpr) -> HirExpr {
        let mut again = place.clone();
        refresh_subtree_ids(&mut again, self.node_ids());
        again
    }

    /// The store that empties the place a user's `free` just released, when
    /// that place is a field a container's teardown releases too.
    ///
    /// `drop bx.data` releases the buffer; `bx`'s destructor then releases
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
    /// which is what [`RootedField::read_by`] resolving means. A complex
    /// receiver (`make().f`) is left alone rather than re-evaluated: the store
    /// would run the receiver's side effects a second time, and a leak is the
    /// side to err on.
    fn clear_freed_place(&mut self, ptr: &HirExpr, span: Span) -> Option<HirStmt> {
        let slot = self.freed_container_slot(ptr)?;
        // Clearing works because every field release the destructor
        // synthesiser emits skips a null slot: `FreeArray` guards the pointer,
        // `DropOwnedObject` is `nullable: true`, a class-less `HeapOwned` field
        // is a plain `libc::free`, and refcount / weak decrements carry
        // `MaybeNull`. A new `ReleaseShape` variant carries its null-skip.
        //
        // The place is spoken for: nothing else may file a release against the
        // storage it held. A local that had already claimed the field's backing
        // (`let old = self.buf;` before the `free`) stops holding the release
        // here and must leave the emission stack with it.
        let displaced = self
            .releases
            .withhold(Backed::Field(slot.field), Withheld::ReleasedByHand);
        self.honour(displaced);
        // The receiver is rebuilt from its root rather than cloned: a clone
        // duplicates the subtree's `HirNodeId`s (read as one node by every
        // id-keyed table) and re-evaluates the receiver expression. A root is a
        // `self` or a bare local — neither re-evaluates.
        let receiver_kind = match slot.field.holder {
            FieldHolder::SelfRecv => HirExprKind::SelfExpr,
            FieldHolder::Local(id) => HirExprKind::Local(id),
        };
        let receiver = self.build_expr(span, slot.receiver_ty.clone(), receiver_kind);
        let null = self.build_expr(span, slot.field_ty.clone(), HirExprKind::NullLiteral);
        let store = self.build_expr(
            span,
            slot.field_ty.clone(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(receiver),
                    index: slot.field.index,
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
    /// Two spellings, one fact. `drop bx.data` names the place outright.
    /// `let a = bx.data; drop a;` names a local — and the local reaches the
    /// same storage, which the ledger knows because the declaration merged the
    /// two names onto one backing. Deciding from the *spelling* is exactly the
    /// drift that made three ways of writing the same free behave three ways.
    fn freed_container_slot(&self, ptr: &HirExpr) -> Option<ContainerSlot> {
        if let HirExprKind::Field(field) = &ptr.kind {
            return Some(ContainerSlot {
                field: RootedField::read_by(ptr)?,
                origin: field.origin,
                receiver_ty: field.receiver.ty.clone(),
                field_ty: ptr.ty.clone(),
            });
        }
        self.container_slot_of(ptr.peel_to_local()?)
    }
}
