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
//! `axle_sema::hir_builder::expr::dispatch::calls::method::shared_transition_call`.

use super::exceptions;
use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::labels;
use axle_common::abi::symbol;
use axle_hir::{HirExpr, HirNodeId, HirType};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;
use inkwell::IntPredicate;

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
/// `node_id` is the `ShareOwned` expression's HIR id; it routes the
/// post-allocation exception poll into the right try-scope (and carries
/// sema's stamped owned-local cleanup list) when `axle_shared_alloc`
/// raises the catchable out-of-memory exception.
pub(in crate::hir_codegen) fn emit_share_owned<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
    result_ty: &HirType,
    node_id: HirNodeId,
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
    let shared = RuntimeCall::new(cg, symbol::SHARED_ALLOC, RuntimeReturn::Basic(ptr_ret))
        .arg_int(size)
        .build_basic(labels::LL_SHARED_ALLOC)?
        .into_pointer_value();
    // `axle_shared_alloc` surfaces OOM as a catchable Axle exception and
    // returns null; poll for it before dereferencing the result so the
    // exception propagates / is caught instead of memcpy-ing into null.
    // On the success path no exception is pending, so the check folds to
    // a single load + cold branch (no observable change). On the OOM edge
    // the consumed source buffer is not reclaimed here — sema excluded it
    // from drop-insertion, so a one-buffer leak on the already-failing
    // allocation path is the bounded cost of yielding a catchable
    // exception instead of a null dereference.
    exceptions::emit_post_call_unwind_check(cg, Some(node_id))?;
    // The whole struct is copied, including the `__type_id` RTTI slot
    // (leading for a normal class, trailing for a throwable one — see
    // `rtti_tag` / `decl_types`), so the copy dispatches as the same
    // concrete class. Alignment 1 is a conservative lower bound — both
    // pointers come from allocators that over-align — and never
    // mis-states the ABI.
    cg.mcg.builder.build_memcpy(shared, 1, src, 1, size)?;
    // The operand is `Consumed` at sema (and excluded from
    // drop-insertion), so reclaim its old buffer here.
    RuntimeCall::new(cg, symbol::FREE, RuntimeReturn::Void)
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
    inner: &HirExpr,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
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

    // The decrement IS the drop of this handle's reference. The runtime
    // returns 1 when the count just reached zero — i.e. this was the
    // last live strong reference.
    let i32_ty = cg.context.i32_type().as_basic_type_enum();
    let rc = RuntimeCall::new(cg, symbol::REFCOUNT_DECREMENT, RuntimeReturn::Basic(i32_ty))
        .arg_ptr(shared)
        .build_basic(labels::LL_REFCOUNT_DEC)?
        .into_int_value();

    let function = cg.current_function()?;
    let unique_bb = cg
        .context
        .append_basic_block(function, labels::LL_TRY_UNWRAP_UNIQUE_BB);
    let shared_bb = cg
        .context
        .append_basic_block(function, labels::LL_TRY_UNWRAP_SHARED_BB);
    let end_bb = cg
        .context
        .append_basic_block(function, labels::LL_TRY_UNWRAP_END_BB);

    let one = cg.context.i32_type().const_int(1, false);
    let is_unique = cg.mcg.builder.build_int_compare(
        IntPredicate::EQ,
        rc,
        one,
        labels::LL_TRY_UNWRAP_IS_UNIQUE,
    )?;
    cg.mcg
        .builder
        .build_conditional_branch(is_unique, unique_bb, shared_bb)?;

    // Unique branch — we held the last reference. Copy the payload into
    // a fresh owned buffer, release the now-orphaned refcount header,
    // and yield the owned pointer.
    cg.mcg.builder.position_at_end(unique_bb);
    let own = cg.emit_struct_malloc(st)?;
    cg.mcg.builder.build_memcpy(own, 1, shared, 1, size)?;
    RuntimeCall::new(cg, symbol::SHARED_FREE, RuntimeReturn::Void)
        .arg_ptr(shared)
        .build(labels::LL_TRY_UNWRAP_SHARED_FREE)?;
    cg.mcg.builder.build_unconditional_branch(end_bb)?;

    // Contended branch — another reference is still live. Our reference
    // is already released by the decrement above; yield `None`. No
    // restore-increment: the surviving holders own the object now.
    cg.mcg.builder.position_at_end(shared_bb);
    cg.mcg.builder.build_unconditional_branch(end_bb)?;

    // Merge — `Nullable<own T>` is an opaque pointer, so `Some` is the
    // owned pointer and `None` is `null`.
    cg.mcg.builder.position_at_end(end_bb);
    let ptr_ty = cg.opaque_ptr_type();
    let null = ptr_ty.const_null();
    let phi = cg
        .mcg
        .builder
        .build_phi(ptr_ty, labels::LL_TRY_UNWRAP_RESULT)?;
    phi.add_incoming(&[(&own, unique_bb), (&null, shared_bb)]);
    Ok(phi.as_basic_value())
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
    RuntimeCall::new(cg, symbol::WEAK_DECREMENT, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_WEAK_DEC)?;
    Ok(val)
}
