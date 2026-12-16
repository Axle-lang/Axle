//! Unary operators `-x`, `!x` and `~x`.
//!
//! Entry: a stamped [`HirUnaryExpr`] and its result type. Exit: one LLVM value;
//! a `Vec` complement is handed to the vector lowering.

use axle_hir_core::ops::UnaryOp;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::OverflowSafety;

use axle_hir::expr::HirUnaryExpr;

use axle_codegen_llvm_kernel::compare::IntCmp;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Int, Value};

use super::{complement_vector, overflow, CheckedOp, IntOperands, OverflowPlan};
use crate::error::CodegenError;
use crate::labels;
use crate::{optimization, ProgramCodegen};

/// Lowers `-x`, `!x` and `~x`.
pub(crate) fn unary<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    unary: &HirUnaryExpr,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let v = cg.lower_expr(&unary.operand)?;

    match unary.op {
        UnaryOp::Neg => lower_neg(cg, v, result_ty, unary.exactness),
        UnaryOp::LogicalNot => lower_logical_not(cg, v),
        UnaryOp::BitNot if matches!(result_ty, HirType::Vec { .. }) => complement_vector(cg, v),
        UnaryOp::BitNot => Ok(cg
            .ir()
            .not(
                downcast::expect_int(v, "bitwise-not (~) operand is an integer")?,
                labels::LL_BNOT,
            )?
            .into()),
    }
}

/// `-x`: float `fneg` (carrying the function's fast-math flags) or integer
/// two's-complement `neg`, as the node's `exactness` says.
fn lower_neg<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    result_ty: &HirType,
    exactness: OverflowSafety,
) -> Result<Value<'ctx>, CodegenError> {
    if result_ty.is_float() {
        let fneg = cg.ir().float_neg(
            downcast::expect_float(v, "float negation operand is a float")?,
            labels::LL_FNEG,
        )?;
        optimization::fast_math::apply_to_float(fneg, cg.current_fp_mode());
        return Ok(fneg.into());
    }

    // `-x` is `0 - x`, and the exact result of that leaves the width only at the
    // minimum of a signed type (or for any non-zero unsigned operand): the node
    // keeps its check unless sema stamped the operand above that minimum.
    let operand = downcast::expect_int(v, "integer negation operand is an integer")?;
    let plan = OverflowPlan {
        op: CheckedOp::Neg,
        safety: exactness,
        signedness: result_ty.scalar_signedness(),
    };

    let negated = IntOperands {
        lhs: operand.repr().const_zero(),
        rhs: operand,
    };

    Ok(overflow::lower_int(cg, plan, negated)?.into())
}

/// `!x` on a bool. Peephole: `!(trunc i8 → i1)`, the shape indexing a `bool[N]`
/// produces, lowers straight to `icmp eq i8 src, 0` instead of `xor i1 …, true`.
fn lower_logical_not<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let int_v = downcast::expect_int(v, "logical-not (!) operand is an integer")?;

    if let Some(src) = bool_trunc_source(int_v) {
        let zero = src.repr().const_zero();
        let cmp = cg
            .ir()
            .int_compare(IntCmp::Eq, src, zero, labels::LL_LNOT)?;
        // Erases the `trunc` the peephole bypassed; a shared one refuses, and
        // the `icmp` over it is left for `instcombine`, which the `-O1`
        // canonicalisation does not run.
        if let Some(trunc) = int_v.instruction() {
            trunc.erase_if_unused();
        }

        return Ok(cmp.into());
    }

    Ok(cg.ir().not(int_v, labels::LL_LNOT)?.into())
}

/// The `i8` source of `int_v` when it is exactly a `trunc i8 → i1`, the operand
/// the `!bool[i]` peephole rewrites; `None` for any other value.
fn bool_trunc_source(int_v: Int<'_>) -> Option<Int<'_>> {
    if int_v.bits() != 1 {
        return None;
    }
    int_v.defining_truncation().filter(|src| src.bits() == 8)
}
