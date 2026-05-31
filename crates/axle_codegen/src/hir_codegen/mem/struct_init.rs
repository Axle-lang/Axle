//! `StructName { field: value, ... }` lowering — alloca-and-populate.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{HirFieldInit, TypeId};
use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

/// `StructName { field: value, ... }` — allocate, populate in
/// declared order, load the resulting struct value.
pub(in crate::hir_codegen) fn struct_init<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    ty: TypeId,
    fields: &[HirFieldInit],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let st = cg
        .mcg
        .type_mapper
        .user_type(ty.0)
        .ok_or_else(|| internal_err(msg::struct_layout_missing(ty)))?;
    let alloca = cg.build_entry_alloca(st.as_basic_type_enum(), labels::LL_STRUCT_INIT)?;
    // Zero-init the alloca so fields not explicitly set in the literal
    // (e.g. `Foo { a: 1 }` where `Foo` also has `b`) read as zero
    // instead of indeterminate stack memory.
    cg.emit_memset_zero(alloca, st)?;
    for f in fields {
        let v = cg.lower_expr(&f.value)?;
        let gep = cg.mcg.builder.build_struct_gep(
            st,
            alloca,
            f.index,
            &labels::ll_struct_init_gep(f.index),
        )?;
        cg.mcg.builder.build_store(gep, v)?;
    }
    cg.mcg
        .builder
        .build_load(st.as_basic_type_enum(), alloca, labels::LL_STRUCT_LOAD)
        .map_err(Into::into)
}
