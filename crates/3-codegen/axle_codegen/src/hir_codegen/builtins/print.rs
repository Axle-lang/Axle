//! `print(...)` / `println(...)` lowering — typed `axle_printf_*`
//! wrappers from `axle_runtime.lib`.
//!
//! One call per arg, plus a trailing `axle_printf_0("\n")` for
//! `println`. The typed wrappers (sext to i32, fpext to f64,
//! ptrtoint to i64) keep the variadic boundary well-defined and
//! sidestep the direct `printf` / ucrt.lib dependency.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::expr::leaves::string_literal::intern_cstring;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::expect_ptr;
use axle_common::abi::fn_name;
use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::{BasicValueEnum, FunctionValue};
use inkwell::AddressSpace;

/// `print(a, b, …)` / `println(a, b, …)` — emit one typed
/// `axle_printf_*` call per argument (from `axle_runtime.lib`, which
/// removes the direct `printf` / ucrt.lib dependency). `println`
/// appends a final `\n` via `axle_printf_0`. Variadic by design —
/// zero-arg `print()` is a no-op and zero-arg `println()` just
/// emits the newline.
pub(super) fn lower_print<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
    append_newline: bool,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Fold the trailing newline into the LAST arg's format string
    // when there is one. `println(x)` then lowers to a single
    // `axle_printf_d("%d\n", x)` instead of
    // `axle_printf_d("%d", x) + axle_printf_0("\n")`. Saves one
    // libc call per `println`-with-args site — a real win in tight
    // log loops (and clean IR otherwise).
    //
    // Zero-arg `println()` keeps the standalone `axle_printf_0`
    // call: there's no other call to fold the newline into.
    let last_idx = args.len().checked_sub(1);
    for (i, arg) in args.iter().enumerate() {
        let trailing_nl = append_newline && Some(i) == last_idx;
        emit_print_arg(cg, arg, trailing_nl)?;
    }
    if append_newline && args.is_empty() {
        let ptr_ty = cg.context.ptr_type(AddressSpace::default());
        let nl = intern_cstring(cg, "\n", labels::LL_CSTR)?;
        let printf_0 = declare_axle_printf(cg, fn_name::PRINTF_0, &[ptr_ty.into()])?;
        cg.ir()
            .call(printf_0, &[nl.into()], labels::LL_PRINTLN_NL)?;
    }
    // print/println return void at the source level; HIR models the
    // call as having `Unit` type — represented by `cg.unit_placeholder()`
    // (an `i8 0`) so surrounding expression slots stay populated.
    Ok(cg.unit_placeholder())
}

/// Emit a single typed `axle_printf_*` call for one argument.
/// Shared between `print` and `println` so variadic calls produce
/// one call per arg.
///
/// Pipeline:
/// 1. Lower the argument to its LLVM value.
/// 2. [`coerce_print_arg`] picks the printf spec and coerces the
///    value to the wrapper's expected ABI shape (sub-i32 → sext i32,
///    f32 → fpext f64, pointer → ptrtoint i64).
/// 3. Declare the typed `axle_printf_*` wrapper and emit the call.
fn emit_print_arg<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    arg: &HirExpr,
    trailing_newline: bool,
) -> Result<(), CodegenError> {
    let value = cg.lower_expr(arg)?;
    let (spec, call_val) = coerce_print_arg(cg, value, &arg.ty)?;
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    // Embed `\n` in the fmt string when this is the last arg of a
    // `println` call. `intern_cstring` builds a private global per
    // unique string so both shapes (`"%d"` and `"%d\n"`) cohabit
    // without colliding.
    let fmt_ptr = if trailing_newline {
        let mut owned = String::with_capacity(spec.fmt.len() + 1);
        owned.push_str(spec.fmt);
        owned.push('\n');
        intern_cstring(cg, &owned, labels::LL_CSTR)?
    } else {
        intern_cstring(cg, spec.fmt, labels::LL_CSTR)?
    };
    let fn_val = declare_axle_printf(
        cg,
        spec.symbol,
        &[ptr_ty.into(), call_val.get_type().into()],
    )?;
    cg.ir().call(
        fn_val,
        &[fmt_ptr.into(), call_val.into()],
        labels::LL_PRINT_CALL,
    )?;
    Ok(())
}

/// Pick the `PrintfSpec` for `ty` and coerce `value` to the
/// matching ABI shape. Sub-i32 ints sign-extend to i32; `f32`
/// promotes to `f64`; pointer kinds go through `ptrtoint i64` so
/// the variadic boundary stays well-defined.
///
/// The (fmt-string, wrapper-symbol) pair comes from
/// `axle_common::abi::printf_spec` — single source of truth for
/// the printf family ABI.
fn coerce_print_arg<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
    ty: &HirType,
) -> Result<
    (
        &'static axle_common::abi::printf_spec::PrintfSpec,
        BasicValueEnum<'ctx>,
    ),
    CodegenError,
> {
    use axle_common::abi::printf_spec::{
        PRINTF_CHAR_SPEC, PRINTF_D_SPEC, PRINTF_F_SPEC, PRINTF_LD_SPEC, PRINTF_S_SPEC,
    };
    match ty {
        // Bool is i1: zero-extend, never sign-extend (sext i1 1 → -1).
        HirType::Bool => Ok((&PRINTF_D_SPEC, zext_to_i32(cg, value)?)),
        HirType::I8 | HirType::I16 | HirType::I32 => Ok((&PRINTF_D_SPEC, sext_to_i32(cg, value)?)),
        HirType::I64 => Ok((&PRINTF_LD_SPEC, value)),
        // The narrow unsigned widths **zero**-extend, and to `i64` rather than
        // `i32`: `u32(4000000000)` is not an `i32` at all, and sign-extending
        // it would print a negative number. Every value of `u8`/`u16`/`u32`
        // is an `i64`, so `%ld` renders each of them exactly.
        HirType::U8 | HirType::U16 | HirType::U32 => Ok((&PRINTF_LD_SPEC, zext_to_i64(cg, value)?)),
        HirType::F32 => Ok((&PRINTF_F_SPEC, fpext_to_f64(cg, value)?)),
        HirType::F64 => Ok((&PRINTF_F_SPEC, value)),
        // Char is i32 in HIR (types.rs maps Char → i32).
        HirType::Char => Ok((&PRINTF_CHAR_SPEC, value)),
        // String is an opaque pointer to a C string in HIR.
        HirType::String => Ok((&PRINTF_S_SPEC, value)),
        // Class instances / borrows / nullable: ptrtoint so the typed
        // wrapper receives an i64, avoiding variadic-boundary UB.
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Nullable(_) => Ok((&PRINTF_LD_SPEC, ptr_to_i64(cg, value)?)),
        // Every remaining variant is enumerated so a new `HirType`
        // breaks this match (CONV-003) and forces a deliberate
        // print-spec decision instead of silently falling into
        // "unsupported". These all reach `print` only via a sema /
        // codegen drift; the typed `internal_err` flags the bug.
        // `u64` is the one integer the printf family cannot carry: its
        // widest argument is an `i64`, and the runtime renders that argument
        // through `i64`'s `Display`, so every `u64` above `i64::MAX` would
        // print as a negative number. A faithful spelling needs a runtime
        // entry point that takes the value unsigned.
        HirType::U64
        | HirType::Unit
        | HirType::ArenaRef(..)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TypeParam(_)
        | HirType::Error => Err(internal_err(msg::print_unsupported_hir_type(ty))),
    }
}

/// Zero-extend an integer to `i64` — the widening an unsigned source needs,
/// where `sext` would invent a sign bit the value does not have. Pass-through
/// for a value already `i64`-wide and for non-int operands.
fn zext_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    Ok(match value {
        BasicValueEnum::IntValue(iv) if iv.get_type().get_bit_width() < 64 => cg
            .ir()
            .int_z_extend(iv, i64_ty, labels::LL_PRINT_ZEXT)?
            .into(),
        other => other,
    })
}

/// Sign-extend a sub-i32 integer to i32. Pass-through for i32 and
/// non-int operands (the latter only happens via type-check
/// upstream — kept defensive).
fn sext_to_i32<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    Ok(match value {
        BasicValueEnum::IntValue(iv) if iv.get_type().get_bit_width() < 32 => cg
            .ir()
            .int_s_extend(iv, i32_ty, labels::LL_PRINT_SEXT)?
            .into(),
        other => other,
    })
}

/// Zero-extend a sub-i32 integer to i32. Used for `Bool` (i1) so
/// `true` prints as `1`, not `-1` (which `sext i1` would produce).
fn zext_to_i32<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i32_ty = cg.context.i32_type();
    Ok(match value {
        BasicValueEnum::IntValue(iv) if iv.get_type().get_bit_width() < 32 => cg
            .ir()
            .int_z_extend(iv, i32_ty, labels::LL_PRINT_ZEXT)?
            .into(),
        other => other,
    })
}

/// Float-extend an `f32` to `f64`. Pass-through for `f64` and
/// non-float operands: `fpext` must widen, so an already-`f64` value
/// is returned as-is — feeding it to `float_ext` would emit an invalid
/// `fpext double to double`. Guarding on `f32` keeps that shape
/// unreachable regardless of the caller.
fn fpext_to_f64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let f64_ty = cg.context.f64_type();
    let f32_ty = cg.context.f32_type();
    Ok(match value {
        BasicValueEnum::FloatValue(fv) if fv.get_type() == f32_ty => cg
            .ir()
            .float_ext(fv, f64_ty, labels::LL_PRINT_FPEXT)?
            .into(),
        other => other,
    })
}

/// `ptrtoint` a pointer value to `i64` so the variadic printf
/// wrapper receives a well-defined width regardless of pointer
/// width on the target.
fn ptr_to_i64<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let i64_ty = cg.context.i64_type();
    let as_int = cg.ir().ptr_to_int(
        expect_ptr(value, "print: ptr_to_i64 operand is a pointer")?,
        i64_ty,
        labels::LL_PTR_INT,
    )?;
    Ok(as_int.into())
}

/// Declare (idempotently) a typed `axle_printf_*` function from
/// `axle_runtime.lib`. `params` must match the runtime signature:
/// `(i8* fmt, T arg) -> i32` (or just `(i8* fmt) -> i32` for `_0`).
fn declare_axle_printf<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    name: &str,
    params: &[BasicMetadataTypeEnum<'ctx>],
) -> Result<FunctionValue<'ctx>, CodegenError> {
    let fn_ty = cg.context.i32_type().fn_type(params, false);
    cg.declare_runtime_fn(name, fn_ty)
}
