//! Bitwise and shift operators over `<lanes x iN>` SIMD vectors — the `Vec`
//! half of [`super::bit`] and [`super::unary`]'s `~`, and of the compound
//! `v &= w` / `v >>= n`.
//!
//! Entry invariant: both operands are the same integer-lane vector type. Sema
//! admits nothing else and broadcasts a scalar shift count into a `Splat` of the
//! left operand's shape, so the width reconciliation the scalar path performs
//! has no counterpart here. The one choice left — `ashr` against `lshr` for
//! `>>` — is the signedness sema stamped, passed in by the caller.

use axle_hir::BitOp;

use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Value, Vector};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Lane-wise `l op r`. `>>` reads `reading`; `>>>` is logical on every lane
/// type, exactly as on a scalar.
pub(in crate::hir_codegen) fn bit_vector<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    op: BitOp,
    l: Value<'ctx>,
    r: Value<'ctx>,
    reading: Signedness,
) -> Result<Value<'ctx>, CodegenError> {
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

/// `value` as a vector with integer lanes. The kernel's integer doors accept
/// any `Vector`, so a float-lane one that slipped past sema would build `and` /
/// `shl` over floats — invalid IR, reported far from here.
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
