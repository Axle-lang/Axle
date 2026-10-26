//! `Shared::wrap(own x)` / `Shared::try_unwrap(s)` codegen.
//!
//! Both transitions move ownership across the `own` ↔ `Shared<T>` boundary and
//! both **consume** their operand: sema marks it `Consumed` in the ownership
//! flow lattice and excludes it from `hir_passes::drop_insertion`, so its
//! storage is reclaimed here exactly once. `ShareOwned` allocates a fresh
//! refcounted slot, memcpys the payload (RTTI tag included) and frees the
//! original; `TryUnwrapShared` makes a single refcount decrement *be* the drop of
//! this handle's reference, yielding `Some(own_ptr)` on the last-reference branch
//! and `None` on the contended one. The full derivation (the `__type_id` copy,
//! the absent restore-increment, the `Nullable<own T>` phi) is in the memory
//! lifecycle page.
//!
//! The copy at a `wrap` site is bounded by the **static** type `T`, and sema
//! guarantees the operand's static type equals its dynamic type there: an
//! `own Base` holding a `Derived` must be re-typed before it is wrappable, so
//! the copy never truncates a more-derived payload.
//!
//! Sema dispatches `Shared.wrap(...)` / `Shared.try_unwrap(...)` to these
//! variants in `hir_builder::expr::dispatch::calls::intrinsics::shared_call`.

use axle_common::abi::symbol;
use axle_hir::{HirExpr, HirType, RefcountAtomicity};

use axle_codegen_kernel::atomics::{Ordering, SyncScope};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Pointer, Value};
use axle_codegen_kernel::regions::{CondBranch, CondBranchLabels};

use super::refcount;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// `Shared::wrap(own x)`: moves the single-owner payload at `inner` into a
/// fresh refcounted slot and reclaims the old buffer.
///
/// `result_ty` is `HeapShared<T>`; `T`'s struct layout gives the copy size and
/// RTTI from the same source the allocator used for `new T()`. Allocation and
/// `memcpy` both use `sizeof(T_static)`, see the module docs for why that never
/// truncates.
pub(in crate::hir_codegen) fn emit_share_owned<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let elem_id = result_ty
        .peel_class_id()
        .ok_or_else(|| internal_err(msg::SHARED_TRANSITION_NON_CLASS_LEAKED_PAST_SEMA))?;
    let st = cg.resolve_struct_type(elem_id)?;
    let size = cg.struct_alloc_size_i64(st)?;

    let src = cg
        .lower_expr(inner)?
        .expect_pointer("Shared::wrap source")?;
    let shared = downcast::expect_ptr(
        RuntimeCall::new(cg, symbol::SHARED_ALLOC)
            .arg(size)
            .build_basic(labels::LL_SHARED_ALLOC)?,
        "axle_shared_alloc returns a pointer",
    )?;
    // `axle_shared_alloc` aborts on OOM, so no post-alloc poll. The whole struct
    // is copied, RTTI slot included, so the copy dispatches as the same class;
    // both pointers carry `T`'s ABI alignment.
    let align = cg.abi_layout().abi_alignment(st);
    cg.memcpy_buffer(shared, align, src, align, size)?;
    // `Consumed` at sema, so its old buffer is reclaimed here.
    RuntimeCall::new(cg, symbol::FREE)
        .arg(src)
        .build(labels::LL_SHARE_WRAP_FREE)?;
    Ok(shared.into())
}

/// `Shared::try_unwrap(s)`: recovers sole ownership when this handle held the
/// last strong reference, else releases it and returns `None`.
///
/// `result_ty` is `Nullable<own T>` (an opaque pointer): `Some` is the
/// freshly-owned payload, `None` is `null`.
pub(in crate::hir_codegen) fn emit_try_unwrap<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    recovery: &axle_hir::HirTryUnwrap,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let inner = recovery.inner.as_ref();
    let elem_id = result_ty
        .peel_class_id()
        .ok_or_else(|| internal_err(msg::SHARED_TRANSITION_NON_CLASS_LEAKED_PAST_SEMA))?;
    let st = cg.resolve_struct_type(elem_id)?;
    let size = cg.struct_alloc_size_i64(st)?;

    let shared = cg
        .lower_expr(inner)?
        .expect_pointer("Shared::try_unwrap source")?;

    // No HIR `RefcountDec` node carries this decrement, so the atomicity comes
    // from the class here rather than from a stamped field.
    let atomicity = cg.refcount_atomicity(Some(elem_id));

    // The decrement IS the drop of this handle's reference; `is_unique` means
    // the count just reached zero. `nullability` is sema's stamp and drives the
    // same null-check elision as `RefcountDec`.
    let nullability = recovery.nullability;
    let is_unique = refcount::emit_dec_is_last(cg, shared, atomicity, nullability)?;

    let unique_arm = CondBranch::open(
        &cg.ir(),
        is_unique,
        CondBranchLabels {
            then: labels::LL_TRY_UNWRAP_UNIQUE_BB,
            els: labels::LL_TRY_UNWRAP_SHARED_BB,
            join: labels::LL_TRY_UNWRAP_END_BB,
        },
    )?;

    // Unique branch. The acquire fence mirrors the runtime's last-drop fence: the
    // decrement used `Release`, so it synchronises with every prior release and
    // the memcpy sees the latest bytes. `Plain` has no cross-thread writer.
    if atomicity == RefcountAtomicity::Atomic {
        cg.ir().fence(Ordering::Acquire, SyncScope::System)?;
    }
    let own = cg.emit_struct_malloc(st)?;
    let align = cg.abi_layout().abi_alignment(st);
    cg.memcpy_buffer(own, align, shared, align, size)?;
    RuntimeCall::new(cg, symbol::SHARED_FREE)
        .arg(shared)
        .build(labels::LL_TRY_UNWRAP_SHARED_FREE)?;
    // `emit_struct_malloc` branches on the allocator's answer, so this arm exits
    // from that guard's ok-block; the region reads the exit from the builder.
    let shared_arm = unique_arm.otherwise(&cg.ir(), Some(own.into()))?;

    // Contended branch: the decrement already released our reference, and the
    // surviving holders own the object, so there is no restore-increment.
    let ptr_ty = cg.pointer_type();
    Ok(shared_arm.seal(
        &cg.ir(),
        ptr_ty.into(),
        Some(ptr_ty.const_null().into()),
        labels::LL_TRY_UNWRAP_RESULT,
    )?)
}

/// `Shared::downgrade(s)`: bumps the weak count and returns the `Weak<T>`, which
/// aliases the same refcount block.
pub(in crate::hir_codegen) fn emit_downgrade<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let ptr = cg.lower_expr(inner)?.expect_pointer("downgrade source")?;
    RuntimeCall::new(cg, symbol::SHARED_DOWNGRADE)
        .arg(ptr)
        .build_basic(labels::LL_DOWNGRADE)
}

/// `Weak::upgrade(w)`: a `Shared<T>` if the payload is alive, else null
/// (`Nullable<Shared<T>>` is an opaque pointer, as `axle_weak_upgrade` returns).
pub(in crate::hir_codegen) fn emit_upgrade<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let ptr = cg.lower_expr(inner)?.expect_pointer("upgrade source")?;
    RuntimeCall::new(cg, symbol::WEAK_UPGRADE)
        .arg(ptr)
        .build_basic(labels::LL_UPGRADE)
}

/// The compiler-inserted scope-exit drop of a `Weak<T>` local. Returns the
/// operand value (like `refcount_dec`) so it fits the expression dispatcher.
pub(in crate::hir_codegen) fn emit_weak_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let ptr = val.expect_pointer("weak_dec source")?;
    emit_weak_dec_slot(cg, ptr)?;
    Ok(val)
}

/// The null-safe `axle_weak_decrement(ptr)` of one slot: releases one weak
/// reference and lets the runtime reclaim the refcount block once every strong
/// and weak edge is gone. It **never** runs a destructor or frees the payload: a
/// `Weak<T>` is non-owning, and a live strong owner holds it, so a strong
/// free here would double-free. Shared by [`emit_weak_dec`] and the per-slot
/// `Weak<U>[]` cleanup ([`axle_hir::ArrayElementCleanup::WeakDec`], consumed by
/// `alloc::array_free` and `mem::reclaim_slot`).
pub(in crate::hir_codegen) fn emit_weak_dec_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, symbol::WEAK_DECREMENT)
        .arg(ptr)
        .build(labels::LL_WEAK_DEC)?;
    Ok(())
}
