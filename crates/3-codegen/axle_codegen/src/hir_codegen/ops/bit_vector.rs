//! Bitwise and shift operators over `<lanes x iN>` SIMD vectors: the `Vec` half
//! of [`super::bit`], of [`super::unary`]'s `~`, and of the compound `v &= w` /
//! `v >>= n`.
//!
//! Entry invariant: both operands are the same integer-lane vector type. Sema
//! admits nothing else and broadcasts a scalar shift count into a `Splat` of the
//! left operand's shape, so the scalar path's width reconciliation has no
//! counterpart here. The one choice left, `ashr` against `lshr` for `>>`, is the
//! signedness sema stamped, passed in by the caller.

use axle_hir::BitOp;

use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Value, Vector};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// A bitwise operator applied to two lowered vector operands.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct VectorBitOperands<'ctx> {
    pub op: BitOp,
    pub lhs: Value<'ctx>,
    pub rhs: Value<'ctx>,
}

/// Lane-wise `lhs op rhs`. `>>` follows `reading`; `>>>` is logical on every
/// lane type, as on a scalar.
pub(in crate::hir_codegen) fn bit_vector<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    operands: VectorBitOperands<'ctx>,
    reading: Signedness,
) -> Result<Value<'ctx>, CodegenError> {
    let VectorBitOperands { op, lhs: l, rhs: r } = operands;
    let lv = integer_lanes(
        l,
        "a Vec-typed bitwise result lowers its left operand to a vector",
    )?;
    let rv = integer_lanes(
        r,
        "a Vec-typed bitwise result lowers its right operand to a vector",
    )?;
    let out = match op {
        BitOp::And => cg.ir().and(lv, rv, labels::LL_AND)?,
        BitOp::Or => cg.ir().or(lv, rv, labels::LL_OR)?,
        BitOp::Xor => cg.ir().xor(lv, rv, labels::LL_XOR)?,
        BitOp::Shl => cg.ir().left_shift(lv, rv, labels::LL_SHL)?,
        BitOp::Shr => {
            let label = match reading {
                Signedness::Signed => labels::LL_ASHR,
                Signedness::Unsigned => labels::LL_LSHR,
            };
            cg.ir().right_shift(lv, rv, reading, label)?
        }
        BitOp::Ushr => cg
            .ir()
            .right_shift(lv, rv, Signedness::Unsigned, labels::LL_LSHR)?,
    };
    Ok(out.into())
}

/// Lane-wise `~v`.
pub(in crate::hir_codegen) fn complement_vector<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let lanes = integer_lanes(v, "a Vec-typed `~` lowers its operand to a vector")?;
    Ok(cg.ir().not(lanes, labels::LL_BNOT)?.into())
}

/// `value` as a vector with integer lanes. The kernel's integer doors accept any
/// `Vector`, so a float-lane one past sema would build `and` / `shl` over floats,
/// invalid IR reported far from here.
fn integer_lanes<'ctx>(
    value: Value<'ctx>,
    invariant: &'static str,
) -> Result<Vector<'ctx>, CodegenError> {
    let v = downcast::expect_vector(value, invariant)?;
    if v.repr().element().as_float().is_some() {
        return Err(internal_err(msg::VECTOR_BIT_FLOAT_LANES_LEAKED_PAST_SEMA));
    }
    Ok(v)
}
