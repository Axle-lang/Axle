//! `Enum::Variant(payload…)` construction — building the inline
//! tagged-union value `{ tag, storage }`.
//!
//! Sema stamps the variant index, discriminant, and (type-checked) payload
//! expressions; codegen only transcribes: alloca the enum value, store the
//! discriminant into the tag field, and store each payload field into the
//! variant's slice of the shared `storage` union (addressed by GEPing the
//! variant's field struct off the storage pointer — opaque pointers make
//! the reinterpret a no-op). A nullary variant of a payload-bearing enum
//! routes here with an empty payload: only the tag is written.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{HirExpr, TypeId};
use inkwell::types::{BasicType, BasicTypeEnum};
use inkwell::values::BasicValueEnum;

/// Lower an `EnumCtor`: evaluate the payload operands, then materialise the
/// `{ tag, storage }` value.
pub(in crate::hir_codegen) fn enum_ctor<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
    discriminant: i64,
    payload: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let mut values = Vec::with_capacity(payload.len());
    for arg in payload {
        values.push(cg.lower_expr(arg)?);
    }
    build_enum_value(cg, enum_ty, discriminant, &values)
}

/// Build a `{ tag, storage }` enum value with the given discriminant and
/// already-lowered payload field values. Shared by `EnumCtor` and the
/// nullary-variant leaf of a payload-bearing enum (empty `payload`).
pub(in crate::hir_codegen) fn build_enum_value<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
    discriminant: i64,
    payload: &[BasicValueEnum<'ctx>],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty.0)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let BasicTypeEnum::IntType(tag_ty) = enum_st
        .get_field_type_at_index(0)
        .ok_or_else(|| internal_err(msg::enum_backing_not_int(enum_ty)))?
    else {
        return Err(internal_err(msg::enum_backing_not_int(enum_ty)));
    };

    let slot = cg.build_entry_alloca(enum_st.as_basic_type_enum(), labels::LL_ENUM_CTOR_ALLOCA)?;
    let tag_ptr = cg
        .mcg
        .builder
        .build_struct_gep(enum_st, slot, 0, labels::LL_ENUM_TAG_GEP)?;
    cg.mcg
        .builder
        .build_store(tag_ptr, tag_ty.const_int(discriminant as u64, false))?;

    if !payload.is_empty() {
        let storage_ptr =
            cg.mcg
                .builder
                .build_struct_gep(enum_st, slot, 1, labels::LL_ENUM_PAYLOAD_GEP)?;
        let field_tys: Vec<BasicTypeEnum<'ctx>> = payload.iter().map(|v| v.get_type()).collect();
        let variant_st = cg.context.struct_type(&field_tys, false);
        for (i, v) in payload.iter().enumerate() {
            let f_ptr = cg.mcg.builder.build_struct_gep(
                variant_st,
                storage_ptr,
                i as u32,
                labels::LL_ENUM_FIELD_GEP,
            )?;
            cg.mcg.builder.build_store(f_ptr, *v)?;
        }
    }

    cg.mcg
        .builder
        .build_load(
            enum_st.as_basic_type_enum(),
            slot,
            labels::LL_ENUM_CTOR_LOAD,
        )
        .map_err(Into::into)
}
