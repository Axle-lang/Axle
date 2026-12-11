//! `T | null` non-pointer representation.
//!
//! A `T | null` whose payload is not pointer-shaped has no spare null sentinel:
//! `0` is a valid `i32`, and a `struct` is laid out inline with nothing to
//! reserve. Both lower to a tagged `{ i1 present, T value }` struct (see
//! [`HirTypeMapper::map`](super::table)). This module owns the two halves of that
//! representation, selected by `HirTypeMapper::nullable_is_tagged`:
//!
//! * **wrap**: [`lift_into_slot`] builds the struct at the flow boundaries
//!   where sema lets a non-null `T` (or the `null` literal) widen into a
//!   nullable slot, deciding from the value's HIR type; [`expect_slot_shape`]
//!   holds the boundary no source type reaches, the `return`.
//! * **read back**: [`present_flag`] / [`extract_value`] feed the `== null`
//!   compare ([`crate::hir_codegen::ops::cmp()`]) and the `??` coalesce
//!   ([`crate::hir_codegen::expr`] control flow).
//!
//! Pointer-shaped inners (`String`, classes, traits, heap wrappers) keep the
//! opaque-pointer representation (null = null pointer); every entry point is a
//! no-op or `None` for them.

use axle_hir::HirType;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Cond, Value};
use axle_codegen_llvm_kernel::types::{Repr, StructRepr};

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

/// `value`, of HIR type `source`, as the tagged `{ i1, T }` struct a `T | null`
/// slot of type `target` holds. A no-op for a target that is not a tagged
/// nullable.
///
/// The source's **type** says which of the three it is, never the LLVM shape
/// of the value: a payload may itself be a struct, and an address may stand
/// for a by-address struct, so the shape cannot tell a wrapper from its
/// payload nor a `null` from a value.
///
/// * the bare `null` literal: `{ false, undef }`;
/// * a `T | null` already: the pair itself, passed through;
/// * anything else: a present `T`, wrapped as `{ true, value }`.
///
/// A value whose shape contradicts its type is refused: wrapping a pair again,
/// or passing a bare payload on as if it were one, stores a present flag where
/// the value's first byte belongs.
pub(in crate::hir_codegen) fn lift_into_slot<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    target: &HirType,
    source: &HirType,
    value: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let Some(pair) = tagged_pair_type(cg, target)? else {
        return Ok(value);
    };
    let already_the_pair = value.repr() == Repr::from(pair);
    match NullableSource::of(source) {
        NullableSource::NullLiteral => absent(cg, pair),
        NullableSource::AlreadyNullable if already_the_pair => Ok(value),
        NullableSource::AlreadyNullable => Err(internal_err(msg::NULLABLE_VALUE_NOT_IN_SLOT_SHAPE)),
        NullableSource::Payload if already_the_pair => {
            Err(internal_err(msg::NULLABLE_PAYLOAD_ALREADY_A_PAIR))
        }
        NullableSource::Payload => present(cg, pair, value),
    }
}

/// `value` as it must already stand for a slot of type `target`: sema lowered
/// it against that slot, so a tagged target is handed the pair. Used where no
/// source type travels with the value; a value in any other shape is refused
/// rather than guessed at.
pub(in crate::hir_codegen) fn expect_slot_shape<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    target: &HirType,
    value: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    match tagged_pair_type(cg, target)? {
        Some(pair) if value.repr() != Repr::from(pair) => {
            Err(internal_err(msg::NULLABLE_VALUE_NOT_IN_SLOT_SHAPE))
        }
        Some(_) | None => Ok(value),
    }
}

/// What a value flowing into a `T | null` slot is, read off its HIR type.
enum NullableSource {
    /// The bare `null` literal, typed `Nullable<Unit>`.
    NullLiteral,
    /// A `T | null` value.
    AlreadyNullable,
    /// A non-null `T`.
    Payload,
}

impl NullableSource {
    fn of(source: &HirType) -> Self {
        let HirType::Nullable(inner) = source else {
            return NullableSource::Payload;
        };
        if matches!(**inner, HirType::Unit) {
            NullableSource::NullLiteral
        } else {
            NullableSource::AlreadyNullable
        }
    }
}

/// The `{ i1, T }` struct `target` lowers to, or `None` when `target` is not a
/// tagged nullable.
fn tagged_pair_type<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    target: &HirType,
) -> Result<Option<StructRepr<'ctx>>, CodegenError> {
    if !is_tagged_nullable(cg, target) {
        return Ok(None);
    }
    let pair = downcast::expect_struct_type(
        cg.mcg.type_mapper.map(target)?,
        "a tagged-nullable type lowers to a struct",
    )?;
    Ok(Some(pair))
}

/// `{ false, undef }`: the absent value of the pair.
fn absent<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    pair: StructRepr<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let agg = cg.ir().insert_field(
        pair.undef(),
        cg.ir().bool_type().const_zero(),
        0,
        labels::LL_NULLABLE_PRESENT,
    )?;
    Ok(agg.into())
}

/// `{ true, payload }`: a present value of the pair.
fn present<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    pair: StructRepr<'ctx>,
    payload: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let agg = cg.ir().insert_field(
        pair.undef(),
        cg.const_bool(true),
        0,
        labels::LL_NULLABLE_PRESENT,
    )?;
    let agg = cg
        .ir()
        .insert_field(agg, payload, 1, labels::LL_NULLABLE_VALUE)?;
    Ok(agg.into())
}

/// `{ present, payload }` for a tagged nullable `target`, the flag being a test
/// computed at run time rather than the constant `true` of [`lift_into_slot`].
///
/// The payload is stored whether or not the flag holds: a reader consults the
/// flag first, so what sits beside an absent flag is never read. Refuses a
/// target that is not a tagged nullable, since a pointer-shaped one has no flag
/// to carry.
pub(in crate::hir_codegen) fn present_when<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    target: &HirType,
    present: Cond<'ctx>,
    payload: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let Some(pair) = tagged_pair_type(cg, target)? else {
        return Err(internal_err(msg::NULLABLE_VALUE_NOT_IN_SLOT_SHAPE));
    };
    let agg = cg.ir().insert_field(
        pair.undef(),
        present.as_int(),
        0,
        labels::LL_NULLABLE_PRESENT,
    )?;
    let agg = cg
        .ir()
        .insert_field(agg, payload, 1, labels::LL_NULLABLE_VALUE)?;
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

#[cfg(test)]
#[path = "nullable_tests.rs"]
mod tests;
