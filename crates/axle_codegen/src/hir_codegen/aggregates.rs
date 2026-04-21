//! Aggregate literal lowering — `TupleInit`, `ArrayInit`, plus
//! the `This` / `ScopedPath` placeholders.
//!
//! Tuples and arrays are alloca'd in the entry path, populated
//! field-by-field via GEPs, then loaded as a basic value.

use super::HirCodegen;
use crate::labels;
use crate::error::CodegenError;
use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;


pub(super) fn tuple_init<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    tuple_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.type_mapper.map(tuple_ty)?;
    let alloca = cg
        .builder
        .build_alloca(llvm_ty, "tuple")
        ?;
    let struct_ty = llvm_ty.into_struct_type();
    for (i, e) in elements.iter().enumerate() {
        let v = cg.lower_expr(e)?;
        let gep = cg
            .builder
            .build_struct_gep(struct_ty, alloca, i as u32, &format!("t.{}", i))
            ?;
        cg.builder.build_store(gep, v)?;
    }
    cg.builder
        .build_load(llvm_ty, alloca, labels::LL_TUPLE_LOAD)
        .map_err(Into::into)
}

pub(super) fn array_init<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    array_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.type_mapper.map(array_ty)?;
    let alloca = cg
        .builder
        .build_alloca(llvm_ty, "arr")
        ?;

    // Determine the element type and index it with GEP.
    let arr_ty = llvm_ty.into_array_type();
    let elem_ty = arr_ty.get_element_type();
    let i32_ty = cg.context.i32_type();
    for (i, e) in elements.iter().enumerate() {
        let v = cg.lower_expr(e)?;
        let idx0 = i32_ty.const_int(0, false);
        let idx_i = i32_ty.const_int(i as u64, false);
        let gep = unsafe {
            cg.builder
                .build_in_bounds_gep(
                    arr_ty.as_basic_type_enum(),
                    alloca,
                    &[idx0, idx_i],
                    &format!("a.{}", i),
                )
                ?
        };
        // Store element; suppress the unused-elem warning by using it.
        let _ = elem_ty;
        cg.builder.build_store(gep, v)?;
    }
    cg.builder
        .build_load(llvm_ty, alloca, labels::LL_ARR_LOAD)
        .map_err(Into::into)
}

/// `this` — loads the implicit receiver pointer.
///
/// `convert_method` injects a compiler-generated `"self"` parameter
/// at position 0 of every method (invisible to the user who writes
/// `this`). `emit_body` records its `ParamId` in `cg.current_this`
/// so this function never needs to assume a fixed index (audit §7.5).
pub(super) fn this_expr<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let self_id = cg.current_this.ok_or_else(|| CodegenError::Internal {
        message: "`this` used outside a method (no self parameter in current function)".into(),
    })?;
    let ptr = cg
        .params
        .get(&self_id)
        .copied()
        .ok_or_else(|| CodegenError::Internal {
            message: format!("`this` param id {} not found in params map", self_id),
        })?;
    let ty = cg.type_mapper.map(result_ty)?;
    cg.builder
        .build_load(ty, ptr, labels::LL_THIS_LOAD)
        .map_err(Into::into)
}

/// `ScopedPath { namespace, name }` — at HIR level this is an enum
/// variant or associated constant. Enum representation is a plain
/// `i32` index today (each variant gets the position it was
/// declared at), which gives codegen a cheap constant to emit.
pub(super) fn scoped_path<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // MVP: every scoped path lowers to a zero `i32`. Real variant
    // indices live on `HirProgram.types` and will replace this once
    // the enum layout is surfaced to codegen.
    Ok(cg.context.i32_type().const_int(0, false).into())
}
