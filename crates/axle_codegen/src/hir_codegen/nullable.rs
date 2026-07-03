//! `T | null` value-primitive representation.
//!
//! A `T | null` over a non-pointer scalar primitive (`i32`, `f64`, …)
//! has no spare null sentinel in its value space (`0` is a valid `i32`),
//! so it lowers to a tagged `{ i1 present, T value }` struct — see
//! [`HirTypeMapper::map`](super::types). This module owns the two halves
//! of that representation codegen reads off the stamped HIR type
//! ([`HirType::is_tagged_nullable_inner`]):
//!
//! * **wrap** — [`coerce_nullable_boundary`] materialises the struct at
//!   the flow boundaries where sema permits a non-null `T` (or the `null`
//!   literal) to widen into a nullable slot: variable init, return, call
//!   argument, match arm.
//! * **read back** — [`present_flag`] / [`extract_value`] feed the
//!   `== null` compare ([`super::ops::cmp`]) and the `??` coalesce
//!   ([`super::expr`] control flow).
//!
//! Pointer-shaped inners (`String`, classes, heap wrappers) keep the
//! opaque-pointer representation (null = null pointer) and never reach
//! these helpers; every entry point is a no-op / `None` for them.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_aggregate_struct, expect_int};
use axle_hir::HirType;
use inkwell::values::{BasicValueEnum, IntValue};

/// `true` when `ty` is a `T | null` whose payload uses the tagged
/// `{ i1, T }` struct (a non-pointer scalar primitive inner).
pub(in crate::hir_codegen) fn is_tagged_nullable(ty: &HirType) -> bool {
    matches!(ty, HirType::Nullable(inner) if inner.is_tagged_nullable_inner())
}

/// Materialise `v` as the tagged `{ i1, T }` struct demanded by a
/// `Nullable<value-primitive>` target slot. Dispatches on the LLVM shape
/// of `v`, which uniquely identifies the source:
///
/// * already a `StructValue` → an existing `Nullable<T>` value, passed
///   through unchanged (identity);
/// * a `PointerValue` → the `null` literal (which lowers to a null
///   opaque pointer regardless of target), rebuilt as `{ false, undef }`;
/// * any scalar → a non-null `T` widening, wrapped as `{ true, v }`.
///
/// A no-op for any non-nullable target or a `Nullable` over a
/// pointer-shaped inner.
pub(in crate::hir_codegen) fn coerce_nullable_boundary<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    target_ty: &HirType,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if !is_tagged_nullable(target_ty) {
        return Ok(v);
    }
    // An existing nullable value flowing on (e.g. `return map.get(k)`).
    if matches!(v, BasicValueEnum::StructValue(_)) {
        return Ok(v);
    }
    let struct_ty = cg.mcg.type_mapper.map(target_ty)?.into_struct_type();
    if matches!(v, BasicValueEnum::PointerValue(_)) {
        // The `null` literal: present = false, payload left undefined.
        let agg = expect_aggregate_struct(
            cg.ir().insert_value(
                struct_ty.get_undef(),
                cg.context.bool_type().const_zero(),
                0,
                labels::LL_NULLABLE_PRESENT,
            )?,
            "nullable present-flag insert yields the { i1, T } struct",
        )?;
        return Ok(agg.into());
    }
    // Non-null `T` widening: present = true, payload = v.
    let agg = expect_aggregate_struct(
        cg.ir().insert_value(
            struct_ty.get_undef(),
            cg.context.bool_type().const_int(1, false),
            0,
            labels::LL_NULLABLE_PRESENT,
        )?,
        "nullable present-flag insert yields the { i1, T } struct",
    )?;
    let agg = expect_aggregate_struct(
        cg.ir().insert_value(agg, v, 1, labels::LL_NULLABLE_VALUE)?,
        "nullable payload insert yields the { i1, T } struct",
    )?;
    Ok(agg.into())
}

/// Extract the `present` flag (`i1`) from a tagged nullable value, or
/// `None` when `v` is not the `{ i1, T }` struct shape. The caller
/// establishes via the HIR type that the operand is a tagged nullable,
/// so a `StructValue` here is unambiguous.
pub(in crate::hir_codegen) fn present_flag<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: BasicValueEnum<'ctx>,
) -> Result<Option<IntValue<'ctx>>, CodegenError> {
    match v {
        BasicValueEnum::StructValue(sv) => {
            let f = cg
                .mcg
                .builder
                .build_extract_value(sv, 0, labels::LL_NULLABLE_PRESENT)?;
            Ok(Some(expect_int(
                f,
                "nullable present flag is the i1 tag in field 0",
            )?))
        }
        _ => Ok(None),
    }
}

/// Extract the payload `T` (field 1) from a tagged nullable value.
pub(in crate::hir_codegen) fn extract_value<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match v {
        BasicValueEnum::StructValue(sv) => {
            Ok(cg
                .mcg
                .builder
                .build_extract_value(sv, 1, labels::LL_NULLABLE_VALUE)?)
        }
        _ => Err(internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT)),
    }
}
