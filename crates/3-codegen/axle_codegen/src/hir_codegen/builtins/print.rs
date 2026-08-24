//! `print(...)` / `println(...)` lowering — typed `axle_printf_*`
//! wrappers from `axle_runtime.lib`.
//!
//! One call per arg, plus a trailing `axle_printf_0("\n")` for
//! `println`. The typed wrappers (sext to i32, fpext to f64,
//! ptrtoint to i64) keep the variadic boundary well-defined and
//! sidestep the direct `printf` / ucrt.lib dependency.

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::expr::leaves::string_literal::intern_cstring;
use crate::hir_codegen::nullable;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use axle_codegen_kernel::{expect_int, expect_ptr};
use axle_common::abi::fn_name;
use axle_common::abi::printf_spec::PrintfSpec;
use axle_hir::{HirExpr, HirType};
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::{BasicValueEnum, FunctionValue};
use inkwell::{AddressSpace, IntPredicate};

/// Which stream a `print`/`println` family call writes to — `PRINT` /
/// `PRINTLN` write stdout, `EPRINT` / `EPRINTLN` write stderr
/// (`hir_codegen::builtins::mod`'s four dispatcher rows each fix one).
/// Threaded through so [`coerce_print_arg`]'s per-`HirType` format-spec
/// choice is written once and shared by both streams; [`stream_spec`] is
/// the only place that reads it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PrintStream {
    Stdout,
    Stderr,
}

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
    stream: PrintStream,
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
        emit_print_arg(cg, arg, trailing_nl, stream)?;
    }
    if append_newline && args.is_empty() {
        let ptr_ty = cg.context.ptr_type(AddressSpace::default());
        let nl = intern_cstring(cg, "\n", labels::LL_CSTR)?;
        let printf_0_symbol = match stream {
            PrintStream::Stdout => fn_name::PRINTF_0,
            PrintStream::Stderr => fn_name::EPRINTF_0,
        };
        let printf_0 = declare_axle_printf(cg, printf_0_symbol, &[ptr_ty.into()])?;
        cg.ir()
            .call(printf_0, &[nl.into()], labels::LL_PRINTLN_NL)?;
    }
    // print/println return void at the source level; HIR models the
    // call as having `Unit` type — represented by `cg.unit_placeholder()`
    // (an `i8 0`) so surrounding expression slots stay populated.
    Ok(cg.unit_placeholder())
}

/// Swap a stdout [`PrintfSpec`] for its stderr twin — same format string, a
/// distinct `axle_eprintf_*` runtime entry point. Paired here rather than
/// re-derived from the `HirType`, so `coerce_print_arg`'s exhaustive type
/// match stays the one place that decides `%d` vs `%c` vs `%s` vs `%f`; this
/// only decides which stream runs whatever it decided. A no-op for
/// [`PrintStream::Stdout`].
///
/// The pairing is on the **whole spec**, not on its symbol: `%c` and `%d`
/// share the `axle_printf_d` wrapper (a char is an i32 code point), so a
/// symbol-keyed lookup cannot tell them apart and renders every stderr
/// `char` as its numeric code. The format string is the half that carries
/// the difference, so both halves are matched.
///
/// # Errors
/// [`internal_err`] when `spec` is a stdout spec with no twin in the table —
/// a construction bug (a new `printf_spec` row added on one side only).
/// Refusing is the point: the alternatives are printing to the wrong stream
/// or under the wrong directive, and both are silent.
fn stream_spec(
    stream: PrintStream,
    spec: &'static PrintfSpec,
) -> Result<&'static PrintfSpec, CodegenError> {
    use axle_common::abi::printf_spec::{
        EPRINTF_CHAR_SPEC, EPRINTF_D_SPEC, EPRINTF_F_SPEC, EPRINTF_LD_SPEC, EPRINTF_LU_SPEC,
        EPRINTF_S_SPEC, PRINTF_CHAR_SPEC, PRINTF_D_SPEC, PRINTF_F_SPEC, PRINTF_LD_SPEC,
        PRINTF_LU_SPEC, PRINTF_S_SPEC,
    };
    if stream == PrintStream::Stdout {
        return Ok(spec);
    }
    match *spec {
        PRINTF_S_SPEC => Ok(&EPRINTF_S_SPEC),
        PRINTF_LD_SPEC => Ok(&EPRINTF_LD_SPEC),
        PRINTF_LU_SPEC => Ok(&EPRINTF_LU_SPEC),
        PRINTF_F_SPEC => Ok(&EPRINTF_F_SPEC),
        PRINTF_CHAR_SPEC => Ok(&EPRINTF_CHAR_SPEC),
        PRINTF_D_SPEC => Ok(&EPRINTF_D_SPEC),
        _ => Err(internal_err(msg::printf_spec_has_no_stderr_twin(
            spec.symbol,
            spec.fmt,
        ))),
    }
}

/// What `print` needs to emit one argument: the format/wrapper pair, the value
/// coerced to the wrapper's ABI shape, and — for a nullable — the `i1` that is
/// true when the value is absent.
type PrintArg<'ctx> = (
    &'static axle_common::abi::printf_spec::PrintfSpec,
    BasicValueEnum<'ctx>,
    Option<inkwell::values::IntValue<'ctx>>,
);

/// What a null prints as. A format string with no directive renders its
/// literal and ignores the argument, so this doubles as the "no value here"
/// format.
const NULL_TEXT: &str = "null";

/// A zero of `v`'s own type — the placeholder an absent nullable's payload is
/// replaced by, so no undef crosses the call boundary.
fn zero_like<'ctx>(cg: &ProgramCodegen<'ctx, '_>, v: BasicValueEnum<'ctx>) -> BasicValueEnum<'ctx> {
    match v {
        BasicValueEnum::IntValue(i) => i.get_type().const_zero().into(),
        BasicValueEnum::FloatValue(f) => f.get_type().const_zero().into(),
        BasicValueEnum::PointerValue(p) => p.get_type().const_null().into(),
        other => {
            let _ = cg;
            other
        }
    }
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
    stream: PrintStream,
) -> Result<(), CodegenError> {
    let value = cg.lower_expr(arg)?;
    let (spec, call_val, absent) = coerce_print_arg(cg, value, &arg.ty)?;
    let spec = stream_spec(stream, spec)?;
    let ptr_ty = cg.context.ptr_type(AddressSpace::default());
    // Embed `\n` in the fmt string when this is the last arg of a
    // `println` call. `intern_cstring` builds a private global per
    // unique string so both shapes (`"%d"` and `"%d\n"`) cohabit
    // without colliding.
    let fmt_of = |cg: &mut ProgramCodegen<'ctx, 'hir>, body: &str| {
        if trailing_newline {
            let mut owned = String::with_capacity(body.len() + 1);
            owned.push_str(body);
            owned.push('\n');
            intern_cstring(cg, &owned, labels::LL_CSTR)
        } else {
            intern_cstring(cg, body, labels::LL_CSTR)
        }
    };
    let fmt_ptr = fmt_of(cg, spec.fmt)?;
    // A nullable that is null prints `null`, and it does so by **selecting the
    // format string** rather than by branching: a format with no directive
    // renders its literal and ignores the argument, so both arms are the one
    // call that was already here.
    let fmt_ptr = match absent {
        None => fmt_ptr,
        Some(is_null) => {
            let null_fmt = fmt_of(cg, NULL_TEXT)?;
            let chosen = cg
                .ir()
                .select(is_null, null_fmt, fmt_ptr, labels::LL_PRINT_NULL_FMT)?;
            expect_ptr(chosen, "the selected print format is a string pointer")?
        }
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
) -> Result<PrintArg<'ctx>, CodegenError> {
    use axle_common::abi::printf_spec::{
        PRINTF_CHAR_SPEC, PRINTF_D_SPEC, PRINTF_F_SPEC, PRINTF_LD_SPEC, PRINTF_LU_SPEC,
        PRINTF_S_SPEC,
    };
    match ty {
        // Bool is i1: zero-extend, never sign-extend (sext i1 1 → -1).
        HirType::Bool => Ok((&PRINTF_D_SPEC, zext_to_i32(cg, value)?, None)),
        HirType::I8 | HirType::I16 | HirType::I32 => {
            Ok((&PRINTF_D_SPEC, sext_to_i32(cg, value)?, None))
        }
        HirType::I64 => Ok((&PRINTF_LD_SPEC, value, None)),
        // The narrow unsigned widths **zero**-extend, and to `i64` rather than
        // `i32`: `u32(4000000000)` is not an `i32` at all, and sign-extending
        // it would print a negative number. Every value of `u8`/`u16`/`u32`
        // is an `i64`, so `%ld` renders each of them exactly.
        HirType::U8 | HirType::U16 | HirType::U32 => {
            Ok((&PRINTF_LD_SPEC, zext_to_i64(cg, value)?, None))
        }
        HirType::F32 => Ok((&PRINTF_F_SPEC, fpext_to_f64(cg, value)?, None)),
        HirType::F64 => Ok((&PRINTF_F_SPEC, value, None)),
        // Char is i32 in HIR (types.rs maps Char → i32).
        HirType::Char => Ok((&PRINTF_CHAR_SPEC, value, None)),
        // String is an opaque pointer to a C string in HIR.
        HirType::String => Ok((&PRINTF_S_SPEC, value, None)),
        // Class instances / borrows: ptrtoint so the typed wrapper receives an
        // i64, avoiding variadic-boundary UB.
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_) => Ok((&PRINTF_LD_SPEC, ptr_to_i64(cg, value)?, None)),
        // `T | null` prints its value, or `null`.
        //
        // Both halves reduce to the same two questions — *is it absent*, and
        // *how does the inner type print* — so both recurse on `inner` for the
        // second. What differs is only how the value is reached:
        //
        // - a nullable over a **value** primitive is a tagged `{ i1, T }`
        //   pair, so the payload is extracted and the tag answers the first
        //   question;
        // - a nullable over a **pointer** is the pointer itself, with `null`
        //   as its own sentinel, so the value is already the inner's
        //   representation and the question is a null compare.
        //
        // Treating both as a pointer is what made `println(xs.get(0))` on an
        // `ArrayList<i32>` an internal error, and printed a `string | null` as
        // its address. `nullable::is_tagged_nullable_inner` is the single
        // decider of which shape a nullable has.
        HirType::Nullable(inner) => {
            let (absent, payload) = if nullable::is_tagged_nullable_inner(cg, inner) {
                let present = nullable::present_flag(cg, value)?
                    .ok_or_else(|| internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT))?;
                let payload = nullable::extract_value(cg, value)?;
                (cg.ir().not(present, labels::LL_PRINT_IS_NULL)?, payload)
            } else {
                // Compared as an integer rather than against a null pointer:
                // the guarded builder's compare takes integers, and the
                // address is the whole of the question either way.
                let as_int = ptr_to_i64(cg, value)?;
                let int_v = expect_int(as_int, "a pointer-shaped nullable ptrtoints to an i64")?;
                let zero = int_v.get_type().const_zero();
                let is_null =
                    cg.ir()
                        .int_compare(IntPredicate::EQ, int_v, zero, labels::LL_PRINT_IS_NULL)?;
                (is_null, value)
            };
            let (spec, coerced, _) = coerce_print_arg(cg, payload, inner)?;
            // An absent value's payload was never written, so it is passed as
            // a zero rather than as whatever the slot held. The `null` format
            // ignores it either way; what this avoids is undef crossing a call
            // boundary.
            let zero = zero_like(cg, coerced);
            let arg = cg
                .ir()
                .select(absent, zero, coerced, labels::LL_PRINT_NULL_VALUE)?;
            Ok((spec, arg, Some(absent)))
        }
        // Every remaining variant is enumerated so a new `HirType`
        // breaks this match (CONV-003) and forces a deliberate
        // print-spec decision instead of silently falling into
        // "unsupported". These all reach `print` only via a sema /
        // codegen drift; the typed `internal_err` flags the bug.
        // Same 64 bits as the `i64` arm, a different runtime entry point: the
        // spec decides which `Display` renders them, and `%ld` would print
        // every value above `i64::MAX` as a negative number.
        HirType::U64 => Ok((&PRINTF_LU_SPEC, value, None)),
        HirType::Unit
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
