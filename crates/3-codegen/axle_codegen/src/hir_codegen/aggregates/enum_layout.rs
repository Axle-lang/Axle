//! Inline enum variant-payload layout: the single source for the LLVM struct a
//! variant's payload occupies inside the enum's shared `storage` union.
//!
//! The write side (`aggregates::enum_ctor`) and the read side
//! (`expr::match_enum`) address that struct through [`variant_payload_struct`],
//! so a payload offset cannot drift between them. The layout comes from the
//! variant's declared field types mapped through the type mapper.

use axle_hir::TypeId;

use axle_codegen_llvm_kernel::types::{Packing, Repr, StructRepr};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{read, ProgramCodegen};

/// The one variant a construction or match arm names, by the two numbers it takes
/// to reach: the discriminant lands in (or is compared against) the tag word, the
/// index selects the payload layout. Kept together because a mismatched pair
/// writes one variant's tag over another's payload layout with no diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) struct VariantSelector {
    /// Position in the enum's declaration order, the index
    /// [`variant_payload_struct`] lays the payload out from.
    pub index: u32,
    /// The tag value an instance of this variant carries.
    pub discriminant: i64,
}

/// The payload of one enum variant as LLVM sees it.
pub(in crate::hir_codegen) struct VariantPayload<'ctx> {
    /// What a caller GEPs through to address a payload field.
    pub layout: StructRepr<'ctx>,
    /// Per-field LLVM types in declaration order, for the read side's load type.
    pub field_types: Vec<Repr<'ctx>>,
}

/// The payload struct of the variant at `variant_index`, from its declared field
/// types so the write and read sides agree.
///
/// # Errors
///
/// An internal error when `enum_ty` does not name an enum, or `variant_index` is
/// out of range for its variants.
pub(in crate::hir_codegen) fn variant_payload_struct<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    enum_ty: TypeId,
    variant_index: u32,
) -> Result<VariantPayload<'ctx>, CodegenError> {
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
    Ok(VariantPayload {
        layout: cg.types().struct_of(&field_tys, Packing::Padded),
        field_types: field_tys,
    })
}
