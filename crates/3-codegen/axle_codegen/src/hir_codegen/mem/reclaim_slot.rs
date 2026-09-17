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
//! # The two premises this lowering rests on
//!
//! Releasing a slot **before** the store that refills it is only safe under two
//! facts neither decided nor checkable here. Both are sema's, and both are
//! silent when they break — the IR stays well-formed and the program reads
//! freed memory.
//!
//! **The store's source may not read the slot.** If the paired
//! `self.<arr>[slot] = <value>` could evaluate `<value>` out of the very slot
//! just released, this is a use-after-free. It cannot, because
//! `hir_builder::stdlib_class::instantiate::element_reclaim` mints a
//! `ReclaimSlot` only for a store whose source is a bare
//! `HirExprKind::Param(_)` — a value already on the stack, naming no memory.
//! The source-spelled `releaseSlot(arr, i)` path
//! (`hir_builder::stmt::release_slot`) pairs the reclaim with a store of the
//! empty value instead, which reads nothing either. Widen either gate to an
//! arbitrary expression and this file must sequence the load of `<value>`
//! ahead of the release.
//!
//! **An unwritten capacity cell must read null.** The null-skip below is what
//! keeps a walk over sparse capacity from tearing down whatever the allocator
//! left there, so the backing buffer has to have been zeroed. That is decided
//! elsewhere — `hir_analyses::alloc_routing::zero_data_for` stamps
//! `zero_data` on the `malloc<T>(n)`, and it decides from
//! `ArrayElementCleanup::classify` at the widest ownership, so every element
//! type reaching a non-`None` disposition here is also a type that buffer was
//! zeroed for. The two tables are separate (`element_reclaim`'s
//! `slot_ownership` names this file's dispositions) and both are exhaustive on
//! `HirType`, so a new element type is answered in each or compiles in
//! neither — a disposition minted here for a type `classify` calls `None`
//! would run a teardown over uninitialised bytes.
//!
//! Entry invariant: the disposition is already decided by sema (CONV-001) —
//! codegen re-derives nothing and keeps no `EmitState` mirror (CONV-004).
//! Exit invariant: the current block continues at `reclaim.cont`, so the
//! following store lowers into a live block.

use axle_hir::{ArrayElementCleanup, HirExpr};

use axle_codegen_kernel::regions::{NullGuard, NullGuardLabels};

use crate::error::CodegenError;
use crate::hir_codegen::alloc::array_free::{emit_dtor_then_free, emit_free_string_slot};
use crate::hir_codegen::alloc::refcount::{emit_refcount_dec_with_drop, PointerNullability};
use crate::hir_codegen::alloc::transitions::emit_weak_dec_slot;
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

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

    // Null slot (an unwritten capacity cell or a cleared tombstone) has
    // nothing to release — mirror the walk's null-skip. The four
    // blocks-and-branch lines are the kernel's `NullGuard`, where an inverted
    // `cond_br` reads exactly like the correct one and so is written once.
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
    guard.close(&cg.ir())?;
    Ok(())
}
