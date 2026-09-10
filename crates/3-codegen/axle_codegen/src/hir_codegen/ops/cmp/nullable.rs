//! Comparison lowering for a tagged `Nullable<value-primitive>`
//! operand — a `{ i1 present, T value }` struct. Peeled off ahead of
//! the scalar / pointer paths (which assume plain operands) by the
//! `cmp` dispatcher in the parent module.

use inkwell::values::BasicValueEnum;

use axle_codegen_kernel::downcast;
use axle_hir::{CmpOp, HirType, ScalarSignedness};

use super::{value_cmp, CmpOperand};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{nullable, ProgramCodegen};
use crate::labels;

/// `==` / `!=` where one operand is a tagged `Nullable<value-primitive>`
/// (`{ i1 present, T value }`). Returns `Some(i1)` when handled, `None`
/// when neither operand is a tagged nullable (the caller proceeds with
/// its scalar / pointer paths).
///
/// `null` participates in every comparison as a value that satisfies no
/// ordering and equals only itself: a present nullable compares by its
/// payload, an absent one is unequal to any concrete value (and to a
/// present nullable), `!= null` is "present", and two absent nullables
/// are equal. The result folds the present flag(s) into the payload
/// compare with `select`s — no branches, so the hot path stays cheap.
///
/// Three shapes for the other operand, each identified by its **type**:
/// a second tagged nullable, the bare `null` literal (which lowers to a
/// null pointer whatever its annotation), or a concrete value.
pub(super) fn cmp_nullable<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: CmpOperand<'ctx, '_>,
    rhs: CmpOperand<'ctx, '_>,
    signedness: ScalarSignedness,
) -> Result<Option<BasicValueEnum<'ctx>>, CodegenError> {
    // Identify the tagged-nullable side, its payload type, and the other
    // operand. Asked of the types: a payload may itself be a struct, so
    // the `{ i1, T }` wrapper and a bare aggregate are the same
    // `StructValue` and the shape no longer tells them apart.
    let (nv, inner, other) = match (lhs.ty, rhs.ty) {
        (HirType::Nullable(inner), _) if nullable::is_tagged_nullable_inner(cg, inner) => {
            (lhs.value, inner.as_ref(), rhs)
        }
        (_, HirType::Nullable(inner)) if nullable::is_tagged_nullable_inner(cg, inner) => {
            (rhs.value, inner.as_ref(), lhs)
        }
        _ => return Ok(None),
    };
    let other_raw = other.value;
    // The tagged-nullable operand normally lowers to the `{ i1, T }`
    // struct. If it lowered to a pointer instead, it is a bare `null`
    // literal that happened to carry a tagged type annotation — defer to
    // the pointer-pair path (`ptr == null`) rather than treating it as a
    // struct.
    let Some(present) = nullable::present_flag(cg, nv)? else {
        return Ok(None);
    };
    let bool_ty = cg.ir().bool_type();
    // The constant an absent operand contributes: `!= null` / a one-sided
    // mismatch is `true` only for `NotEq`; `==`-of-equals and every
    // ordering yield `false` when absent.
    let absent = cg
        .ir()
        .const_exact(bool_ty, i128::from(matches!(op, CmpOp::NotEq)))?;

    // Bare `null` literal on the other side (a null pointer): no payload to
    // compare — the result is the present flag (`!= null`) or its negation
    // (`== null`); an ordering against `null` is vacuously `false`.
    if matches!(other_raw, BasicValueEnum::PointerValue(_)) {
        let res = match op {
            CmpOp::NotEq => present.as_int().into(),
            CmpOp::Eq => cg
                .ir()
                .cond_not(present, labels::LL_NULLABLE_IS_NULL)?
                .as_int()
                .into(),
            _ => absent.into(),
        };
        return Ok(Some(res));
    }

    // A second tagged nullable: both payloads exist only when both are
    // present. Both-absent compares equal (`== → true`); exactly one
    // present is a mismatch (`!= → true`); otherwise compare payloads.
    if nullable::is_tagged_nullable(cg, other.ty) {
        let other_present = nullable::present_flag(cg, other_raw)?
            .ok_or_else(|| internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT))?;
        let lv = nullable::extract_value(cg, nv)?;
        let rv = nullable::extract_value(cg, other_raw)?;
        let payload_cmp = downcast::expect_int(
            value_cmp(cg, op, lv, rv, inner, signedness)?,
            "nullable payload compare yields i1",
        )?;
        let both_present =
            cg.ir()
                .cond_and(present, other_present, labels::LL_NULLABLE_BOTH_PRESENT)?;
        let neither = cg.ir().cond_not(
            cg.ir()
                .cond_or(present, other_present, labels::LL_NULLABLE_NEITHER)?,
            labels::LL_NULLABLE_NEITHER,
        )?;
        // both absent → `op == Eq`; exactly one present → `op == NotEq`.
        let both_absent = cg
            .ir()
            .const_exact(bool_ty, i128::from(matches!(op, CmpOp::Eq)))?;
        let one_sided = downcast::expect_int(
            cg.ir()
                .select(neither, both_absent, absent, labels::LL_NULLABLE_SELECT)?,
            "nullable one-sided select is i1",
        )?;
        let res = cg.ir().select(
            both_present,
            payload_cmp,
            one_sided,
            labels::LL_NULLABLE_SELECT,
        )?;
        return Ok(Some(res));
    }

    // Concrete value: compare the payload at the inner type, fold in the
    // present flag. An absent nullable yields the `absent` constant.
    let value = nullable::extract_value(cg, nv)?;
    let payload_cmp = downcast::expect_int(
        value_cmp(cg, op, value, other_raw, inner, signedness)?,
        "nullable payload cmp yields i1",
    )?;
    let res = cg
        .ir()
        .select(present, payload_cmp, absent, labels::LL_NULLABLE_SELECT)?;
    Ok(Some(res))
}
