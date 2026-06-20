//! `[a, b, c]` literal lowering — alloca + slot-by-slot store.

use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Lower an `[a, b, c]` array literal: alloca the `[N x T]`, store each
/// element into its slot, and load the aggregate back as the value.
/// `Bool` elements widen to their `i8` storage shape before the store.
pub(in crate::hir_codegen) fn array_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    array_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(array_ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, labels::LL_ARRAY_ALLOCA)?;

    let arr_ty = llvm_ty.into_array_type();
    let elem_hir = array_ty.array_element();
    let i32_ty = cg.context.i32_type();
    for (i, e) in elements.iter().enumerate() {
        let v_raw = cg.lower_expr(e)?;
        let v = match elem_hir {
            Some(et) => crate::hir_codegen::array_storage::widen_to_storage(cg, v_raw, et)?,
            None => v_raw,
        };
        let idx0 = i32_ty.const_int(0, false);
        let idx_i = i32_ty.const_int(i as u64, false);
        // SAFETY: `i` ranges over `0..elements.len()`, and the alloca was
        // typed `[elements.len() x T]`, so the `[0, i]` GEP addresses an
        // in-bounds slot of the array.
        let gep = unsafe {
            cg.mcg.builder.build_in_bounds_gep(
                arr_ty.as_basic_type_enum(),
                alloca,
                &[idx0, idx_i],
                &labels::ll_array_elem(i),
            )?
        };
        cg.mcg.builder.build_store(gep, v)?;
    }
    cg.mcg
        .builder
        .build_load(llvm_ty, alloca, labels::LL_ARR_LOAD)
        .map_err(Into::into)
}
