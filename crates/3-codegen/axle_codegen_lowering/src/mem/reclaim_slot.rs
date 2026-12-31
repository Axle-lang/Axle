//! `HirStmtKind::ReclaimSlot` lowering — release the displaced element of
//! one owned collection slot **before** a mutator overwrites it.
//!
//! Transcribes the `ReclaimSlot { place, cleanup }` node sema's reclaim rewrite
//! stamps ahead of a `self.<arr>[slot] = elem` store: `place` is the
//! `receiver[idx]` read of the slot being overwritten, so this loads its
//! current value, skips a null slot (the null-skip the `FreeArray` per-element
//! walk applies over sparse capacity), and dispatches on the sema-stamped
//! [`ArrayElementCleanup`] disposition, reusing the per-slot cleanup emitters
//! verbatim — exactly one iteration of `alloc::array_free::emit_element_walk`
//! without the loop.
//!
//! A slot holding a struct is the exception to the load: the value lies in the
//! slot, so its destructor is handed the slot's address and nothing is loaded
//! or tested — one iteration of the walk a `ValueDtor` teardown runs. A slot holding
//! a task is another: it is a number, and the runtime skips one that names no task.
//!
//! Entry invariant: `place` already carries the store's signedness / bounds
//! policy, and the disposition is already decided by sema — codegen
//! re-derives nothing and keeps no `EmitState` mirror. Exit
//! invariant: the current block continues at `reclaim.cont`, so the following
//! store lowers into a live block.
//!
//! Releasing a slot before the store that refills it is safe only under two
//! facts neither decided nor checkable here — the store's source may not read
//! the slot, and an unwritten capacity cell must read null. Both are sema's to
//! hold, and both are silent when they break; they are developed in the memory
//! lifecycle page.
//!
//! The per-slot emitters are the same ones the `FreeArray` walk calls, so the
//! reclaim and the array teardown can never disagree on how a `Shared`, a
//! `string` or a user class is released — the reclaim is that walk's body, once.

use axle_hir_core::verdict::ArrayElementCleanup;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::regions::{NullGuard, NullGuardLabels};

use crate::alloc::array_free::{
    emit_dtor_then_free, emit_free_buffer_slot, emit_free_string_slot, FreeDoor,
};
use crate::alloc::dtor;
use crate::alloc::refcount::{emit_refcount_dec_with_drop, PointerNullability};
use crate::alloc::trait_drop;
use crate::alloc::transitions::emit_weak_dec_slot;
use crate::assignment;
use crate::ctx::llvm_helpers::ExpectPointer;
use crate::error::CodegenError;
use crate::labels;
use crate::stmt::cleanup;
use crate::ProgramCodegen;

/// Lower a single-slot reclaim: load `place`'s current value, skip if null,
/// else apply `cleanup`.
pub(crate) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    place: &HirExpr,
    cleanup: &ArrayElementCleanup,
) -> Result<(), CodegenError> {
    // `None` carries no release; sema does not emit a `ReclaimSlot` for a POD
    // element, but guard defensively so the load / null-check is skipped.
    if matches!(cleanup, ArrayElementCleanup::None) {
        return Ok(());
    }

    // A struct slot is the value: its destructor takes the slot's address, and
    // an unwritten slot holds null handles each field release skips.
    if let ArrayElementCleanup::ValueDtor(struct_id) = cleanup {
        let slot = assignment::addr_of(cg, place)?.expect_pointer("reclaim_slot")?;
        return dtor::emit_if_any(cg, *struct_id, slot);
    }

    if matches!(cleanup, ArrayElementCleanup::CancelTask) {
        return cleanup::lower_cancel_future_handle(cg, place);
    }

    // Load the value currently in the slot through the same addressing the
    // following store uses (`place` carries the store's `idx_signedness` /
    // bounds policy), yielding the displaced element pointer.
    let elem = cg.lower_expr(place)?.expect_pointer("reclaim_slot")?;

    // Null slot (an unwritten capacity cell or a cleared tombstone) has
    // nothing to release — mirror the walk's null-skip.
    let guard = NullGuard::open(
        &cg.ir(),
        elem,
        NullGuardLabels {
            compare: labels::LL_RECLAIM_IS_NULL,
            work: labels::LL_RECLAIM_CLEANUP_BB,
            join: labels::LL_RECLAIM_CONT_BB,
        },
    )?;
    match cleanup {
        // Handled above; enumerated so a new disposition variant breaks here.
        ArrayElementCleanup::None
        | ArrayElementCleanup::ValueDtor(_)
        | ArrayElementCleanup::CancelTask => {}
        ArrayElementCleanup::FreeString => emit_free_string_slot(cg, elem)?,
        ArrayElementCleanup::RefcountDec(class, atomicity) => {
            // A displaced slot may be unwritten capacity (zero-initialised),
            // so it is null-checked regardless of the element's static type.
            emit_refcount_dec_with_drop(
                cg,
                elem,
                *class,
                *atomicity,
                PointerNullability::MaybeNull,
            )?
        }
        ArrayElementCleanup::DtorThenFree(class) => {
            emit_dtor_then_free(cg, Some(*class), elem, FreeDoor::Frame)?
        }

        // A displaced `Weak<U>` slot: release only its weak reference
        // (null-safe), never a strong dtor/free — the pointed-to `U` a live
        // strong owner still holds must survive the overwrite.
        ArrayElementCleanup::WeakDec => emit_weak_dec_slot(cg, elem)?,

        // A displaced `Trait` slot: the object's class — and therefore its
        // destructor — is a run-time fact, so the release is the tag dispatch.
        ArrayElementCleanup::TraitObject(trait_id) => {
            // The slot was null-checked above.
            trait_drop::release(cg, *trait_id, elem, PointerNullability::NonNull)?
        }

        // A displaced inner buffer of a `T[][]`: `place` reads the slot, so its
        // type is the buffer's.
        ArrayElementCleanup::FreeBuffer => emit_free_buffer_slot(cg, &place.ty, elem)?,
    }
    guard.close(&cg.ir())?;
    Ok(())
}
