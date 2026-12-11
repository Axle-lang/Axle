//! The format spec and ABI coercion `print` applies to one argument.
//!
//! Entry: a lowered value, the [`PrintRendering`] sema settled for its type,
//! and that type. Exit: a [`PrintArg`] whose value has the shape the spec's
//! wrapper takes (sub-i32 ints widened to i32, `f32` promoted to `f64`,
//! pointers `ptrtoint`ed to i64 so the variadic boundary stays well-defined).
//! The `(fmt, wrapper)` pair is `axle_common::abi::printf_spec`'s.

use axle_common::abi::printf_spec::{
    PrintfSpec, PRINTF_B_SPEC, PRINTF_CHAR_SPEC, PRINTF_D_SPEC, PRINTF_F_SPEC, PRINTF_LD_SPEC,
    PRINTF_LU_SPEC, PRINTF_S_SPEC,
};
use axle_common::IntBits;
use axle_hir::{HirType, PrintRendering};

use axle_codegen_llvm_kernel::compare::{IntCmp, Signedness};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Cond, Value};
use axle_codegen_llvm_kernel::types::FloatBits;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::builtins::widen::Widening;
use crate::hir_codegen::{nullable, ProgramCodegen};
use crate::labels;

/// What `print` needs to emit one argument.
pub(super) struct PrintArg<'ctx> {
    /// The format/wrapper pair.
    pub(super) spec: &'static PrintfSpec,
    /// The value coerced to the wrapper's ABI shape.
    pub(super) value: Value<'ctx>,
    /// For a nullable, the `i1` that is true when the value is absent.
    pub(super) absent: Option<Cond<'ctx>>,
}

impl<'ctx> PrintArg<'ctx> {
    fn present(spec: &'static PrintfSpec, value: Value<'ctx>) -> Self {
        Self {
            spec,
            value,
            absent: None,
        }
    }
}

/// Pick the [`PrintfSpec`] for `rendering` and coerce `value` to its wrapper's
/// shape.
///
/// `ty` is the type `rendering` was computed from. It answers the one question a
/// rendering cannot: whether a `T | null` over a program-defined `User` is
/// tagged, which only the codegen type mapper can tell from its definition.
pub(super) fn coerce_print_arg<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Value<'ctx>,
    rendering: PrintRendering,
    ty: &HirType,
) -> Result<PrintArg<'ctx>, CodegenError> {
    match rendering {
        // `%b` over the `axle_printf_d` wrapper `%c` also uses: a `bool` is an
        // `i1` widened to the wrapper's `i32`; the directive renders it as
        // `true` / `false`.
        PrintRendering::Bool => {
            let widened = Widening {
                target: IntBits::B32,
                signedness: Signedness::Unsigned,
                label: labels::LL_PRINT_ZEXT,
            }
            .apply_to_value(cg, value)?;
            Ok(PrintArg::present(&PRINTF_B_SPEC, widened))
        }
        PrintRendering::SignedNarrow => {
            let widened = Widening {
                target: IntBits::B32,
                signedness: Signedness::Signed,
                label: labels::LL_PRINT_SEXT,
            }
            .apply_to_value(cg, value)?;
            Ok(PrintArg::present(&PRINTF_D_SPEC, widened))
        }
        PrintRendering::I64 => Ok(PrintArg::present(&PRINTF_LD_SPEC, value)),
        // Same 64 bits as `i64`, a different runtime entry point: `%ld` would
        // print every value above `i64::MAX` as negative.
        PrintRendering::U64 => Ok(PrintArg::present(&PRINTF_LU_SPEC, value)),
        // The narrow unsigned widths **zero**-extend, to `i64` rather than
        // `i32`: `u32(4000000000)` is not an `i32`, and every `u8`/`u16`/`u32`
        // is exactly an `i64`.
        PrintRendering::UnsignedNarrow => {
            let widened = Widening {
                target: IntBits::B64,
                signedness: Signedness::Unsigned,
                label: labels::LL_PRINT_ZEXT,
            }
            .apply_to_value(cg, value)?;
            Ok(PrintArg::present(&PRINTF_LD_SPEC, widened))
        }
        PrintRendering::F32 => {
            let promoted = fpext_to_f64(cg, value)?;
            Ok(PrintArg::present(&PRINTF_F_SPEC, promoted))
        }
        PrintRendering::F64 => Ok(PrintArg::present(&PRINTF_F_SPEC, value)),
        PrintRendering::Char => Ok(PrintArg::present(&PRINTF_CHAR_SPEC, value)),
        PrintRendering::String => Ok(PrintArg::present(&PRINTF_S_SPEC, value)),
        // Class instances and borrows go through `ptrtoint` so the typed
        // wrapper receives an i64.
        PrintRendering::Address => {
            let address = ptr_to_i64(cg, value)?;
            Ok(PrintArg::present(&PRINTF_LD_SPEC, address))
        }
        PrintRendering::Nullable(payload) => coerce_nullable(cg, value, *payload, ty),
        // Sema never stamps a deferred rendering on a value it accepts, so one
        // reaching codegen means sema and codegen disagree.
        PrintRendering::Deferred => Err(internal_err(msg::print_unsupported_hir_type(ty))),
    }
}

/// `T | null`: the inner's own coercion plus the flag that says to print
/// `null` instead.
///
/// Over a payload that is not pointer-shaped (a value primitive, an inline
/// aggregate, a struct) a nullable is a tagged `{ i1, T }` pair, so the
/// payload is extracted and the tag says absent; over a **pointer** it is the
/// pointer itself with `null` as its own sentinel, so the question is a null
/// compare. `nullable::is_tagged_nullable_inner` decides which shape applies.
fn coerce_nullable<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Value<'ctx>,
    inner_rendering: PrintRendering,
    nullable_ty: &HirType,
) -> Result<PrintArg<'ctx>, CodegenError> {
    let inner = nullable_ty.peel_nullable();
    let (absent, payload) = if nullable::is_tagged_nullable_inner(cg, inner) {
        let present = nullable::present_flag(cg, value)?
            .ok_or_else(|| internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT))?;
        let payload = nullable::extract_value(cg, value)?;
        (
            cg.ir().cond_not(present, labels::LL_PRINT_IS_NULL)?,
            payload,
        )
    } else {
        // Compared as an integer: the guarded builder's compare takes integers.
        let as_int = ptr_to_i64(cg, value)?;
        let int_v =
            downcast::expect_int(as_int, msg::A_POINTER_SHAPED_NULLABLE_PTRTOINTS_TO_AN_I64)?;
        let zero = int_v.repr().const_zero();
        let is_null = cg
            .ir()
            .int_compare(IntCmp::Eq, int_v, zero, labels::LL_PRINT_IS_NULL)?;
        (is_null, value)
    };

    let coerced = coerce_print_arg(cg, payload, inner_rendering, inner)?;

    // An absent payload was never written; passing zero keeps undef from
    // crossing the call boundary (the `null` format ignores it either way).
    let zero = cg.ir().zero_of(coerced.value.repr());
    let value = cg
        .ir()
        .select(absent, zero, coerced.value, labels::LL_PRINT_NULL_VALUE)?;
    Ok(PrintArg {
        spec: coerced.spec,
        value,
        absent: Some(absent),
    })
}

/// Promote an `f32` to `f64`. An `f64` or non-float passes through, since
/// `fpext double to double` is invalid IR.
fn fpext_to_f64<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    value: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let f64_ty = cg.types().float(FloatBits::B64);
    let f32_ty = cg.types().float(FloatBits::B32);
    Ok(match value.as_float().filter(|fv| fv.repr() == f32_ty) {
        Some(fv) => cg
            .ir()
            .float_ext(fv, f64_ty, labels::LL_PRINT_FPEXT)?
            .into(),
        None => value,
    })
}

/// `ptrtoint` to `i64` so the variadic wrapper sees a fixed width whatever the
/// target's pointer width.
fn ptr_to_i64<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    value: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    let i64_ty = cg.types().int(IntBits::B64);
    let as_int = cg.ir().ptr_to_int(
        downcast::expect_ptr(value, msg::PRINT_PTR_TO_I64_OPERAND_IS_A_POINTER)?,
        i64_ty,
        labels::LL_PTR_INT,
    )?;
    Ok(as_int.into())
}
