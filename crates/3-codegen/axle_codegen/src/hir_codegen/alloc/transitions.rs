//! `Shared::wrap(own x)` / `Shared::try_unwrap(s)` codegen.
//!
//! Both transitions move ownership across the `own` ↔ `Shared<T>`
//! boundary, and both **consume** their operand — sema marks it
//! `Consumed` in the ownership-flow lattice and excludes it from
//! `hir_passes::drop_insertion`, so the operand's storage is reclaimed
//! here exactly once (never double-freed):
//!
//! - `ShareOwned(inner)`: allocate a fresh refcounted slot, memcpy the
//!   payload (including the `__type_id` RTTI slot — leading for a normal
//!   class, trailing for a throwable one, see `rtti_tag`/`decl_types` —
//!   so the copy dispatches as the same concrete class) from the source
//!   heap buffer, `free` the original buffer, return the new shared
//!   pointer. `axle_shared_alloc` can raise a catchable out-of-memory
//!   exception (returning null); the post-allocation poll routes it
//!   before the memcpy dereferences the slot. Escape analysis keeps the
//!   operand heap-resident so the `free` is valid.
//!
//! - `TryUnwrapShared(inner)`: a single `axle_refcount_decrement` IS
//!   the drop of this handle's reference. The runtime returns `1` when
//!   the strong count just hit zero (we held the last reference): copy
//!   the payload into a fresh owned buffer, release the refcount header
//!   with `axle_shared_free`, and yield `Some(own_ptr)`. Otherwise
//!   another reference is still live, the handle is gone, and we yield
//!   `None`. There is no restore-increment: on the contended branch
//!   the reference is genuinely released (the surviving holders free
//!   the object at their own scope exits), so the path is leak-free.
//!   `Nullable<own T>` lowers to an opaque pointer (`null == None`), so
//!   the merge is a single `phi` of the owned pointer against `null`.
//!
//! Sema dispatch from source-level `Shared.wrap(...)` /
//! `Shared.try_unwrap(...)` call sites to these HIR variants lives in
//! `axle_sema::hir_builder::expr::dispatch::calls::shared_call::shared_transition_call`.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::labels;
use axle_codegen_kernel::{expect_ptr, Diamond};
use axle_common::abi::{fn_name, symbol};
use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, PointerValue};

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
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let elem_id = result_ty
        .peel_class_id()
        .ok_or_else(|| unsupported("Shared::wrap requires a class payload type"))?;
    let st = cg.resolve_struct_type(elem_id)?;
    let size = st
        .size_of()
        .ok_or_else(|| internal_err(msg::runtime_alloc_size_unknown(st)))?;

    let src = cg
        .lower_expr(inner)?
        .expect_pointer("Shared::wrap source")?;
    let ptr_ret = cg.opaque_ptr_type().as_basic_type_enum();
    // Resolve the allocator/deallocator through the one role→symbol table
    // (CONV-005) so this consumed-buffer `free` below can never diverge
    // from the `free` the paired allocation sites emit.
    let alloc_sym = cg.abi().resolve_runtime(fn_name::SHARED_ALLOC)?;
    let shared = expect_ptr(
        RuntimeCall::new(cg, &alloc_sym, RuntimeReturn::Basic(ptr_ret))
            .arg_int(size)
            .build_basic(labels::LL_SHARED_ALLOC)?,
        "axle_shared_alloc returns a pointer",
    )?;
    // `axle_shared_alloc` aborts on OOM (it never returns null for a live
    // allocation), so there is no post-alloc poll: the returned pointer is
    // always valid to memcpy into.
    // The whole struct is copied, including the `__type_id` RTTI slot
    // (leading for a normal class, trailing for a throwable one — see
    // `rtti_tag` / `decl_types`), so the copy dispatches as the same
    // concrete class. Both pointers carry at least `T`'s ABI alignment
    // (the allocators over-align), so passing it lets LLVM widen the
    // copy into aligned vector stores instead of a byte-wise loop.
    let align = cg.abi_layout().abi_alignment(&st);
    cg.memcpy_buffer(shared, align, src, align, size)?;
    // The operand is `Consumed` at sema (and excluded from
    // drop-insertion), so reclaim its old buffer here — through the
    // resolver so this `free` matches the allocator's `free` symbol.
    let free_sym = cg.abi().resolve_runtime(fn_name::FREE)?;
    RuntimeCall::new(cg, &free_sym, RuntimeReturn::Void)
        .arg_ptr(src)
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
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let inner = recovery.inner.as_ref();
    let elem_id = result_ty
        .peel_class_id()
        .ok_or_else(|| unsupported("Shared::try_unwrap requires a class payload type"))?;
    let st = cg.resolve_struct_type(elem_id)?;
    let size = st
        .size_of()
        .ok_or_else(|| internal_err(msg::runtime_alloc_size_unknown(st)))?;

    let shared = cg
        .lower_expr(inner)?
        .expect_pointer("Shared::try_unwrap source")?;

    // No HIR `RefcountDec` node carries this decrement (the source
    // expression is `Shared::try_unwrap(s)`, not a compiler-inserted
    // refcount node) — resolve the atomic-vs-plain shape from the class at
    // this call site instead of threading a stamped field through.
    let atomicity = cg.refcount_atomicity(Some(elem_id));

    // The decrement IS the drop of this handle's reference. The shared
    // dec-then-compare prologue yields `is_unique` — true when the strong
    // count just reached zero (this was the last live strong reference).
    // `inner`'s static type drives the null-check elision the same way the
    // `RefcountDec` node's operand does.
    // Read, not re-derived: the operand's *shape* decides whether the guard
    // stays (a value out of a container holds a null a non-nullable type
    // denies), and a shape is a fact sema states (CONV-001). Stamped on the
    // node by the lowering that built it.
    let nullability = recovery.nullability;
    let is_unique = super::refcount::emit_dec_is_last(cg, shared, atomicity, nullability)?;

    let function = cg.current_function()?;
    let unique_bb = cg.ir().append_in(function, labels::LL_TRY_UNWRAP_UNIQUE_BB);
    let shared_bb = cg.ir().append_in(function, labels::LL_TRY_UNWRAP_SHARED_BB);
    let end_bb = cg.ir().append_in(function, labels::LL_TRY_UNWRAP_END_BB);

    cg.ir().cond_br(is_unique, unique_bb, shared_bb)?;

    // Unique branch — we held the last reference. Copy the payload into
    // a fresh owned buffer, release the now-orphaned refcount header,
    // and yield the owned pointer.
    cg.ir().position(unique_bb);
    // Acquire fence before reading the payload, mirroring the runtime's
    // last-drop `fence(Acquire)`: the decrement above used `Release`, so this
    // fence synchronises with every prior release-decrement and the memcpy
    // below sees the latest payload bytes (the `Arc::drop` discipline).
    // `RefcountAtomicity::Plain` never had a cross-thread writer to
    // synchronise with, so the fence is skipped.
    if atomicity == axle_hir::RefcountAtomicity::Atomic {
        cg.ir().fence(inkwell::AtomicOrdering::Acquire, false, "")?;
    }
    let own = cg.emit_struct_malloc(st)?;
    let align = cg.abi_layout().abi_alignment(&st);
    cg.memcpy_buffer(own, align, shared, align, size)?;
    let free_sym = cg.abi().resolve_runtime(fn_name::SHARED_FREE)?;
    RuntimeCall::new(cg, &free_sym, RuntimeReturn::Void)
        .arg_ptr(shared)
        .build(labels::LL_TRY_UNWRAP_SHARED_FREE)?;
    // The block this arm *leaves* from, which is not the one it entered:
    // `emit_struct_malloc` branches on the allocator's answer, so the arm
    // continues in the guard's ok-block. A phi naming `unique_bb` would name a
    // block that no longer reaches the merge — `PHI node entries do not match
    // predecessors`, rejected by `module.verify()`.
    let unique_exit = cg.ir().insert_block();
    cg.ir().br(end_bb)?;

    // Contended branch — another reference is still live. Our reference
    // is already released by the decrement above; yield `None`. No
    // restore-increment: the surviving holders own the object now.
    cg.ir().position(shared_bb);
    let shared_exit = cg.ir().insert_block();
    cg.ir().br(end_bb)?;

    // Merge — `Nullable<own T>` is an opaque pointer, so `Some` is the
    // owned pointer and `None` is `null`.
    cg.ir().position(end_bb);
    let ptr_ty = cg.opaque_ptr_type();
    let null = ptr_ty.const_null();
    // Both arms end in an unconditional `br end_bb`, so the diamond is the
    // two-live shape: the owned pointer against the `None` null.
    Ok(Diamond::seal(
        &cg.ir(),
        ptr_ty.into(),
        (Some(own.into()), unique_exit),
        (Some(null.into()), shared_exit),
        labels::LL_TRY_UNWRAP_RESULT,
    )?)
}

/// `Shared::downgrade(s)` — bump the weak count, return the `Weak<T>`
/// pointer (it aliases the very same refcount block).
pub(in crate::hir_codegen) fn emit_downgrade<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = cg.lower_expr(inner)?.expect_pointer("downgrade source")?;
    let ret = cg.opaque_ptr_type().as_basic_type_enum();
    RuntimeCall::new(cg, symbol::SHARED_DOWNGRADE, RuntimeReturn::Basic(ret))
        .arg_ptr(ptr)
        .build_basic(labels::LL_DOWNGRADE)
}

/// `Weak::upgrade(w)` — recover a `Shared<T>` if the payload is still
/// alive, else null. `Nullable<Shared<T>>` lowers to an opaque pointer
/// (`null == None`), exactly what `axle_weak_upgrade` returns.
pub(in crate::hir_codegen) fn emit_upgrade<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = cg.lower_expr(inner)?.expect_pointer("upgrade source")?;
    let ret = cg.opaque_ptr_type().as_basic_type_enum();
    RuntimeCall::new(cg, symbol::WEAK_UPGRADE, RuntimeReturn::Basic(ret))
        .arg_ptr(ptr)
        .build_basic(labels::LL_UPGRADE)
}

/// Compiler-inserted scope-exit drop of a `Weak<T>` local —
/// `axle_weak_decrement` (release a weak ref, free the block when last).
/// Returns the operand value (like `refcount_dec`) so it fits the
/// expression dispatcher.
pub(in crate::hir_codegen) fn emit_weak_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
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
    ptr: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    RuntimeCall::new(cg, symbol::WEAK_DECREMENT, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_WEAK_DEC)?;
    Ok(())
}
