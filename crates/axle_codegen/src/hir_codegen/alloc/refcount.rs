//! `RefcountInc` / `RefcountDec` lowering — increment / decrement
//! the strong count of a refcounted heap pointer via the runtime
//! ABI.
//!
//! `RefcountDec` is the drop site. When the runtime returns `1`
//! (the strong count just hit zero), this module emits the branch
//! that invokes the class destructor (if registered) and frees the
//! storage via `axle_shared_free`:
//!
//! ```text
//!     %rc = call i32 @axle_refcount_decrement(ptr %p)
//!     %is_zero = icmp eq i32 %rc, 1
//!     br i1 %is_zero, label %rc.drop, label %rc.end
//! rc.drop:
//!     call void @T::__dtor(ptr %p)        ; if T has a dtor
//!     call void @axle_shared_free(ptr %p)
//!     br label %rc.end
//! rc.end:
//!     ; control resumes here
//! ```

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::labels;
use axle_codegen_kernel::expect_int;
use axle_common::abi::fn_name;
use axle_hir::{HirExpr, TypeId};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue};
use inkwell::IntPredicate;

/// Strong count the runtime's `axle_refcount_decrement` returns when the
/// count just reached zero — i.e. the caller held the **last** strong
/// reference and now owns the drop. The `shared-refcount.md` contract
/// (`decrement` returns 1 on last drop) lives here as one named sentinel
/// rather than a bare `1` compared at three drop sites.
pub(in crate::hir_codegen) const REFCOUNT_LAST_DROP: u64 = 1;

/// `RefcountInc { class_id, inner }` — emit
/// `axle_refcount_increment(ptr)` then return the pointer
/// unchanged. `class_id` is unused at the inc site (only the dec
/// site fires the destructor) but kept on the variant for
/// uniformity with `RefcountDec`.
pub(in crate::hir_codegen) fn refcount_inc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    _class_id: Option<TypeId>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let sym = cg.abi().resolve_runtime(fn_name::REFCOUNT_INCREMENT)?;
    let ptr = val.expect_pointer("refcount_inc")?;
    RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_INC)?;
    Ok(val)
}

/// Increment the strong count of an already-materialised refcounted
/// pointer via `axle_refcount_increment`. The raw-pointer sibling of
/// [`refcount_inc`] (which lowers an `HirExpr` first): used where the
/// pointer is already in hand — a `Shared<T>` capture co-owned into a
/// closure environment at capture time.
///
/// # Errors
/// Propagates the runtime-symbol resolution / IR-assembly failures.
pub(in crate::hir_codegen) fn emit_refcount_inc_ptr<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let sym = cg.abi().resolve_runtime(fn_name::REFCOUNT_INCREMENT)?;
    RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_INC)?;
    Ok(())
}

/// `RefcountDec { class_id, inner }` — emit the conditional drop
/// pattern documented in the module header. `class_id` is read
/// directly from the HIR variant (stamped by sema), not re-derived
/// from `inner.ty`.
pub(in crate::hir_codegen) fn refcount_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    class_id: Option<TypeId>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let ptr = val.expect_pointer("refcount_dec")?;
    emit_refcount_dec_with_drop(cg, ptr, class_id)?;
    Ok(val)
}

/// Emit `axle_refcount_decrement(ptr)` and compare the returned strong
/// count against [`REFCOUNT_LAST_DROP`], yielding the `i1` "this was the
/// last strong reference" predicate. The shared prologue of every
/// dec-then-drop site — the single-object drop and the `FreeArray`
/// per-slot walk (through [`emit_refcount_dec_with_drop`]) and the
/// `Shared::try_unwrap` recovery — so the drop sentinel is compared in
/// exactly one place.
///
/// # Errors
/// [`internal_err`](crate::error::internal_err) when the runtime call
/// returns no value (a signature mismatch on `axle_refcount_decrement`).
pub(in crate::hir_codegen) fn emit_dec_is_last<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    let dec_sym = cg.abi().resolve_runtime(fn_name::REFCOUNT_DECREMENT)?;
    let dec_ret = expect_int(
        RuntimeCall::new(
            cg,
            &dec_sym,
            RuntimeReturn::Basic(i32_ty.as_basic_type_enum()),
        )
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_DEC)?
        .ok_or_else(|| internal_err(msg::REFCOUNT_DEC_VOID_RETURN))?,
        "axle_refcount_decrement returns the new i32 strong count",
    )?;
    let sentinel = i32_ty.const_int(REFCOUNT_LAST_DROP, false);
    Ok(cg.ir().int_compare(
        IntPredicate::EQ,
        dec_ret,
        sentinel,
        labels::LL_REFCOUNT_IS_ZERO,
    )?)
}

/// The dec-then-conditional-drop diamond documented in the module header:
/// decrement the strong count and, on the last-strong drop, invoke the
/// class destructor (when `class_id` is `Some` and one is registered)
/// then release the storage via `axle_shared_free`. The single emitter
/// behind `RefcountDec` (single object) and the `FreeArray` per-slot walk
/// (`Shared<U>` element), so the memory-critical last-drop sequence lives
/// in one place and cannot drift between the two.
///
/// # Errors
/// Propagates the decrement / destructor resolution and IR-assembly
/// failures.
pub(in crate::hir_codegen) fn emit_refcount_dec_with_drop<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    class_id: Option<TypeId>,
) -> Result<(), CodegenError> {
    let is_last = emit_dec_is_last(cg, ptr)?;
    let free_sym = cg.abi().resolve_runtime(fn_name::SHARED_FREE)?;

    let parent_fn = cg
        .ir()
        .insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| internal_err(msg::REFCOUNT_DEC_NO_INSERT_BLOCK))?;
    let drop_bb = cg.ir().append_in(parent_fn, labels::LL_REFCOUNT_DROP_BB);
    let end_bb = cg.ir().append_in(parent_fn, labels::LL_REFCOUNT_END_BB);
    cg.ir().cond_br(is_last, drop_bb, end_bb)?;

    cg.ir().position(drop_bb);
    // Run the class destructor before releasing the storage —
    // `axle_shared_free` frees the block but never invokes the user dtor,
    // so without this an owning element's RAII resources leak on the last
    // drop.
    if let Some(class_id) = class_id {
        if let Some(&dtor_fid) = cg.indices.destructors.get(&class_id) {
            let dtor_fn = cg.resolve_function(dtor_fid)?;
            cg.ir()
                .call(dtor_fn, &[ptr.into()], labels::LL_REFCOUNT_DTOR_CALL)?;
        }
    }
    RuntimeCall::new(cg, &free_sym, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_FREE_CALL)?;
    cg.ir().br(end_bb)?;

    cg.ir().position(end_bb);
    Ok(())
}
