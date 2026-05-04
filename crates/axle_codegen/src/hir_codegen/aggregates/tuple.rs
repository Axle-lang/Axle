//! `(a, b, c)` tuple literal lowering — alloca, populate, load.

use super::super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;
use axle_hir::{HirExpr, HirType};
use inkwell::values::BasicValueEnum;

pub(in crate::hir_codegen) fn tuple_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elements: &[HirExpr],
    tuple_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let llvm_ty = cg.mcg.type_mapper.map(tuple_ty)?;
    let alloca = cg.build_entry_alloca(llvm_ty, labels::LL_TUPLE_ALLOCA)?;
    let struct_ty = llvm_ty.into_struct_type();
    for (i, e) in elements.iter().enumerate() {
        let v = cg.lower_expr(e)?;
        let gep = cg.mcg.builder.build_struct_gep(
            struct_ty,
            alloca,
            i as u32,
            &labels::ll_tuple_field(i),
        )?;
        cg.mcg.builder.build_store(gep, v)?;
    }
    cg.mcg
        .builder
        .build_load(llvm_ty, alloca, labels::LL_TUPLE_LOAD)
        .map_err(Into::into)
}
