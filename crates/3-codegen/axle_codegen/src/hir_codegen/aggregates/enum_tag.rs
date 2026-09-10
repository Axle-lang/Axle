//! Reading past an enum's tag.
//!
//! An enum value carries the enum's own layout — a tag-first aggregate — at
//! every point it exists, because every expression that produces one produces
//! it that way (`aggregates::scoped_path`, `aggregates::enum_ctor`). So there
//! is no *write* side here: nothing has to be lifted into that shape on its
//! way into a slot, an argument, or a return. What remains is the read: the
//! three places that want the discriminant rather than the value.

use inkwell::values::BasicValueEnum;

use axle_hir::HirType;

use crate::error::CodegenError;
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

/// The discriminant of an enum operand.
///
/// Shared by `ops::cmp` (enum `==`), `expr::match_expr` (variant patterns) and
/// the `EnumToInt` cast, so all three read the tag the same way — an
/// extraction from field 0 of the aggregate. A value that is already an
/// integer passes through: the compare path reaches here with the two sides of
/// a mixed comparison, only one of which is the enum.
pub(in crate::hir_codegen) fn unwrap_enum_tag<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match v {
        BasicValueEnum::StructValue(sv) => Ok(cg.ir().extract_value(sv, 0, labels::LL_ENUM_TAG)?),
        other => Ok(other),
    }
}

/// `true` when `ty` is a user `enum` — the predicate the read side gates on,
/// so the `HirType::User(id) → HirTypeDef::Enum` lookup is not re-spelled at
/// every site that has to reach past the tag.
pub(in crate::hir_codegen) fn is_user_enum(cg: &ProgramCodegen<'_, '_>, ty: &HirType) -> bool {
    read::layout::is_user_enum(cg, ty)
}
