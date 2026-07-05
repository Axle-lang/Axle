//! Enum ABI-boundary normalisation — the bare-tag ⟷ single-field
//! `%T.<Enum>` wrapper reconciliation.
//!
//! A user `enum` value lives in two shapes: a bare integer tag (a variant
//! literal) and the single-field `{ iN }` wrapper struct (a value loaded
//! from an enum-typed slot, and the LLVM type an enum parameter / return /
//! field declares). These helpers are the single home for the "does this
//! value need enum-boundary normalisation?" decision so the
//! `HirType::User(id) → HirTypeDef::Enum` lookup and the wrap/unwrap
//! reconciliation are not re-spelled at every ABI boundary (call arg,
//! return slot, compare operand). The bitcode merge rejects a module whose
//! argument type disagrees with the signature, so the wrap side must run
//! wherever a bare tag crosses into a wrapper-typed position.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_aggregate_struct;
use axle_hir::{HirType, HirTypeDef, TypeId};
use inkwell::values::BasicValueEnum;

/// Normalise an enum operand to its tag value. A variant literal is
/// already the bare tag; a value loaded from an enum-typed slot is the
/// single-field `{ iN }` wrapper struct whose field 0 is the tag. Shared
/// by `ops::cmp` (enum `==`) and `expr::match_expr` (variant patterns) so
/// both read the tag the same way — no drift.
pub(in crate::hir_codegen) fn unwrap_enum_tag<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match v {
        BasicValueEnum::StructValue(sv) => {
            Ok(cg
                .mcg
                .builder
                .build_extract_value(sv, 0, labels::LL_ENUM_TAG)?)
        }
        other => Ok(other),
    }
}

/// Inverse of [`unwrap_enum_tag`]: lift a bare tag value into the
/// single-field `%T.<Enum>` wrapper struct so it matches the LLVM type
/// of an enum-typed parameter or field. A value already in the wrapper
/// shape (a loaded enum slot) passes through unchanged.
///
/// A nullary variant literal (`Enum::Variant` on a payload-free enum)
/// materialises as the bare tag, but a callee's enum parameter has the
/// wrapper-struct type. Passing the bare tag through would emit a call
/// whose argument type disagrees with the signature — tolerated in
/// memory and at direct object emit, but rejected by the bitcode reader
/// when the stdlib merge re-parses the module. Wrapping here keeps the
/// argument's LLVM type equal to the parameter's.
pub(in crate::hir_codegen) fn wrap_enum_tag<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    enum_ty: TypeId,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if matches!(v, BasicValueEnum::StructValue(_)) {
        return Ok(v);
    }
    let enum_st = cg
        .mcg
        .type_mapper
        .user_type(enum_ty.0)
        .ok_or_else(|| internal_err(msg::scoped_path_not_enum(enum_ty)))?;
    let agg = expect_aggregate_struct(
        cg.ir()
            .insert_value(enum_st.get_undef(), v, 0, labels::LL_ENUM_TAG)?,
        "enum-tag wrap insert yields the single-field struct",
    )?;
    Ok(agg.into())
}

/// `true` when `ty` is a user `enum`. Single predicate for the
/// "does this value need enum-boundary normalisation?" question, so the
/// `HirType::User(id) → HirTypeDef::Enum` lookup is not re-spelled at
/// every ABI boundary (call arg / return slot / compare operand).
pub(in crate::hir_codegen) fn is_user_enum(cg: &ProgramCodegen<'_, '_>, ty: &HirType) -> bool {
    matches!(ty, HirType::User(id) if matches!(cg.hir.type_def(*id), HirTypeDef::Enum { .. }))
}

/// Lift `v` into its `%T.<Enum>` wrapper struct *iff* `ty` is a user
/// enum, so a value crossing an ABI boundary (call argument, return
/// slot) carries the LLVM type the parameter / return declares. A no-op
/// for any non-enum type or an already-wrapped struct value. The single
/// home for the "needs enum-boundary normalisation?" decision on the
/// wrap side — the bare-tag ⟷ wrapper reconciliation that the bitcode
/// merge rejects when it diverges from the signature (see
/// [`wrap_enum_tag`]). The compare / `EnumToInt` sites read the inverse
/// ([`unwrap_enum_tag`]) gated on the same [`is_user_enum`] predicate.
pub(in crate::hir_codegen) fn coerce_enum_boundary<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    ty: &HirType,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if let HirType::User(id) = ty {
        if matches!(cg.hir.type_def(*id), HirTypeDef::Enum { .. }) {
            return wrap_enum_tag(cg, *id, v);
        }
    }
    Ok(v)
}
