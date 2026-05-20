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
use crate::labels;
use axle_common::abi::fn_name;
use axle_hir::{HirExpr, HirType, TypeId};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, PointerValue};
use inkwell::IntPredicate;

fn pointer_or_invariant(val: BasicValueEnum) -> Result<PointerValue, CodegenError> {
    match val {
        BasicValueEnum::PointerValue(p) => Ok(p),
        _ => Err(internal_err(msg::REFCOUNT_OP_NOT_POINTER)),
    }
}

/// `RefcountInc(e)` — emit `axle_refcount_increment(ptr)` then
/// return the pointer unchanged.
pub(in crate::hir_codegen) fn refcount_inc<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let sym = cg.abi().resolve_runtime(fn_name::REFCOUNT_INCREMENT)?;
    let ptr = pointer_or_invariant(val)?;
    RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_INC)?;
    Ok(val)
}

/// `RefcountDec(e)` — emit the conditional drop pattern documented
/// in the module header. Returns the input pointer unchanged.
pub(in crate::hir_codegen) fn refcount_dec<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let ptr = pointer_or_invariant(val)?;
    emit_dec_with_drop(cg, ptr, peel_class(&inner.ty))?;
    Ok(val)
}

/// Strip pointer wrappers to recover the inner `TypeId` for the
/// destructor lookup. Returns `None` when the inner shape is not a
/// class — the dec still fires, only the dtor call is skipped.
fn peel_class(ty: &HirType) -> Option<TypeId> {
    let mut cur = ty;
    loop {
        match cur {
            HirType::HeapShared(inner) | HirType::HeapOwned(inner) | HirType::Borrow(inner) => {
                cur = inner.as_ref()
            }
            HirType::ArenaRef(inner, _) => cur = inner.as_ref(),
            HirType::User(id) => return Some(*id),
            _ => return None,
        }
    }
}

fn emit_dec_with_drop<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr: PointerValue<'ctx>,
    class_id: Option<TypeId>,
) -> Result<(), CodegenError> {
    let i32_ty = cg.context.i32_type().as_basic_type_enum();
    let i32_int_ty = cg.context.i32_type();
    let dec_sym = cg.abi().resolve_runtime(fn_name::REFCOUNT_DECREMENT)?;
    let free_sym = cg.abi().resolve_runtime(fn_name::SHARED_FREE)?;

    let dec_ret = RuntimeCall::new(cg, &dec_sym, RuntimeReturn::Basic(i32_ty))
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_DEC)?
        .ok_or_else(|| internal_err(msg::REFCOUNT_DEC_VOID_RETURN))?
        .into_int_value();

    let parent_fn = cg
        .mcg
        .builder
        .get_insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| internal_err(msg::REFCOUNT_DEC_NO_INSERT_BLOCK))?;

    let drop_bb = cg
        .context
        .append_basic_block(parent_fn, labels::LL_REFCOUNT_DROP_BB);
    let end_bb = cg
        .context
        .append_basic_block(parent_fn, labels::LL_REFCOUNT_END_BB);

    let one = i32_int_ty.const_int(1, false);
    let is_zero = cg.mcg.builder.build_int_compare(
        IntPredicate::EQ,
        dec_ret,
        one,
        labels::LL_REFCOUNT_IS_ZERO,
    )?;
    cg.mcg
        .builder
        .build_conditional_branch(is_zero, drop_bb, end_bb)?;

    cg.mcg.builder.position_at_end(drop_bb);
    if let Some(class_id) = class_id {
        if let Some(&dtor_fid) = cg.indices.destructors.get(&class_id) {
            let dtor_fn = cg.resolve_function(dtor_fid)?;
            cg.mcg
                .builder
                .build_call(dtor_fn, &[ptr.into()], labels::LL_REFCOUNT_DTOR_CALL)?;
        }
    }
    RuntimeCall::new(cg, &free_sym, RuntimeReturn::Void)
        .arg_ptr(ptr)
        .build(labels::LL_REFCOUNT_FREE_CALL)?;
    cg.mcg.builder.build_unconditional_branch(end_bb)?;

    cg.mcg.builder.position_at_end(end_bb);
    Ok(())
}
