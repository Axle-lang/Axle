//! `T | null` non-pointer representation.
//!
//! A `T | null` whose payload is not pointer-shaped has no spare null sentinel:
//! `0` is a valid `i32`, and a `struct` is laid out inline with nothing to
//! reserve. Both lower to a tagged `{ i1 present, T value }` struct (see
//! [`HirTypeMapper::map`](super::table)). This module owns the two halves of that
//! representation, selected by `HirTypeMapper::nullable_is_tagged`:
//!
//! * **wrap**: [`coerce_nullable_boundary`] builds the struct at the flow
//!   boundaries where sema lets a non-null `T` (or the `null` literal) widen into
//!   a nullable slot: variable init, return, call argument, match arm.
//! * **read back**: [`present_flag`] / [`extract_value`] feed the `== null`
//!   compare ([`crate::hir_codegen::ops::cmp`]) and the `??` coalesce
//!   ([`crate::hir_codegen::expr`] control flow).
//!
//! Pointer-shaped inners (`String`, classes, traits, heap wrappers) keep the
//! opaque-pointer representation (null = null pointer); every entry point is a
//! no-op or `None` for them.

use axle_hir::HirType;

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Cond, Value};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Whether a `T | null` over `inner` uses the tagged `{ i1, T }` struct rather
/// than a sentinel. The rule lives in [`axle_hir::nullable`].
pub(in crate::hir_codegen) fn is_tagged_nullable_inner(
    cg: &ProgramCodegen<'_, '_>,
    inner: &HirType,
) -> bool {
    cg.mcg.type_mapper.nullable_is_tagged(inner)
}

/// Whether `ty` *is* a `T | null` carried as the tagged struct.
pub(in crate::hir_codegen) fn is_tagged_nullable(
    cg: &ProgramCodegen<'_, '_>,
    ty: &HirType,
) -> bool {
    matches!(ty, HirType::Nullable(inner) if is_tagged_nullable_inner(cg, inner))
}

/// Whether `ty` is a `C | null` over an object (a class, an exception or a trait
/// object): the object's own address with `null` as the sentinel, so identity
/// and ordering of the pair are those of two addresses.
pub(in crate::hir_codegen) fn is_nullable_object(
    cg: &ProgramCodegen<'_, '_>,
    ty: &HirType,
) -> bool {
    matches!(
        ty,
        HirType::Nullable(inner)
            if !is_tagged_nullable_inner(cg, inner)
                && matches!(inner.peel_ownership(), HirType::User(_) | HirType::TraitObject { .. })
    )
}

/// `v` as the tagged `{ i1, T }` struct a `T | null` target slot demands when `T`
/// is not pointer-shaped, dispatching on the LLVM shape of `v`, which identifies
/// the source:
///
/// * a value whose LLVM type *is* the target's `{ i1, T }`: an existing
///   `Nullable<T>` flowing on, passed through;
/// * a `Pointer`: the `null` literal (a null opaque pointer whatever the
///   target), rebuilt as `{ false, undef }`;
/// * anything else: a non-null `T` widening, wrapped as `{ true, v }`.
///
/// The first test compares types, not shapes: a payload may itself be a struct,
/// so "is a struct" cannot tell the wrapper from its payload, and a bare `Event`
/// would pass through as if already wrapped.
///
/// A no-op for a non-nullable target or a `Nullable` over a pointer-shaped inner.
pub(in crate::hir_codegen) fn coerce_nullable_boundary<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    target_ty: &HirType,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    if !is_tagged_nullable(cg, target_ty) {
        return Ok(v);
    }
    let struct_ty = downcast::expect_struct_type(
        cg.mcg.type_mapper.map(target_ty)?,
        "a tagged-nullable type lowers to a struct",
    )?;
    // E.g. `return map.get(k)`.
    if v.repr() == struct_ty.into() {
        return Ok(v);
    }
    if v.as_pointer().is_some() {
        let agg = cg.ir().insert_field(
            struct_ty.undef(),
            cg.ir().bool_type().const_zero(),
            0,
            labels::LL_NULLABLE_PRESENT,
        )?;
        return Ok(agg.into());
    }
    let agg = cg.ir().insert_field(
        struct_ty.undef(),
        cg.const_bool(true),
        0,
        labels::LL_NULLABLE_PRESENT,
    )?;
    let agg = cg.ir().insert_field(agg, v, 1, labels::LL_NULLABLE_VALUE)?;
    Ok(agg.into())
}

/// The `present` flag (`i1`) of a tagged nullable value, or `None` when `v` is
/// not a struct. The caller has established from the HIR type that the operand
/// is a tagged nullable, so a struct here is unambiguous.
pub(in crate::hir_codegen) fn present_flag<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: Value<'ctx>,
) -> Result<Option<Cond<'ctx>>, CodegenError> {
    let Some(sv) = v.as_struct() else {
        return Ok(None);
    };
    let f = cg.ir().extract_field(sv, 0, labels::LL_NULLABLE_PRESENT)?;
    Ok(Some(Cond::assume(downcast::expect_int(
        f,
        "nullable present flag is the i1 tag in field 0",
    )?)))
}

/// The payload `T` (field 1) of a tagged nullable value.
pub(in crate::hir_codegen) fn extract_value<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let sv = v
        .as_struct()
        .ok_or_else(|| internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT))?;
    Ok(cg.ir().extract_field(sv, 1, labels::LL_NULLABLE_VALUE)?)
}

/// Which way the flag [`test_and_value`] returns reads; the two are one negation
/// apart, so a `bool` would not say which `true` meant.
pub(in crate::hir_codegen) enum NullTest {
    /// `true` when a value is there, what a `select` picks its operand on.
    Present,
    /// `true` when there is none, what a `cond_br` takes the fallback on.
    Absent,
}

/// The two things any branch on a possibly-null operand needs: the flag to test
/// and the value that flows on the non-null edge.
///
/// A tagged `{ i1, T }` carries the flag in field 0 and the value in field 1; a
/// pointer-shaped nullable *is* its own value, with the null compare as the flag.
/// Each `test` emits the comparison that answers it directly, so neither
/// polarity costs an extra instruction.
pub(in crate::hir_codegen) fn test_and_value<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    ty: &HirType,
    value: Value<'ctx>,
    test: NullTest,
) -> Result<(Cond<'ctx>, Value<'ctx>), CodegenError> {
    if is_tagged_nullable(cg, ty) {
        let present = present_flag(cg, value)?
            .ok_or_else(|| internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT))?;
        let flag = match test {
            NullTest::Present => present,
            NullTest::Absent => cg.ir().cond_not(present, labels::LL_NULLABLE_IS_NULL)?,
        };
        return Ok((flag, extract_value(cg, value)?));
    }
    let Some(ptr) = value.as_pointer() else {
        return Err(internal_err(msg::NULL_COALESCE_LHS_NOT_PTR));
    };
    let flag = match test {
        NullTest::Present => cg.ir().is_not_null(ptr, labels::LL_COALESCE_IS_NULL)?,
        NullTest::Absent => cg.ir().is_null(ptr, labels::LL_COALESCE_IS_NULL)?,
    };
    Ok((flag, value))
}
