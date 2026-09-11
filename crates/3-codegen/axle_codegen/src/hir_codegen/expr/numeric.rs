//! Numeric coercion helpers — widening / narrowing operands to a
//! common LLVM type. Shared between `ops::arith` and `ops::cmp` so
//! a mixed pair like `i32 == f64` doesn't crash inkwell inside
//! `into_int_value`.

use inkwell::types::{FloatType, IntType};
use inkwell::values::BasicValueEnum;

use axle_codegen_kernel::downcast;
use axle_hir::{HirType, ScalarSignedness};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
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
    v: BasicValueEnum<'ctx>,
    target: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let target_ll = cg.mcg.type_mapper.map(target)?;
    if v.get_type() == target_ll {
        return Ok(v);
    }
    match target {
        HirType::F32 | HirType::F64 => coerce_to_float(
            cg,
            v,
            downcast::expect_float_type(
                target_ll,
                "numeric coercion float target is a float type",
            )?,
        ),
        // `Char` lowers to `i32`, so it reconciles widths through the
        // integer path exactly like the `I*` scalars. Without this arm a
        // mixed-width `char`/`int` op (e.g. an i32 literal not yet widened)
        // would feed `build_int_*` two different widths — valid IR text
        // but a bitcode-reader reject (same failure the bitwise note in
        // `ops::bit` documents).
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
    v: BasicValueEnum<'ctx>,
    f_target: FloatType<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match v {
        BasicValueEnum::IntValue(i) => Ok(cg
            .ir()
            .signed_int_to_float(i, f_target, labels::LL_SITOFP)?
            .into()),
        BasicValueEnum::FloatValue(f) => {
            if float_bits(f.get_type())? < float_bits(f_target)? {
                Ok(cg.ir().float_ext(f, f_target, labels::LL_FPEXT)?.into())
            } else {
                Ok(cg.ir().float_trunc(f, f_target, labels::LL_FPTRUNC)?.into())
            }
        }
        _ => Ok(v),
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
    v: BasicValueEnum<'ctx>,
    i_target: IntType<'ctx>,
    signedness: ScalarSignedness,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let BasicValueEnum::IntValue(i) = v else {
        return Ok(v);
    };
    cg.match_int_width(i, i_target, signedness).map(Into::into)
}

/// Bit-width of a float type. inkwell lacks a direct getter, so
/// compare against the context's `f32_type` / `f64_type` singletons.
///
/// Axle's HIR only has `F32` / `F64`, so every float reaching here
/// must be one of the two. Any other width (f16 / f128 / bfloat)
/// means a sema invariant broke; it surfaces as a propagated internal
/// error rather than a panic, so a stray fpext / fptrunc never
/// silently misroutes and the regression carries a diagnostic.
pub(in crate::hir_codegen) fn float_bits(ty: FloatType<'_>) -> Result<u32, CodegenError> {
    let ctx = ty.get_context();
    if ty == ctx.f64_type() {
        Ok(64)
    } else if ty == ctx.f32_type() {
        Ok(32)
    } else {
        Err(internal_err(msg::FLOAT_BITS_NON_F32_F64))
    }
}

// Numeric promotion splits across the two phases: the *unified type*
// is decided in sema — stamped on `HirArithBinary::unified_ty` /
// `HirCmpBinary::unified_ty` at lowering time and read here directly.
// The *per-operand width instruction* (`sext` / `zext` / `trunc` /
// `sitofp`) is still chosen here from the runtime LLVM width, since
// sema does not wrap binary operands in `Cast` nodes. That choice is
// total only because Axle has solely signed scalars plus `i1` (the one
// `zext` case): a new unsigned scalar would have to be carried as a
// stamped per-operand witness (as the index/range model already does)
// rather than re-derived from width here.

#[cfg(test)]
mod tests {
    use inkwell::context::Context;

    use super::float_bits;

    #[test]
    fn test_float_bits_f32_f64_return_widths() {
        let ctx = Context::create();
        assert_eq!(float_bits(ctx.f32_type()).unwrap(), 32);
        assert_eq!(float_bits(ctx.f64_type()).unwrap(), 64);
    }

    #[test]
    fn test_float_bits_unexpected_width_is_internal_err() {
        let ctx = Context::create();
        // f16 is never emitted by Axle's HIR; the helper must surface a
        // propagated internal error instead of panicking.
        assert!(float_bits(ctx.f16_type()).is_err());
    }
}
