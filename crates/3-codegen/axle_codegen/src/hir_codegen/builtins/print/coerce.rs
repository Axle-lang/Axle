//! The format spec and ABI coercion `print` applies to one argument.
//!
//! Entry: a lowered value and its HIR type. Exit: a [`PrintArg`] whose value
//! has the shape the spec's wrapper takes (sub-i32 ints widened to i32, `f32`
//! promoted to `f64`, pointers `ptrtoint`ed to i64 so the variadic boundary
//! stays well-defined). The `(fmt, wrapper)` pair is
//! `axle_common::abi::printf_spec`'s.

use axle_common::abi::printf_spec::{
    PrintfSpec, PRINTF_B_SPEC, PRINTF_CHAR_SPEC, PRINTF_D_SPEC, PRINTF_F_SPEC, PRINTF_LD_SPEC,
    PRINTF_LU_SPEC, PRINTF_S_SPEC,
};
use axle_common::IntBits;
use axle_hir::HirType;

use axle_codegen_kernel::compare::{IntCmp, Signedness};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Cond, Value};
use axle_codegen_kernel::types::FloatBits;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::builtins::widen::widen_int;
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

/// Pick the [`PrintfSpec`] for `ty` and coerce `value` to its wrapper's shape.
pub(super) fn coerce_print_arg<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Value<'ctx>,
    ty: &HirType,
) -> Result<PrintArg<'ctx>, CodegenError> {
    match ty {
        // `%b` over the `axle_printf_d` wrapper `%c` also uses: a `bool` is an
        // `i1` widened to the wrapper's `i32`; the directive renders it as
        // `true` / `false`.
        HirType::Bool => {
            let widened = widen_value(
                cg,
                value,
                IntBits::B32,
                Signedness::Unsigned,
                labels::LL_PRINT_ZEXT,
            )?;
            Ok(PrintArg::present(&PRINTF_B_SPEC, widened))
        }
        HirType::I8 | HirType::I16 | HirType::I32 => {
            let widened = widen_value(
                cg,
                value,
                IntBits::B32,
                Signedness::Signed,
                labels::LL_PRINT_SEXT,
            )?;
            Ok(PrintArg::present(&PRINTF_D_SPEC, widened))
        }
        HirType::I64 => Ok(PrintArg::present(&PRINTF_LD_SPEC, value)),
        // Same 64 bits as `i64`, a different runtime entry point: `%ld` would
        // print every value above `i64::MAX` as negative.
        HirType::U64 => Ok(PrintArg::present(&PRINTF_LU_SPEC, value)),
        // The narrow unsigned widths **zero**-extend, to `i64` rather than
        // `i32`: `u32(4000000000)` is not an `i32`, and every `u8`/`u16`/`u32`
        // is exactly an `i64`.
        HirType::U8 | HirType::U16 | HirType::U32 => {
            let widened = widen_value(
                cg,
                value,
                IntBits::B64,
                Signedness::Unsigned,
                labels::LL_PRINT_ZEXT,
            )?;
            Ok(PrintArg::present(&PRINTF_LD_SPEC, widened))
        }
        HirType::F32 => {
            let promoted = fpext_to_f64(cg, value)?;
            Ok(PrintArg::present(&PRINTF_F_SPEC, promoted))
        }
        HirType::F64 => Ok(PrintArg::present(&PRINTF_F_SPEC, value)),
        HirType::Char => Ok(PrintArg::present(&PRINTF_CHAR_SPEC, value)),
        HirType::String => Ok(PrintArg::present(&PRINTF_S_SPEC, value)),
        // Class instances and borrows go through `ptrtoint` so the typed
        // wrapper receives an i64.
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_) => {
            let address = ptr_to_i64(cg, value)?;
            Ok(PrintArg::present(&PRINTF_LD_SPEC, address))
        }
        HirType::Nullable(inner) => coerce_nullable(cg, value, inner),
        // Enumerated so a new `HirType` forces a print-spec decision; each of
        // these reaches `print` only through a sema / codegen drift.
        HirType::Unit
        | HirType::ArenaRef(..)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => Err(internal_err(msg::print_unsupported_hir_type(ty))),
    }
}

/// `T | null`: the inner's own coercion plus the flag that says to print
/// `null` instead.
///
/// Over a **value** primitive a nullable is a tagged `{ i1, T }` pair, so the
/// payload is extracted and the tag says absent; over a **pointer** it is the
/// pointer itself with `null` as its own sentinel, so the question is a null
/// compare. `nullable::is_tagged_nullable_inner` decides which shape applies.
fn coerce_nullable<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Value<'ctx>,
    inner: &HirType,
) -> Result<PrintArg<'ctx>, CodegenError> {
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

    let coerced = coerce_print_arg(cg, payload, inner)?;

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

/// Widen an integer `value` to `target`; a non-integer or an already-wide
/// operand passes through (the type check upstream makes the former defensive).
fn widen_value<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    value: Value<'ctx>,
    target: IntBits,
    signedness: Signedness,
    label: &str,
) -> Result<Value<'ctx>, CodegenError> {
    match value.as_int() {
        Some(int_v) => Ok(widen_int(cg, int_v, target, signedness, label)?.into()),
        None => Ok(value),
    }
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
