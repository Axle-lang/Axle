//! Enum-variant pattern matching — tag compare + inline-union payload
//! destructuring. Split out of `match_expr` so each file keeps one focus.
//!
//! The scrutinee enum value is `{ tag, storage }` (or a bare tag for a
//! payload-free enum); a variant arm compares the tag to the stamped
//! discriminant and, when the variant binds payload fields, reads each out
//! of the union storage into its local — the destructure mirror of
//! `aggregates::enum_ctor`'s construction.

use super::slot;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::aggregates;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_hir::{HirTypeDef, LocalId, TypeId};
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, IntValue};

/// Match an enum-variant pattern: normalise the scrutinee to its tag
/// (a variant literal is already the tag; a loaded enum value is the
/// `{ tag, … }` struct) and compare it to the stamped discriminant. The
/// constant is built in the tag's own integer type, so the backing width
/// is honoured without a separate lookup. When the variant carries payload
/// binders, each bound field is read out of the inline union into its local.
pub(super) fn match_enum_variant<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: BasicValueEnum<'ctx>,
    enum_ty: TypeId,
    variant_index: u32,
    discriminant: i64,
    binds: &[(u32, LocalId)],
    bindings: &mut Vec<(u32, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<IntValue<'ctx>, CodegenError> {
    let tag = aggregates::unwrap_enum_tag(cg, scrutinee)?.into_int_value();
    let disc = tag.get_type().const_int(discriminant as u64, false);
    let matched = cg.mcg.builder.build_int_compare(
        inkwell::IntPredicate::EQ,
        tag,
        disc,
        labels::LL_MATCH_EQ,
    )?;
    if !binds.is_empty() {
        bind_enum_payload(cg, scrutinee, enum_ty, variant_index, binds, bindings)?;
    }
    Ok(matched)
}

/// Read a matched variant's payload fields out of the inline union and
/// materialise each into its bound local. The enum value is spilled to an
/// alloca so the union storage can be GEP'd; the storage pointer is then
/// reinterpreted as the variant's field struct (opaque pointers make the
/// reinterpret free). Mirrors `match_struct`'s field load + bind.
fn bind_enum_payload<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    scrutinee: BasicValueEnum<'ctx>,
    enum_ty: TypeId,
    variant_index: u32,
    binds: &[(u32, LocalId)],
    bindings: &mut Vec<(u32, Option<slot::LocalSlot<'ctx>>)>,
) -> Result<(), CodegenError> {
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty.0)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let slot = cg.entry_alloca_init(scrutinee.get_type(), scrutinee, labels::LL_ENUM_SPILL)?;
    let storage_ptr =
        cg.mcg
            .builder
            .build_struct_gep(enum_st, slot, 1, labels::LL_ENUM_PAYLOAD_GEP)?;
    let field_tys = variant_field_llvm_types(cg, enum_ty, variant_index)?;
    let variant_st = cg.context.struct_type(&field_tys, false);
    for (field_index, local_id) in binds {
        let f_ty = *field_tys.get(*field_index as usize).ok_or_else(|| {
            internal_err(msg::enum_payload_field_index_oor(enum_ty, *field_index))
        })?;
        let f_ptr = cg.mcg.builder.build_struct_gep(
            variant_st,
            storage_ptr,
            *field_index,
            labels::LL_ENUM_FIELD_GEP,
        )?;
        let val = cg
            .mcg
            .builder
            .build_load(f_ty, f_ptr, labels::LL_ENUM_PAYLOAD_LOAD)?;
        let alloca = cg.entry_alloca_init(f_ty, val, labels::LL_MATCH_BIND)?;
        let prev = cg
            .state
            .bindings
            .locals
            .insert(local_id.0, slot::LocalSlot::Alloca(alloca));
        bindings.push((local_id.0, prev));
    }
    Ok(())
}

/// The LLVM types of a variant's payload fields, in declaration order.
fn variant_field_llvm_types<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    enum_ty: TypeId,
    variant_index: u32,
) -> Result<Vec<BasicTypeEnum<'ctx>>, CodegenError> {
    let variants = match cg.hir.type_def(enum_ty) {
        HirTypeDef::Enum { variants, .. } => variants,
        _ => return Err(internal_err(msg::scoped_path_not_enum(enum_ty))),
    };
    let variant = variants
        .get(variant_index as usize)
        .ok_or_else(|| internal_err(msg::enum_variant_index_oor(enum_ty, variant_index)))?;
    variant
        .fields
        .iter()
        .map(|t| cg.mcg.type_mapper.map(t))
        .collect()
}
