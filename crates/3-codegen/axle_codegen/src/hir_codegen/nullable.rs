//! `T | null` non-pointer representation.
//!
//! A `T | null` whose payload is not pointer-shaped has no spare null
//! sentinel to spend: `0` is a valid `i32`, and a `struct` is laid out
//! inline with nothing to reserve. Both therefore lower to a tagged
//! `{ i1 present, T value }` struct — see
//! [`HirTypeMapper::map`](super::types). This module owns the two halves
//! of that representation, read off the stamped HIR type through
//! `HirTypeMapper::is_tagged_nullable`:
//!
//! * **wrap** — [`coerce_nullable_boundary`] materialises the struct at
//!   the flow boundaries where sema permits a non-null `T` (or the `null`
//!   literal) to widen into a nullable slot: variable init, return, call
//!   argument, match arm.
//! * **read back** — [`present_flag`] / [`extract_value`] feed the
//!   `== null` compare ([`super::ops::cmp`]) and the `??` coalesce
//!   ([`super::expr`] control flow).
//!
//! Pointer-shaped inners (`String`, classes, traits, heap wrappers) keep
//! the opaque-pointer representation (null = null pointer) and never
//! reach these helpers; every entry point is a no-op / `None` for them.

use inkwell::types::BasicType;
use inkwell::values::BasicValueEnum;

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Cond;
use axle_hir::HirType;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// `true` when a `T | null` over `inner` uses the tagged `{ i1, T }`
/// struct rather than a sentinel. The rule and its reasoning live in
/// [`axle_hir::nullable`]; the mapper carries the answer set it needs.
pub(in crate::hir_codegen) fn is_tagged_nullable_inner(
    cg: &ProgramCodegen<'_, '_>,
    inner: &HirType,
) -> bool {
    cg.mcg.type_mapper.nullable_is_tagged(inner)
}

/// `true` when `ty` *is* a `T | null` carried as the tagged struct.
pub(in crate::hir_codegen) fn is_tagged_nullable(
    cg: &ProgramCodegen<'_, '_>,
    ty: &HirType,
) -> bool {
    matches!(ty, HirType::Nullable(inner) if is_tagged_nullable_inner(cg, inner))
}

/// Materialise `v` as the tagged `{ i1, T }` struct demanded by a
/// `Nullable<value-primitive>` target slot. Dispatches on the LLVM shape
/// of `v`, which uniquely identifies the source:
///
/// * a value whose LLVM type *is* the target's `{ i1, T }` struct → an
///   existing `Nullable<T>` flowing on, passed through unchanged;
/// * a `PointerValue` → the `null` literal (which lowers to a null
///   opaque pointer regardless of target), rebuilt as `{ false, undef }`;
/// * anything else → a non-null `T` widening, wrapped as `{ true, v }`.
///
/// The first test compares types rather than shapes because a payload
/// may itself be a struct: once a value type can sit in a nullable, "is
/// a `StructValue`" no longer distinguishes the wrapper from its
/// payload, and a bare `Event` would be passed through as if it were
/// already wrapped — a `{ i1, T }` slot filled with a `T`.
///
/// A no-op for any non-nullable target or a `Nullable` over a
/// pointer-shaped inner.
pub(in crate::hir_codegen) fn coerce_nullable_boundary<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    target_ty: &HirType,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if !is_tagged_nullable(cg, target_ty) {
        return Ok(v);
    }
    let struct_ty = downcast::expect_struct_type(
        cg.mcg.type_mapper.map(target_ty)?,
        "a tagged-nullable type lowers to a struct",
    )?;
    // An existing nullable value flowing on (e.g. `return map.get(k)`).
    if v.get_type() == struct_ty.as_basic_type_enum() {
        return Ok(v);
    }
    if matches!(v, BasicValueEnum::PointerValue(_)) {
        // The `null` literal: present = false, payload left undefined.
        let agg = downcast::expect_aggregate_struct(
            cg.ir().insert_value(
                struct_ty.get_undef(),
                cg.ir().bool_type().const_zero(),
                0,
                labels::LL_NULLABLE_PRESENT,
            )?,
            "nullable present-flag insert yields the { i1, T } struct",
        )?;
        return Ok(agg.into());
    }
    // Non-null `T` widening: present = true, payload = v.
    let agg = downcast::expect_aggregate_struct(
        cg.ir().insert_value(
            struct_ty.get_undef(),
            cg.ir().const_exact(cg.ir().bool_type(), 1)?,
            0,
            labels::LL_NULLABLE_PRESENT,
        )?,
        "nullable present-flag insert yields the { i1, T } struct",
    )?;
    let agg = downcast::expect_aggregate_struct(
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
) -> Result<Option<Cond<'ctx>>, CodegenError> {
    match v {
        BasicValueEnum::StructValue(sv) => {
            let f = cg.ir().extract_value(sv, 0, labels::LL_NULLABLE_PRESENT)?;
            Ok(Some(Cond::assume(downcast::expect_int(
                f,
                "nullable present flag is the i1 tag in field 0",
            )?)))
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
            Ok(cg.ir().extract_value(sv, 1, labels::LL_NULLABLE_VALUE)?)
        }
        _ => Err(internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT)),
    }
}

/// Which way the flag [`test_and_value`] returns reads.
///
/// Named rather than a `bool` because the two are one negation apart and
/// nothing at a call site would say which one `true` meant.
pub(in crate::hir_codegen) enum NullTest {
    /// `true` when a value is there — what a `select` picks the operand on.
    Present,
    /// `true` when there is none — what a `cond_br` takes the fallback on.
    Absent,
}

/// Reduce a possibly-null operand to the two things any branch on one
/// needs: the flag to test, and the value that flows on the non-null edge.
///
/// The representations reach both differently, and that is the whole of
/// what this hides. A tagged `{ i1, T }` carries the flag in field 0 and
/// the value in field 1; a pointer-shaped nullable *is* its own value,
/// with the null compare as the flag. Each `test` emits the comparison
/// that answers it directly, so neither polarity costs an extra
/// instruction.
pub(in crate::hir_codegen) fn test_and_value<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    ty: &HirType,
    value: BasicValueEnum<'ctx>,
    test: NullTest,
) -> Result<(Cond<'ctx>, BasicValueEnum<'ctx>), CodegenError> {
    if is_tagged_nullable(cg, ty) {
        let present = present_flag(cg, value)?
            .ok_or_else(|| internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT))?;
        let flag = match test {
            NullTest::Present => present,
            NullTest::Absent => cg.ir().cond_not(present, labels::LL_NULLABLE_IS_NULL)?,
        };
        return Ok((flag, extract_value(cg, value)?));
    }
    let BasicValueEnum::PointerValue(ptr) = value else {
        return Err(internal_err(msg::NULL_COALESCE_LHS_NOT_PTR));
    };
    let flag = match test {
        NullTest::Present => cg.ir().is_not_null(ptr, labels::LL_COALESCE_IS_NULL)?,
        NullTest::Absent => cg.ir().is_null(ptr, labels::LL_COALESCE_IS_NULL)?,
    };
    Ok((flag, value))
}
