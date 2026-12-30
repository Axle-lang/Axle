//! Facts about how a user type is laid out — the shapes the LLVM struct and
//! the tag comparisons are built from.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::program::{EnumTeardown, HirEnumVariant, HirTypeDef};

use crate::ProgramCodegen;

/// The variants of enum `id`, or `None` when `id` names anything else.
pub(crate) fn enum_variants<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> Option<&'hir [HirEnumVariant]> {
    match cg.type_def(id) {
        Some(HirTypeDef::Enum { variants, .. }) => Some(variants.as_slice()),
        _ => None,
    }
}

/// What each variant of enum `id` releases, or `None` when sema found nothing to
/// release.
pub(crate) fn enum_teardown<'hir>(
    cg: &ProgramCodegen<'_, 'hir>,
    id: TypeId,
) -> Option<&'hir EnumTeardown> {
    cg.hir.enum_teardowns.get(&id)
}

/// The variants of enum `id` together with its backing integer type — the tag
/// width every discriminant is emitted and compared at. `None` when `id` names
/// anything else.
pub(crate) fn enum_shape<'hir>(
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
pub(crate) fn is_user_enum(cg: &ProgramCodegen<'_, '_>, ty: &HirType) -> bool {
    matches!(ty, HirType::User(id) if enum_variants(cg, *id).is_some())
}
