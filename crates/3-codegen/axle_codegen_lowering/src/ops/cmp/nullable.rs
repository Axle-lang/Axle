//! Comparison lowering for a tagged `Nullable<value-primitive>` operand, a
//! `{ i1 present, T value }` struct. The `cmp` dispatcher peels it off ahead of
//! the scalar / pointer paths, which assume plain operands.

use axle_hir_core::ops::CmpOp;
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Cond, Int, Value};

use super::{value_cmp, CmpOperand, CmpSpec, Operands};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::{nullable, ProgramCodegen};

/// A comparison where one operand is a tagged `Nullable<value-primitive>`;
/// `Some(i1)` when handled, `None` when neither operand is one.
///
/// `null` satisfies no ordering and equals only itself: a present nullable
/// compares by its payload, an absent one is unequal to any concrete value (and
/// to a present nullable), `!= null` means "present", and two absent nullables
/// are equal. The present flag(s) fold into the payload compare with `select`s,
/// not branches.
///
/// The other operand has one of three shapes, each identified by its **type**: a
/// second tagged nullable, the bare `null` literal (a null pointer whatever its
/// annotation), or a concrete value.
pub(super) fn cmp_nullable<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    spec: CmpSpec<'_>,
    operands: Operands<'ctx, '_>,
) -> Result<Option<Value<'ctx>>, CodegenError> {
    let CmpSpec { op, signedness, .. } = spec;
    let Operands { lhs, rhs } = operands;
    // Asked of the types: a payload may itself be a struct, so the `{ i1, T }`
    // wrapper and a bare aggregate are the same `StructValue`.
    let (tagged, payload_ty, other) = match (lhs.ty, rhs.ty) {
        (HirType::Nullable(inner), _) if nullable::is_tagged_nullable_inner(cg, inner) => {
            (lhs.value, inner.as_ref(), rhs)
        }
        (_, HirType::Nullable(inner)) if nullable::is_tagged_nullable_inner(cg, inner) => {
            (rhs.value, inner.as_ref(), lhs)
        }
        _ => return Ok(None),
    };
    // Lowered to a pointer instead of `{ i1, T }`, it is a bare `null` carrying a
    // tagged annotation: the pointer-pair path handles it.
    let Some(present) = nullable::present_flag(cg, tagged)? else {
        return Ok(None);
    };
    let comparison = NullableCmp {
        op,
        signedness,
        payload_ty,
        tagged,
        present,
        other,
    };

    let result = match (
        comparison.other.value.as_pointer().is_some(),
        nullable::is_tagged_nullable(cg, comparison.other.ty),
    ) {
        (true, _) => comparison.against_null_literal(cg)?,
        (false, true) => comparison.against_tagged_nullable(cg)?,
        (false, false) => comparison.against_concrete_value(cg)?,
    };
    Ok(Some(result.into()))
}

/// What the three cases of [`cmp_nullable`] share, built once: the tagged
/// operand, its present flag and the operand on the other side.
struct NullableCmp<'ctx, 'a> {
    op: CmpOp,
    signedness: ScalarSignedness,
    payload_ty: &'a HirType,
    tagged: Value<'ctx>,
    present: Cond<'ctx>,
    other: CmpOperand<'ctx, 'a>,
}

impl<'ctx> NullableCmp<'ctx, '_> {
    /// What an absent operand contributes: `true` only for `NotEq`.
    fn absent_result(&self, cg: &ProgramCodegen<'ctx, '_>) -> Int<'ctx> {
        cg.const_bool(matches!(self.op, CmpOp::NotEq)).as_int()
    }

    /// The payload compare at the inner type, an `i1`.
    fn compare_payloads(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        lhs: Value<'ctx>,
        rhs: Value<'ctx>,
    ) -> Result<Int<'ctx>, CodegenError> {
        let spec = CmpSpec {
            op: self.op,
            common_ty: self.payload_ty,
            signedness: self.signedness,
        };
        Ok(downcast::expect_int(
            value_cmp(cg, spec, Operands::both(lhs, rhs, self.payload_ty))?,
            "nullable payload compare yields i1",
        )?)
    }

    /// Bare `null` on the other side: no payload, so the result is the present
    /// flag (`!= null`) or its negation (`== null`); an ordering is `false`.
    fn against_null_literal(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
    ) -> Result<Int<'ctx>, CodegenError> {
        let absent = self.absent_result(cg);
        Ok(match self.op {
            CmpOp::NotEq => self.present.as_int(),
            CmpOp::Eq => cg
                .ir()
                .cond_not(self.present, labels::LL_NULLABLE_IS_NULL)?
                .as_int(),
            CmpOp::Less | CmpOp::LessEq | CmpOp::Greater | CmpOp::GreaterEq => absent,
        })
    }

    /// A second tagged nullable: both payloads exist only when both are present;
    /// both absent is equal, exactly one present a mismatch.
    fn against_tagged_nullable(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
    ) -> Result<Int<'ctx>, CodegenError> {
        let absent = self.absent_result(cg);
        let other_present = nullable::present_flag(cg, self.other.value)?
            .ok_or_else(|| internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT))?;
        let lhs_payload = nullable::extract_value(cg, self.tagged)?;
        let rhs_payload = nullable::extract_value(cg, self.other.value)?;
        let payload_cmp = self.compare_payloads(cg, lhs_payload, rhs_payload)?;
        let both_present = cg.ir().cond_and(
            self.present,
            other_present,
            labels::LL_NULLABLE_BOTH_PRESENT,
        )?;
        let neither = cg.ir().cond_not(
            cg.ir()
                .cond_or(self.present, other_present, labels::LL_NULLABLE_NEITHER)?,
            labels::LL_NULLABLE_NEITHER,
        )?;
        // both absent → `op == Eq`; exactly one present → `op == NotEq`.
        let both_absent = cg.const_bool(matches!(self.op, CmpOp::Eq)).as_int();
        let one_sided = cg
            .ir()
            .select(neither, both_absent, absent, labels::LL_NULLABLE_SELECT)?;
        Ok(cg.ir().select(
            both_present,
            payload_cmp,
            one_sided,
            labels::LL_NULLABLE_SELECT,
        )?)
    }

    /// Concrete value: the payload compare at the inner type, folded with the
    /// present flag.
    fn against_concrete_value(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
    ) -> Result<Int<'ctx>, CodegenError> {
        let absent = self.absent_result(cg);
        let payload = nullable::extract_value(cg, self.tagged)?;
        let payload_cmp = self.compare_payloads(cg, payload, self.other.value)?;
        Ok(cg.ir().select(
            self.present,
            payload_cmp,
            absent,
            labels::LL_NULLABLE_SELECT,
        )?)
    }
}
