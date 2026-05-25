//! `HirStmtKind::FreeArray` lowering — release a dynamic-array
//! buffer with an optional per-element cleanup walk.
//!
//! Two HIR shapes reach this lowerer :
//!
//! * `FreeArray { ptr, element_cleanup: None }` — POD element type.
//!   Collapses to a single `libc::free(ptr)` (the same shape as
//!   [`super::free::lower_free`]).
//! * `FreeArray { ptr, element_cleanup: Some(block) }` — element
//!   type carries an ownership header (refcount) or a destructor.
//!   Codegen emits a `for-i in 0..len` loop that, for every
//!   non-null slot, runs `block` (whose body is a `RefcountDec` or
//!   a `<class>::__dtor + libc::free` pair, built by the cleanup
//!   pass), then releases the buffer.
//!
//! The walk reads the dynamic-array length from the `i64`
//! immediately above the user-visible pointer — codegen's array
//! layout is `[ i64 capacity | i64 length ] [ T x capacity ]`.

use super::runtime_call::{RuntimeCall, RuntimeReturn};
use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::llvm_helpers::BasicValueExt;
use crate::labels;
use axle_common::abi::fn_name;
use axle_hir::{HirBlock, HirExpr};

/// `FreeArray` lowering. `element_cleanup` is `None` for POD
/// element types ; `Some(block)` for refcounted / destructor-bearing
/// element types.
pub(in crate::hir_codegen) fn lower_free_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ptr_expr: &HirExpr,
    element_cleanup: Option<&HirBlock>,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(ptr_expr)?;
    let arr_ptr = v.expect_pointer("free_array")?;

    if let Some(block) = element_cleanup {
        emit_element_walk(cg, arr_ptr, block)?;
    }

    let sym = cg.abi().resolve_runtime(fn_name::FREE)?;
    RuntimeCall::new(cg, &sym, RuntimeReturn::Void)
        .arg_ptr(arr_ptr)
        .build(labels::LL_FREE_CALL)?;
    Ok(())
}

/// Emit the per-element cleanup loop : load the array length from
/// the `i64` slot at offset `-8`, iterate `0..len`, run `block` for
/// every non-null slot.
fn emit_element_walk<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arr_ptr: inkwell::values::PointerValue<'ctx>,
    block: &HirBlock,
) -> Result<(), CodegenError> {
    use inkwell::IntPredicate;

    let i64_ty = cg.context.i64_type();
    let opaque_ptr_ty = cg.opaque_ptr_type();

    // length lives at `ptr - 8` (i64 length, then i64 capacity above
    // it) per the dynamic-array layout in `aggregates/array`.
    let neg_eight = i64_ty.const_int((-8i64) as u64, true);
    let len_ptr = unsafe {
        cg.mcg.builder.build_gep(
            cg.context.i8_type(),
            arr_ptr,
            &[neg_eight],
            labels::LL_ARR_FREE_LEN_GEP,
        )?
    };
    let len_val = cg
        .mcg
        .builder
        .build_load(i64_ty, len_ptr, labels::LL_ARR_FREE_LEN)?
        .into_int_value();

    let parent_fn = cg
        .mcg
        .builder
        .get_insert_block()
        .and_then(|bb| bb.get_parent())
        .ok_or_else(|| {
            crate::error::internal_err(crate::error::msg::REFCOUNT_DEC_NO_INSERT_BLOCK)
        })?;
    let header_bb = cg
        .context
        .append_basic_block(parent_fn, labels::LL_ARR_FREE_HEADER_BB);
    let body_bb = cg
        .context
        .append_basic_block(parent_fn, labels::LL_ARR_FREE_BODY_BB);
    let cleanup_bb = cg
        .context
        .append_basic_block(parent_fn, labels::LL_ARR_FREE_CLEANUP_BB);
    let cont_bb = cg
        .context
        .append_basic_block(parent_fn, labels::LL_ARR_FREE_CONT_BB);
    let exit_bb = cg
        .context
        .append_basic_block(parent_fn, labels::LL_ARR_FREE_EXIT_BB);

    // Induction storage : an alloca initialised to 0, incremented at
    // the loop tail. Cheaper than a phi here because the walk emits
    // few iterations of straight-line IR.
    let i_slot = cg
        .mcg
        .builder
        .build_alloca(i64_ty, labels::LL_ARR_FREE_I_SLOT)?;
    cg.mcg.builder.build_store(i_slot, i64_ty.const_zero())?;
    cg.mcg.builder.build_unconditional_branch(header_bb)?;

    cg.mcg.builder.position_at_end(header_bb);
    let iv = cg
        .mcg
        .builder
        .build_load(i64_ty, i_slot, labels::LL_ARR_FREE_IV)?
        .into_int_value();
    let in_range = cg.mcg.builder.build_int_compare(
        IntPredicate::SLT,
        iv,
        len_val,
        labels::LL_ARR_FREE_IN_RANGE,
    )?;
    cg.mcg
        .builder
        .build_conditional_branch(in_range, body_bb, exit_bb)?;

    cg.mcg.builder.position_at_end(body_bb);
    let slot_ptr = unsafe {
        cg.mcg.builder.build_gep(
            opaque_ptr_ty,
            arr_ptr,
            &[iv],
            labels::LL_ARR_FREE_SLOT_GEP,
        )?
    };
    let elem = cg
        .mcg
        .builder
        .build_load(opaque_ptr_ty, slot_ptr, labels::LL_ARR_FREE_ELEM)?
        .into_pointer_value();
    let is_null = cg
        .mcg
        .builder
        .build_is_null(elem, labels::LL_ARR_FREE_IS_NULL)?;
    cg.mcg
        .builder
        .build_conditional_branch(is_null, cont_bb, cleanup_bb)?;

    cg.mcg.builder.position_at_end(cleanup_bb);
    crate::hir_codegen::dispatch_stmt::lower_block(cg, block)?;
    if !cg.current_block_is_terminated() {
        cg.mcg.builder.build_unconditional_branch(cont_bb)?;
    }

    cg.mcg.builder.position_at_end(cont_bb);
    let next = cg.mcg.builder.build_int_add(
        iv,
        i64_ty.const_int(1, false),
        labels::LL_ARR_FREE_NEXT,
    )?;
    cg.mcg.builder.build_store(i_slot, next)?;
    cg.mcg.builder.build_unconditional_branch(header_bb)?;

    cg.mcg.builder.position_at_end(exit_bb);
    Ok(())
}
