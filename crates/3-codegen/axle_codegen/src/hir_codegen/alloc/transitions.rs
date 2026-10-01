//! `Shared::wrap(own x)` / `Shared::try_unwrap(s)` codegen.
//!
//! Both transitions move ownership across the `own` ↔ `Shared<T>` boundary and
//! both **consume** their operand — sema marks it `Consumed` in the ownership
//! flow lattice and excludes it from `hir_passes::drop_insertion`, so the
//! operand's storage is reclaimed here exactly once. `ShareOwned` allocates a
//! fresh refcounted slot, memcpys the payload (RTTI tag included) from the
//! source and frees the original; `TryUnwrapShared` makes a single refcount
//! decrement *be* the drop of this handle's reference, yielding `Some(own_ptr)`
//! on the last-reference branch and `None` on the contended one. The full
//! derivation — the `__type_id` copy, the null OOM poll, the absent
//! restore-increment, the `Nullable<own T>` phi — is in the memory lifecycle
//! page.
//!
//! The copy at a `wrap` site is bounded by the **static** type `T`, and sema
//! guarantees the operand's static type equals its dynamic type there: an
//! `own Base` holding a `Derived` must be re-typed before it is wrappable, so
//! the copy never truncates a more-derived payload.
//!
//! Sema dispatch from `Shared.wrap(...)` / `Shared.try_unwrap(...)` to these
//! variants lives in `hir_builder::expr::dispatch::calls::shared_call`.

use axle_common::abi::{fn_name, symbol};
use axle_hir::{HirExpr, HirType, RefcountAtomicity};

use axle_codegen_kernel::atomics::{Ordering, SyncScope};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Pointer, Value};
use axle_codegen_kernel::regions::{CondBranch, CondBranchLabels};

use super::runtime_call::RuntimeCall;
use super::{refcount, ProgramCodegen};
use crate::abi_resolver::runtime_symbol;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::ExpectPointer;
use crate::labels;

/// `Shared::wrap(own x)` — move the single-owner payload at `inner`
/// into a fresh refcounted slot and reclaim the old buffer.
///
/// `result_ty` is `HeapShared<T>`; `T` is resolved to its struct
/// layout so the copy size and RTTI come from the same source of truth
/// the allocator used for `new T()`. The copy is bounded by the
/// **static** type `T`: the allocation and `memcpy` both use
/// `sizeof(T_static)`. Sema guarantees the operand's static type equals
/// its dynamic type at a `wrap` site (an `own Base` holding a `Derived`
/// is not wrappable without an explicit re-type), so the copy never
/// truncates a more-derived payload.
///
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
    // Resolve the allocator/deallocator through the one role→symbol table
    // (CONV-005) so this consumed-buffer `free` below can never diverge
    // from the `free` the paired allocation sites emit.
    let alloc_sym = runtime_symbol(fn_name::SHARED_ALLOC)?;
    let shared = downcast::expect_ptr(
        RuntimeCall::new(cg, alloc_sym)
            .arg(size)
            .build_basic(labels::LL_SHARED_ALLOC)?,
        "axle_shared_alloc returns a pointer",
    )?;
    // `axle_shared_alloc` aborts on OOM, so the returned pointer is always valid
    // to memcpy into — no post-alloc poll. The whole struct is copied, RTTI slot
    // included, so the copy dispatches as the same concrete class; both pointers
    // carry at least `T`'s ABI alignment, letting LLVM use vector stores.
    let align = cg.abi_layout().abi_alignment(st);
    cg.memcpy_buffer(shared, align, src, align, size)?;
    // The operand is `Consumed` at sema (and excluded from
    // drop-insertion), so reclaim its old buffer here — through the
    // resolver so this `free` matches the allocator's `free` symbol.
    let free_sym = runtime_symbol(fn_name::FREE)?;
    RuntimeCall::new(cg, free_sym)
        .arg(src)
        .build(labels::LL_SHARE_WRAP_FREE)?;
    Ok(shared.into())
}

/// `Shared::try_unwrap(s)` — recover sole ownership when this handle
/// held the last strong reference, else release it and return `None`.
///
/// `result_ty` is `Nullable<own T>` (an opaque pointer): `Some` is the
/// freshly-owned payload pointer, `None` is `null`.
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

    // No HIR `RefcountDec` node carries this decrement (the source
    // expression is `Shared::try_unwrap(s)`, not a compiler-inserted
    // refcount node) — resolve the atomic-vs-plain shape from the class at
    // this call site instead of threading a stamped field through.
    let atomicity = cg.refcount_atomicity(Some(elem_id));

    // The decrement IS the drop of this handle's reference; the shared
    // dec-then-compare prologue yields `is_unique` (the count just reached zero).
    // `nullability` is a shape sema stamped on the node — read, not re-derived —
    // and drives the same null-check elision as `RefcountDec`.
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

    // Unique branch — we held the last reference. Copy the payload into
    // a fresh owned buffer, release the now-orphaned refcount header,
    // and yield the owned pointer.
    //
    // Acquire fence before reading the payload, mirroring the runtime's last-drop
    // `fence(Acquire)`: the decrement used `Release`, so this synchronises with
    // every prior release and the memcpy sees the latest bytes (`Arc::drop`).
    // `Plain` never had a cross-thread writer, so the fence is skipped.
    if atomicity == RefcountAtomicity::Atomic {
        cg.ir().fence(Ordering::Acquire, SyncScope::System)?;
    }
    let own = cg.emit_struct_malloc(st)?;
    let align = cg.abi_layout().abi_alignment(st);
    cg.memcpy_buffer(own, align, shared, align, size)?;
    let free_sym = runtime_symbol(fn_name::SHARED_FREE)?;
    RuntimeCall::new(cg, free_sym)
        .arg(shared)
        .build(labels::LL_TRY_UNWRAP_SHARED_FREE)?;
    // This arm does not leave from the block it entered: `emit_struct_malloc`
    // branches on the allocator's answer, so it continues in that guard's
    // ok-block. The region reads the exit from the builder, so the φ names the
    // block that actually reaches the merge.
    let shared_arm = unique_arm.otherwise(&cg.ir(), Some(own.into()))?;

    // Contended branch — another reference is still live. Our reference is
    // already released by the decrement; yield `None` with no restore-increment,
    // since the surviving holders own the object. `Some` is the owned pointer.
    let ptr_ty = cg.pointer_type();
    Ok(shared_arm.seal(
        &cg.ir(),
        ptr_ty.into(),
        Some(ptr_ty.const_null().into()),
        labels::LL_TRY_UNWRAP_RESULT,
    )?)
}

/// `Shared::downgrade(s)` — bump the weak count, return the `Weak<T>`
/// pointer (it aliases the very same refcount block).
pub(in crate::hir_codegen) fn emit_downgrade<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let ptr = cg.lower_expr(inner)?.expect_pointer("downgrade source")?;
    RuntimeCall::new(cg, symbol::SHARED_DOWNGRADE)
        .arg(ptr)
        .build_basic(labels::LL_DOWNGRADE)
}

/// `Weak::upgrade(w)` — recover a `Shared<T>` if the payload is still
/// alive, else null. `Nullable<Shared<T>>` lowers to an opaque pointer
/// (`null == None`), exactly what `axle_weak_upgrade` returns.
pub(in crate::hir_codegen) fn emit_upgrade<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let ptr = cg.lower_expr(inner)?.expect_pointer("upgrade source")?;
    RuntimeCall::new(cg, symbol::WEAK_UPGRADE)
        .arg(ptr)
        .build_basic(labels::LL_UPGRADE)
}

/// Compiler-inserted scope-exit drop of a `Weak<T>` local —
/// `axle_weak_decrement` (release a weak ref, free the block when last).
/// Returns the operand value (like `refcount_dec`) so it fits the
/// expression dispatcher.
pub(in crate::hir_codegen) fn emit_weak_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let ptr = val.expect_pointer("weak_dec source")?;
    emit_weak_dec_slot(cg, ptr)?;
    Ok(val)
}

/// The null-safe weak-reference drop for a single slot pointer —
/// `axle_weak_decrement(ptr)`. Releases ONE weak reference and, once every
/// strong and weak edge is gone, lets the runtime reclaim the refcount
/// block. It **never** runs a destructor and **never** frees the pointed-to
/// object: a `Weak<T>` is non-owning, so a live strong owner still holds the
/// payload — a strong free here would double-free it. Shared by the
/// expression-level `WeakDec` drop ([`emit_weak_dec`]) and the per-slot
/// `Weak<U>[]` element cleanup ([`axle_hir::ArrayElementCleanup::WeakDec`],
/// consumed by `alloc::array_free` and `mem::reclaim_slot`).
pub(in crate::hir_codegen) fn emit_weak_dec_slot<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, symbol::WEAK_DECREMENT)
        .arg(ptr)
        .build(labels::LL_WEAK_DEC)?;
    Ok(())
}
