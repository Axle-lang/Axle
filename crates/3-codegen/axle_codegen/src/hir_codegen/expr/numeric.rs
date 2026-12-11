//! Numeric coercion: widening / narrowing operands to a common LLVM type, shared
//! by `ops::arith`, `ops::cmp` and the assignment, ternary and match paths, so a
//! mixed pair like `i32 == f64` reaches the operator at one width.
//!
//! Promotion splits across the phases. The *unified type* is sema's, stamped on
//! `HirArithBinary::unified_ty` / `HirCmpBinary::unified_ty`. The *per-operand
//! instruction* (`sext` / `zext` / `trunc` / `sitofp` / `fpext` / `fptrunc`) is
//! chosen here from the operand's LLVM width and the target's stamped
//! `ScalarSignedness`, since sema does not wrap binary operands in `Cast` nodes.

use axle_hir::{HirType, ScalarSignedness};

use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Value;
use axle_codegen_llvm_kernel::types::{FloatRepr, IntRepr};

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;

/// Widens / narrows a numeric operand to the LLVM type of the arithmetic result:
/// int to a wider (`sext` / `zext`) or narrower (`trunc`) int, int to float
/// (`sitofp` / `uitofp`), float to a wider (`fpext`) or narrower (`fptrunc`)
/// float.
///
/// A non-numeric operand passes through unchanged; sema rejected the op.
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
        // `Char` lowers to `i32` and reconciles widths through the integer path;
        // without this arm a mixed-width `char` / `int` op would feed two widths
        // to the integer ops, valid IR text a bitcode reader rejects.
        HirType::Bounded { .. }
        | HirType::I8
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
        // A non-numeric target is left for the later downcast to report.
        HirType::Bool
        | HirType::Unit
        | HirType::String
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => Ok(v),
    }
}

/// Coerces a numeric value to float `f_target`: `sitofp` / `uitofp` from an int,
/// `fpext` / `fptrunc` from a float. A non-numeric source (pointer, vector, …)
/// passes through for the caller's downcast to report.
fn coerce_to_float<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    v: Value<'ctx>,
    from: &HirType,
    f_target: FloatRepr<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    if let Some(i) = v.as_int() {
        // The *source*'s signedness picks the instruction, and an LLVM integer
        // does not carry it: `u32` 4000000000 and `i32` -294967296 are the same
        // bits, and `sitofp` would give the float the signed reading.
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

/// Coerces a numeric value to integer `i_target` through the single
/// [`ProgramCodegen::match_int_width`], which also lowers the `IntWidening` /
/// `IntTruncation` / `EnumToInt` casts, so the extension decision has one home.
///
/// `signedness` is the *unified type's* and the operand's too: sema refuses a
/// binary operation mixing signed and unsigned operands, so the two agree when
/// the widening is emitted. That makes reading it off the target sound where the
/// operand's own type is not in hand.
///
/// A non-integer source (a `null` pointer flowing into a numeric slot on a
/// tolerant sema path) passes through for the later downcast to report.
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
