//! Facts about how a user type is laid out — the shapes the LLVM struct and
//! the tag comparisons are built from.

use crate::hir_codegen::ProgramCodegen;
use axle_hir::{HirEnumVariant, HirType, HirTypeDef, TypeId};

/// The variants of enum `id`, or `None` when `id` names anything else.
pub(in crate::hir_codegen) fn enum_variants<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> Option<&'hir [HirEnumVariant]> {
    match cg.type_def(id) {
        Some(HirTypeDef::Enum { variants, .. }) => Some(variants.as_slice()),
        _ => None,
    }
}

/// The variants of enum `id` together with its backing integer type — the tag
/// width every discriminant is emitted and compared at. `None` when `id` names
/// anything else.
pub(in crate::hir_codegen) fn enum_shape<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> Option<(&'hir [HirEnumVariant], &'hir HirType)> {
    match cg.type_def(id) {
        Some(HirTypeDef::Enum {
            variants, backing, ..
        }) => Some((variants.as_slice(), backing)),
        _ => None,
    }
}

/// Whether `ty` is a user `enum`, and therefore needs the bare-tag ⟷ wrapper
/// normalisation at an ABI boundary. The single predicate behind that
/// question, so the `HirType::User(id)` → `HirTypeDef::Enum` walk is not
/// re-spelled at every call argument, return slot and compare operand.
pub(in crate::hir_codegen) fn is_user_enum(cg: &ProgramCodegen<'_, '_>, ty: &HirType) -> bool {
    matches!(ty, HirType::User(id) if enum_variants(cg, *id).is_some())
}

/// The number of user types the program declares — one past the largest
/// `TypeId.0` any RTTI tag can hold, which bounds the `!range` metadata on a
/// tag load.
pub(in crate::hir_codegen) fn type_count(cg: &ProgramCodegen<'_, '_>) -> usize {
    cg.hir.types.len()
}
