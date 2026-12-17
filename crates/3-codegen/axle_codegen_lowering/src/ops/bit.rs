//! Scalar bitwise operators (`& | ^ << >> >>>`) over integers.
//!
//! Entry: a stamped [`HirBitBinary`] and its result type. Exit: one LLVM
//! integer value whose operands were brought to a common width first; a `Vec`
//! result is handed to the vector lowering instead.

use axle_hir_core::ops::BitOp;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirBitBinary;

use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::ir::{FnBuilder, Int, Value};

use super::{bit_vector, VectorBitOperands};
use crate::error::CodegenError;
use crate::{labels, ProgramCodegen};

/// The two integer operands of a bitwise op.
#[derive(Clone, Copy)]
struct BitOperands<'ctx> {
    lhs: Int<'ctx>,
    rhs: Int<'ctx>,
}

/// Lowers a bitwise op: `>>` is arithmetic (sign-replicating, `ashr`) on a
/// signed value and logical on an unsigned one, `>>>` always logical (`lshr`).
///
/// **Widths are reconciled here, not left to sema.** LLVM's `and` / `or` /
/// `xor` / `shl` / `lshr` / `ashr` require both operands to share an integer
/// type, and `a & 1` arrives with `a : i64` beside an `i32`-defaulted literal.
/// The mismatch is no diagnostic: the IR printer and verifier wave it through,
/// the bitcode writer encodes wrong record arities, and the reader rejects the
/// module with `Invalid record`. The narrow side therefore widens to the wider,
/// `sext` for the symmetric ops (by `reading`) and `zext` for a shift count,
/// which is never negative.
///
/// A `Vec` result lowers through [`bit_vector()`], where sema has already made
/// both operands the same vector.
pub(crate) fn bit<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    b: &HirBitBinary,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    // Sema's stamp in the kernel's vocabulary, converted once here since every
    // callee below asks how the operands' bits are read; a `bool` would drop
    // the question.
    let reading = Signedness::from_signed(b.signedness.is_signed());

    if let HirType::Vec { .. } = result_ty {
        let l = cg.lower_expr(&b.lhs)?;
        let r = cg.lower_expr(&b.rhs)?;
        let operands = VectorBitOperands {
            op: b.op,
            lhs: l,
            rhs: r,
        };

        return bit_vector(cg, operands, reading);
    }

    let l = cg.lower_int(&b.lhs)?;
    let r = cg.lower_int(&b.rhs)?;
    let operands = BitOperands { lhs: l, rhs: r };
    Ok(match b.op {
        BitOp::And => {
            let BitOperands { lhs, rhs } = reconcile_bitop_widths(cg.ir(), operands, reading)?;
            cg.ir().and(lhs, rhs, labels::LL_AND)?.into()
        }
        BitOp::Or => {
            let BitOperands { lhs, rhs } = reconcile_bitop_widths(cg.ir(), operands, reading)?;
            cg.ir().or(lhs, rhs, labels::LL_OR)?.into()
        }
        BitOp::Xor => {
            let BitOperands { lhs, rhs } = reconcile_bitop_widths(cg.ir(), operands, reading)?;
            cg.ir().xor(lhs, rhs, labels::LL_XOR)?.into()
        }
        BitOp::Shl => {
            let r = match_shift_width(cg.ir(), operands)?;
            cg.ir().left_shift(l, r, labels::LL_SHL)?.into()
        }

        // The *type* decides `>>`: keep the sign on a signed value, shift in
        // zeros on an unsigned one. `ashr` regardless would answer
        // `u32(4000000000) >> 1` with 4147483648.
        BitOp::Shr => {
            let r = match_shift_width(cg.ir(), operands)?;
            let label = match reading {
                Signedness::Signed => labels::LL_ASHR,
                Signedness::Unsigned => labels::LL_LSHR,
            };
            cg.ir().right_shift(l, r, reading, label)?.into()
        }

        // `>>>` asks for the logical shift outright, on both signednesses.
        BitOp::Ushr => {
            let r = match_shift_width(cg.ir(), operands)?;
            cg.ir()
                .right_shift(l, r, Signedness::Unsigned, labels::LL_LSHR)?
                .into()
        }
    })
}

/// Widens the narrower operand to the wider type so LLVM's `and` / `or` / `xor`
/// see same-typed operands, extending the way `reading` says.
///
/// The extension decides the high bits the result carries. `sext` preserves a
/// signed value (`sext i32 -1 to i64` is `-1`, and `-1 & x` must stay a full
/// mask); `zext` preserves an unsigned one (`u32(0x80000000)` sign-extended
/// would set all 32 high bits of the `i64`, and `&` would keep them).
fn reconcile_bitop_widths<'ctx>(
    fb: FnBuilder<'ctx, '_>,
    operands: BitOperands<'ctx>,
    reading: Signedness,
) -> Result<BitOperands<'ctx>, CodegenError> {
    let BitOperands { lhs: l, rhs: r } = operands;
    let lhs_bits = l.bits();
    let rhs_bits = r.bits();

    if lhs_bits == rhs_bits {
        return Ok(operands);
    }

    let (narrow, wide_ty, label) = if lhs_bits < rhs_bits {
        (l, r.repr(), labels::LL_BITOP_LHS_WIDEN)
    } else {
        (r, l.repr(), labels::LL_BITOP_RHS_WIDEN)
    };

    let ext = match reading {
        Signedness::Signed => fb.int_s_extend(narrow, wide_ty, label)?,
        Signedness::Unsigned => fb.int_z_extend(narrow, wide_ty, label)?,
    };

    if lhs_bits < rhs_bits {
        Ok(BitOperands { lhs: ext, rhs: r })
    } else {
        Ok(BitOperands { lhs: l, rhs: ext })
    }
}

/// Brings the shift count `r` to the bit width of `l` so LLVM's `shl` / `ashr` /
/// `lshr` see same-typed operands: `zext` when narrower (a count is never
/// negative), `trunc` when wider.
///
/// Truncating is sound because sema has already confined every non-literal count
/// to `[0, width)` with a mask (`hir_builder::expr::binary::shift_count::confine`),
/// so the dropped high bits are zero; a literal count outside the width is
/// refused there with E0001. A count this function saw above the width would be
/// `poison`, which is why the confinement is stamped before codegen and not
/// decided here.
fn match_shift_width<'ctx>(
    fb: FnBuilder<'ctx, '_>,
    operands: BitOperands<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let BitOperands { lhs: l, rhs: r } = operands;
    let lhs_bits = l.bits();
    let rhs_bits = r.bits();

    if lhs_bits == rhs_bits {
        return Ok(r);
    }

    let lhs_ty = l.repr();
    let cast = if rhs_bits < lhs_bits {
        fb.int_z_extend(r, lhs_ty, labels::LL_SHIFT_COUNT_ZEXT)?
    } else {
        fb.int_truncate(r, lhs_ty, labels::LL_SHIFT_COUNT_TRUNC)?
    };

    Ok(cast)
}
