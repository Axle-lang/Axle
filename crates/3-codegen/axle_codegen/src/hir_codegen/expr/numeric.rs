//! Numeric coercion helpers — widening / narrowing operands to a common LLVM
//! type. Shared between `ops::arith` and `ops::cmp`, so a mixed pair like
//! `i32 == f64` reaches one of them already at one width.
//!
//! Numeric promotion splits across the two phases. The *unified type* is
//! sema's, stamped on `HirArithBinary::unified_ty` / `HirCmpBinary::unified_ty`
//! and read here. The *per-operand instruction* (`sext` / `zext` / `trunc` /
//! `sitofp` / `fpext` / `fptrunc`) is chosen here from the operand's LLVM
//! width and the target's stamped `ScalarSignedness`, since sema does not wrap
//! binary operands in `Cast` nodes.

use axle_hir::{HirType, ScalarSignedness};

use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Value;
use axle_codegen_kernel::types::{FloatRepr, IntRepr};

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;

/// Widen / narrow a numeric operand so its LLVM type matches the
/// arithmetic result width. Handles:
/// * int → wider int (`sext`) or narrower int (`trunc`).
/// * int → float (`sitofp`).
/// * float → wider float (`fpext`) or narrower float (`fptrunc`).
///
/// Non-numeric operands are passed through unchanged — sema should
/// have rejected the op before we got here.
pub(in crate::hir_codegen) fn coerce_numeric<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    from: &HirType,
    target: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let target_ll = cg.mcg.type_mapper.map(target)?;
    if v.repr() == target_ll {
        return Ok(v);
    }
    match target {
        HirType::F32 | HirType::F64 => coerce_to_float(
            cg,
            v,
            from,
            downcast::expect_float_type(
                target_ll,
                "numeric coercion float target is a float type",
            )?,
        ),
        // `Char` lowers to `i32`, so it reconciles widths through the integer path
        // like the `I*` scalars. Without this arm a mixed-width `char` / `int` op
        // would feed `build_int_*` two widths — valid IR text but a bitcode-reader
        // reject.
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::Char => coerce_to_int(
            cg,
            v,
            downcast::expect_int_type(target_ll, "numeric coercion int target is an integer type")?,
            target.scalar_signedness(),
        ),
        // Non-numeric target — leave untouched; the later `into_*_value`
        // dispatch will surface the mismatch.
        _ => Ok(v),
    }
}

/// Coerce a numeric value to float `f_target`: `sitofp` from int,
/// `fpext` / `fptrunc` from a wider / narrower float. A non-numeric
/// source (pointer / vector / …) passes through so the caller's
/// `into_*_value` surfaces the mismatch if the shape is genuinely wrong.
fn coerce_to_float<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    from: &HirType,
    f_target: FloatRepr<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    if let Some(i) = v.as_int() {
        // The instruction depends on the *source*'s signedness, which an LLVM
        // integer type does not carry: `u32` 4000000000 is the same bits as
        // `i32` -294967296, and only the HIR type says which one was meant.
        // `sitofp` would hand the float the signed reading.
        let signed = from.scalar_signedness().is_signed();
        let (reading, label) = if signed {
            (Signedness::Signed, labels::LL_SITOFP)
        } else {
            (Signedness::Unsigned, labels::LL_UITOFP)
        };
        return Ok(cg.ir().int_to_float(i, f_target, reading, label)?.into());
    }
    let Some(f) = v.as_float() else {
        return Ok(v);
    };
    if f.repr().bits()? < f_target.bits()? {
        Ok(cg.ir().float_ext(f, f_target, labels::LL_FPEXT)?.into())
    } else {
        Ok(cg.ir().float_trunc(f, f_target, labels::LL_FPTRUNC)?.into())
    }
}

/// Coerce a numeric value to integer `i_target`, matching width via the
/// single [`ProgramCodegen::match_int_width`] reconciliation point. The
/// same rule lowers the `IntWidening` / `IntTruncation` / `EnumToInt`
/// casts, so the extension decision has one home and cannot drift between
/// the arithmetic-operand and cast paths.
///
/// `signedness` is the *unified type's*, and it is the operand's too: a
/// binary operation mixing a signed and an unsigned operand is refused in
/// sema rather than reconciled, so the two never disagree by the time the
/// widening is emitted. That is what makes reading it off the target sound
/// here, where the operand's own type is no longer in hand.
///
/// A non-integer source (e.g. a `null` pointer flowing into a numeric slot
/// on a tolerant sema path) passes through so the later `into_*_value`
/// dispatch surfaces the mismatch.
fn coerce_to_int<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    i_target: IntRepr<'ctx>,
    signedness: ScalarSignedness,
) -> Result<Value<'ctx>, CodegenError> {
    let Some(i) = v.as_int() else {
        return Ok(v);
    };
    cg.match_int_width(i, i_target, signedness).map(Into::into)
}
