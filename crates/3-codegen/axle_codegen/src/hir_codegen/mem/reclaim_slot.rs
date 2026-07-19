//! `HirStmtKind::ReclaimSlot` lowering — release the displaced element of
//! one owned collection slot **before** a mutator overwrites it.
//!
//! Pipeline role: transcribes the `ReclaimSlot { place, cleanup }` node the
//! `axle_sema` reclaim rewrite stamps ahead of a `self.<arr>[slot] = elem`
//! store. `place` is the `receiver[idx]` read of the slot being overwritten;
//! this loads its current value, skips a null slot (the same null-skip the
//! `FreeArray` per-element walk applies over sparse capacity), and dispatches
//! on the sema-stamped [`ArrayElementCleanup`] disposition — reusing the
//! per-slot cleanup emitters verbatim: exactly one iteration of
//! `alloc::array_free::emit_element_walk` without the loop.
//!
//! Entry invariant: the disposition is already decided by sema (CONV-001) —
//! codegen re-derives nothing and keeps no `EmitState` mirror (CONV-004).
//! Exit invariant: the current block continues at `reclaim.cont`, so the
//! following store lowers into a live block.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::array_free::{emit_dtor_then_free, emit_free_string_slot};
use crate::hir_codegen::alloc::refcount::{emit_refcount_dec_with_drop, PointerNullability};
use crate::hir_codegen::alloc::transitions::emit_weak_dec_slot;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{ArrayElementCleanup, HirExpr};

/// Lower a single-slot reclaim: load `place`'s current value, skip if null,
/// else apply `cleanup`.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    place: &HirExpr,
    cleanup: &ArrayElementCleanup,
) -> Result<(), CodegenError> {
    // `None` carries no release; sema does not emit a `ReclaimSlot` for a POD
    // element, but guard defensively so the load / null-check is skipped.
    if matches!(cleanup, ArrayElementCleanup::None) {
        return Ok(());
    }

    // Load the value currently in the slot through the same addressing the
    // following store uses (`place` carries the store's `idx_signedness` /
    // bounds policy), yielding the displaced element pointer.
    let elem = cg.lower_expr(place)?.expect_pointer("reclaim_slot")?;

    let parent_fn = cg
        .ir()
        .insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| internal_err(msg::REFCOUNT_DEC_NO_INSERT_BLOCK))?;
    let cleanup_bb = cg.ir().append_in(parent_fn, labels::LL_RECLAIM_CLEANUP_BB);
    let cont_bb = cg.ir().append_in(parent_fn, labels::LL_RECLAIM_CONT_BB);

    // Null slot (an unwritten capacity cell or a cleared tombstone) has
    // nothing to release — mirror the walk's null-skip.
    let is_null = cg.ir().is_null(elem, labels::LL_RECLAIM_IS_NULL)?;
    cg.ir().cond_br(is_null, cont_bb, cleanup_bb)?;

    cg.ir().position(cleanup_bb);
    match cleanup {
        // Handled above; enumerated so a new disposition variant breaks here.
        ArrayElementCleanup::None => {}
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
        ArrayElementCleanup::DtorThenFree(class) => emit_dtor_then_free(cg, Some(*class), elem)?,
        // A displaced `Weak<U>` slot: release only its weak reference
        // (null-safe), never a strong dtor/free — the pointed-to `U` a live
        // strong owner still holds must survive the overwrite.
        ArrayElementCleanup::WeakDec => emit_weak_dec_slot(cg, elem)?,
    }
    if !cg.current_block_is_terminated() {
        cg.ir().br(cont_bb)?;
    }

    cg.ir().position(cont_bb);
    Ok(())
}
