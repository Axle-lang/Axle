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

use axle_hir::TypeId;

use axle_codegen_kernel::types::{Packing, Repr, StructRepr};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{read, ProgramCodegen};

/// The one variant a construction or a match arm names, addressed by the two
/// numbers it takes to reach.
///
/// They are two because they answer different questions — the discriminant is
/// the value that lands in (or is compared against) the tag word, the index
/// selects the payload layout the fields are written or read through — and
/// they are one struct because both are facts about the *same* variant,
/// consumed by two steps that must not disagree about which. As separate
/// positionals they are a `u32` and an `i64` with nothing binding them: a
/// mismatched pair writes one variant's tag and lays its payload out as
/// another's, and the reading side does the same in mirror, each field landing
/// at the wrong offset with no diagnostic (CONV-014).
///
/// It lives beside [`variant_payload_struct`] for the reason that derivation
/// does: the write side (`aggregates::enum_ctor`) and the read side
/// (`expr::match_enum`) must name the variant the same way, so they name it
/// through one type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) struct VariantSelector {
    /// Position of the variant in its enum's declaration order — the index
    /// [`variant_payload_struct`] lays the payload out from.
    pub index: u32,
    /// The tag value an instance of this variant carries.
    pub discriminant: i64,
}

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
) -> Result<(StructRepr<'ctx>, Vec<Repr<'ctx>>), CodegenError> {
    let Some(variants) = read::layout::enum_variants(cg, enum_ty) else {
        return Err(internal_err(msg::scoped_path_not_enum(enum_ty)));
    };
    let variant = variants
        .get(variant_index as usize)
        .ok_or_else(|| internal_err(msg::enum_variant_index_oor(enum_ty, variant_index)))?;
    let field_tys: Vec<Repr<'ctx>> = variant
        .fields
        .iter()
        .map(|t| cg.mcg.type_mapper.map(t))
        .collect::<Result<_, _>>()?;
    let variant_st = cg.types().struct_of(&field_tys, Packing::Padded);
    Ok((variant_st, field_tys))
}
