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

fn llvm_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError::LlvmError {
        message: e.to_string(),
    }
}

pub(super) fn tuple_init<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    elements: &[HirExpr],
    tuple_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.type_mapper.map(tuple_ty)?;
    let alloca = cg
        .builder
        .build_alloca(llvm_ty, "tuple")
        .map_err(llvm_err)?;
    let struct_ty = llvm_ty.into_struct_type();
    for (i, e) in elements.iter().enumerate() {
        let v = super::expr::lower(cg, e)?;
        let gep = cg
            .builder
            .build_struct_gep(struct_ty, alloca, i as u32, &format!("t.{}", i))
            .map_err(llvm_err)?;
        cg.builder.build_store(gep, v).map_err(llvm_err)?;
    }
    cg.builder
        .build_load(llvm_ty, alloca, labels::LL_TUPLE_LOAD)
        .map_err(llvm_err)
}

pub(super) fn array_init<'ctx>(
    cg: &mut HirCodegen<'ctx>,
    elements: &[HirExpr],
    array_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.type_mapper.map(array_ty)?;
    let alloca = cg
        .builder
        .build_alloca(llvm_ty, "arr")
        .map_err(llvm_err)?;

    // Determine the element type and index it with GEP.
    let arr_ty = llvm_ty.into_array_type();
    let elem_ty = arr_ty.get_element_type();
    let i32_ty = cg.context.i32_type();
    for (i, e) in elements.iter().enumerate() {
        let v = super::expr::lower(cg, e)?;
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
                .map_err(llvm_err)?
        };
        // Store element; suppress the unused-elem warning by using it.
        let _ = elem_ty;
        cg.builder.build_store(gep, v).map_err(llvm_err)?;
    }
    cg.builder
        .build_load(llvm_ty, alloca, labels::LL_ARR_LOAD)
        .map_err(llvm_err)
}

/// `this` — MVP: behaves like `Param(0)` (the receiver is always
/// the first parameter of a method). A cleaner long-term design
/// will bind `this` at method entry and look it up in a dedicated
/// slot; until method lowering wires that, using param 0 matches
/// the convention the hir_builder sets up.
pub(super) fn this_expr<'ctx>(
    cg: &HirCodegen<'ctx>,
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = cg
        .params
        .get(&0)
        .copied()
        .ok_or_else(|| CodegenError::Internal {
            message: "`this` used outside a method (no Param(0) bound)".into(),
        })?;
    let ty = cg.type_mapper.map(result_ty)?;
    cg.builder
        .build_load(ty, ptr, labels::LL_THIS_LOAD)
        .map_err(llvm_err)
}

/// `ScopedPath { namespace, name }` — at HIR level this is an enum
/// variant or associated constant. Enum representation is a plain
/// `i32` index today (each variant gets the position it was
/// declared at), which gives codegen a cheap constant to emit.
pub(super) fn scoped_path<'ctx>(
    cg: &HirCodegen<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // MVP: every scoped path lowers to a zero `i32`. Real variant
    // indices live on `HirProgram.types` and will replace this once
    // the enum layout is surfaced to codegen.
    Ok(cg.context.i32_type().const_int(0, false).into())
}
