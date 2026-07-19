//! Inline enum variant-payload layout — the single source for the LLVM
//! struct that a variant's payload fields occupy inside the enum's shared
//! `storage` union.
//!
//! An enum value is `{ tag, storage }`; a variant's payload is written and
//! read through a struct GEP off the `storage` pointer. The write side
//! (`aggregates::enum_ctor`) and the read side (`expr::match_enum`) must
//! address that struct with the *same* field layout, or a payload offset
//! drifts and the binary reads a corrupted field with no diagnostic. This
//! module owns the derivation once: both sides call
//! [`variant_payload_struct`], so the two are the same layout by
//! construction. The layout comes from the variant's DECLARED field types
//! (`HirTypeDef::Enum`), mapped through the type mapper — no re-derivation
//! from HIR shape (CONV-001), a pure type query (no raw builder).

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use axle_hir::{HirTypeDef, TypeId};
use inkwell::types::{BasicTypeEnum, StructType};

/// The LLVM struct occupied by the payload fields of the variant at
/// `variant_index`, plus the per-field LLVM types in declaration order.
///
/// The struct is what a caller GEPs through to address a payload field;
/// the field-type vector lets the read side pick the load type of a
/// specific bound field by index. Both are derived from the variant's
/// declared field types, so the write (`enum_ctor`) and read
/// (`match_enum`) sides of the inline union agree by construction — the
/// selector is the sema-stamped `variant_index`, never a re-derivation.
///
/// # Errors
///
/// Returns an internal error when `enum_ty` does not name an enum, or when
/// `variant_index` is out of range for that enum's variant list.
pub(in crate::hir_codegen) fn variant_payload_struct<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    enum_ty: TypeId,
    variant_index: u32,
) -> Result<(StructType<'ctx>, Vec<BasicTypeEnum<'ctx>>), CodegenError> {
    let HirTypeDef::Enum { variants, .. } = cg.hir.type_def(enum_ty) else {
        return Err(internal_err(msg::scoped_path_not_enum(enum_ty)));
    };
    let variant = variants
        .get(variant_index as usize)
        .ok_or_else(|| internal_err(msg::enum_variant_index_oor(enum_ty, variant_index)))?;
    let field_tys: Vec<BasicTypeEnum<'ctx>> = variant
        .fields
        .iter()
        .map(|t| cg.mcg.type_mapper.map(t))
        .collect::<Result<_, _>>()?;
    let variant_st = cg.context.struct_type(&field_tys, false);
    Ok((variant_st, field_tys))
}
